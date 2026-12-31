//! The language and time zone of the person behind the current request.
//!
//! The app sends them with every call. They are kept in a task-local, so anything that writes a text for people
//! (`t!`) finds them without passing them around. Work that outlives the request has to take them along with [`keep`].

use std::future::Future;

use axum::{
    extract::Request,
    http::{HeaderMap, header},
    middleware::Next,
    response::Response,
};
use hubbub_protocol::lang::{self, Lang};

#[derive(Debug, Clone, Copy, Default)]
pub struct Reader {
    pub lang: Lang,
    /// Minutes from UTC: 420 in Vietnam, -300 in New York.
    pub utc_offset: i32,
}

tokio::task_local! {
    static READER: Reader;
}

pub fn current() -> Reader {
    READER.try_with(|reader| *reader).unwrap_or_default()
}

/// Tells `t!` where to look. Called once at startup.
pub fn install() {
    lang::set_reader(|| current().lang);
}

fn read(headers: &HeaderMap) -> Reader {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    Reader {
        lang: text(header::ACCEPT_LANGUAGE.as_str()).map(Lang::accept).unwrap_or_default(),
        utc_offset: text("x-utc-offset").and_then(|v| v.parse().ok()).unwrap_or(0).clamp(-840, 840),
    }
}

pub async fn from_request(request: Request, next: Next) -> Response {
    let reader = read(request.headers());
    READER.scope(reader, next.run(request)).await
}

/// Writes a text for somebody who is not here.
pub fn in_lang<T>(lang: Lang, write: impl FnOnce() -> T) -> T {
    READER.sync_scope(Reader { lang, utc_offset: 0 }, write)
}

/// Does something for a reader who has not called us.
pub fn with<F: Future>(reader: Reader, work: F) -> impl Future<Output = F::Output> {
    READER.scope(reader, work)
}

/// Keeps the current reader for work that goes on after the request.
pub fn keep<F: Future>(work: F) -> impl Future<Output = F::Output> {
    READER.scope(current(), work)
}

/// Like [`keep`], for work on a blocking thread.
pub fn keep_blocking<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let reader = current();
    move || READER.sync_scope(reader, work)
}
