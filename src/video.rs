//! A video file decoded on threads of its own (FFmpeg's decoder, see dec.c), with a few decoded
//! frames waiting in a queue for the render thread.

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_longlong, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

#[repr(C)]
struct DecFrame {
    plane: [*const u8; 3],
    stride: [c_int; 3],
    width: c_int,
    height: c_int,
    chroma_width: c_int,
    chroma_height: c_int,
    reference: *mut c_void,
}

#[repr(C)]
struct DecInfo {
    width: c_int,
    height: c_int,
    fps_num: c_int,
    fps_den: c_int,
    bit_rate: c_longlong,
    duration_ms: c_longlong,
    codec: [c_char; 32],
    pixel_format: [c_char; 32],
    profile: [c_char; 32],
    b_frames: c_int,
}

extern "C" {
    fn dec_open(path: *const c_char, threads: c_int, looped: c_int, info: *mut DecInfo, err: *mut c_char, err_size: c_int) -> *mut c_void;
    fn dec_next(dec: *mut c_void, out: *mut DecFrame, err: *mut c_char, err_size: c_int) -> c_int;
    fn dec_close(dec: *mut c_void);
    fn dec_frame_free(reference: *mut c_void);
}

/// A decoded picture: luma, then the two chroma planes at half size. The planes are the decoder's
/// own memory (no copy): rows are `strides[i]` bytes apart, of which the first are the picture.
/// Dropping the picture gives the memory back to the decoder.
pub struct Picture {
    pub planes: [*const u8; 3],
    pub strides: [usize; 3],
    reference: *mut c_void,
}

// The memory is reference-counted by FFmpeg with atomic counters; a picture has one owner.
unsafe impl Send for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe { dec_frame_free(self.reference) };
    }
}

#[derive(Clone, Debug)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bit_rate: i64,
    pub duration_ms: i64,
    pub codec: String,
    /// The codec's profile as FFmpeg names it ("High", "Main", ...), and whether pictures
    /// are stored out of order (B-frames), which costs more to decode.
    pub profile: String,
    pub b_frames: bool,
}

#[repr(C)]
struct ConvInfo {
    width: c_int,
    height: c_int,
    fps_num: c_int,
    fps_den: c_int,
    duration_ms: c_longlong,
    codec: [c_char; 32],
    pixel_format: [c_char; 32],
    rotation: c_int,
}

extern "C" {
    fn conv_probe(path: *const c_char, info: *mut ConvInfo, err: *mut c_char, err_size: c_int) -> c_int;
    fn conv_run(input: *const c_char, output: *const c_char, threads: c_int, tick: unsafe extern "C" fn(*mut c_void, f64) -> c_int, user: *mut c_void, err: *mut c_char, err_size: c_int) -> c_int;
}

/// What an uploaded file holds, as far as it matters for converting it (see conv.c).
#[derive(Clone, Debug)]
pub struct Source {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_ms: i64,
    pub codec: String,
    pub pixel_format: String,
    /// Degrees the picture is turned for showing.
    pub rotation: u32,
}

impl Source {
    /// Is the file already what the camera plays with the least CPU? Then it is left as it is.
    pub fn fits(&self) -> bool {
        self.codec == "mpeg2video" && self.width <= 1920 && self.height <= 1088 && self.fps <= 30.5 && self.rotation == 0 && (self.pixel_format == "yuv420p" || self.pixel_format == "yuvj420p")
    }

    /// Bytes the converted file will take, roughly (the rate conv.c asks the encoder for).
    pub fn converted_size(&self) -> u64 {
        let (w, h) = if self.rotation % 180 == 90 { (self.height, self.width) } else { (self.width, self.height) };
        let scale = (1920.0 / w.max(1) as f64).min(1080.0 / h.max(1) as f64).min(1.0);
        let rate = (w as f64 * scale * h as f64 * scale * 2.9).max(1_500_000.0);
        (self.duration_ms.max(0) as f64 / 1000.0 * rate / 8.0 * 1.1) as u64
    }
}

/// What a file holds, without decoding it. An Err says why it cannot be converted.
pub fn source(path: &str) -> Result<Source, String> {
    let c_path = CString::new(path).map_err(|_| "The file name holds a zero byte".to_string())?;
    let mut err = [0 as c_char; 256];
    let mut info: ConvInfo = unsafe { std::mem::zeroed() };
    if unsafe { conv_probe(c_path.as_ptr(), &mut info, err.as_mut_ptr(), err.len() as c_int) } != 0 {
        return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
    }
    Ok(Source {
        width: info.width.max(0) as u32,
        height: info.height.max(0) as u32,
        fps: if info.fps_den > 0 { info.fps_num as f64 / info.fps_den as f64 } else { 0.0 },
        duration_ms: info.duration_ms,
        codec: unsafe { CStr::from_ptr(info.codec.as_ptr()) }.to_string_lossy().into_owned(),
        pixel_format: unsafe { CStr::from_ptr(info.pixel_format.as_ptr()) }.to_string_lossy().into_owned(),
        rotation: info.rotation.max(0) as u32,
    })
}

/// Converts `input` into `output`: MPEG-2 in a transport stream, 25 pictures a second, at most
/// full HD. Runs on the calling thread until it is done, with `threads` threads each inside the
/// decoder and the encoder. `tick` gets the share that is done (0 to
/// 1) after every picture; it may wait, and it ends the conversion by returning false.
/// Ok(true): done. Ok(false): ended by the tick. The caller removes an unfinished output.
pub fn convert(input: &str, output: &str, threads: u32, tick: &mut dyn FnMut(f64) -> bool) -> Result<bool, String> {
    unsafe extern "C" fn call(user: *mut c_void, share: f64) -> c_int {
        let tick = &mut *(user as *mut &mut dyn FnMut(f64) -> bool);
        !tick(share) as c_int
    }
    let bad = |_| "The file name holds a zero byte".to_string();
    let (c_in, c_out) = (CString::new(input).map_err(bad)?, CString::new(output).map_err(bad)?);
    let mut err = [0 as c_char; 256];
    let mut tick = tick;
    let user = &mut tick as *mut &mut dyn FnMut(f64) -> bool as *mut c_void;
    match unsafe { conv_run(c_in.as_ptr(), c_out.as_ptr(), threads as c_int, call, user, err.as_mut_ptr(), err.len() as c_int) } {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned()),
    }
}

/// Decoded pictures waiting for the render thread.
const QUEUE: usize = 4;

#[derive(Default)]
struct Shared {
    ready: VecDeque<Picture>,
    /// Milliseconds the decoder took per picture since the last `take_stats`: sum, max, count.
    decode: (f64, f64, u32),
    error: Option<String>,
    /// A file that is played once has no more pictures to come.
    ended: bool,
}

pub struct Video {
    pub info: Info,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Handle(*mut c_void);
// The decoder is used by the one thread it is moved to.
unsafe impl Send for Handle {}

impl Video {
    /// What a file holds, without decoding a picture. An Err says why this build cannot play it.
    pub fn probe(path: &str) -> Result<Info, String> {
        let (dec, info) = Self::start(path, 1, false)?;
        unsafe { dec_close(dec) };
        Ok(info)
    }

    /// Opens the file and its decoder.
    fn start(path: &str, threads: u32, looped: bool) -> Result<(*mut c_void, Info), String> {
        let c_path = CString::new(path).map_err(|_| "The file name holds a zero byte".to_string())?;
        let mut err = [0 as c_char; 256];
        let mut info: DecInfo = unsafe { std::mem::zeroed() };
        let dec = unsafe { dec_open(c_path.as_ptr(), threads as c_int, looped as c_int, &mut info, err.as_mut_ptr(), err.len() as c_int) };
        if dec.is_null() {
            return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
        }
        let info = Info {
            width: info.width.max(0) as u32,
            height: info.height.max(0) as u32,
            fps: if info.fps_den > 0 { info.fps_num as f64 / info.fps_den as f64 } else { 0.0 },
            bit_rate: info.bit_rate,
            duration_ms: info.duration_ms,
            codec: unsafe { CStr::from_ptr(info.codec.as_ptr()) }.to_string_lossy().into_owned(),
            profile: unsafe { CStr::from_ptr(info.profile.as_ptr()) }.to_string_lossy().into_owned(),
            b_frames: info.b_frames != 0,
        };
        Ok((dec, info))
    }

    /// Opens the file and starts decoding ahead. `threads`: threads inside the decoder.
    pub fn open(path: &str, threads: u32, looped: bool) -> Result<Video, String> {
        let (dec, info) = Self::start(path, threads, looped)?;
        if info.width == 0 || info.height == 0 {
            unsafe { dec_close(dec) };
            return Err("The file does not say how large its pictures are".into());
        }
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = Handle(dec);
        let size = (info.width, info.height);
        let thread = {
            let (shared, stop) = (shared.clone(), stop.clone());
            std::thread::Builder::new().name("decode".into()).spawn(move || {
                let handle = handle;
                decode(handle.0, size, &shared, &stop);
                unsafe { dec_close(handle.0) };
            })
        };
        match thread {
            Ok(thread) => Ok(Video { info, shared, stop, thread: Some(thread) }),
            Err(e) => {
                unsafe { dec_close(dec) };
                Err(format!("No decoder thread: {e}"))
            }
        }
    }

    /// Is a picture waiting?
    pub fn ready(&self) -> Result<bool, String> {
        let shared = self.shared.0.lock().unwrap();
        match &shared.error {
            Some(e) if shared.ready.is_empty() => Err(e.clone()),
            _ => Ok(!shared.ready.is_empty()),
        }
    }

    /// A file that is played once has been shown to its last picture.
    pub fn finished(&self) -> bool {
        let shared = self.shared.0.lock().unwrap();
        shared.ended && shared.ready.is_empty()
    }

    pub fn take(&self) -> Option<Picture> {
        let picture = self.shared.0.lock().unwrap().ready.pop_front();
        self.shared.1.notify_all();
        picture
    }

    /// (average ms, longest ms) the decoder took per picture since the last call.
    pub fn take_stats(&self) -> (f64, f64) {
        let mut shared = self.shared.0.lock().unwrap();
        let (sum, max, count) = std::mem::take(&mut shared.decode);
        (if count == 0 { 0.0 } else { sum / count as f64 }, max)
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.1.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.0.lock().unwrap().ready.clear();
    }
}

fn decode(dec: *mut c_void, size: (u32, u32), shared: &(Mutex<Shared>, Condvar), stop: &AtomicBool) {
    let mut err = [0 as c_char; 256];
    while !stop.load(Ordering::Relaxed) {
        // Wait for room first, so a decoded picture never waits inside the decoder.
        {
            let mut state = shared.0.lock().unwrap();
            while state.ready.len() >= QUEUE && !stop.load(Ordering::Relaxed) {
                state = shared.1.wait_timeout(state, std::time::Duration::from_millis(50)).unwrap().0;
            }
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let started = Instant::now();
        let mut frame: DecFrame = unsafe { std::mem::zeroed() };
        let code = unsafe { dec_next(dec, &mut frame, err.as_mut_ptr(), err.len() as c_int) };
        if code == 1 {
            shared.0.lock().unwrap().ended = true;
            return;
        }
        if code < 0 {
            shared.0.lock().unwrap().error = Some(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
            return;
        }
        let picture = Picture { planes: frame.plane, strides: frame.stride.map(|s| s.max(0) as usize), reference: frame.reference };
        // The textures have the size the file announced: a picture of another size, or one stored
        // bottom-up, cannot be uploaded as it is.
        let fits = frame.width as u32 == size.0 && frame.height as u32 == size.1 && (0..3).all(|i| frame.stride[i] >= if i == 0 { frame.width } else { frame.chroma_width });
        if !fits {
            shared.0.lock().unwrap().error = Some("The video changes its picture size on the way, which is not supported".into());
            return;
        }
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut state = shared.0.lock().unwrap();
        state.decode.0 += ms;
        state.decode.1 = state.decode.1.max(ms);
        state.decode.2 += 1;
        state.ready.push_back(picture);
    }
}
