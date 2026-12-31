//! Uploads files and reports the progress.

use std::{
    cell::{Cell, RefCell},
    ops::Deref,
    rc::Rc,
};

use futures_channel::oneshot;
use futures_util::future::{AbortHandle, abortable, try_join_all};
use hubbub_protocol::{
    FileId, Uuid,
    file::{FileInfo, FileKind, StartUpload, UploadTicket, Voice, whole_size},
    lang::{self, Lang},
    limits,
    secret::SecretId,
};
use leptos::{prelude::*, task::spawn_local};
use send_wrapper::SendWrapper;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Blob, File, ProgressEvent, Url, XmlHttpRequest};

use crate::{
    api::{self, Reply, fail},
    dom,
};

/// Several parts at a time make better use of a fast connection.
const PARTS_AT_ONCE: usize = 3;
/// How often to try again while the device does have a network.
const PATIENCE: i32 = 8;

thread_local! {
    static RUNNING: Cell<u32> = const { Cell::new(0) };
}

/// Whether closing the page now would cut something off.
pub fn is_busy() -> bool {
    RUNNING.get() > 0
}

struct Running;

impl Running {
    fn start() -> Self {
        RUNNING.set(RUNNING.get() + 1);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(RUNNING.get() - 1);
    }
}

/// A file on its way up.
#[derive(Clone)]
pub struct Upload {
    pub key: Uuid,
    pub name: String,
    pub size: i64,
    pub kind: FileKind,
    pub voice: Option<Voice>,
    /// A temporary address to show a photo before it is uploaded.
    pub preview: Option<String>,
    /// From 0 to 1.
    pub progress: ArcRwSignal<f64>,
    pub result: ArcRwSignal<Option<Reply<FileInfo>>>,
    inner: SendWrapper<Rc<Inner>>,
}

struct Inner {
    file: File,
    /// What the server calls it.
    id: Cell<Option<FileId>>,
    stop: RefCell<Option<AbortHandle>>,
    /// Who wants to know when it is done.
    waiting: RefCell<Vec<oneshot::Sender<()>>>,
}

impl Upload {
    pub fn start(file: File, as_file: bool) -> Self {
        let mime = file.type_();
        let photo = matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp" | "image/gif");
        let kind = if photo && !as_file { FileKind::Photo } else { FileKind::File };
        let preview = photo.then(|| Url::create_object_url_with_blob(&file).ok()).flatten();
        Self::new(file, kind, None, preview)
    }

    pub fn voice(file: File, voice: Voice) -> Self {
        Self::new(file, FileKind::Voice, Some(voice), None)
    }

    fn new(file: File, kind: FileKind, voice: Option<Voice>, preview: Option<String>) -> Self {
        let upload = Self {
            key: Uuid::new_v4(),
            name: file.name(),
            size: file.size() as i64,
            kind,
            voice,
            preview,
            progress: ArcRwSignal::new(0.0),
            result: ArcRwSignal::new(None),
            inner: SendWrapper::new(Rc::new(Inner {
                file,
                id: Cell::new(None),
                stop: RefCell::new(None),
                waiting: RefCell::new(Vec::new()),
            })),
        };
        upload.run();
        upload
    }

    /// Begins, or begins again after it failed.
    pub fn run(&self) {
        let this = self.clone();
        this.progress.set(0.0);
        this.result.set(None);
        spawn_local(async move {
            let progress = this.progress.clone();
            let (kind, voice, inner) = (this.kind, this.voice.clone(), this.inner.clone());
            let job = deliver(&inner.file, kind, voice, None, &inner.id, move |part| progress.set(part));
            let (job, stop) = abortable(job);
            this.inner.stop.replace(Some(stop));
            // Nobody waits for one that was stopped.
            if let Ok(result) = job.await {
                this.result.set(Some(result));
                for tell in this.inner.waiting.take() {
                    let _ = tell.send(());
                }
            }
        });
    }

    /// Waits until it has arrived, or failed for good.
    pub async fn settle(&self) -> Reply<FileInfo> {
        loop {
            if let Some(result) = self.result.get_untracked() {
                return result;
            }
            let (tell, told) = oneshot::channel();
            self.inner.waiting.borrow_mut().push(tell);
            let _ = told.await;
        }
    }

    pub fn error(&self) -> Option<String> {
        self.result.with(|r| r.as_ref().and_then(|r| r.as_ref().err().map(|e| e.message.clone())))
    }

    pub fn is_pending(&self) -> bool {
        self.result.with(Option::is_none)
    }

    /// Changed their mind: stops it, and the server throws away what it has got.
    pub fn cancel(&self) {
        if let Some(stop) = self.inner.stop.take() {
            stop.abort();
        }
        if let Some(id) = self.inner.id.take() {
            take_back(id);
        }
        self.close();
    }

    /// The preview is not needed any more.
    pub fn close(&self) {
        if let Some(url) = &self.preview {
            let _ = Url::revoke_object_url(url);
        }
    }
}

fn take_back(id: FileId) {
    spawn_local(async move {
        let _ = api::act("DELETE", &format!("/files/{id}")).await;
    });
}

pub async fn send(file: File, kind: FileKind, progress: impl Fn(f64) + 'static) -> Reply<FileInfo> {
    deliver(&file, kind, None, None, &Cell::new(None), progress).await
}

/// A file for a secret chat, already sealed.
pub async fn send_sealed(file: File, chat: SecretId, progress: impl Fn(f64) + 'static) -> Reply<FileInfo> {
    deliver(&file, FileKind::File, None, Some(chat), &Cell::new(None), progress).await
}

/// Announces the file, sends the content where the server says, and reports that it is done.
async fn deliver(
    file: &File,
    kind: FileKind,
    voice: Option<Voice>,
    secret: Option<SecretId>,
    id: &Cell<Option<FileId>>,
    progress: impl Fn(f64) + 'static,
) -> Reply<FileInfo> {
    let size = file.size() as i64;
    let max = if kind.is_image() { limits::PHOTO_MAX_BYTES } else { limits::FILE_MAX_BYTES };
    if size == 0 {
        return Err(fail("invalid", t!("This file is empty")));
    }
    if size > max {
        return Err(fail("too_large", t!("Files can have {max} at most", max = whole_size(max))));
    }
    let _running = Running::start();
    let request = StartUpload { kind, name: file.name(), mime: file.type_(), size, voice, secret };
    let ticket: UploadTicket = insist(async || api::post("/files", &request).await).await?;
    id.set(Some(ticket.file_id));

    let progress: Rc<dyn Fn(f64)> = Rc::new(progress);
    let content = async {
        match ticket.part_bytes {
            Some(part) => push_parts(&ticket, file, part, progress).await,
            None => {
                let report: Rc<dyn Fn(f64)> = Rc::new(move |sent| progress(sent / size as f64));
                insist(async || push(&ticket.url, &ticket.headers, file, report.clone()).await).await
            }
        }?;
        insist(async || api::post(&format!("/files/{}/complete", ticket.file_id), &()).await).await
    };
    let result = content.await;
    if result.is_err() {
        id.set(None);
        take_back(ticket.file_id);
    }
    result
}

/// Tries again for as long as only the connection is to blame.
async fn insist<T>(attempt: impl AsyncFn() -> Reply<T>) -> Reply<T> {
    let mut failures = 0;
    loop {
        match attempt().await {
            Err(error) if error.code == api::OFFLINE && failures < PATIENCE => {
                // On a train through a tunnel, it just waits.
                if window().navigator().on_line() {
                    failures += 1;
                }
                dom::sleep(1_000 * failures.clamp(1, 5)).await;
            }
            result => return result,
        }
    }
}

async fn push_parts(ticket: &UploadTicket, file: &File, part_bytes: i64, progress: Rc<dyn Fn(f64)>) -> Reply<()> {
    let (size, step) = (file.size(), part_bytes as f64);
    let count = (size / step).ceil() as usize;
    let next = Cell::new(0);
    let sent = Rc::new(RefCell::new(vec![0.0; count]));
    let worker = async || {
        loop {
            let number = next.replace(next.get() + 1);
            if number >= count {
                return Ok(());
            }
            let start = number as f64 * step;
            let part = file
                .slice_with_f64_and_f64(start, (start + step).min(size))
                .map_err(|_| fail("invalid", t!("This file cannot be read")))?;
            let url = format!("{}?part={number}", ticket.url);
            let (sent, progress) = (sent.clone(), progress.clone());
            let report: Rc<dyn Fn(f64)> = Rc::new(move |bytes| {
                sent.borrow_mut()[number] = bytes;
                progress(sent.borrow().iter().sum::<f64>() / size);
            });
            insist(async || push(&url, &ticket.headers, &part, report.clone()).await).await?;
        }
    };
    try_join_all((0..PARTS_AT_ONCE.min(count)).map(|_| worker())).await.map(drop)
}

/// A request that ends when nobody waits for it any more.
struct Request {
    inner: XmlHttpRequest,
    _on_progress: Closure<dyn Fn(ProgressEvent)>,
    _on_end: Closure<dyn FnMut()>,
}

impl Deref for Request {
    type Target = XmlHttpRequest;

    fn deref(&self) -> &XmlHttpRequest {
        &self.inner
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if let Ok(upload) = self.inner.upload() {
            upload.set_onprogress(None);
        }
        self.inner.set_onloadend(None);
        let _ = self.inner.abort();
    }
}

/// `fetch` cannot report upload progress yet, so this uses `XMLHttpRequest`. `report` hears how many bytes have been sent.
async fn push(url: &str, headers: &[(String, String)], content: &Blob, report: Rc<dyn Fn(f64)>) -> Reply<()> {
    let broken = || fail(api::OFFLINE, t!("The upload was interrupted. Try again"));
    let on_progress = Closure::<dyn Fn(ProgressEvent)>::new({
        let report = report.clone();
        move |event: ProgressEvent| report(event.loaded())
    });
    let (done, finished) = oneshot::channel::<()>();
    let mut done = Some(done);
    let on_end = Closure::<dyn FnMut()>::new(move || {
        if let Some(done) = done.take() {
            let _ = done.send(());
        }
    });
    let request = Request {
        inner: XmlHttpRequest::new().map_err(|_| broken())?,
        _on_progress: on_progress,
        _on_end: on_end,
    };
    request.open_with_async("PUT", url, true).map_err(|_| broken())?;
    // Only for our own server: the storage may refuse headers that are not part of the signature.
    if url.starts_with('/') {
        let _ = request.set_request_header("accept-language", lang::current().code());
    }
    for (name, value) in headers {
        let _ = request.set_request_header(name, value);
    }
    if let Ok(upload) = request.upload() {
        upload.set_onprogress(Some(request._on_progress.as_ref().unchecked_ref()));
    }
    request.set_onloadend(Some(request._on_end.as_ref().unchecked_ref()));
    request.send_with_opt_blob(Some(content)).map_err(|_| broken())?;
    let _ = finished.await;

    match request.status().unwrap_or(0) {
        200..=299 => {
            report(content.size());
            Ok(())
        }
        // The server is restarting, or there is no connection.
        0 | 502..=504 => Err(broken()),
        status => {
            let text = request.response_text().ok().flatten().unwrap_or_default();
            Err(serde_json::from_str(&text)
                .unwrap_or_else(|_| fail("internal", t!("The storage refused the file (code {status})", status))))
        }
    }
}

/// `1.4 MB`
pub fn human_size(bytes: i64) -> String {
    let bytes = bytes as f64;
    let (value, unit) = match bytes {
        b if b < 1024.0 => return format!("{b} B"),
        b if b < 1024.0 * 1024.0 => (b / 1024.0, "KB"),
        b if b < 1024.0 * 1024.0 * 1024.0 => (b / 1024.0 / 1024.0, "MB"),
        b => (b / 1024.0 / 1024.0 / 1024.0, "GB"),
    };
    let text = if value < 10.0 { format!("{value:.1}") } else { format!("{value:.0}") };
    format!("{} {unit}", decimal(text.strip_suffix(".0").unwrap_or(&text)))
}

/// Swaps in the decimal mark of the app's language.
pub fn decimal(text: &str) -> String {
    match lang::current() {
        Lang::En => text.to_owned(),
        Lang::Vi => text.replace('.', ","),
    }
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::lang::Lang;

    use super::human_size;

    #[test]
    fn sizes_use_the_decimal_mark_of_the_language() {
        assert_eq!([1_500, 2 << 30].map(human_size), ["1.5 KB", "2 GB"]);
        crate::prefs::use_lang(Lang::Vi);
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1_500), "1,5 KB");
        assert_eq!(human_size(20 * 1024 * 1024), "20 MB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024 / 2), "1,5 GB");
    }
}
