//! Files in secret chats. They are sealed on the device, and the key travels inside a message.

use base64::prelude::*;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce, aead::Aead};
use hubbub_protocol::{
    FileId, Uuid,
    file::{FileKind, Voice, whole_size},
    secret::{SECRET_FILE_MAX, SecretId},
};
use js_sys::{Array, Promise, Uint8Array};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, BlobPropertyBag, CanvasRenderingContext2d, File, FilePropertyBag, HtmlCanvasElement, ImageBitmap,
    Response,
};

use crate::{
    api::{Reply, fail},
    upload,
};

const NONCE: usize = 24;
/// Photos are made smaller than this, which also removes the place where they were taken.
const PHOTO_SIDE: f64 = 2_048.0;

/// Everything about a file that the server must not know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecretFile {
    pub id: FileId,
    key: String,
    pub kind: FileKind,
    pub name: String,
    pub mime: String,
    pub size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
}

impl SecretFile {
    /// Seals a file and uploads it.
    pub async fn send(
        chat: SecretId,
        file: File,
        voice: Option<Voice>,
        progress: impl Fn(f64) + 'static,
    ) -> Reply<Self> {
        let unreadable = || fail("invalid", t!("This file cannot be read"));
        if file.size() > SECRET_FILE_MAX as f64 {
            let max = whole_size(SECRET_FILE_MAX);
            return Err(fail("too_large", t!("Files can have {max} at most", max)));
        }
        let (mut name, mut mime) = (file.name(), file.type_());
        let mut kind = if voice.is_some() { FileKind::Voice } else { FileKind::File };
        let mut content: Blob = file.into();
        let mut shape = None;
        if matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp") {
            let (smaller, size) = shrink(&content).await.ok_or_else(unreadable)?;
            (kind, content, shape) = (FileKind::Photo, smaller, Some(size));
            name = format!("{}.jpg", name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem));
            mime = "image/jpeg".to_owned();
        }
        let size = content.size() as i64;
        let plain = bytes(&content).await.ok_or_else(unreadable)?;
        let (key, sealed) = seal(&plain).ok_or_else(unreadable)?;
        let options = FilePropertyBag::new();
        options.set_type("application/octet-stream");
        let sealed = Array::of1(&Uint8Array::from(sealed.as_slice()));
        let sealed =
            File::new_with_u8_array_sequence_and_options(&sealed, "sealed", &options).map_err(|_| unreadable())?;
        let done = upload::send_sealed(sealed, chat, progress).await?;
        Ok(Self { id: done.id, key, kind, name, mime, size, shape, voice })
    }

    /// Fetches the file and opens it.
    pub async fn open(&self) -> Option<Blob> {
        let path = format!("/api/files/{}", self.id);
        let response: Response = JsFuture::from(window().fetch_with_str(&path)).await.ok()?.unchecked_into();
        if !response.ok() {
            return None;
        }
        let sealed: Blob = JsFuture::from(response.blob().ok()?).await.ok()?.unchecked_into();
        let plain = open(&self.key, &bytes(&sealed).await?)?;
        let options = BlobPropertyBag::new();
        options.set_type(self.safe_type());
        let content = Array::of1(&Uint8Array::from(plain.as_slice()));
        Blob::new_with_u8_array_sequence_and_options(&content, &options).ok()
    }

    /// The other side says what kind of file it is. A page would run as part of this app, so only pictures and sound get
    /// their real type.
    fn safe_type(&self) -> &str {
        let playable = match self.kind {
            FileKind::Photo => {
                matches!(self.mime.as_str(), "image/jpeg" | "image/png" | "image/webp" | "image/gif")
            }
            FileKind::Voice => self.mime.starts_with("audio/"),
            _ => false,
        };
        if playable { &self.mime } else { "application/octet-stream" }
    }
}

async fn bytes(blob: &Blob) -> Option<Vec<u8>> {
    let buffer = JsFuture::from(blob.array_buffer()).await.ok()?;
    Some(Uint8Array::new(&buffer).to_vec())
}

/// Returns a new key and the sealed content.
fn seal(plain: &[u8]) -> Option<(String, Vec<u8>)> {
    let random = || *Uuid::new_v4().as_bytes();
    let key: [u8; 32] = [random(), random()].concat().try_into().ok()?;
    let nonce: [u8; NONCE] = [random(), random()].concat()[..NONCE].try_into().ok()?;
    let sealed = XChaCha20Poly1305::new(&key.into()).encrypt(&XNonce::from(nonce), plain).ok()?;
    Some((BASE64_STANDARD.encode(key), [nonce.as_slice(), &sealed].concat()))
}

fn open(key: &str, sealed: &[u8]) -> Option<Vec<u8>> {
    let key: [u8; 32] = BASE64_STANDARD.decode(key).ok()?.try_into().ok()?;
    let (nonce, sealed) = sealed.split_first_chunk::<NONCE>()?;
    XChaCha20Poly1305::new(&key.into()).decrypt(&XNonce::from(*nonce), sealed).ok()
}

/// Paints a photo again, at most as large as a screen.
async fn shrink(photo: &Blob) -> Option<(Blob, (u32, u32))> {
    let read = window().create_image_bitmap_with_blob(photo).ok()?;
    let picture: ImageBitmap = JsFuture::from(read).await.ok()?.unchecked_into();
    let (width, height) = (f64::from(picture.width()), f64::from(picture.height()));
    let scale = (PHOTO_SIDE / width.max(height)).min(1.0);
    let (width, height) = ((width * scale).round().max(1.0), (height * scale).round().max(1.0));
    let canvas: HtmlCanvasElement = document().create_element("canvas").ok()?.unchecked_into();
    canvas.set_width(width as u32);
    canvas.set_height(height as u32);
    let brush: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.unchecked_into();
    // What was transparent would turn black.
    brush.set_fill_style_str("#fff");
    brush.fill_rect(0.0, 0.0, width, height);
    brush.draw_image_with_image_bitmap_and_dw_and_dh(&picture, 0.0, 0.0, width, height).ok()?;
    let painted = Promise::new(&mut |resolve, _| {
        let done = Closure::once_into_js(move |blob: JsValue| {
            let _ = resolve.call1(&JsValue::NULL, &blob);
        });
        let _ = canvas.to_blob_with_type_and_encoder_options(done.unchecked_ref(), "image/jpeg", &0.85.into());
    });
    let blob = JsFuture::from(painted).await.ok()?.dyn_into().ok()?;
    Some((blob, (width as u32, height as u32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_open_only_with_their_key_and_unchanged() {
        let (key, sealed) = seal(b"a photo").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"a photo"));
        assert_eq!(open(&key, &sealed).unwrap(), b"a photo");
        let (other, _) = seal(b"").unwrap();
        assert_eq!(open(&other, &sealed), None);
        let mut changed = sealed.clone();
        changed[30] ^= 1;
        assert_eq!(open(&key, &changed), None);
        assert_eq!(open(&key, &sealed[..10]), None);
        assert_eq!(open("short", &sealed), None);
    }

    #[test]
    fn pages_never_open_as_pages() {
        let file = |kind, mime: &str| SecretFile {
            id: Uuid::nil(),
            key: String::new(),
            kind,
            name: String::new(),
            mime: mime.into(),
            size: 1,
            shape: None,
            voice: None,
        };
        for (kind, mime, safe) in [
            (FileKind::Photo, "image/jpeg", "image/jpeg"),
            (FileKind::Photo, "image/svg+xml", "application/octet-stream"),
            (FileKind::File, "text/html", "application/octet-stream"),
            (FileKind::Voice, "audio/webm", "audio/webm"),
            (FileKind::Voice, "text/html", "application/octet-stream"),
        ] {
            assert_eq!(file(kind, mime).safe_type(), safe, "{mime}");
        }
    }
}
