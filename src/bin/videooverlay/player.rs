//! Playback: one video file at a time, decoded on the CPU, its three planes uploaded to the GPU,
//! converted to RGB in a shader and drawn straight into the overlay buffer.
//!
//! Where a clip plays is given in fractions of the picture. An overlay is made of pixels of one
//! stream, and streams have different sizes, so every stream of the camera gets an overlay of its
//! own, sized for it: the clip covers the same part of the picture in all of them. The overlays
//! exist only while a clip plays; when it ends or is stopped, the camera's own picture is back.

use overlaycore::axo::{self, Axo, Buffer};
use overlaycore::gl::{self, Gl, Target};
use overlaycore::json;
use overlaycore::sys;
use overlaycore::vdo::{Stream, Vdo};
use overlaycore::video::{Info, Video};
use std::collections::HashMap;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Where uploaded video files live in the camera's own storage, below the app's folder. Survives
/// updates of the app. Files on the SD card are in the app's folder there.
pub const MEDIA: &str = "localdata/media";
/// Fastest playback the drawing path holds (measured on ARTPEC-8: about 32 ms per full HD frame).
const MAX_FPS: f64 = 30.5;

/// What to play and where. The rectangle is in fractions of the picture, from its top left corner.
#[derive(Clone, Debug)]
pub struct Play {
    pub file: String,
    /// Where the file is: on the SD card or in the camera's own storage.
    pub path: String,
    pub looped: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub opacity: f32,
}

impl Play {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"file\":{},\"loop\":{},\"x\":{},\"y\":{},\"width\":{},\"height\":{},\"opacity\":{}}}",
            json::string(&self.file), self.looped, json::number(self.x, 4), json::number(self.y, 4), json::number(self.width, 4), json::number(self.height, 4), json::number(self.opacity as f64, 2)
        )
    }
}

#[derive(Default)]
struct State {
    /// "starting", "playing", "ended", "stopped" or "error".
    phase: &'static str,
    error: Option<String>,
    info: Option<Info>,
    shown: u64,
    dropped: u64,
    /// The last whole second: pictures shown, and the app's share of all the camera's cores in percent.
    fps: f64,
    cpu: f64,
    memory: f64,
    /// The streams the clip is drawn into right now.
    streams: Vec<Stream>,
}

pub struct Session {
    pub id: u64,
    pub play: Play,
    started: u64,
    stop: AtomicBool,
    state: Mutex<State>,
}

impl Session {
    pub fn running(&self) -> bool {
        matches!(self.state.lock().unwrap().phase, "starting" | "playing")
    }

    pub fn to_json(&self) -> String {
        let s = self.state.lock().unwrap();
        let info = s.info.as_ref().map(info_json).unwrap_or_else(|| "null".into());
        format!(
            "{{\"id\":{},\"started\":{},\"play\":{},\"phase\":{},\"error\":{},\"video\":{},\"shown\":{},\"dropped\":{},\"fps\":{},\"cpu\":{},\"memoryMb\":{},\"streams\":[{}]}}",
            self.id, self.started, self.play.to_json(), json::string(s.phase), s.error.as_deref().map(json::string).unwrap_or_else(|| "null".into()),
            info, s.shown, s.dropped, json::number(s.fps, 1), json::number(s.cpu, 1), json::number(s.memory, 0),
            s.streams.iter().map(|x| format!("{{\"width\":{},\"height\":{}}}", x.width, x.height)).collect::<Vec<_>>().join(",")
        )
    }
}

pub fn info_json(info: &Info) -> String {
    format!(
        "{{\"codec\":{},\"width\":{},\"height\":{},\"fps\":{},\"kbit\":{},\"seconds\":{}}}",
        json::string(&info.codec), info.width, info.height, json::number(info.fps, 3), info.bit_rate / 1000, json::number(info.duration_ms as f64 / 1000.0, 1)
    )
}

/// Can this build play the file at full speed? The reason if not.
pub fn playable(info: &Info) -> Result<(), String> {
    if info.fps > MAX_FPS {
        return Err(format!("{} pictures a second is more than the camera can draw: convert the clip to 25 or 30", json::number(info.fps, 2)));
    }
    if info.width > 1920 || info.height > 1088 {
        return Err(format!("{} x {} is larger than full HD: convert the clip to 1920 x 1080 or smaller", info.width, info.height));
    }
    Ok(())
}

/// A clip that plays, but costs more of the camera than it has to: what to tell its owner.
pub fn advice(info: &Info) -> Option<String> {
    let large = info.width as u64 * info.height as u64 > 1280 * 720;
    if info.codec == "h264" && large && (info.b_frames || info.profile.starts_with("High") || info.profile == "Main") {
        return Some(format!("H.264 {} at this size is heavy for the camera and may not keep up.", if info.profile.is_empty() { "of this kind" } else { &info.profile }));
    }
    // B-frames in MPEG-2 cost more too, but the file's header does not say whether it has any.
    None
}

pub struct Player {
    axo: Result<Arc<Axo>, String>,
    vdo: Result<Arc<Vdo>, String>,
    /// The camera's own resolution, read once.
    picture: (u32, u32),
    /// The session that plays, or the last one, whose end the page still shows (no thread then).
    current: Mutex<Option<(Arc<Session>, Option<std::thread::JoinHandle<()>>)>>,
}

impl Player {
    pub fn new() -> Player {
        let axo = Axo::open().map(Arc::new);
        if let Err(e) = &axo {
            eprintln!("The overlay library is not available: {e}");
        }
        let vdo = Vdo::open().map(Arc::new);
        if let Err(e) = &vdo {
            eprintln!("The video system is not available: {e}");
        }
        let picture = vdo.as_ref().ok().and_then(|vdo| vdo.picture(1).ok()).filter(|(w, h)| *w > 0 && *h > 0).unwrap_or((1920, 1080));
        Player { axo, vdo, picture, current: Mutex::new(None) }
    }

    pub fn overlay_error(&self) -> Option<&str> {
        self.axo.as_ref().err().or(self.vdo.as_ref().err()).map(|e| e.as_str())
    }

    /// The camera's own resolution: the picture the fractions of a rectangle refer to.
    pub fn picture(&self) -> (u32, u32) {
        self.picture
    }

    pub fn vdo(&self) -> Result<&Vdo, String> {
        self.vdo.as_deref().map_err(|e| e.clone())
    }

    pub fn session(&self) -> Option<Arc<Session>> {
        self.current.lock().unwrap().as_ref().map(|(session, _)| session.clone())
    }

    /// Ends what is playing and waits until its overlay is gone.
    pub fn stop(&self) {
        let mut current = self.current.lock().unwrap();
        Self::end(&mut current);
    }

    fn end(current: &mut Option<(Arc<Session>, Option<std::thread::JoinHandle<()>>)>) {
        if let Some((session, thread)) = current {
            session.stop.store(true, Ordering::Relaxed);
            // The session stays readable: its last state is what the page shows.
            if let Some(thread) = thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Starts a clip. What was playing is ended first.
    pub fn play(&self, play: Play) -> Result<Arc<Session>, String> {
        let axo = self.axo.as_ref().map_err(|e| format!("The overlay library is not available: {e}"))?.clone();
        let vdo = self.vdo.as_ref().map_err(|e| format!("The video system is not available: {e}"))?.clone();
        let mut current = self.current.lock().unwrap();
        Self::end(&mut current);
        let started = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let id = current.as_ref().map(|(s, _)| s.id + 1).unwrap_or(0).max(started);
        let session = Arc::new(Session { id, play, started, stop: AtomicBool::new(false), state: Mutex::new(State { phase: "starting", ..Default::default() }) });
        let thread = {
            let session = session.clone();
            std::thread::Builder::new().name("render".into()).spawn(move || {
                let result = render(&session, &axo, &vdo);
                let mut state = session.state.lock().unwrap();
                match result {
                    Ok(()) => state.phase = if session.stop.load(Ordering::Relaxed) { "stopped" } else { "ended" },
                    Err(e) => {
                        eprintln!("{}: {e}", session.play.file);
                        state.phase = "error";
                        state.error = Some(e);
                    }
                }
            })
        }
        .map_err(|e| format!("No render thread: {e}"))?;
        *current = Some((session.clone(), Some(thread)));
        Ok(session)
    }
}

const VERTEX: &str = "#version 300 es
in vec2 pos;
out vec2 uv;
void main() {
  // Row 0 of the overlay buffer is the top of the picture and y = -1 of the framebuffer.
  uv = pos * 0.5 + 0.5;
  gl_Position = vec4(pos, 0.0, 1.0);
}";

// The three planes of a decoded picture (YUV 4:2:0), BT.709, limited range.
const FRAGMENT: &str = "#version 300 es
precision mediump float;
in vec2 uv;
out vec4 color;
uniform sampler2D luma;
uniform sampler2D cb;
uniform sampler2D cr;
uniform float alpha;
void main() {
  float y = 1.1644 * (texture(luma, uv).r - 0.0627);
  float u = texture(cb, uv).r - 0.5;
  float v = texture(cr, uv).r - 0.5;
  color = vec4(y + 1.7927 * v, y - 0.2132 * u - 0.5329 * v, y + 2.1124 * u, alpha);
}";

/// The overlay of one stream.
struct Out {
    stream: Stream,
    overlay: i32,
    /// The clip's rectangle in pixels of this stream, and the buffers' size with their padding.
    size: (u32, u32),
    full: (u32, u32),
    format: axo::Format,
    /// A framebuffer per overlay buffer, made when the buffer is first handed out.
    targets: HashMap<u64, Target>,
}

/// The streams of the camera, asked for twice a second on a thread of its own: asking takes too
/// long for the time between two pictures.
struct Watch {
    /// The streams as last heard of, and how many times in a row asking has failed since (with
    /// the reason): one failed answer changes nothing, only a video system that stays silent does.
    list: Arc<Mutex<(Vec<Stream>, u32, String)>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    fn start(vdo: &Arc<Vdo>) -> Watch {
        // Streams of video channel 1; channel 0 are streams the camera makes for itself.
        let ask = |vdo: &Vdo| vdo.streams().map(|list| list.into_iter().filter(|s| s.channel == 1).collect::<Vec<_>>());
        let first = match ask(vdo) {
            Ok(streams) => (streams, 0, String::new()),
            Err(e) => (Vec::new(), 1, e),
        };
        let list = Arc::new(Mutex::new(first));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (vdo, list, stop) = (vdo.clone(), list.clone(), stop.clone());
            std::thread::Builder::new().name("streams".into()).spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    // Woken early when the clip ends, so stopping does not wait for this.
                    std::thread::park_timeout(Duration::from_millis(500));
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let now = ask(&vdo);
                    let mut list = list.lock().unwrap();
                    match now {
                        Ok(streams) => *list = (streams, 0, String::new()),
                        Err(e) => {
                            list.1 += 1;
                            list.2 = e;
                        }
                    }
                }
            })
        };
        Watch { list, stop, thread: thread.ok() }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// Asking for the streams may fail this many times in a row (5 seconds) before a clip gives up.
const SILENT_LIMIT: u32 = 10;
/// A stream that refused an overlay is asked again after this time.
const ASK_AGAIN: Duration = Duration::from_secs(3);

fn render(session: &Session, axo: &Axo, vdo: &Arc<Vdo>) -> Result<(), String> {
    let play = &session.play;
    // One thread inside the decoder: measured, a second one costs more CPU and shows no more pictures.
    let video = Video::open(&play.path, 1, play.looped)?;
    let info = video.info.clone();
    session.state.lock().unwrap().info = Some(info.clone());
    playable(&info)?;
    if !axo.dma_buf_supported() {
        return Err("This camera does not hand out overlay buffers the GPU can draw into".into());
    }
    let gl = Gl::new()?;
    let watch = Watch::start(vdo);
    let mut outs: HashMap<u32, Out> = HashMap::new();
    let result = frames(session, axo, &gl, &video, &info, &watch, &mut outs);
    let mut removed = Ok(());
    for (_, mut out) in outs.drain() {
        for (_, target) in out.targets.drain() {
            gl.release(target);
        }
        // A stream that closed has taken its overlay with it: that is no failure.
        if let Err(e) = axo.remove(out.overlay) {
            if e.code != axo::ERR_NO_STREAM && !session.stop.load(Ordering::Relaxed) && result.is_ok() {
                eprintln!("Removing an overlay: {e}");
            }
        }
    }
    session.state.lock().unwrap().streams.clear();
    removed = result.and(removed);
    removed
}

/// Makes the overlays match the streams that exist: one per stream, none for a stream that is gone.
fn follow(play: &Play, axo: &Axo, gl: &Gl, streams: &[Stream], outs: &mut HashMap<u32, Out>, refused: &mut Vec<(Stream, Instant)>) {
    // Gone, or another stream under the same number (another size).
    let gone: Vec<u32> = outs.iter().filter(|(_, out)| !streams.contains(&out.stream)).map(|(id, _)| *id).collect();
    for id in gone {
        if let Some(mut out) = outs.remove(&id) {
            for (_, target) in out.targets.drain() {
                gl.release(target);
            }
            let _ = axo.remove(out.overlay);
        }
    }
    refused.retain(|(stream, since)| streams.contains(stream) && since.elapsed() < ASK_AGAIN);
    for stream in streams {
        if outs.contains_key(&stream.id) || refused.iter().any(|(r, _)| r == stream) {
            continue;
        }
        // The rectangle in pixels of this stream, even and inside the picture.
        let pixels = |fraction: f64, of: u32| (((fraction.clamp(0.0, 1.0) * of as f64).round() as u32) & !1).clamp(2.min(of), of);
        let size = (pixels(play.width, stream.width), pixels(play.height, stream.height));
        match axo.create(Some(stream.id), size.0, size.1, play.x.clamp(0.0, 1.0), play.y.clamp(0.0, 1.0), axo::FLAGS_GPU, 3, true) {
            Ok(overlay) => {
                outs.insert(stream.id, Out { stream: *stream, overlay: overlay.id, size, full: (overlay.full_width, overlay.full_height), format: overlay.format, targets: HashMap::new() });
            }
            // A stream that takes no overlays, or one that closed meanwhile: left alone for a while.
            Err(e) => {
                eprintln!("No overlay on the stream {} ({} x {}): {e}", stream.id, stream.width, stream.height);
                refused.push((*stream, Instant::now()));
            }
        }
    }
}

fn frames(session: &Session, axo: &Axo, gl: &Gl, video: &Video, info: &Info, watch: &Watch, outs: &mut HashMap<u32, Out>) -> Result<(), String> {
    let g = &gl.gl;
    let program = gl.program(VERTEX, FRAGMENT)?;
    let (cw, ch) = (info.width.div_ceil(2), info.height.div_ceil(2));
    let planes = [(c"luma", info.width, info.height), (c"cb", cw, ch), (c"cr", cw, ch)];
    let mut textures = [0 as c_uint; 3];
    unsafe {
        (g.glUseProgram)(program);
        (g.glUniform1f)(gl.uniform(program, c"alpha"), session.play.opacity.clamp(0.0, 1.0));
        static QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        let mut buffer = 0;
        (g.glGenBuffers)(1, &mut buffer);
        (g.glBindBuffer)(gl::ARRAY_BUFFER, buffer);
        (g.glBufferData)(gl::ARRAY_BUFFER, std::mem::size_of_val(&QUAD) as isize, QUAD.as_ptr() as *const c_void, gl::STATIC_DRAW);
        (g.glVertexAttribPointer)(0, 2, gl::FLOAT, 0, 0, std::ptr::null());
        (g.glEnableVertexAttribArray)(0);
        (g.glPixelStorei)(gl::UNPACK_ALIGNMENT, 1);
        for (unit, (uniform, w, h)) in planes.iter().enumerate() {
            (g.glActiveTexture)(gl::TEXTURE0 + unit as c_uint);
            (g.glGenTextures)(1, &mut textures[unit]);
            (g.glBindTexture)(gl::TEXTURE_2D, textures[unit]);
            // Linear: the picture is scaled to the rectangle by the GPU.
            for (name, value) in [(gl::TEXTURE_MIN_FILTER, gl::LINEAR), (gl::TEXTURE_MAG_FILTER, gl::LINEAR), (gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE), (gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE)] {
                (g.glTexParameteri)(gl::TEXTURE_2D, name, value);
            }
            (g.glTexImage2D)(gl::TEXTURE_2D, 0, gl::R8 as c_int, *w as c_int, *h as c_int, 0, gl::RED, gl::UNSIGNED_BYTE, std::ptr::null());
            (g.glUniform1i)(gl.uniform(program, uniform), unit as c_int);
        }
    }
    gl.check("setting up the picture")?;

    // Draws the picture that is in the textures into a buffer of one stream's overlay.
    let draw = |out: &mut Out, buffer: &Buffer| -> Result<(), String> {
        if !out.targets.contains_key(&buffer.id) {
            let fd = axo.dma_buf_fd(buffer);
            if fd < 0 {
                return Err("The overlay buffer has no dma-buf".into());
            }
            out.targets.insert(buffer.id, gl.target(fd, out.full.0, out.full.1, out.format)?);
        }
        unsafe {
            (g.glBindFramebuffer)(gl::FRAMEBUFFER, out.targets[&buffer.id].framebuffer);
            if out.full != out.size {
                // The padding the device adds stays transparent.
                (g.glViewport)(0, 0, out.full.0 as c_int, out.full.1 as c_int);
                (g.glClearColor)(0.0, 0.0, 0.0, 0.0);
                (g.glClear)(gl::COLOR_BUFFER_BIT);
            }
            (g.glViewport)(0, 0, out.size.0 as c_int, out.size.1 as c_int);
            (g.glDrawArrays)(gl::TRIANGLE_STRIP, 0, 4);
        }
        Ok(())
    };

    let period = 1.0 / if info.fps >= 1.0 { info.fps } else { 25.0 };
    // The decoder needs a moment for its first pictures.
    let asked = Instant::now();
    while !video.ready()? && !video.finished() && asked.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut started = Instant::now();
    let mut cpu = sys::Cpu::default();
    cpu.sample(1.0);
    let (mut second, mut shown_in_second, mut last) = (1u64, 0u32, started);
    let mut frame: u64 = 0;
    let mut known: Vec<Stream> = Vec::new();
    let mut refused: Vec<(Stream, Instant)> = Vec::new();
    loop {
        if session.stop.load(Ordering::Relaxed) || video.finished() {
            return Ok(());
        }
        let streams = {
            let list = watch.list.lock().unwrap();
            if list.1 >= SILENT_LIMIT {
                return Err(format!("Asking for the camera's streams: {}", list.2));
            }
            list.0.clone()
        };
        if streams != known || outs.len() + refused.len() != streams.len() || refused.iter().any(|(_, since)| since.elapsed() >= ASK_AGAIN) {
            follow(&session.play, axo, gl, &streams, outs, &mut refused);
            session.state.lock().unwrap().streams = streams.iter().copied().filter(|s| outs.contains_key(&s.id)).collect();
            known = streams;
        }
        if outs.is_empty() && session.play.looped {
            // Nobody watches a stream: a looped clip waits where it is, and the decoder with it
            // (its queue is full), so the app takes no CPU until somebody watches again.
            // A clip that is played once goes on instead, so that it ends when it should.
            let waiting = Instant::now();
            {
                let mut state = session.state.lock().unwrap();
                state.phase = "playing";
                state.fps = 0.0;
                state.cpu = 0.0;
            }
            std::thread::sleep(Duration::from_millis(100));
            started += waiting.elapsed();
            last = Instant::now();
            cpu.sample(1.0);
            shown_in_second = 0;
            continue;
        }
        let due = started + Duration::from_secs_f64(period * frame as f64);
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
        } else {
            // Behind by whole pictures: the time moves on, the clip does not skip ahead.
            let behind = ((now - due).as_secs_f64() / period) as u64;
            frame += behind;
        }
        frame += 1;
        if !video.ready()? {
            session.state.lock().unwrap().dropped += 1;
            continue;
        }
        let Some(picture) = video.take() else { continue };
        let (mut drawn, mut waited) = (0u32, 0u32);
        let mut lost: Vec<u32> = Vec::new();
        // A buffer of every stream first, then all are drawn, then the GPU is waited for once:
        // waiting per stream costs a multiple with several streams.
        let mut buffers: Vec<(u32, Buffer)> = Vec::new();
        for (id, out) in outs.iter() {
            match axo.get_buffer(out.overlay) {
                Ok(buffer) => buffers.push((*id, buffer)),
                // No free buffer in time (a stream slower than the clip): not drawn this time.
                Err(e) if e.code == axo::ERR_WAIT => waited += 1,
                // The stream has closed, or the overlay is in trouble: it is made again later.
                Err(_) => lost.push(*id),
            }
        }
        // The picture goes to the GPU only when there is a buffer to draw it into.
        if !buffers.is_empty() {
            unsafe {
                for (unit, (_, w, h)) in planes.iter().enumerate() {
                    (g.glActiveTexture)(gl::TEXTURE0 + unit as c_uint);
                    (g.glBindTexture)(gl::TEXTURE_2D, textures[unit]);
                    // Straight from the decoder's memory, whose rows are longer than the picture is wide.
                    (g.glPixelStorei)(gl::UNPACK_ROW_LENGTH, picture.strides[unit] as c_int);
                    (g.glTexSubImage2D)(gl::TEXTURE_2D, 0, 0, 0, *w as c_int, *h as c_int, gl::RED, gl::UNSIGNED_BYTE, picture.planes[unit] as *const c_void);
                }
            }
        }
        // The GPU has its copy: the decoder gets its memory back.
        drop(picture);
        let mut failed = Ok(());
        for (id, buffer) in &buffers {
            if failed.is_ok() {
                failed = draw(outs.get_mut(id).expect("an overlay per buffer"), buffer);
            }
        }
        if !buffers.is_empty() {
            // The buffers are submitted next, so the GPU must be done with them.
            unsafe { (g.glFinish)() };
            if failed.is_ok() {
                failed = gl.check("uploading and drawing a picture");
            }
        }
        // A buffer that was handed out is always submitted.
        for (id, buffer) in buffers {
            match axo.submit(buffer) {
                Ok(()) => drawn += 1,
                Err(_) => lost.push(id),
            }
        }
        failed?;
        for id in lost {
            if let Some(mut out) = outs.remove(&id) {
                for (_, target) in out.targets.drain() {
                    gl.release(target);
                }
                let _ = axo.remove(out.overlay);
                // Not made again for this stream, which is closing.
                refused.push((out.stream, Instant::now()));
            }
        }
        if drawn > 0 {
            shown_in_second += 1;
        }
        let mut state = session.state.lock().unwrap();
        // Without a viewer the clip still moves on in time, and counts as playing.
        state.phase = "playing";
        if drawn > 0 {
            state.shown += 1;
        } else if waited > 0 {
            state.dropped += 1;
        }
        if started.elapsed().as_secs() >= second {
            let now = Instant::now();
            let seconds = (now - last).as_secs_f64();
            last = now;
            second = started.elapsed().as_secs() + 1;
            state.fps = shown_in_second as f64 / seconds.max(0.001);
            shown_in_second = 0;
            // Percent of one core, over the number of cores: the share of the whole camera.
            state.cpu = cpu.sample(seconds).process / sys::cores() as f64;
            state.memory = sys::memory_mb();
        }
    }
}
