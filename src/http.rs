//! A very small HTTP/1.1 server. The host only ever talks to the camera's own reverse proxy on
//! localhost, with a handful of routes, so every connection is one request on its own thread
//! and is closed afterwards. Writing it by hand keeps the binary small and lets the live stream
//! (Server-Sent Events) flush every line.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEAD: usize = 16 * 1024;
/// Largest body a request may carry: one piece of an uploaded video file.
pub const MAX_BODY: usize = 4 * 1024 * 1024;

pub struct Request {
    pub method: String,
    /// Path without the query, percent-decoded.
    pub path: String,
    /// The query as it came, without the "?".
    query: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A query parameter, percent-decoded.
    pub fn param(&self, name: &str) -> Option<String> {
        self.query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| decode(value))
    }

    /// The query as it came, without the "?".
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// "gzip" when the body is compressed.
    pub encoding: Option<&'static str>,
    /// May the browser keep it? Only files whose name changes with their content.
    pub keep: bool,
}

impl Response {
    pub fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Response {
        Response { status, content_type, body: body.into(), encoding: None, keep: false }
    }
    pub fn json(status: u16, body: impl Into<Vec<u8>>) -> Response {
        Response::new(status, "application/json", body)
    }
    pub fn text(status: u16, body: &str) -> Response {
        Response::new(status, "text/plain; charset=utf-8", body)
    }
}

/// What a handler answers: a whole response, or a stream it writes itself.
pub enum Answer {
    Full(Response),
    /// The handler gets the socket after the response head was sent (Server-Sent Events).
    Stream(Box<dyn FnOnce(&mut TcpStream) + Send>),
}

pub fn serve<H>(addr: &str, handler: H) -> std::io::Result<()>
where
    H: Fn(Request) -> Answer + Send + Sync + 'static,
{
    let listener = TcpListener::bind(addr)?;
    let handler = Arc::new(handler);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let handler = handler.clone();
        let _ = std::thread::Builder::new().name("http".into()).spawn(move || connection(stream, &*handler));
    }
    Ok(())
}

fn connection(mut stream: TcpStream, handler: &dyn Fn(Request) -> Answer) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_nodelay(true);
    let request = match read(&stream) {
        Ok(r) => r,
        Err(status) => {
            // The same shape as the API's own errors, so the page can show the sentence.
            let text = match status {
                413 => "Too large: a request may carry 4 MB at most",
                411 => "The request must say how long its body is",
                _ => "Bad request",
            };
            if status == 413 {
                // The sender is still sending. An answer before it is done reaches a browser behind
                // the camera's proxy as "502 Bad Gateway", so what comes is taken and thrown away
                // (64 MB at most, and no pause longer than a second).
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let _ = std::io::copy(&mut (&stream).take(64 * 1024 * 1024), &mut std::io::sink());
            }
            let _ = write(&mut stream, &Response::json(status, format!("{{\"error\":{}}}", crate::json::string(text))));
            return;
        }
    };
    match handler(request) {
        Answer::Full(response) => {
            let _ = write(&mut stream, &response);
        }
        Answer::Stream(run) => {
            // X-Accel-Buffering and no-transform ask proxies to pass every event on at once.
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store, no-transform\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n";
            // A reader that stops taking data must not hold the stream, and with it the run, forever.
            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
            if stream.write_all(head.as_bytes()).is_ok() {
                run(&mut stream);
            }
        }
    }
}

fn read(stream: &TcpStream) -> Result<Request, u16> {
    let mut reader = BufReader::new(stream.take((MAX_HEAD + MAX_BODY) as u64));
    let mut line = String::new();
    let mut head = 0;
    let mut next = |reader: &mut BufReader<_>, line: &mut String| -> Result<(), u16> {
        line.clear();
        let n = reader.read_line(line).map_err(|_| 400u16)?;
        head += n;
        if n == 0 || head > MAX_HEAD {
            return Err(400);
        }
        Ok(())
    };
    next(&mut reader, &mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().ok_or(400u16)?.to_string(), parts.next().ok_or(400u16)?.to_string());
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let (path, query) = (decode(path), query.to_string());
    let mut headers = Vec::new();
    loop {
        next(&mut reader, &mut line)?;
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        let (name, value) = l.split_once(':').ok_or(400u16)?;
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    let mut request = Request { method, path, query, headers, body: Vec::new() };
    if request.header("Transfer-Encoding").is_some() {
        return Err(411);
    }
    let length: usize = match request.header("Content-Length") {
        Some(v) => v.parse().map_err(|_| 400u16)?,
        None => 0,
    };
    if length > MAX_BODY {
        return Err(413);
    }
    request.body.resize(length, 0);
    reader.read_exact(&mut request.body).map_err(|_| 400u16)?;
    Ok(request)
}

fn write(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let reason = match r.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        507 => "Insufficient Storage",
        _ => "Error",
    };
    // no-store by default: after an update of the app the browser must not show the old page.
    // Files with a content hash in their name can be kept for good: a new build has new names.
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Cache-Control: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        r.status,
        reason,
        r.content_type,
        r.body.len(),
        r.encoding.map(|e| format!("Content-Encoding: {e}\r\n")).unwrap_or_default(),
        if r.keep { "public, max-age=31536000, immutable" } else { "no-store" }
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&r.body)?;
    stream.flush()
}

/// Percent-decoding of a path or a query value: every %XX becomes its byte. Bytes that do not form
/// UTF-8 are replaced.
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A value of a query text ("a=1&b=2"), percent-decoded.
pub fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| decode(value))
}

/// A state-changing request from a browser must come from a page of this camera: the Origin
/// header names the host the browser used, which the proxy passes on as X-Forwarded-Host (or
/// Host). A request without Origin is no browser's cross-site request (a script, the camera's own
/// event rules); the camera's web server has checked its login like every other.
pub fn same_origin(request: &Request) -> bool {
    let Some(origin) = request.header("Origin") else { return true };
    let host = origin.split_once("://").map(|(_, h)| h).unwrap_or(origin);
    let named = request.header("X-Forwarded-Host").or(request.header("Host")).unwrap_or("");
    named.split(',').any(|h| h.trim().eq_ignore_ascii_case(host))
}
