//! Records a voice message with the device's microphone.

use std::{cell::RefCell, rc::Rc, time::Duration};

use hubbub_protocol::file::Voice;
use js_sys::{Array, Promise, Reflect, Uint8Array};
use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AnalyserNode, AudioContext, Blob, BlobEvent, BlobPropertyBag, File, FilePropertyBag, MediaRecorder,
    MediaRecorderOptions, MediaStream, MediaStreamConstraints, MediaStreamTrack,
};

/// What browsers can record, best first. Nearly all of them play every one of these.
const TYPES: [&str; 4] =
    ["audio/webm;codecs=opus", "audio/mp4;codecs=mp4a.40.2", "audio/mp4", "audio/ogg;codecs=opus"];
/// How often the loudness is measured.
const TICK: Duration = Duration::from_millis(60);
/// How many of the latest measurements are on the screen while recording.
pub const SHOWN: usize = 56;

/// Why there is no recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The person said no, or did so earlier.
    NotAllowed,
    NoMicrophone,
    /// The page was not opened over HTTPS, or the browser is too old.
    Unavailable,
    Broken,
}

impl Refused {
    pub fn why(self) -> &'static str {
        match self {
            Self::NotAllowed | Self::Unavailable if crate::outside::host_app().is_some() => {
                t!("The browser inside this app does not hand out the microphone. Open Hubbub in Chrome or Safari")
            }
            Self::NotAllowed => {
                t!("Hubbub may not use the microphone. You can allow it next to the address of this page")
            }
            Self::NoMicrophone => t!("No microphone was found"),
            Self::Unavailable => t!("The microphone only works when Hubbub is opened over HTTPS"),
            Self::Broken => t!("The recording did not work. Try again"),
        }
    }

    /// Reads what `getUserMedia` complains about.
    pub fn from_error(error: &JsValue) -> Self {
        let name = Reflect::get(error, &"name".into()).ok().and_then(|n| n.as_string()).unwrap_or_default();
        match name.as_str() {
            "NotAllowedError" | "SecurityError" => Self::NotAllowed,
            "NotFoundError" | "OverconstrainedError" => Self::NoMicrophone,
            _ => Self::Broken,
        }
    }
}

/// A recording that is going on. Dropping it turns the microphone off.
pub struct Recorder {
    recorder: MediaRecorder,
    stream: MediaStream,
    parts: Rc<RefCell<Vec<Blob>>>,
    levels: Rc<RefCell<Vec<f32>>>,
    started: i64,
    mime: String,
    ticking: Option<IntervalHandle>,
    _on_part: Closure<dyn FnMut(BlobEvent)>,
}

/// Hears how loud it is.
pub struct Ear {
    context: AudioContext,
    analyser: AnalyserNode,
}

impl Ear {
    pub fn new(stream: &MediaStream) -> Result<Self, JsValue> {
        let context = AudioContext::new()?;
        let analyser = context.create_analyser()?;
        analyser.set_fft_size(1024);
        context.create_media_stream_source(stream)?.connect_with_audio_node(&analyser)?;
        Ok(Self { context, analyser })
    }

    /// From 0.0 to 1.0, spread out so that quiet speech is still visible.
    pub fn level(&self) -> f32 {
        let mut wave = [0.0f32; 1024];
        self.analyser.get_float_time_domain_data(&mut wave);
        let power = wave.iter().map(|v| v * v).sum::<f32>() / wave.len() as f32;
        power.sqrt().sqrt().min(1.0)
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = self.context.close();
    }
}

impl Recorder {
    /// `tick` is told how long it has been going on, and the latest levels from 0 to [`Voice::LOUDEST`].
    pub async fn start(tick: impl Fn(i32, Vec<u8>) + 'static) -> Result<Self, Refused> {
        let stream = microphone().await?;
        // From here on the microphone is on, so a failure has to turn it off again.
        Self::with(stream.clone(), tick).map_err(|_| {
            silence(&stream);
            Refused::Broken
        })
    }

    fn with(stream: MediaStream, tick: impl Fn(i32, Vec<u8>) + 'static) -> Result<Self, JsValue> {
        let options = MediaRecorderOptions::new();
        if let Some(mime) = TYPES.into_iter().find(|mime| MediaRecorder::is_type_supported(mime)) {
            options.set_mime_type(mime);
        }
        options.set_audio_bits_per_second(32_000);
        let recorder = MediaRecorder::new_with_media_stream_and_media_recorder_options(&stream, &options)?;

        let parts = Rc::new(RefCell::new(Vec::new()));
        let on_part = {
            let parts = parts.clone();
            Closure::<dyn FnMut(BlobEvent)>::new(move |event: BlobEvent| {
                if let Some(part) = event.data().filter(|part| part.size() > 0.0) {
                    parts.borrow_mut().push(part);
                }
            })
        };
        recorder.set_ondataavailable(Some(on_part.as_ref().unchecked_ref()));

        let ear = Ear::new(&stream)?;
        recorder.start_with_time_slice(1_000)?;
        let started = crate::dom::now();
        let levels = Rc::new(RefCell::new(Vec::new()));
        let ticking = {
            let (levels, recorder) = (levels.clone(), recorder.clone());
            set_interval_with_handle(
                move || {
                    let millis = ((crate::dom::now() - started) as i32).min(Voice::MAX_MILLIS);
                    if millis == Voice::MAX_MILLIS && recorder.state() == web_sys::RecordingState::Recording {
                        let _ = recorder.pause();
                    }
                    let mut levels = levels.borrow_mut();
                    levels.push(ear.level());
                    let latest = &levels[levels.len().saturating_sub(SHOWN)..];
                    tick(millis, latest.iter().map(|l| (l * f32::from(Voice::LOUDEST)).round() as u8).collect());
                },
                TICK,
            )?
        };
        let mime = recorder.mime_type();
        Ok(Self { recorder, stream, parts, levels, started, mime, ticking: Some(ticking), _on_part: on_part })
    }

    /// Ends the recording. `None` when there is hardly anything to hear.
    pub async fn finish(self) -> Option<(File, Voice)> {
        let millis = ((crate::dom::now() - self.started) as i32).min(Voice::MAX_MILLIS);
        let stopped = Promise::new(&mut |resolve, _| self.recorder.set_onstop(Some(&resolve)));
        self.recorder.stop().ok()?;
        JsFuture::from(stopped).await.ok()?;
        if millis < 500 {
            return None;
        }
        let voice = Voice::new(millis, &self.levels.borrow());
        let mime = self.mime.split(';').next().filter(|m| !m.is_empty()).unwrap_or("audio/webm").to_owned();

        let options = BlobPropertyBag::new();
        options.set_type(&mime);
        let parts: Array = self.parts.borrow().iter().collect();
        let whole = Blob::new_with_blob_sequence_and_options(&parts, &options).ok()?;
        let bytes = Uint8Array::new(&JsFuture::from(whole.array_buffer()).await.ok()?).to_vec();
        if bytes.is_empty() {
            return None;
        }
        let bytes = with_length(&bytes, millis).unwrap_or(bytes);

        let options = FilePropertyBag::new();
        options.set_type(&mime);
        let content = Array::of1(&Uint8Array::from(bytes.as_slice()));
        let name = format!("voice.{}", mime.rsplit('/').next().unwrap_or("webm"));
        File::new_with_u8_array_sequence_and_options(&content, &name, &options).ok().map(|file| (file, voice))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(ticking) = self.ticking.take() {
            ticking.clear();
        }
        self.recorder.set_ondataavailable(None);
        silence(&self.stream);
    }
}

async fn microphone() -> Result<MediaStream, Refused> {
    let constraints = MediaStreamConstraints::new();
    constraints.set_audio(&JsValue::TRUE);
    media(&constraints).await
}

/// Asks for the microphone or the camera. The browser asks the person.
pub async fn media(constraints: &MediaStreamConstraints) -> Result<MediaStream, Refused> {
    let devices = window().navigator().media_devices().map_err(|_| Refused::Unavailable)?;
    if devices.is_undefined() {
        return Err(Refused::Unavailable);
    }
    let asked = devices.get_user_media_with_constraints(constraints).map_err(|e| Refused::from_error(&e))?;
    JsFuture::from(asked).await.map(JsCast::unchecked_into).map_err(|e| Refused::from_error(&e))
}

/// Whether this browser can record at all.
pub fn can_record() -> bool {
    Reflect::has(&window(), &"MediaRecorder".into()).unwrap_or(false)
}

pub fn silence(stream: &MediaStream) {
    for track in stream.get_tracks() {
        track.unchecked_into::<MediaStreamTrack>().stop();
    }
}

// ---- WebM ----

struct Element {
    id: u32,
    /// Where its content begins.
    content: usize,
    /// Where it ends, unless it goes on for as long as the file does.
    end: Option<usize>,
}

/// Reads the head of the element that begins at `at`.
fn element(webm: &[u8], at: usize) -> Option<Element> {
    let first = *webm.get(at)?;
    let id_length = first.leading_zeros() as usize + 1;
    if id_length > 4 {
        return None;
    }
    let id = webm.get(at..at + id_length)?.iter().fold(0u32, |id, b| id << 8 | u32::from(*b));

    let at = at + id_length;
    let first = *webm.get(at)?;
    let length = first.leading_zeros() as usize + 1;
    if length > 8 {
        return None;
    }
    let raw = webm.get(at..at + length)?.iter().fold(0u64, |size, b| size << 8 | u64::from(*b));
    let ones = (1u64 << (7 * length)) - 1;
    let content = at + length;
    let size = raw & ones;
    Some(Element { id, content, end: (size != ones).then(|| content.checked_add(size as usize)).flatten() })
}

/// Browsers write a recording while it goes on and never come back to note how long it is. Without that, players cannot jump
/// to a place in it. This adds the length to a WebM file, and gives up on anything unusual.
fn with_length(webm: &[u8], millis: i32) -> Option<Vec<u8>> {
    const HEAD: u32 = 0x1A45_DFA3;
    const SEGMENT: u32 = 0x1853_8067;
    const INFO: u32 = 0x1549_A966;
    const SCALE: u32 = 0x2A_D7B1;
    const LENGTH: u32 = 0x4489;

    let head = element(webm, 0).filter(|e| e.id == HEAD)?;
    let segment = element(webm, head.end?).filter(|e| e.id == SEGMENT && e.end.is_none())?;
    let mut start = segment.content;
    let info = loop {
        let part = element(webm, start)?;
        if part.id == INFO {
            break part;
        }
        start = part.end?;
    };
    let end = info.end.filter(|end| *end <= webm.len())?;

    // Times are counted in steps of so many nanoseconds, a million unless it says otherwise.
    let mut step = 1_000_000.0;
    let mut at = info.content;
    while at < end {
        let part = element(webm, at)?;
        let until = part.end.filter(|until| *until <= end)?;
        match part.id {
            LENGTH => return None,
            SCALE => step = webm[part.content..until].iter().fold(0u64, |n, b| n << 8 | u64::from(*b)) as f64,
            _ => {}
        }
        at = until;
    }
    if step <= 0.0 {
        return None;
    }

    let length = (f64::from(millis) * 1_000_000.0 / step).to_be_bytes();
    let size = (end - info.content + 3 + length.len()) as u64;
    let mut out = Vec::with_capacity(webm.len() + 20);
    out.extend_from_slice(&webm[..start]);
    out.extend_from_slice(&INFO.to_be_bytes());
    out.extend_from_slice(&(size | 1 << 56).to_be_bytes());
    out.extend_from_slice(&webm[info.content..end]);
    out.extend_from_slice(&[0x44, 0x89, 0x88]);
    out.extend_from_slice(&length);
    out.extend_from_slice(&webm[end..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The way Chrome begins a recording.
    fn webm(info: &[u8]) -> Vec<u8> {
        let mut file = vec![0x1A, 0x45, 0xDF, 0xA3, 0x83, 1, 2, 3];
        file.extend([0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        file.extend([0x15, 0x49, 0xA9, 0x66, 0x80 | info.len() as u8]);
        file.extend(info);
        file.extend([0x16, 0x54, 0xAE, 0x6B, 0x82, 7, 8]);
        file
    }

    const SCALE: [u8; 7] = [0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40];

    #[test]
    fn the_length_is_added() {
        let before = webm(&SCALE);
        let after = with_length(&before, 2_500).unwrap();
        assert_eq!(after.len(), before.len() + 7 + 11, "a longer size, and the length itself");
        let info = element(&after, 20).unwrap();
        let end = info.end.unwrap();
        assert_eq!(&after[info.content..info.content + 7], SCALE);
        assert_eq!(f64::from_be_bytes(after[end - 8..end].try_into().unwrap()), 2_500.0);
        assert_eq!(&after[end..], [0x16, 0x54, 0xAE, 0x6B, 0x82, 7, 8], "the rest stays");
        assert_eq!(with_length(&after, 2_500), None, "once is enough");
    }

    #[test]
    fn unusual_files_stay_as_they_are() {
        assert_eq!(with_length(b"", 1), None);
        assert_eq!(with_length(b"OggS\0\x02", 1), None);
        assert_eq!(with_length(&webm(&SCALE)[..26], 1), None, "cut off");
        assert_eq!(with_length(&[0x1A, 0x45, 0xDF, 0xA3, 0xFF, 0, 0], 1), None);
        let mut broken = webm(&SCALE);
        broken[28] = 0x8F;
        assert_eq!(with_length(&broken, 1), None, "a part that is longer than what it is in");
    }
}
