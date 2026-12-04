//! A benchmark run: one test mode draws a full overlay at a fixed rate for a set time, and every
//! second one line of measurements is added to the run.
//!
//! Modes (the experiment of the PoC plan each one answers):
//!   idle      no overlay: the camera's own load, as the line to compare with
//!   e1-cpu    E1  an animated full picture written by the CPU into the overlay buffer
//!   e1-gpu    E1  the same drawn by the GPU straight into the overlay buffer (dma-buf)
//!   e2-rgba   E2  a new RGBA picture uploaded as a texture every frame, drawn by the GPU
//!   e2-yuv    E2  a new luma plane and a half-size chroma plane every frame, converted in a shader
//!   e5-video  E5  a video file (MPEG-2 or H.264) decoded on the CPU, its planes uploaded and converted in a shader
//!
//! Every frame shows its number as large digits at the top left, so a recording shows dropped or
//! repeated frames. The number counts time: a frame that was not drawn leaves a gap.

use overlaycore::axo::{self, Axo, Buffer, Overlay};
use overlaycore::gl::{self, Gl, Target};
use overlaycore::json;
use overlaycore::sys;
use overlaycore::video::Video;
use std::collections::HashMap;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where uploaded video files live, below the app's folder. Survives updates of the app.
pub const MEDIA: &str = "localdata/media";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Idle,
    E1Cpu,
    E1Gpu,
    E2Rgba,
    E2Yuv,
    E5Video,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::Idle, Mode::E1Cpu, Mode::E1Gpu, Mode::E2Rgba, Mode::E2Yuv, Mode::E5Video];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Idle => "idle",
            Mode::E1Cpu => "e1-cpu",
            Mode::E1Gpu => "e1-gpu",
            Mode::E2Rgba => "e2-rgba",
            Mode::E2Yuv => "e2-yuv",
            Mode::E5Video => "e5-video",
        }
    }

    pub fn parse(text: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == text)
    }

    fn gpu(self) -> bool {
        matches!(self, Mode::E1Gpu | Mode::E2Rgba | Mode::E2Yuv | Mode::E5Video)
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub mode: Mode,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub seconds: u32,
    /// Opacity of the overlay, 0 to 1.
    pub alpha: f32,
    /// Buffers the overlay cycles through: 2 or 3.
    pub buffers: u32,
    /// GPU modes: ask the device for its compressed storage, which Axis recommends with the GPU.
    pub compressed: bool,
    /// e5-video: the file in the media folder, and the threads inside the decoder.
    pub file: String,
    pub threads: u32,
    /// e5-video: start again at the end of the file. Without it the run ends with the file.
    pub looped: bool,
}

impl Config {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"mode\":{},\"width\":{},\"height\":{},\"fps\":{},\"seconds\":{},\"alpha\":{},\"buffers\":{},\"compressed\":{},\"file\":{},\"threads\":{},\"loop\":{}}}",
            json::string(self.mode.name()), self.width, self.height, self.fps, self.seconds, json::number(self.alpha as f64, 2), self.buffers, self.compressed, json::string(&self.file), self.threads, self.looped
        )
    }
}

/// Milliseconds of one step, added up over some frames.
#[derive(Clone, Copy, Default)]
struct Stat {
    sum: f64,
    max: f64,
    count: u32,
}

impl Stat {
    fn add(&mut self, ms: f64) {
        self.sum += ms;
        self.max = self.max.max(ms);
        self.count += 1;
    }
    fn merge(&mut self, other: &Stat) {
        self.sum += other.sum;
        self.max = self.max.max(other.max);
        self.count += other.count;
    }
    fn to_json(self) -> String {
        let avg = if self.count == 0 { 0.0 } else { self.sum / self.count as f64 };
        format!("{{\"avg\":{},\"max\":{}}}", json::number(avg, 3), json::number(self.max, 3))
    }
}

/// What happened to the frames of some stretch of time.
#[derive(Clone, Copy, Default)]
struct Frames {
    /// Drawn and submitted.
    shown: u32,
    /// The device had no free buffer in time (AXO_ERR_WAIT): not drawn.
    waited: u32,
    /// Not even started, because the frame before took longer than its time slot.
    skipped: u32,
    /// No stream shows the overlay (AXO_ERR_NO_STREAM).
    no_stream: u32,
    /// Shown, but getting the buffer, drawing and submitting took longer than one frame time.
    over_budget: u32,
    get: Stat,
    upload: Stat,
    /// e5-video: what the decoder took per picture, on its own threads (not part of `work`).
    decode: Stat,
    /// e5-video: no decoded picture was ready in time: not drawn.
    starved: u32,
    draw: Stat,
    submit: Stat,
    /// get + upload + draw + submit
    work: Stat,
}

impl Frames {
    fn merge(&mut self, o: &Frames) {
        self.shown += o.shown;
        self.waited += o.waited;
        self.skipped += o.skipped;
        self.no_stream += o.no_stream;
        self.over_budget += o.over_budget;
        self.get.merge(&o.get);
        self.upload.merge(&o.upload);
        self.decode.merge(&o.decode);
        self.starved += o.starved;
        self.draw.merge(&o.draw);
        self.submit.merge(&o.submit);
        self.work.merge(&o.work);
    }
    fn fields(&self) -> String {
        format!(
            "\"shown\":{},\"dropped\":{},\"waited\":{},\"skipped\":{},\"noStream\":{},\"starved\":{},\"overBudget\":{},\"decodeMs\":{},\"getMs\":{},\"uploadMs\":{},\"drawMs\":{},\"submitMs\":{},\"workMs\":{}",
            self.shown, self.waited + self.skipped + self.starved, self.waited, self.skipped, self.no_stream, self.starved, self.over_budget,
            self.decode.to_json(), self.get.to_json(), self.upload.to_json(), self.draw.to_json(), self.submit.to_json(), self.work.to_json()
        )
    }
}

#[derive(Default)]
pub struct State {
    /// One JSON object per second.
    pub samples: Vec<String>,
    second: Frames,
    total: Frames,
    /// Sums over the samples, for the averages of the summary.
    cpu_process: Stat,
    cpu_system: Stat,
    memory: Stat,
    temperature: Stat,
    pub overlay: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    /// The warm-up is over and the frames count from now on.
    pub ready: bool,
    pub elapsed: f64,
}

pub struct Run {
    pub id: u64,
    pub config: Config,
    /// Seconds since 1970 when the run started.
    pub started: u64,
    pub stop: AtomicBool,
    pub state: Mutex<State>,
}

impl Run {
    /// The run as one JSON object: what was asked, how far it is, and the totals.
    pub fn summary(&self) -> String {
        let s = self.state.lock().unwrap();
        let fps = if s.elapsed > 0.0 { s.total.shown as f64 / s.elapsed } else { 0.0 };
        format!(
            "{{\"id\":{},\"started\":{},\"config\":{},\"running\":{},\"elapsed\":{},\"fps\":{},{},\"cpuProcess\":{},\"cpuSystem\":{},\"memoryMb\":{},\"temperature\":{},\"overlay\":{},\"error\":{}}}",
            self.id, self.started, self.config.to_json(), !s.done, json::number(s.elapsed, 1), json::number(fps, 2), s.total.fields(),
            s.cpu_process.to_json(), s.cpu_system.to_json(), s.memory.to_json(),
            if s.temperature.count == 0 { "null".into() } else { s.temperature.to_json() },
            s.overlay.clone().unwrap_or_else(|| "null".into()),
            s.error.as_deref().map(json::string).unwrap_or_else(|| "null".into())
        )
    }
}

/// Starts the run on its own threads. `finished` is called once, when everything is released.
pub fn start(run: Arc<Run>, axo: Option<Arc<Axo>>, finished: impl FnOnce(&Run) + Send + 'static) {
    let render = {
        let run = run.clone();
        std::thread::Builder::new().name("render".into()).spawn(move || {
            let result = render(&run, axo.as_deref());
            let mut state = run.state.lock().unwrap();
            if let Err(e) = result {
                eprintln!("run {} ({}) failed: {e}", run.id, run.config.mode.name());
                state.error = Some(e);
            }
            state.done = true;
        })
    };
    let render = match render {
        Ok(handle) => handle,
        Err(e) => {
            let mut state = run.state.lock().unwrap();
            state.error = Some(format!("No render thread: {e}"));
            state.done = true;
            drop(state);
            finished(&run);
            return;
        }
    };
    let _ = std::thread::Builder::new().name("stats".into()).spawn(move || {
        let sources = sys::temperature_sources();
        let mut cpu = sys::Cpu::default();
        // The clock of the run starts when the warm-up is over.
        loop {
            let state = run.state.lock().unwrap();
            if state.ready || state.done {
                break;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
        cpu.sample(1.0);
        let started = Instant::now();
        let mut last = started;
        let mut n = 0u32;
        loop {
            n += 1;
            let due = started + Duration::from_secs(n as u64);
            // Short steps, so the end of the run is seen soon.
            let mut done = false;
            while Instant::now() < due && !done {
                std::thread::sleep(Duration::from_millis(20).min(due.saturating_duration_since(Instant::now())));
                done = run.state.lock().unwrap().done;
            }
            let now = Instant::now();
            let seconds = (now - last).as_secs_f64();
            last = now;
            let load = cpu.sample(seconds);
            let memory = sys::memory_mb();
            let temperature = sys::temperature(&sources);
            let mut state = run.state.lock().unwrap();
            let second = std::mem::take(&mut state.second);
            state.total.merge(&second);
            state.elapsed = (now - started).as_secs_f64();
            // The last stretch of a run is shorter than a second: it only counts in the totals.
            if !done || seconds > 0.5 {
                state.cpu_process.add(load.process);
                state.cpu_system.add(load.system);
                state.memory.add(memory);
                if let Some(t) = temperature {
                    state.temperature.add(t);
                }
                let threads: Vec<String> = load.threads.iter().filter(|(_, p)| *p >= 0.5).map(|(name, p)| format!("{}:{}", json::string(name), json::number(*p, 1))).collect();
                let sample = format!(
                    "{{\"t\":{},\"fps\":{},{},\"cpuProcess\":{},\"cpuSystem\":{},\"threads\":{{{}}},\"memoryMb\":{},\"temperature\":{}}}",
                    json::number(state.elapsed, 2), json::number(second.shown as f64 / seconds.max(0.001), 2), second.fields(),
                    json::number(load.process, 1), json::number(load.system, 1), threads.join(","), json::number(memory, 1), json::option(temperature, 1)
                );
                state.samples.push(sample);
            }
            if done {
                break;
            }
        }
        let _ = render.join();
        finished(&run);
    });
}

fn render(run: &Run, axo: Option<&Axo>) -> Result<(), String> {
    let config = &run.config;
    if config.mode == Mode::Idle {
        run.state.lock().unwrap().ready = true;
        let started = Instant::now();
        while !run.stop.load(Ordering::Relaxed) && started.elapsed().as_secs() < config.seconds as u64 {
            std::thread::sleep(Duration::from_millis(50));
        }
        return Ok(());
    }
    let axo = axo.ok_or("The overlay library is not available on this device")?;
    if !config.mode.gpu() {
        let overlay = axo.create(None, config.width, config.height, 0.0, 0.0, axo::FLAGS_NONE, config.buffers, false).map_err(|e| format!("Creating the overlay: {e}"))?;
        describe(run, &overlay, "");
        let mut painter = CpuPainter::new(config);
        let result = pace(run, axo, &overlay, None, |buffer, frame| painter.paint(axo, buffer, frame));
        let removed = axo.remove(overlay.id).map_err(|e| format!("Removing the overlay: {e}"));
        return result.and(removed);
    }
    if !axo.dma_buf_supported() {
        return Err("This device does not hand out overlay buffers as dma-buf, so the GPU cannot draw into them".into());
    }
    // The overlay of a video is as large as its pictures.
    let video = if config.mode == Mode::E5Video { Some(Video::open(&format!("{MEDIA}/{}", config.file), config.threads, config.looped)?) } else { None };
    let (width, height) = video.as_ref().map(|v| (v.info.width, v.info.height)).unwrap_or((config.width, config.height));
    let gl = Gl::new()?;
    let flags = axo::FLAGS_GPU | if config.compressed { axo::FLAGS_COMPRESSED } else { 0 };
    let overlay = axo.create(None, width, height, 0.0, 0.0, flags, config.buffers, true).map_err(|e| format!("Creating the overlay: {e}"))?;
    describe(run, &overlay, &gl.string(gl::RENDERER));
    if let Some(video) = &video {
        let info = &video.info;
        let mut state = run.state.lock().unwrap();
        let overlay_text = state.overlay.take().unwrap_or_default();
        state.overlay = Some(format!(
            "{},\"codec\":{},\"videoFps\":{},\"videoKbit\":{}}}",
            overlay_text.trim_end_matches('}'), json::string(&info.codec), json::number(info.fps, 3), info.bit_rate / 1000
        ));
    }
    let result = match Scene::new(&gl, config, &overlay, video.as_ref()) {
        Ok(mut scene) => {
            let result = pace(run, axo, &overlay, video.as_ref(), |buffer, frame| scene.draw(axo, buffer, frame));
            scene.release();
            result
        }
        Err(e) => Err(e),
    };
    let removed = axo.remove(overlay.id).map_err(|e| format!("Removing the overlay: {e}"));
    result.and(removed)
}

fn describe(run: &Run, overlay: &Overlay, renderer: &str) {
    run.state.lock().unwrap().overlay = Some(format!(
        "{{\"width\":{},\"height\":{},\"fullWidth\":{},\"fullHeight\":{},\"fourcc\":{},\"modifier\":{},\"renderer\":{}}}",
        overlay.width, overlay.height, overlay.full_width, overlay.full_height,
        json::string(&overlay.format.fourcc_text()), json::string(&format!("0x{:x}", overlay.format.modifier)), json::string(renderer)
    ));
}

/// The frame loop: one frame per time slot, until the time is up or Stop. `draw` fills a buffer
/// and answers the milliseconds of it that were texture upload.
/// Frames drawn before a run counts.
const WARM_UP: u64 = 12;

fn pace(run: &Run, axo: &Axo, overlay: &Overlay, video: Option<&Video>, mut draw: impl FnMut(&Buffer, u64) -> Result<f64, String>) -> Result<(), String> {
    let config = &run.config;
    let period = 1.0 / config.fps as f64;
    // Warm-up, not counted: the first frames create the buffers, the render targets and the textures.
    for frame in 0..WARM_UP {
        if let Some(video) = video {
            // The decoder needs a moment for its first pictures.
            let asked = Instant::now();
            while !video.ready()? && asked.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if let Ok(buffer) = axo.get_buffer(overlay.id) {
            let drawn = draw(&buffer, frame);
            axo.submit(buffer).map_err(|e| format!("Submitting the overlay buffer: {e}"))?;
            drawn?;
        }
        std::thread::sleep(Duration::from_secs_f64(period));
    }
    run.state.lock().unwrap().ready = true;
    let started = Instant::now();
    let length = Duration::from_secs(config.seconds as u64);
    let ms = |from: Instant, to: Instant| (to - from).as_secs_f64() * 1000.0;
    let mut frame: u64 = 0;
    loop {
        if run.stop.load(Ordering::Relaxed) || started.elapsed() >= length {
            return Ok(());
        }
        let due = started + Duration::from_secs_f64(period * frame as f64);
        let now = Instant::now();
        if now < due {
            std::thread::sleep(due - now);
        } else {
            // Behind by whole frames: those are not drawn, the counter moves on with the time.
            let behind = ((now - due).as_secs_f64() / period) as u64;
            if behind > 0 {
                frame += behind;
                run.state.lock().unwrap().second.skipped += behind as u32;
            }
        }
        if let Some(video) = video {
            if video.finished() {
                // Played once: the overlay goes and the camera's own picture is back.
                return Ok(());
            }
            if !video.ready()? {
                run.state.lock().unwrap().second.starved += 1;
                frame += 1;
                continue;
            }
        }
        let t0 = Instant::now();
        let buffer = match axo.get_buffer(overlay.id) {
            Ok(buffer) => buffer,
            Err(e) if e.code == axo::ERR_WAIT || e.code == axo::ERR_NO_STREAM => {
                let mut state = run.state.lock().unwrap();
                if e.code == axo::ERR_WAIT { state.second.waited += 1 } else { state.second.no_stream += 1 }
                frame += 1;
                continue;
            }
            Err(e) => return Err(format!("Getting an overlay buffer: {e}")),
        };
        let t1 = Instant::now();
        let drawn = draw(&buffer, frame);
        let t2 = Instant::now();
        let submitted = axo.submit(buffer).map_err(|e| format!("Submitting the overlay buffer: {e}"));
        let t3 = Instant::now();
        let upload = drawn?;
        submitted?;
        let mut state = run.state.lock().unwrap();
        let second = &mut state.second;
        second.shown += 1;
        if let Some(video) = video {
            let (average, longest) = video.take_stats();
            if longest > 0.0 {
                second.decode.add(average);
                second.decode.max = second.decode.max.max(longest);
            }
        }
        second.get.add(ms(t0, t1));
        second.upload.add(upload);
        second.draw.add((ms(t1, t2) - upload).max(0.0));
        second.submit.add(ms(t2, t3));
        second.work.add(ms(t0, t3));
        if ms(t0, t3) > period * 1000.0 {
            second.over_budget += 1;
        }
        drop(state);
        frame += 1;
    }
}

// ---- The frame counter: seven-segment digits as rectangles ----

/// (x, y, width, height) in pixels from the top left corner of the picture.
type Rect = (i32, i32, i32, i32);

const DIGITS: usize = 6;
const DIGIT_HEIGHT: i32 = 96;
const COUNTER_AT: (i32, i32) = (48, 48);

/// The box behind the counter and the lit segments of `number`.
fn counter(number: u64) -> (Rect, Vec<Rect>) {
    let (h, w, t) = (DIGIT_HEIGHT, DIGIT_HEIGHT / 2, DIGIT_HEIGHT / 8);
    let step = w + 2 * t;
    let (x0, y0) = COUNTER_AT;
    let back = (x0 - 2 * t, y0 - 2 * t, step * DIGITS as i32 + 2 * t, h + 4 * t);
    // Segments a to g as bits 6 to 0.
    const SHAPES: [u8; 10] = [0b1111110, 0b0110000, 0b1101101, 0b1111001, 0b0110011, 0b1011011, 0b1011111, 0b1110000, 0b1111111, 0b1111011];
    let mut lit = Vec::with_capacity(DIGITS * 7);
    let mut rest = number;
    for place in (0..DIGITS).rev() {
        let shape = SHAPES[(rest % 10) as usize];
        rest /= 10;
        let x = x0 + step * place as i32;
        let segments: [Rect; 7] = [
            (x, y0, w, t),
            (x + w - t, y0, t, h / 2),
            (x + w - t, y0 + h / 2, t, h / 2),
            (x, y0 + h - t, w, t),
            (x, y0 + h / 2, t, h / 2),
            (x, y0, t, h / 2),
            (x, y0 + h / 2 - t / 2, w, t),
        ];
        for (i, segment) in segments.iter().enumerate() {
            if shape & (0b1000000 >> i) != 0 {
                lit.push(*segment);
            }
        }
    }
    (back, lit)
}

/// The colour of the moving gradient at a position from 0 to 1: red, green, blue from 0 to 255.
fn gradient(position: f64) -> [u8; 3] {
    let wave = |shift: f64| (127.5 + 127.5 * (std::f64::consts::TAU * (position + shift)).sin()) as u8;
    [wave(0.0), wave(1.0 / 3.0), wave(2.0 / 3.0)]
}

// ---- E1 with the CPU ----

struct CpuPainter {
    width: usize,
    height: usize,
    /// Two periods of the gradient as ARGB32 words, so a row can start anywhere in the first.
    row: Vec<u32>,
    alpha: u32,
}

impl CpuPainter {
    fn new(config: &Config) -> CpuPainter {
        let width = config.width as usize;
        let alpha = (config.alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        let row = (0..2 * width)
            .map(|x| {
                let [r, g, b] = gradient(x as f64 / width as f64);
                alpha << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
            })
            .collect();
        CpuPainter { width, height: config.height as usize, row, alpha }
    }

    /// Every pixel changes with every frame: each row is the gradient, moved along by the frame
    /// number and by the row.
    fn paint(&mut self, axo: &Axo, buffer: &Buffer, frame: u64) -> Result<f64, String> {
        let (data, size, buffer_width, buffer_height) = axo.data(buffer).map_err(|e| format!("The buffer's memory: {e}"))?;
        let (buffer_width, buffer_height) = (buffer_width as usize, buffer_height as usize);
        let stride = buffer_width * 4;
        if buffer_width == 0 || stride * buffer_height > size {
            return Err(format!("The buffer of {size} bytes does not fit {buffer_width} x {buffer_height} pixels"));
        }
        let (width, height) = (self.width.min(buffer_width), self.height.min(buffer_height));
        let fill = |x: i32, y: i32, w: i32, h: i32, color: u32| {
            let (x0, y0) = (x.clamp(0, width as i32) as usize, y.clamp(0, height as i32) as usize);
            let (x1, y1) = ((x + w).clamp(0, width as i32) as usize, (y + h).clamp(0, height as i32) as usize);
            for row in y0..y1 {
                // Safety: inside the buffer, checked above.
                unsafe { std::slice::from_raw_parts_mut(data.add(row * stride + x0 * 4) as *mut u32, x1 - x0) }.fill(color);
            }
        };
        for y in 0..buffer_height {
            // Safety: one row of the buffer, checked above; device memory is aligned to pages.
            let target = unsafe { std::slice::from_raw_parts_mut(data.add(y * stride) as *mut u32, buffer_width) };
            if y < height {
                let start = (frame as usize * 16 + y * 2) % self.width;
                target[..width].copy_from_slice(&self.row[start..start + width]);
                // The padding the device added stays transparent.
                target[width..].fill(0);
            } else {
                target.fill(0);
            }
        }
        let (back, lit) = counter(frame);
        fill(back.0, back.1, back.2, back.3, self.alpha << 24);
        for (x, y, w, h) in lit {
            fill(x, y, w, h, self.alpha << 24 | 0xffffff);
        }
        Ok(0.0)
    }
}

// ---- The GPU modes ----

const VERTEX: &str = "#version 300 es
in vec2 pos;
out vec2 uv;
void main() {
  // Row 0 of the overlay buffer is the top of the picture and y = -1 of the framebuffer.
  uv = pos * 0.5 + 0.5;
  gl_Position = vec4(pos, 0.0, 1.0);
}";

const GRADIENT: &str = "#version 300 es
precision mediump float;
in vec2 uv;
out vec4 color;
uniform float t;
uniform float alpha;
void main() {
  float p = uv.x + uv.y * 0.5 + t;
  vec3 c = 0.5 + 0.5 * sin(6.2831853 * (vec3(p) + vec3(0.0, 0.3333, 0.6667)));
  color = vec4(c, alpha);
}";

const TEXTURE: &str = "#version 300 es
precision mediump float;
in vec2 uv;
out vec4 color;
uniform sampler2D image;
uniform float alpha;
void main() {
  color = vec4(texture(image, uv).rgb, alpha);
}";

// The three planes of a decoded picture (YUV 4:2:0), BT.709, limited range.
const PLANAR: &str = "#version 300 es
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

// BT.709, limited range, as a video decoder delivers it.
const YUV: &str = "#version 300 es
precision mediump float;
in vec2 uv;
out vec4 color;
uniform sampler2D luma;
uniform sampler2D chroma;
uniform float alpha;
void main() {
  float y = 1.1644 * (texture(luma, uv).r - 0.0627);
  vec2 c = texture(chroma, uv).rg - 0.5;
  color = vec4(y + 1.7927 * c.y, y - 0.2132 * c.x - 0.5329 * c.y, y + 2.1124 * c.x, alpha);
}";

/// How many different source pictures an upload mode cycles through. They are made before the
/// run, so the frame time holds the upload and not the making of the picture.
const SOURCES: usize = 4;

struct Scene<'a> {
    gl: &'a Gl,
    mode: Mode,
    width: u32,
    height: u32,
    full_width: u32,
    full_height: u32,
    format: axo::Format,
    alpha: f32,
    targets: HashMap<u64, Target>,
    #[allow(dead_code)]
    program: c_uint,
    u_t: c_int,
    textures: [c_uint; 3],
    video: Option<&'a Video>,
    /// Per source picture: its planes (RGBA, or luma and chroma).
    sources: Vec<Vec<Vec<u8>>>,
}

impl<'a> Scene<'a> {
    fn new(gl: &'a Gl, config: &Config, overlay: &Overlay, video: Option<&'a Video>) -> Result<Scene<'a>, String> {
        let g = &gl.gl;
        let (width, height) = (overlay.width, overlay.height);
        let fragment = match config.mode {
            Mode::E2Rgba => TEXTURE,
            Mode::E2Yuv => YUV,
            Mode::E5Video => PLANAR,
            _ => GRADIENT,
        };
        let program = gl.program(VERTEX, fragment)?;
        let mut scene = Scene {
            gl, mode: config.mode, width, height, full_width: overlay.full_width, full_height: overlay.full_height, format: overlay.format,
            alpha: config.alpha.clamp(0.0, 1.0), targets: HashMap::new(), program, u_t: gl.uniform(program, c"t"), textures: [0; 3], video, sources: Vec::new(),
        };
        unsafe {
            (g.glUseProgram)(program);
            (g.glUniform1f)(gl.uniform(program, c"alpha"), scene.alpha);
            // One quad over the whole viewport.
            static QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            let mut buffer = 0;
            (g.glGenBuffers)(1, &mut buffer);
            (g.glBindBuffer)(gl::ARRAY_BUFFER, buffer);
            (g.glBufferData)(gl::ARRAY_BUFFER, std::mem::size_of_val(&QUAD) as isize, QUAD.as_ptr() as *const c_void, gl::STATIC_DRAW);
            (g.glVertexAttribPointer)(0, 2, gl::FLOAT, 0, 0, std::ptr::null());
            (g.glEnableVertexAttribArray)(0);
            (g.glPixelStorei)(gl::UNPACK_ALIGNMENT, 1);
            // The planes of an upload mode: (uniform, internal format, format, width, height).
            let planes: Vec<(&std::ffi::CStr, c_uint, c_uint, u32, u32)> = match config.mode {
                Mode::E2Rgba => vec![(c"image", gl::RGBA8, gl::RGBA, width, height)],
                Mode::E2Yuv => vec![(c"luma", gl::R8, gl::RED, width, height), (c"chroma", gl::RG8, gl::RG, width.div_ceil(2), height.div_ceil(2))],
                Mode::E5Video => vec![(c"luma", gl::R8, gl::RED, width, height), (c"cb", gl::R8, gl::RED, width.div_ceil(2), height.div_ceil(2)), (c"cr", gl::R8, gl::RED, width.div_ceil(2), height.div_ceil(2))],
                _ => Vec::new(),
            };
            for (unit, (uniform, internal, format, w, h)) in planes.iter().enumerate() {
                (g.glActiveTexture)(gl::TEXTURE0 + unit as c_uint);
                (g.glGenTextures)(1, &mut scene.textures[unit]);
                (g.glBindTexture)(gl::TEXTURE_2D, scene.textures[unit]);
                for (name, value) in [(gl::TEXTURE_MIN_FILTER, gl::LINEAR), (gl::TEXTURE_MAG_FILTER, gl::LINEAR), (gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE), (gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE)] {
                    (g.glTexParameteri)(gl::TEXTURE_2D, name, value);
                }
                (g.glTexImage2D)(gl::TEXTURE_2D, 0, *internal as c_int, *w as c_int, *h as c_int, 0, *format, gl::UNSIGNED_BYTE, std::ptr::null());
                (g.glUniform1i)(gl.uniform(program, uniform), unit as c_int);
            }
            gl.check("setting up the scene")?;
        }
        scene.sources = (0..SOURCES).map(|k| source(config.mode, width as usize, height as usize, k)).filter(|planes| !planes.is_empty()).collect();
        Ok(scene)
    }

    fn draw(&mut self, axo: &Axo, buffer: &Buffer, frame: u64) -> Result<f64, String> {
        let gl = self.gl;
        let g = &gl.gl;
        if !self.targets.contains_key(&buffer.id) {
            // The first time a buffer comes by. The device cycles through a few, so they are kept.
            let fd = axo.dma_buf_fd(buffer);
            if fd < 0 {
                return Err("The overlay buffer has no dma-buf".into());
            }
            self.targets.insert(buffer.id, gl.target(fd, self.full_width, self.full_height, self.format)?);
        }
        let target = &self.targets[&buffer.id];
        let mut upload = 0.0;
        unsafe {
            (g.glBindFramebuffer)(gl::FRAMEBUFFER, target.framebuffer);
            if self.full_width != self.width || self.full_height != self.height {
                // The padding stays transparent.
                (g.glDisable)(gl::SCISSOR_TEST);
                (g.glClearColor)(0.0, 0.0, 0.0, 0.0);
                (g.glClear)(gl::COLOR_BUFFER_BIT);
            }
            (g.glViewport)(0, 0, self.width as c_int, self.height as c_int);
            if let Some(video) = self.video {
                if let Some(picture) = video.take() {
                    let started = Instant::now();
                    let (cw, ch) = (self.width.div_ceil(2), self.height.div_ceil(2));
                    for (unit, (w, h)) in [(self.width, self.height), (cw, ch), (cw, ch)].into_iter().enumerate() {
                        (g.glActiveTexture)(gl::TEXTURE0 + unit as c_uint);
                        (g.glBindTexture)(gl::TEXTURE_2D, self.textures[unit]);
                        (g.glPixelStorei)(gl::UNPACK_ROW_LENGTH, picture.strides[unit] as c_int);
                        (g.glTexSubImage2D)(gl::TEXTURE_2D, 0, 0, 0, w as c_int, h as c_int, gl::RED, gl::UNSIGNED_BYTE, picture.planes[unit] as *const c_void);
                    }
                    upload = started.elapsed().as_secs_f64() * 1000.0;
                    (g.glPixelStorei)(gl::UNPACK_ROW_LENGTH, 0);
                    drop(picture);
                }
            } else if !self.sources.is_empty() {
                let started = Instant::now();
                let planes = &self.sources[frame as usize % self.sources.len()];
                let formats: &[(c_uint, u32, u32)] = if self.mode == Mode::E2Yuv {
                    &[(gl::RED, self.width, self.height), (gl::RG, self.width.div_ceil(2), self.height.div_ceil(2))]
                } else {
                    &[(gl::RGBA, self.width, self.height)]
                };
                for (unit, (format, w, h)) in formats.iter().enumerate() {
                    (g.glActiveTexture)(gl::TEXTURE0 + unit as c_uint);
                    (g.glBindTexture)(gl::TEXTURE_2D, self.textures[unit]);
                    (g.glTexSubImage2D)(gl::TEXTURE_2D, 0, 0, 0, *w as c_int, *h as c_int, *format, gl::UNSIGNED_BYTE, planes[unit].as_ptr() as *const c_void);
                }
                upload = started.elapsed().as_secs_f64() * 1000.0;
            } else {
                // One pass of the gradient every four seconds at 25 frames a second.
                (g.glUniform1f)(self.u_t, (frame % 100) as f32 / 100.0);
            }
            (g.glDisable)(gl::SCISSOR_TEST);
            (g.glDrawArrays)(gl::TRIANGLE_STRIP, 0, 4);
            // The counter: cleared rectangles. Row 0 of the buffer is y = 0 of the framebuffer.
            (g.glEnable)(gl::SCISSOR_TEST);
            let (back, lit) = counter(frame);
            (g.glScissor)(back.0, back.1, back.2, back.3);
            (g.glClearColor)(0.0, 0.0, 0.0, self.alpha);
            (g.glClear)(gl::COLOR_BUFFER_BIT);
            (g.glClearColor)(1.0, 1.0, 1.0, self.alpha);
            for (x, y, w, h) in lit {
                (g.glScissor)(x, y, w, h);
                (g.glClear)(gl::COLOR_BUFFER_BIT);
            }
            (g.glDisable)(gl::SCISSOR_TEST);
            // The buffer is submitted next, so the GPU must be done with it.
            (g.glFinish)();
        }
        gl.check("drawing a frame")?;
        Ok(upload)
    }

    fn release(&mut self) {
        for (_, target) in self.targets.drain() {
            self.gl.release(target);
        }
    }
}

/// Source picture `k` of an upload mode, as its planes.
fn source(mode: Mode, width: usize, height: usize, k: usize) -> Vec<Vec<u8>> {
    // A still picture with a bright bar that moves a little from picture to picture: easy for the
    // encoder, so the stream shows the cost of the upload and not of the content.
    let bar = width / 2 + k * 16..width / 2 + k * 16 + 64;
    match mode {
        Mode::E2Rgba => {
            let row: Vec<u8> = (0..2 * width).flat_map(|x| { let [r, g, b] = gradient(x as f64 / width as f64); [r, g, b, 255] }).collect();
            let mut pixels = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                let start = y % width * 4;
                pixels.extend_from_slice(&row[start..start + width * 4]);
                let at = pixels.len() - width * 4;
                pixels[at + bar.start * 4..at + bar.end * 4].fill(255);
            }
            vec![pixels]
        }
        Mode::E2Yuv => {
            // Brightness as a ramp, the colour once around over the picture.
            let luma: Vec<u8> = (0..width * height).map(|i| { let (x, y) = (i % width, i / width); if bar.contains(&x) { 235 } else { 16 + (((x + y / 2) % width) * 219 / width) as u8 } }).collect();
            let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
            let chroma: Vec<u8> = (0..cw * ch).flat_map(|i| { let (x, y) = (i % cw, i / cw); [(16 + x * 224 / cw) as u8, (16 + y * 224 / ch) as u8] }).collect();
            vec![luma, chroma]
        }
        _ => Vec::new(),
    }
}
