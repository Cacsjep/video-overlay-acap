//! Overlay Bench: the benchmark ACAP of the video overlay PoC. One binary with switchable test
//! modes, selected over HTTP, one mode per experiment; one line of measurements per second.
//!
//! The camera's web server forwards `/local/overlaybench/api/...` and `/ui/...` to this process
//! (reverse proxy in the manifest) after it has checked the login, admin only.
//!
//!   GET    api/info            the app, the modes, whether the overlay library is there
//!   GET    api/caps            E3: the GPU capability table (collected once)
//!   POST   api/run?mode=..     starts a run: mode, width, height, fps, seconds, alpha, buffers, compressed
//!   POST   api/stop            ends the run
//!   GET    api/status          the run as it is now, with its totals
//!   GET    api/samples?from=n  the per-second lines of the run, from line n
//!   GET    api/events          the same as a live stream (Server-Sent Events), one event a second
//!   GET    api/results         the summaries of finished runs
//!   DELETE api/results         forgets them
//!   GET    api/media           the uploaded video files
//!   PUT    api/media/<name>?offset=n   one piece of a file (4 MB at most), in order
//!   DELETE api/media/<name>
//!   GET    ui/...              the page

mod bench;
mod caps;

use overlaycore::{assets, axo, http, json, sys};

use bench::{Config, Mode, Run};
use http::{Answer, Request, Response};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MOUNT: &str = "/local/overlaybench/";
/// Longest run: a day, for the soak test (E9).
const MAX_SECONDS: u32 = 24 * 3600;


struct App {
    axo: Result<Arc<axo::Axo>, String>,
    run: Mutex<Option<Arc<Run>>>,
    caps: Mutex<Option<String>>,
    /// Summaries of finished runs, one JSON object per line. Survives updates of the app.
    results: String,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let addr = value("--addr").unwrap_or_else(|| "127.0.0.1:2723".into());
    let results = value("--results").unwrap_or_else(|| "localdata/results.jsonl".into());
    let axo = axo::Axo::open().map(Arc::new);
    if let Err(e) = &axo {
        eprintln!("The overlay library is not available: {e}");
    }
    let app = Arc::new(App { axo, run: Mutex::new(None), caps: Mutex::new(None), results });
    eprintln!("overlaybench {} listening on {addr}", env!("CARGO_PKG_VERSION"));
    if let Err(e) = http::serve(&addr, move |request| app.clone().handle(request)) {
        eprintln!("Cannot listen on {addr}: {e}");
        std::process::exit(1);
    }
}

fn error(status: u16, message: &str) -> Answer {
    Answer::Full(Response::json(status, format!("{{\"error\":{}}}", json::string(message))))
}

fn ok(body: String) -> Answer {
    Answer::Full(Response::json(200, body))
}

impl App {
    fn handle(self: Arc<Self>, request: Request) -> Answer {
        let path = match request.path.find(MOUNT) {
            Some(0) => request.path[MOUNT.len()..].to_string(),
            _ => request.path.trim_start_matches('/').to_string(),
        };
        let parts: Vec<&str> = path.split('/').collect();
        let method = request.method.as_str();
        if method != "GET" && !same_origin(&request) {
            return error(403, "This request does not come from a page of this camera");
        }
        match (method, parts.as_slice()) {
            ("GET", ["api", "info"]) => {
                let modes: Vec<String> = Mode::ALL.iter().map(|m| json::string(m.name())).collect();
                ok(format!(
                    "{{\"app\":\"overlaybench\",\"version\":{},\"modes\":[{}],\"overlay\":{},\"overlayError\":{},\"cores\":{}}}",
                    json::string(env!("CARGO_PKG_VERSION")), modes.join(","), self.axo.is_ok(),
                    self.axo.as_ref().err().map(|e| json::string(e)).unwrap_or_else(|| "null".into()), sys::cores()
                ))
            }
            ("GET", ["api", "caps"]) => {
                if self.active().is_some() {
                    // A second OpenGL context beside a run would change what the run measures.
                    if let Some(caps) = self.caps.lock().unwrap().clone() {
                        return ok(caps);
                    }
                    return error(409, "A run is going on. The capabilities are read when it has ended.");
                }
                let mut caps = self.caps.lock().unwrap();
                if caps.is_none() {
                    let app = self.clone();
                    let collected = std::thread::Builder::new().name("caps".into()).spawn(move || caps::collect(app.axo.as_deref().map_err(|e| e.as_str()))).ok().and_then(|t| t.join().ok());
                    match collected {
                        Some(text) => *caps = Some(text),
                        None => return error(500, "Reading the capabilities failed"),
                    }
                }
                ok(caps.clone().unwrap_or_default())
            }
            ("POST", ["api", "run"]) => self.start(&request),
            ("POST", ["api", "stop"]) => {
                if let Some(run) = self.active() {
                    run.stop.store(true, Ordering::Relaxed);
                }
                ok("{\"ok\":true}".into())
            }
            ("GET", ["api", "status"]) => ok(self.status()),
            ("GET", ["api", "samples"]) => {
                let from: usize = request.param("from").and_then(|v| v.parse().ok()).unwrap_or(0);
                let run = self.run.lock().unwrap().clone();
                match run {
                    Some(run) => {
                        let state = run.state.lock().unwrap();
                        ok(format!("{{\"id\":{},\"from\":{},\"samples\":[{}]}}", run.id, from.min(state.samples.len()), state.samples[from.min(state.samples.len())..].join(",")))
                    }
                    None => ok("{\"id\":null,\"from\":0,\"samples\":[]}".into()),
                }
            }
            ("GET", ["api", "events"]) => {
                let app = self.clone();
                Answer::Stream(Box::new(move |stream| app.events(stream)))
            }
            ("GET", ["api", "results"]) => {
                let text = std::fs::read_to_string(&self.results).unwrap_or_default();
                let lines: Vec<&str> = text.lines().filter(|l| l.starts_with('{')).collect();
                ok(format!("[{}]", lines.join(",")))
            }
            ("DELETE", ["api", "results"]) => {
                let _ = std::fs::remove_file(&self.results);
                ok("{\"ok\":true}".into())
            }
            ("GET", ["api", "media"]) => {
                let mut list: Vec<(String, u64)> = std::fs::read_dir(bench::MEDIA).map(|d| d.flatten().filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?.len()))).collect()).unwrap_or_default();
                list.sort();
                ok(format!("[{}]", list.iter().map(|(name, size)| format!("{{\"name\":{},\"size\":{size}}}", json::string(name))).collect::<Vec<_>>().join(",")))
            }
            // A file arrives in pieces: offset 0 starts it, every further piece must continue where the file ends.
            ("PUT", ["api", "media", name]) if assets::plain_name(name) => {
                let offset: u64 = request.param("offset").and_then(|v| v.parse().ok()).unwrap_or(0);
                let path = format!("{}/{name}", bench::MEDIA);
                let _ = std::fs::create_dir_all(bench::MEDIA);
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if offset != 0 && offset != size {
                    return error(409, &format!("The file is {size} bytes long: continue there"));
                }
                let opened = if offset == 0 { std::fs::File::create(&path) } else { std::fs::OpenOptions::new().append(true).open(&path) };
                match opened.and_then(|mut file| file.write_all(&request.body)) {
                    Ok(()) => ok(format!("{{\"size\":{}}}", offset + request.body.len() as u64)),
                    Err(e) => error(500, &format!("Writing the file: {e}")),
                }
            }
            ("DELETE", ["api", "media", name]) if assets::plain_name(name) => {
                let _ = std::fs::remove_file(format!("{}/{name}", bench::MEDIA));
                ok("{\"ok\":true}".into())
            }
            ("GET", ["ui", rest @ ..]) => Answer::Full(assets::file(assets::BENCH, &rest.join("/"))),
            _ => error(404, "Not found"),
        }
    }

    /// The run that is going on, if one is.
    fn active(&self) -> Option<Arc<Run>> {
        self.run.lock().unwrap().clone().filter(|run| !run.state.lock().unwrap().done)
    }

    fn status(&self) -> String {
        let run = self.run.lock().unwrap().clone();
        format!("{{\"run\":{}}}", run.map(|r| r.summary()).unwrap_or_else(|| "null".into()))
    }

    fn start(self: &Arc<Self>, request: &Request) -> Answer {
        let number = |name: &str, default: u32, min: u32, max: u32| -> Result<u32, String> {
            match request.param(name) {
                None => Ok(default),
                Some(text) => text.parse::<u32>().ok().filter(|v| (min..=max).contains(v)).ok_or(format!("{name} must be a whole number from {min} to {max}")),
            }
        };
        let config = (|| -> Result<Config, String> {
            let mode = request.param("mode").and_then(|m| Mode::parse(&m)).ok_or("mode must be one of: idle, e1-cpu, e1-gpu, e2-rgba, e2-yuv, e5-video")?;
            let alpha = match request.param("alpha") {
                None => 1.0,
                Some(text) => text.parse::<f32>().ok().filter(|v| (0.0..=1.0).contains(v)).ok_or("alpha must be a number from 0 to 1")?,
            };
            Ok(Config {
                mode,
                width: number("width", 1920, 16, 3840)?,
                height: number("height", 1080, 16, 2160)?,
                fps: number("fps", 25, 1, 60)?,
                seconds: number("seconds", 60, 1, MAX_SECONDS)?,
                alpha,
                buffers: number("buffers", 3, 1, 3)?,
                compressed: request.param("compressed").is_some_and(|v| v == "1" || v == "true"),
                file: match (mode, request.param("file")) {
                    (Mode::E5Video, Some(name)) if assets::plain_name(&name) => name,
                    (Mode::E5Video, _) => return Err("file must name an uploaded video (see api/media)".into()),
                    _ => String::new(),
                },
                threads: number("threads", 2, 1, 4)?,
                looped: request.param("loop").is_some_and(|v| v == "1" || v == "true"),
            })
        })();
        let config = match config {
            Ok(config) => config,
            Err(e) => return error(400, &e),
        };
        let mut slot = self.run.lock().unwrap();
        if slot.as_ref().is_some_and(|run| !run.state.lock().unwrap().done) {
            return error(409, "A run is going on. Stop it first.");
        }
        let started = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let id = slot.as_ref().map(|r| r.id + 1).unwrap_or(0).max(started);
        let run = Arc::new(Run { id, config, started, stop: AtomicBool::new(false), state: Mutex::new(Default::default()) });
        *slot = Some(run.clone());
        drop(slot);
        let app = self.clone();
        bench::start(run.clone(), self.axo.as_ref().ok().cloned(), move |run| {
            let line = run.summary();
            if let Some(dir) = std::path::Path::new(&app.results).parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            match std::fs::OpenOptions::new().create(true).append(true).open(&app.results) {
                Ok(mut file) => {
                    let _ = writeln!(file, "{line}");
                }
                Err(e) => eprintln!("The result of run {} is not saved: {e}", run.id),
            }
        });
        ok(format!("{{\"id\":{id}}}"))
    }

    /// The live stream of a page: once a second the run as it is and the lines that are new.
    fn events(&self, stream: &mut std::net::TcpStream) {
        let (mut id, mut sent) = (0u64, 0usize);
        loop {
            let run = self.run.lock().unwrap().clone();
            let event = match &run {
                Some(run) => {
                    if run.id != id {
                        id = run.id;
                        sent = 0;
                    }
                    let summary = run.summary();
                    let state = run.state.lock().unwrap();
                    let new = state.samples[sent.min(state.samples.len())..].join(",");
                    let from = sent;
                    sent = state.samples.len();
                    format!("data: {{\"run\":{summary},\"from\":{from},\"samples\":[{new}]}}\n\n")
                }
                None => "data: {\"run\":null,\"from\":0,\"samples\":[]}\n\n".to_string(),
            };
            if stream.write_all(event.as_bytes()).and_then(|_| stream.flush()).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    }
}

/// A state-changing request from a browser must come from a page of this camera: the Origin
/// header names the host the browser used, which the proxy passes on as X-Forwarded-Host (or
/// Host). A request without Origin is no browser's cross-site request (the host script, curl);
/// the camera's web server has checked its admin login like every other.
fn same_origin(request: &Request) -> bool {
    let Some(origin) = request.header("Origin") else { return true };
    let host = origin.split_once("://").map(|(_, h)| h).unwrap_or(origin);
    let named = request.header("X-Forwarded-Host").or(request.header("Host")).unwrap_or("");
    named.split(',').any(|h| h.trim().eq_ignore_ascii_case(host))
}
