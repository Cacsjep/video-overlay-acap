//! Uploads are converted on the camera, in the background: whatever arrives (from the page or
//! over the API) and is not yet the kind of file the camera plays with the least CPU becomes
//! MPEG-2 in a transport stream (overlaycore::video::convert). The clip keeps its name, so an event rule
//! or a script that names it goes on working.
//!
//! One clip at a time, at low priority, on THREADS threads each in the decoder and the encoder:
//! the owner allows the converter up to 70 % of the camera's CPU while nothing plays. While a clip
//! plays it works in short steps with long pauses, so both together stay inside the 30 % the app
//! may take then.

use crate::{megabytes, Clip};
use overlaycore::{sys, video};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// A file whose pieces stopped coming this long ago is taken for complete, if the upload did not
/// say how large the file is.
const QUIET: Duration = Duration::from_secs(5);
/// Left free in a storage beside the converted file.
const RESERVE: u64 = 32 * 1024 * 1024;

/// Threads inside the decoder and inside the encoder. Measured on ARTPEC-8 (four cores): see the README.
const THREADS: u32 = 3;

type Key = (String, u64, u64);

pub enum Stage {
    Ready,
    /// Not looked at yet, or its turn has not come.
    Waiting,
    /// The share that is done, 0 to 1.
    Converting(f64),
    /// It stays as it was uploaded; why.
    Failed(String),
}

#[derive(Default)]
struct State {
    /// Uploads under way: when the last piece came and how large the file will be (0: not said).
    arriving: HashMap<String, (Instant, u64)>,
    /// Files that were looked at: None is fine as it is (or converted), Some why it could not be.
    known: HashMap<Key, Option<String>>,
    /// The clip being converted and the share that is done.
    job: Option<(String, f64)>,
    cancel: bool,
    /// The last conversion that was done, as JSON: for seeing what it cost.
    last: Option<String>,
}

/// CPU time this process has used, in seconds (utime + stime of /proc/self/stat, 100 ticks a second).
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap_or("").split_whitespace().collect();
    let ticks = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (ticks(11) + ticks(12)) / 100.0
}

/// The last finished conversion as JSON, or "null".
pub fn last() -> String {
    STATE.lock().unwrap().last.clone().unwrap_or_else(|| "null".into())
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

fn key(clip: &Clip) -> Key {
    (clip.name.clone(), clip.size, clip.changed)
}

/// A piece of an upload arrived. `whole`: the size of the file as the upload announced it, or 0.
pub fn piece(name: &str, whole: u64) {
    let mut state = STATE.lock().unwrap();
    let whole = if whole > 0 { whole } else { state.arriving.get(name).map(|a| a.1).unwrap_or(0) };
    state.arriving.insert(name.to_string(), (Instant::now(), whole));
    if state.job.as_ref().is_some_and(|job| job.0 == name) {
        state.cancel = true;
    }
}

/// A clip was deleted.
pub fn gone(name: &str) {
    let mut state = STATE.lock().unwrap();
    state.arriving.remove(name);
    if state.job.as_ref().is_some_and(|job| job.0 == name) {
        state.cancel = true;
    }
}

pub fn stage(clip: &Clip) -> Stage {
    let state = STATE.lock().unwrap();
    if let Some((_, share)) = state.job.as_ref().filter(|job| job.0 == clip.name) {
        return Stage::Converting(*share);
    }
    match state.known.get(&key(clip)) {
        Some(None) => Stage::Ready,
        Some(Some(why)) => Stage::Failed(why.clone()),
        None => Stage::Waiting,
    }
}

/// May the clip be played now? Not while it is being converted or waits for it: the file as it
/// was uploaded is what the camera plays badly.
pub fn playable(clip: &Clip) -> Result<(), String> {
    match stage(clip) {
        Stage::Ready | Stage::Failed(_) => Ok(()),
        Stage::Converting(share) => Err(format!("{} is being converted for the camera ({:.0} % done). Play it when that is finished.", clip.name, share * 100.0)),
        // Not looked at yet: a file that needs no conversion plays at once.
        Stage::Waiting => match video::source(&clip.path.to_string_lossy()) {
            Ok(source) if !source.fits() => Err(format!("{} is waiting to be converted for the camera. Play it when that is finished (see api/media).", clip.name)),
            _ => Ok(()),
        },
    }
}

/// Starts the thread. `playing` says whether a clip plays right now.
pub fn start(playing: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        extern "C" {
            // sys/resource.h. On Linux, "process 0" is the calling thread.
            fn setpriority(which: std::ffi::c_int, who: u32, priority: std::ffi::c_int) -> std::ffi::c_int;
        }
        unsafe { setpriority(0, 0, 15) };
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let stores = crate::stores();
            // What a conversion left behind when the app was stopped in the middle of it.
            for folder in stores.iter().filter_map(|s| s.folder.as_ref()) {
                for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') && name.ends_with(".converting") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            let clips = crate::clips(&stores);
            let next = {
                let mut state = STATE.lock().unwrap();
                state.known.retain(|k, _| clips.iter().any(|c| key(c) == *k));
                state.arriving.retain(|_, a| a.0.elapsed() < Duration::from_secs(60));
                let complete = |c: &Clip| match state.arriving.get(&c.name) {
                    Some((last, whole)) => (*whole > 0 && c.size >= *whole) || last.elapsed() >= QUIET,
                    None => true,
                };
                clips.iter().find(|c| !state.known.contains_key(&key(c)) && complete(c)).cloned()
            };
            let Some(clip) = next else { continue };
            let verdict = work(&clip, &playing);
            let mut state = STATE.lock().unwrap();
            state.job = None;
            state.cancel = false;
            match verdict {
                // Converted or ended on the way: the file is another one now and is looked at again.
                Verdict::Again => {}
                Verdict::Fine => {
                    state.known.insert(key(&clip), None);
                }
                Verdict::Failed(why) => {
                    eprintln!("convert: {}: {why}", clip.name);
                    state.known.insert(key(&clip), Some(why));
                }
            }
        }
    });
}

enum Verdict {
    Fine,
    Again,
    Failed(String),
}

fn work(clip: &Clip, playing: &dyn Fn() -> bool) -> Verdict {
    let path = clip.path.to_string_lossy().into_owned();
    let source = match video::source(&path) {
        Ok(source) => source,
        // Not a video the camera knows: the list says so (see media), nothing to convert.
        Err(_) => return Verdict::Fine,
    };
    if source.fits() {
        return Verdict::Fine;
    }
    let folder = clip.path.parent().unwrap_or(std::path::Path::new("."));
    let (need, room) = (source.converted_size(), sys::space(folder).map(|s| s.0.saturating_sub(RESERVE)).unwrap_or(0));
    if need > room {
        return Verdict::Failed(format!("Not converted for the camera: that needs about {} beside the file, and {} are free. Delete a clip and upload it again.", megabytes(need), megabytes(room)));
    }
    let output = folder.join(format!(".{}.converting", clip.name));
    STATE.lock().unwrap().job = Some((clip.name.clone(), 0.0));
    eprintln!("convert: {} ({} {}x{}, {:.1} s) starts", clip.name, source.codec, source.width, source.height, source.duration_ms as f64 / 1000.0);
    let started = Instant::now();
    let cpu = cpu_seconds();
    let mut last = Instant::now();
    let mut tick = |share: f64| {
        {
            let mut state = STATE.lock().unwrap();
            if state.cancel {
                return false;
            }
            if let Some(job) = state.job.as_mut() {
                job.1 = share;
            }
        }
        // Beside a clip that plays: long pauses between short pieces of work, which is done on
        // several cores at once.
        if playing() {
            std::thread::sleep((last.elapsed() * 5).min(Duration::from_millis(1000)));
        }
        last = Instant::now();
        true
    };
    let result = video::convert(&path, &output.to_string_lossy(), THREADS, &mut tick);
    // The file must still be the one that was converted: an upload may have replaced it.
    let same = std::fs::metadata(&clip.path).map(|m| m.len() == clip.size).unwrap_or(false) && !STATE.lock().unwrap().cancel;
    match result {
        Ok(true) if same => match std::fs::rename(&output, &clip.path) {
            Ok(()) => {
                let seconds = started.elapsed().as_secs_f64();
                // Of all cores together. It holds what a clip that played meanwhile took, too.
                let share = (cpu_seconds() - cpu) / seconds.max(0.1) / sys::cores().max(1) as f64 * 100.0;
                eprintln!("convert: {} done in {seconds:.0} s, {share:.0} % of the CPU", clip.name);
                STATE.lock().unwrap().last = Some(format!(
                    "{{\"name\":{},\"videoSeconds\":{:.1},\"seconds\":{seconds:.1},\"cpu\":{share:.1}}}",
                    overlaycore::json::string(&clip.name), source.duration_ms as f64 / 1000.0
                ));
                Verdict::Again
            }
            Err(e) => {
                let _ = std::fs::remove_file(&output);
                Verdict::Failed(format!("Not converted for the camera: {e}"))
            }
        },
        Ok(_) => {
            let _ = std::fs::remove_file(&output);
            Verdict::Again
        }
        Err(e) => {
            let _ = std::fs::remove_file(&output);
            Verdict::Failed(format!("Not converted for the camera: {e}"))
        }
    }
}
