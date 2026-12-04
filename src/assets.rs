//! The built pages, embedded by build.rs, and the media folder both apps keep uploaded files in.

use crate::http::Response;

include!(concat!(env!("OUT_DIR"), "/ui.rs"));

/// A file of an embedded page.
pub fn file(table: &[(&str, &[u8])], name: &str) -> Response {
    let name = if name.is_empty() { "index.html" } else { name };
    let Some((_, bytes)) = table.iter().find(|(n, _)| *n == name) else {
        return Response::text(404, "Not found");
    };
    let kind = match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    };
    let mut response = Response::new(200, kind, bytes.to_vec());
    // Embedded gzip-compressed (build.rs). Vite puts a content hash into the names under assets/.
    response.encoding = Some("gzip");
    response.keep = name.starts_with("assets/");
    response
}

/// A plain file name, so it stays inside the folder it is meant for.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
