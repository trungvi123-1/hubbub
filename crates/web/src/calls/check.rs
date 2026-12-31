//! Four pictures that two people in a call can compare.
//!
//! The server introduces the devices to each other. A dishonest one could introduce both to itself instead and listen in.
//! Then the two would see different pictures. So that it cannot search for a case where they happen to match, each side
//! adds a random number, and the first one promises its number before it hears the other (like ZRTP does).

use hubbub_protocol::Uuid;
use sha2::{Digest, Sha256};

/// Easy to tell apart, and to name on the phone.
const PICTURES: [&str; 64] = [
    "🐶", "🐱", "🦁", "🐎", "🦄", "🐷", "🐘", "🐰", "🐼", "🐓", "🐧", "🐢", "🐟", "🐙", "🦋", "🌷", "🌳", "🌵",
    "🍄", "🌏", "🌙", "☁️", "🔥", "🍌", "🍎", "🍓", "🌽", "🍕", "🎂", "❤️", "😀", "🤖", "🎩", "👓", "🔧", "🎅",
    "👍", "☂️", "⌛", "⏰", "🎁", "💡", "📕", "✏️", "📎", "✂️", "🔒", "🔑", "🔨", "☎️", "🏁", "🚂", "🚲", "✈️",
    "🚀", "🏆", "⚽", "🎸", "🎺", "🔔", "⚓", "🎧", "📁", "📌",
];

pub type Pictures = [&'static str; 4];

/// One side of the conversation.
pub struct Check {
    /// Made the first step in the call.
    first: bool,
    number: [u8; 32],
    /// What the other side has promised.
    promise: Option<String>,
}

/// What to do after hearing something.
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    pub say: Option<String>,
    pub pictures: Option<Pictures>,
}

impl Check {
    pub fn new(first: bool) -> Self {
        let mut number = [0; 32];
        number[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        number[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        Self { first, number, promise: None }
    }

    /// What to say once the two can talk.
    pub fn begin(&self) -> Option<String> {
        self.first.then(|| format!("promise {}", hex(&Sha256::digest(self.number))))
    }

    /// `prints` are the fingerprints of the two devices, the first one's first. Returns nothing when the other side does
    /// not play by the rules.
    pub fn hear(&mut self, text: &str, prints: (&str, &str)) -> Option<Step> {
        let (what, value) = text.split_once(' ')?;
        match (what, self.first) {
            ("promise", false) if self.promise.is_none() => {
                self.promise = Some(value.to_owned());
                Some(Step { say: Some(format!("number {}", hex(&self.number))), pictures: None })
            }
            ("number", true) => {
                let theirs = unhex(value)?;
                let pictures = pictures(prints, &self.number, &theirs);
                Some(Step { say: Some(format!("open {}", hex(&self.number))), pictures: Some(pictures) })
            }
            ("open", false) => {
                let theirs = unhex(value)?;
                let kept = self.promise.take()? == hex(&Sha256::digest(theirs));
                kept.then(|| Step { say: None, pictures: Some(pictures(prints, &theirs, &self.number)) })
            }
            _ => None,
        }
    }
}

fn pictures(prints: (&str, &str), first: &[u8; 32], second: &[u8; 32]) -> Pictures {
    let mut hash = Sha256::new();
    for part in [b"hubbub call".as_slice(), prints.0.as_bytes(), prints.1.as_bytes(), first, second] {
        hash.update((part.len() as u32).to_be_bytes());
        hash.update(part);
    }
    let hash = hash.finalize();
    std::array::from_fn(|i| PICTURES[usize::from(hash[i]) % PICTURES.len()])
}

/// The fingerprint of the key that protects a call, from the text that describes one side of it.
pub fn fingerprint(sdp: &str) -> Option<&str> {
    sdp.lines().find_map(|line| line.strip_prefix("a=fingerprint:")).map(str::trim)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(seen_by_ann: (&str, &str), seen_by_ben: (&str, &str)) -> (Pictures, Pictures) {
        let (mut ann, mut ben) = (Check::new(true), Check::new(false));
        assert_eq!(ben.begin(), None);
        let number = ben.hear(&ann.begin().unwrap(), seen_by_ben).unwrap().say.unwrap();
        let step = ann.hear(&number, seen_by_ann).unwrap();
        let last = ben.hear(&step.say.unwrap(), seen_by_ben).unwrap();
        (step.pictures.unwrap(), last.pictures.unwrap())
    }

    #[test]
    fn both_see_the_same_unless_somebody_sits_in_between() {
        let (ann, ben) = talk(("AA", "BB"), ("AA", "BB"));
        assert_eq!(ann, ben);
        // It would take sixteen million tries on average.
        let differ = (0..20).filter(|_| {
            let (ann, ben) = talk(("AA", "XX"), ("YY", "BB"));
            ann != ben
        });
        assert_eq!(differ.count(), 20);
        let distinct: std::collections::HashSet<_> = PICTURES.iter().collect();
        assert_eq!(distinct.len(), 64);
    }

    #[test]
    fn broken_promises_are_noticed() {
        let (ann, mut ben) = (Check::new(true), Check::new(false));
        ben.hear(&ann.begin().unwrap(), ("AA", "BB")).unwrap();
        assert_eq!(ben.hear(&format!("open {}", "00".repeat(32)), ("AA", "BB")), None);
        let mut ann = ann;
        for nonsense in ["", "number", "number xyz", "open 00", "promise 00"] {
            assert_eq!(ann.hear(nonsense, ("AA", "BB")), None, "{nonsense}");
        }
    }

    #[test]
    fn finds_the_fingerprint() {
        let sdp = "v=0\r\na=group:BUNDLE 0\r\na=fingerprint:sha-256 12:AB\r\na=setup:actpass\r\n";
        assert_eq!(fingerprint(sdp), Some("sha-256 12:AB"));
        assert_eq!(fingerprint("v=0"), None);
    }
}
