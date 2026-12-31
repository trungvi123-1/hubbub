//! Serves the web app, which is built into the server's executable.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rust_embed::Embed;

use crate::state::App;

/// Debug builds read the files from disk, so changing the app does not mean rebuilding the server.
#[derive(Embed)]
#[folder = "../../dist"]
#[allow_missing = true]
struct Dist;

pub async fn serve(request: Request) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    let brotli = request
        .headers()
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("br"));
    if let Some(response) = file(path, brotli) {
        return response;
    }
    // Page addresses such as /invite/abc are handled by the app itself; files have to exist.
    let is_asset = path.rsplit('/').next().is_some_and(|name| name.contains('.'));
    if is_asset || path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    file("index.html", brotli).unwrap_or_else(|| {
        (StatusCode::SERVICE_UNAVAILABLE, "The app has not been built yet. Run: cargo xtask web").into_response()
    })
}

/// Which version of the app this server hands out: the address of its program, which has a hash of the content in it.
pub fn version() -> String {
    let page = Dist::get("index.html").map(|file| file.data).unwrap_or_default();
    program_in(&String::from_utf8_lossy(&page)).to_owned()
}

fn program_in(page: &str) -> &str {
    let Some(end) = page.find(".wasm\"") else { return "" };
    let start = page[..end].rfind('"').map_or(0, |at| at + 1);
    &page[start..end + ".wasm".len()]
}

fn file(path: &str, brotli: bool) -> Option<Response> {
    if path.is_empty() || path.ends_with(".br") {
        return None;
    }
    let compressed = brotli.then(|| Dist::get(&format!("{path}.br"))).flatten();
    let encoded = compressed.is_some();
    let content = compressed.or_else(|| Dist::get(path))?;
    let mime = match path.rsplit('.').next()? {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    };
    // Files with a hash in their name never change, so they can be cached forever.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache)
        .header(header::VARY, "accept-encoding");
    if encoded {
        response = response.header(header::CONTENT_ENCODING, "br");
    }
    response.body(Body::from(content.data)).ok()
}

/// The page every widget runs in. Its code comes from other people and their AI, so it gets a place of its own: as if it
/// were another site, and without any way to reach the network. All it can do is talk to the app around it.
pub async fn frame() -> Response {
    let policy = "sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline'; \
                  style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; \
                  form-action 'none'; base-uri 'none'; frame-ancestors 'self'; webrtc 'block'";
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        // The app asks for it with a number that changes whenever the page does.
        (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        (header::CONTENT_SECURITY_POLICY, policy),
        (header::X_DNS_PREFETCH_CONTROL, "off"),
    ];
    (headers, include_str!("frame.html")).into_response()
}

/// The browser's last line of defence: only this site's code runs, and no other site can embed it.
pub async fn security_headers(State(app): State<App>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let bucket = app.storage.origin.as_deref().unwrap_or_default();
    let policy = format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' blob: data: {bucket}; media-src 'self' blob: {bucket}; font-src 'self'; \
         connect-src 'self' {bucket}; frame-src 'self'; manifest-src 'self'; worker-src 'self'; \
         base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    );
    let headers = response.headers_mut();
    // Uploaded files already carry a stricter policy of their own.
    if let (false, Ok(policy)) = (headers.contains_key(header::CONTENT_SECURITY_POLICY), policy.parse()) {
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if app.config.is_https() {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_version_of_the_app() {
        let page = r#"<link rel="stylesheet" href="/assets/hubbub-23aa59729a4d.css">
            <link rel="preload" href="/assets/hubbub-3564f4fc8212.wasm" as="fetch">"#;
        assert_eq!(program_in(page), "/assets/hubbub-3564f4fc8212.wasm");
        assert_eq!(program_in("<p>Nothing here</p>"), "");
    }
}
