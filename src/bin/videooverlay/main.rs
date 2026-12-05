//! Video Overlay: plays uploaded video clips inside the camera's own stream, as an overlay.
//!
//! The camera's web server forwards `/local/videooverlay/api/...` and `/ui/...` to this process
//! (reverse proxy in the manifest) after it has checked the login, admin only.
//!
//!   GET    api/info                    the app and what it can play
//!   GET    api/streams                 the camera's resolution and its streams, as the video system reports them
//!   GET    api/storage                 where clips are kept (SD card, camera) and how much room each has
//!   GET    api/media                   the uploaded clips, with what each one holds, and the storages.
//!                                      A clip that is not MPEG-2 is converted on the camera after its
//!                                      upload: "state" is waiting, converting (with "progress"), ready or failed
//!   PUT    api/media/<name>?offset=n   one piece of a file (4 MB at most), in order. With offset 0 also
//!                                      store=sd|flash (default: the SD card if there is one) and size=<bytes
//!                                      of the whole file>, which is refused at once if it does not fit
//!   DELETE api/media/<name>
//!   POST   api/play?file=..            plays a clip: file, loop, opacity, and where: x, y, width, height
//!                                      as fractions of the picture (0 to 1), the same in every stream
//!   POST   api/stop                    ends playback, the camera's own picture is back
//!   GET    api/status                  what is playing
//!   GET    api/events                  the same as a live stream (Server-Sent Events)
//!   GET    api/presets                 saved ways to play a clip
//!   PUT    api/presets/<name>?file=..  saves one (same values as api/play)
//!   DELETE api/presets/<name>
//!   POST   api/trigger/<name>          plays a preset: the address an event rule of the camera calls
//!   GET    ui/...                      the page

mod convert;
mod player;

use overlaycore::video::Video;
use overlaycore::{assets, card, http, json, sys};

use http::{Answer, Request, Response};
use player::{Play, Player, MEDIA};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MOUNT: &str = "/local/videooverlay/";
const PRESETS: &str = "localdata/presets.txt";
/// All clips in the camera's own storage together: its flash is small and wears out.
const FLASH_LIMIT: u64 = 200 * 1024 * 1024;
/// Left free for the camera itself in its own storage, and for other writers on the SD card.
const FLASH_RESERVE: u64 = 16 * 1024 * 1024;
const CARD_RESERVE: u64 = 32 * 1024 * 1024;

/// A place clips are kept in.
struct Store {
    id: &'static str,
    name: &'static str,
    /// None when it cannot be used now, with the reason in `note`.
    folder: Option<PathBuf>,
    note: Option<String>,
    /// Bytes the clips in it take, bytes an upload may still take, and its size (for the camera's
    /// own storage: the share clips may take).
    used: u64,
    free: u64,
    total: u64,
}

impl Store {
    fn to_json(&self) -> String {
        format!(
            "{{\"id\":{},\"name\":{},\"available\":{},\"note\":{},\"used\":{},\"free\":{},\"total\":{}}}",
            json::string(self.id), json::string(self.name), self.folder.is_some(), self.note.as_deref().map(json::string).unwrap_or_else(|| "null".into()), self.used, self.free, self.total
        )
    }
}

/// An uploaded file.
#[derive(Clone)]
struct Clip {
    name: String,
    size: u64,
    changed: u64,
    store: &'static str,
    path: PathBuf,
}

/// The storages, the SD card first: it is the one to use when it is there.
fn stores() -> Vec<Store> {
    let sum = |folder: &Path| list(folder).iter().map(|(_, size, _)| size).sum::<u64>();
    let sd = match card::card() {
        Ok(folder) => match sys::space(&folder) {
            Some((free, total)) => Store { id: "sd", name: "SD card", used: sum(&folder), free: free.saturating_sub(CARD_RESERVE), total, folder: Some(folder), note: None },
            None => Store { id: "sd", name: "SD card", folder: None, note: Some("The SD card cannot be read".into()), used: 0, free: 0, total: 0 },
        },
        Err(note) => Store { id: "sd", name: "SD card", folder: None, note: Some(note), used: 0, free: 0, total: 0 },
    };
    let _ = std::fs::create_dir_all(MEDIA);
    let used = sum(Path::new(MEDIA));
    let disk = sys::space(Path::new(MEDIA)).map(|(free, _)| free.saturating_sub(FLASH_RESERVE)).unwrap_or(0);
    let flash = Store { id: "flash", name: "Camera", folder: Some(PathBuf::from(MEDIA)), note: None, used, free: FLASH_LIMIT.saturating_sub(used).min(disk), total: FLASH_LIMIT };
    vec![sd, flash]
}

/// The clips of all storages, by name. A name that is in both counts where it is found first.
fn clips(stores: &[Store]) -> Vec<Clip> {
    let mut clips: Vec<Clip> = Vec::new();
    for store in stores {
        let Some(folder) = &store.folder else { continue };
        for (name, size, changed) in list(folder) {
            if !clips.iter().any(|c| c.name == name) {
                clips.push(Clip { path: folder.join(&name), name, size, changed, store: store.id });
            }
        }
    }
    clips.sort_by(|a, b| a.name.cmp(&b.name));
    clips
}

fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb < 10.0 { format!("{mb:.1} MB") } else { format!("{mb:.0} MB") }
}

struct App {
    player: Player,
    /// What each file holds, by (name, size, time changed): reading it opens a decoder.
    probed: Mutex<HashMap<(String, u64, u64), String>>,
    /// One writer at a time for the presets file.
    presets: Mutex<()>,
    /// One piece of an upload at a time: checking where a file ends and adding to it belong together.
    upload: Mutex<()>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let addr = value("--addr").unwrap_or_else(|| "127.0.0.1:2724".into());
    card::start();
    let app = Arc::new(App { player: Player::new(), probed: Mutex::new(HashMap::new()), presets: Mutex::new(()), upload: Mutex::new(()) });
    let watched = app.clone();
    convert::start(move || watched.player.session().is_some_and(|s| s.running()));
    eprintln!("videooverlay {} listening on {addr}", env!("CARGO_PKG_VERSION"));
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

/// The values of api/play, from a query text. `file` must name an uploaded clip.
fn parse_play(query: &str) -> Result<Play, String> {
    let fraction = |name: &str, default: f64| -> Result<f64, String> {
        match http::query_value(query, name) {
            None => Ok(default),
            Some(text) => text.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)).ok_or(format!("{name} must be a number from 0 to 1")),
        }
    };
    let file = http::query_value(query, "file").filter(|name| assets::plain_name(name)).ok_or("file must name an uploaded clip (see api/media)")?;
    let Some(clip) = clips(&stores()).into_iter().find(|c| c.name == file) else {
        return Err(format!("There is no clip named {file}"));
    };
    let play = Play {
        file,
        path: clip.path.to_string_lossy().into_owned(),
        looped: http::query_value(query, "loop").is_some_and(|v| v == "1" || v == "true"),
        x: fraction("x", 0.0)?,
        y: fraction("y", 0.0)?,
        width: fraction("width", 1.0)?,
        height: fraction("height", 1.0)?,
        opacity: fraction("opacity", 1.0)? as f32,
    };
    if play.width < 0.05 || play.height < 0.05 {
        return Err("width and height must be at least 0.05 of the picture".into());
    }
    if play.x + play.width > 1.0005 || play.y + play.height > 1.0005 {
        return Err("The rectangle must stay inside the picture".into());
    }
    Ok(play)
}

/// The query text a preset is stored as: only the values api/play knows, in a fixed order.
fn play_query(play: &Play) -> String {
    format!(
        "file={}&loop={}&x={}&y={}&width={}&height={}&opacity={}",
        play.file, play.looped as u8, json::number(play.x, 4), json::number(play.y, 4), json::number(play.width, 4), json::number(play.height, 4),
        json::number(play.opacity as f64, 2)
    )
}

impl App {
    fn handle(self: Arc<Self>, request: Request) -> Answer {
        let path = match request.path.find(MOUNT) {
            Some(0) => request.path[MOUNT.len()..].to_string(),
            _ => request.path.trim_start_matches('/').to_string(),
        };
        let parts: Vec<&str> = path.split('/').collect();
        let method = request.method.as_str();
        if method != "GET" && !http::same_origin(&request) {
            return error(403, "This request does not come from a page of this camera");
        }
        match (method, parts.as_slice()) {
            ("GET", ["api", "info"]) => ok(format!(
                "{{\"app\":\"videooverlay\",\"version\":{},\"overlay\":{},\"overlayError\":{},\"cores\":{},\"lastConversion\":{},\"pieceLimit\":{},\"picture\":{{\"width\":{},\"height\":{}}}}}",
                json::string(env!("CARGO_PKG_VERSION")), self.player.overlay_error().is_none(),
                self.player.overlay_error().map(json::string).unwrap_or_else(|| "null".into()), sys::cores(), convert::last(), http::MAX_BODY, self.player.picture().0, self.player.picture().1
            )),
            // What the camera's video system reports: for finding out why a clip is not where it should be.
            ("GET", ["api", "streams"]) => {
                let vdo = match self.player.vdo() {
                    Ok(vdo) => vdo,
                    Err(e) => return error(500, &e),
                };
                let picture = match vdo.picture(1) {
                    Ok((w, h)) => format!("{{\"width\":{w},\"height\":{h}}}"),
                    Err(e) => json::string(&e),
                };
                match vdo.streams() {
                    Ok(list) => ok(format!("{{\"picture\":{picture},\"streams\":[{}]}}", list.iter().map(|s| format!("{{\"id\":{},\"width\":{},\"height\":{},\"channel\":{}}}", s.id, s.width, s.height, s.channel)).collect::<Vec<_>>().join(","))),
                    Err(e) => error(500, &e),
                }
            }
            ("GET", ["api", "storage"]) => ok(format!("[{}]", stores().iter().map(Store::to_json).collect::<Vec<_>>().join(","))),
            ("GET", ["api", "media"]) => ok(self.media()),
            // A file arrives in pieces: offset 0 starts it, every further piece must continue where the file ends.
            ("PUT", ["api", "media", name]) if assets::plain_name(name) => {
                let offset: u64 = request.param("offset").and_then(|v| v.parse().ok()).unwrap_or(0);
                let _one = self.upload.lock().unwrap();
                if self.player.session().is_some_and(|s| s.running() && s.play.file == *name) {
                    return error(409, "This clip is playing. Stop it first.");
                }
                let stores = stores();
                let existing = clips(&stores).into_iter().find(|c| c.name == *name);
                // The first piece chooses the storage, every further one goes where the file is.
                let store = if offset == 0 {
                    match request.param("store") {
                        Some(id) => match stores.iter().find(|s| s.id == id) {
                            Some(store) if store.folder.is_some() => store,
                            Some(store) => return error(409, &format!("{} cannot be used: {}", store.name, store.note.as_deref().unwrap_or("not available"))),
                            None => return error(400, "store must be sd or flash"),
                        },
                        None => stores.iter().find(|s| s.folder.is_some()).expect("the camera's own storage is always there"),
                    }
                } else {
                    match &existing {
                        Some(clip) if clip.size == offset => stores.iter().find(|s| s.id == clip.store).expect("a clip is in a storage"),
                        Some(clip) => return error(409, &format!("The file is {} bytes long: continue there", clip.size)),
                        None => return error(409, "The file is 0 bytes long: continue there"),
                    }
                };
                let path = store.folder.as_ref().expect("a usable storage has a folder").join(name);
                // The whole file must fit before its first piece is taken. A file of this name
                // that is replaced gives its room back.
                let whole: u64 = request.param("size").and_then(|v| v.parse().ok()).unwrap_or(0);
                let (need, room) = if offset == 0 {
                    (whole.max(request.body.len() as u64), store.free + existing.as_ref().filter(|c| c.store == store.id).map(|c| c.size).unwrap_or(0))
                } else {
                    (request.body.len() as u64, store.free)
                };
                if need > room {
                    if offset != 0 {
                        let _ = std::fs::remove_file(&path);
                    }
                    let limit = if store.id == "flash" { format!(" Clips may take {} there.", megabytes(FLASH_LIMIT)) } else { String::new() };
                    return error(507, &format!("The file needs {}, but only {} are free in the storage \"{}\".{limit} Delete a clip or choose another storage.", megabytes(need), megabytes(room), store.name));
                }
                if let Some(clip) = existing.as_ref().filter(|c| offset == 0 && c.store != store.id) {
                    let _ = std::fs::remove_file(&clip.path);
                }
                convert::piece(name, whole);
                let opened = if offset == 0 { std::fs::File::create(&path) } else { std::fs::OpenOptions::new().append(true).open(&path) };
                match opened.and_then(|mut file| file.write_all(&request.body)) {
                    Ok(()) => ok(format!("{{\"size\":{},\"store\":{}}}", offset + request.body.len() as u64, json::string(store.id))),
                    Err(e) => {
                        // A piece that is only partly there (the storage is full) would be taken for a clip.
                        let _ = std::fs::remove_file(&path);
                        error(500, &format!("Writing the file: {e}. The upload was dropped."))
                    }
                }
            }
            ("DELETE", ["api", "media", name]) if assets::plain_name(name) => {
                if self.player.session().is_some_and(|s| s.running() && s.play.file == *name) {
                    self.player.stop();
                }
                convert::gone(name);
                for store in stores() {
                    if let Some(folder) = store.folder {
                        let _ = std::fs::remove_file(folder.join(name));
                    }
                }
                ok("{\"ok\":true}".into())
            }
            ("POST", ["api", "play"]) => match parse_play(request.query()) {
                Ok(play) => self.start(play),
                Err(e) => error(400, &e),
            },
            ("POST", ["api", "stop"]) => {
                self.player.stop();
                ok(self.status())
            }
            ("GET", ["api", "status"]) => ok(self.status()),
            ("GET", ["api", "events"]) => {
                let app = self.clone();
                Answer::Stream(Box::new(move |stream| app.events(stream)))
            }
            ("GET", ["api", "presets"]) => ok(self.presets_json()),
            ("PUT", ["api", "presets", name]) if assets::plain_name(name) => match parse_play(request.query()) {
                Ok(play) => {
                    let _guard = self.presets.lock().unwrap();
                    let mut list = presets();
                    list.retain(|(n, _)| n != name);
                    if list.len() >= 50 {
                        return error(409, "There are 50 presets already. Delete one first.");
                    }
                    list.push((name.to_string(), play_query(&play)));
                    match save_presets(&list) {
                        Ok(()) => ok("{\"ok\":true}".into()),
                        Err(e) => error(500, &format!("Saving the preset: {e}")),
                    }
                }
                Err(e) => error(400, &e),
            },
            ("DELETE", ["api", "presets", name]) if assets::plain_name(name) => {
                let _guard = self.presets.lock().unwrap();
                let mut list = presets();
                list.retain(|(n, _)| n != name);
                match save_presets(&list) {
                    Ok(()) => ok("{\"ok\":true}".into()),
                    Err(e) => error(500, &format!("Saving the presets: {e}")),
                }
            }
            ("POST", ["api", "trigger", name]) => match presets().into_iter().find(|(n, _)| n == name) {
                Some((_, query)) => match parse_play(&query) {
                    Ok(play) => self.start(play),
                    Err(e) => error(409, &format!("The preset cannot be played: {e}")),
                },
                None => error(404, "There is no preset of this name"),
            },
            ("GET", ["ui", rest @ ..]) => Answer::Full(assets::file(assets::PLAYER, &rest.join("/"))),
            ("GET", [""]) => Answer::Full(assets::file(assets::PLAYER, "")),
            _ => error(404, "Not found"),
        }
    }

    fn start(&self, play: Play) -> Answer {
        if let Some(Err(e)) = clips(&stores()).iter().find(|c| c.name == play.file).map(convert::playable) {
            return error(409, &e);
        }
        match self.player.play(play) {
            Ok(session) => ok(format!("{{\"session\":{}}}", session.to_json())),
            Err(e) => error(500, &e),
        }
    }

    fn status(&self) -> String {
        format!("{{\"session\":{}}}", self.player.session().map(|s| s.to_json()).unwrap_or_else(|| "null".into()))
    }

    /// The clips, each with what it holds or why it cannot be played.
    fn media(&self) -> String {
        let stores = stores();
        let list = clips(&stores);
        let mut probed = self.probed.lock().unwrap();
        probed.retain(|key, _| list.iter().any(|c| (&c.name, c.size, c.changed) == (&key.0, key.1, key.2)));
        let playing = self.player.session().filter(|s| s.running());
        let entries: Vec<String> = list
            .iter()
            .map(|clip| {
                let key = (clip.name.clone(), clip.size, clip.changed);
                let stage = convert::stage(clip);
                let state = match &stage {
                    convert::Stage::Ready => "\"state\":\"ready\"".to_string(),
                    convert::Stage::Waiting => "\"state\":\"waiting\"".to_string(),
                    convert::Stage::Converting(share) => format!("\"state\":\"converting\",\"progress\":{}", json::number(*share, 3)),
                    convert::Stage::Failed(why) => format!("\"state\":\"failed\",\"notConverted\":{}", json::string(why)),
                };
                // Not while a clip plays: a second decoder would take CPU from the first.
                let about = match (probed.get(&key), &playing) {
                    // What the file holds now does not matter: it is about to become another one.
                    _ if matches!(stage, convert::Stage::Waiting | convert::Stage::Converting(_)) => "\"video\":null,\"problem\":null,\"advice\":null".to_string(),
                    (Some(about), _) => about.clone(),
                    (None, Some(_)) => "\"video\":null,\"problem\":null".to_string(),
                    (None, None) => {
                        let about = match Video::probe(&clip.path.to_string_lossy()) {
                            Ok(info) => format!(
                                "\"video\":{},\"problem\":{},\"advice\":{}",
                                player::info_json(&info),
                                player::playable(&info).err().map(|e| json::string(&e)).unwrap_or_else(|| "null".into()),
                                player::advice(&info).map(|e| json::string(&e)).unwrap_or_else(|| "null".into())
                            ),
                            Err(e) => format!("\"video\":null,\"problem\":{}", json::string(&e)),
                        };
                        probed.insert(key, about.clone());
                        about
                    }
                };
                format!("{{\"name\":{},\"size\":{},\"store\":{},{state},{about}}}", json::string(&clip.name), clip.size, json::string(clip.store))
            })
            .collect();
        format!(
            "{{\"stores\":[{}],\"used\":{},\"clips\":[{}]}}",
            stores.iter().map(Store::to_json).collect::<Vec<_>>().join(","),
            list.iter().map(|c| c.size).sum::<u64>(),
            entries.join(",")
        )
    }

    fn presets_json(&self) -> String {
        let entries: Vec<String> = presets()
            .iter()
            .map(|(name, query)| {
                let play = match parse_play(query) {
                    Ok(play) => format!("\"play\":{},\"problem\":null", play.to_json()),
                    Err(e) => format!("\"play\":null,\"problem\":{}", json::string(&e)),
                };
                format!("{{\"name\":{},{play}}}", json::string(name))
            })
            .collect();
        format!("[{}]", entries.join(","))
    }

    /// The status twice a second, as long as the reader takes it.
    fn events(&self, stream: &mut std::net::TcpStream) {
        loop {
            let event = format!("data: {}\n\n", self.status());
            if stream.write_all(event.as_bytes()).and_then(|_| stream.flush()).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// The files of a folder: (name, size, time changed), by name.
fn list(folder: &Path) -> Vec<(String, u64, u64)> {
    let mut list: Vec<(String, u64, u64)> = std::fs::read_dir(folder)
        .map(|dir| {
            dir.flatten()
                .filter_map(|entry| {
                    // Names with a dot in front are files in the making (see convert).
                    let meta = entry.metadata().ok().filter(|m| m.is_file() && !entry.file_name().to_string_lossy().starts_with('.'))?;
                    let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
                    Some((entry.file_name().to_string_lossy().into_owned(), meta.len(), changed))
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort();
    list
}

/// The presets: (name, query text), one per line as "name<tab>query".
fn presets() -> Vec<(String, String)> {
    std::fs::read_to_string(PRESETS).unwrap_or_default().lines().filter_map(|line| line.split_once('\t')).map(|(name, query)| (name.to_string(), query.to_string())).collect()
}

fn save_presets(list: &[(String, String)]) -> std::io::Result<()> {
    let text: String = list.iter().map(|(name, query)| format!("{name}\t{query}\n")).collect();
    // Written beside and moved over: a power cut leaves the old file or the new one.
    let _ = std::fs::create_dir_all("localdata");
    let temporary = format!("{PRESETS}.new");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temporary, PRESETS)
}
