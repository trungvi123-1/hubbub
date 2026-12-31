use serde::{Deserialize, Serialize};

use crate::{FileId, MessageId, secret::SecretId};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// Photos: the server recompresses them, strips the location and makes a thumbnail.
    Photo,
    /// Files are kept exactly as sent.
    File,
    Avatar,
    /// Recorded right in the app.
    Voice,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::File => "file",
            Self::Avatar => "avatar",
            Self::Voice => "voice",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "photo" => Self::Photo,
            "file" => Self::File,
            "avatar" => Self::Avatar,
            "voice" => Self::Voice,
            _ => return None,
        })
    }

    pub fn is_image(self) -> bool {
        matches!(self, Self::Photo | Self::Avatar)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileInfo {
    pub id: FileId,
    pub kind: FileKind,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
}

/// What there is to see of a voice message before anyone plays it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Voice {
    pub millis: i32,
    /// How loud it is from beginning to end, from 0 to [`Voice::LOUDEST`].
    pub peaks: Vec<u8>,
}

impl Voice {
    pub const PEAKS: usize = 48;
    pub const LOUDEST: u8 = 31;
    /// One hour.
    pub const MAX_MILLIS: i32 = 60 * 60 * 1000;

    /// `levels` are measured at regular intervals, from 0.0 to 1.0.
    pub fn new(millis: i32, levels: &[f32]) -> Self {
        let loudest = levels.iter().copied().fold(0.05, f32::max);
        let peaks = (0..Self::PEAKS.min(levels.len()))
            .map(|i| {
                let count = Self::PEAKS.min(levels.len());
                let part = &levels[i * levels.len() / count..(i + 1) * levels.len() / count];
                let level = part.iter().copied().fold(0.0, f32::max) / loudest;
                (level.clamp(0.0, 1.0) * f32::from(Self::LOUDEST)).round() as u8
            })
            .collect();
        Self { millis: millis.clamp(1, Self::MAX_MILLIS), peaks }
    }

    pub fn is_valid(&self) -> bool {
        (1..=Self::MAX_MILLIS).contains(&self.millis)
            && self.peaks.len() <= Self::PEAKS
            && self.peaks.iter().all(|p| *p <= Self::LOUDEST)
    }

    /// `1:07`. Nothing lasts 0:00.
    pub fn length(&self) -> String {
        clock(i64::from(self.millis + 500).max(1_000))
    }
}

/// `4:07`, or `1:04:07` after an hour, for the time that has passed.
pub fn clock(millis: i64) -> String {
    let seconds = millis.max(0) / 1000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, minutes, seconds) => format!("{minutes}:{seconds:02}"),
        (hours, minutes, seconds) => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartUpload {
    pub kind: FileKind,
    pub name: String,
    pub mime: String,
    pub size: i64,
    /// For voice messages, which the server does not decode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
    /// A sealed file for a secret chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretId>,
}

/// Where the app sends the bytes. It may be the Hubbub server or, through a signed link, the cloud storage
/// itself; the app does the same thing either way.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadTicket {
    pub file_id: FileId,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Send the content in parts of this many bytes, each to `url?part=0`, `url?part=1` and so on, in any order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_bytes: Option<i64>,
}

/// `2 GB` or `20 MB`, for limits.
pub fn whole_size(bytes: i64) -> String {
    let mb = bytes / 1024 / 1024;
    if mb >= 1024 && mb % 1024 == 0 { format!("{} GB", mb / 1024) } else { format!("{mb} MB") }
}

/// A photo or file shared in a chat, with the message that carries it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedFile {
    pub file: FileInfo,
    pub message_id: MessageId,
    pub seq: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_recording_is_boiled_down() {
        let levels: Vec<f32> = (0..1_000).map(|i| if i < 500 { 0.1 } else { 0.4 }).collect();
        let voice = Voice::new(50_000, &levels);
        assert_eq!(voice.peaks.len(), Voice::PEAKS);
        assert_eq!((voice.peaks[0], voice.peaks[47]), (8, Voice::LOUDEST), "quiet people fill the picture too");
        assert!(voice.is_valid());
        assert_eq!(Voice::new(120, &[0.0, 0.0]).peaks, [0, 0], "silence stays flat");
        assert_eq!(Voice::new(0, &[]), Voice { millis: 1, peaks: Vec::new() });
    }

    #[test]
    fn made_up_values_are_noticed() {
        for voice in [
            Voice { millis: 0, peaks: vec![1] },
            Voice { millis: Voice::MAX_MILLIS + 1, peaks: vec![1] },
            Voice { millis: 5, peaks: vec![1; 49] },
            Voice { millis: 5, peaks: vec![32] },
        ] {
            assert!(!voice.is_valid(), "{voice:?}");
        }
    }

    #[test]
    fn lengths() {
        assert_eq!([0, 999, 1_000, 61_400, 600_000].map(clock), ["0:00", "0:00", "0:01", "1:01", "10:00"]);
        assert_eq!(clock(3_600_000 + 65_000), "1:01:05");
        let length = |millis| Voice { millis, peaks: Vec::new() }.length();
        assert_eq!([400, 3_060, 3_700].map(length), ["0:01", "0:03", "0:04"]);
    }
}
