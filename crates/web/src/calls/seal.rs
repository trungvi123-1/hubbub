//! Keys and packets for calls that go through the server, so that it cannot listen in.
//!
//! Two devices agree on a key with each other (Curve25519). What a device says and shows is encrypted once, with a key it
//! made for that, and everybody who needs it gets that key through the one they share with it. When somebody comes or goes,
//! there is a new one.

use base64::prelude::*;
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use hubbub_protocol::call::{CallId, SeatId};
use sha2::{Digest, Sha256};
use vodozemac::{Curve25519PublicKey, Curve25519SecretKey};

/// In front of every packet: what is inside, which key opens it, and its number.
const HEAD: usize = 10;
/// Inside: when it was recorded.
const TIME: usize = 8;

/// Tells everything here apart from other uses of the same mathematics.
const PURPOSE: &[u8] = b"hubbub call through the server 1";

/// A picture that can be shown without the ones before it.
const ALONE: u8 = 1 << 2;
/// Sound that the app has packed itself, see [`super::plain`].
const PLAIN: u8 = 1 << 3;
/// Where the kind of picture begins, which takes two bits.
const KIND: u8 = 4;
/// Pictures travel in pieces. This is the first piece of one, and this the last.
const FIRST: u8 = 1 << 6;
const LAST: u8 = 1 << 7;

/// What is in a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label {
    /// The place in the call, see [`super::Slot`].
    pub slot: u8,
    pub alone: bool,
    pub plain: bool,
    /// How a picture is packed, as a number that `studio.js` knows.
    pub kind: u8,
    /// Whether a picture begins and ends here.
    pub first: bool,
    pub last: bool,
}

impl Label {
    pub fn sound(slot: u8, plain: bool) -> Self {
        Self { slot, alone: false, plain, kind: 0, first: true, last: true }
    }

    pub fn picture(slot: u8, alone: bool, kind: u8) -> Self {
        Self { slot, alone, plain: false, kind, first: true, last: true }
    }

    fn byte(self) -> u8 {
        let flag = |on: bool, bit: u8| if on { bit } else { 0 };
        let flags =
            flag(self.alone, ALONE) | flag(self.plain, PLAIN) | flag(self.first, FIRST) | flag(self.last, LAST);
        (self.slot & 3) | flags | (self.kind & 3) << KIND
    }

    fn read(byte: u8) -> Self {
        let flag = |bit: u8| byte & bit != 0;
        Self {
            slot: byte & 3,
            alone: flag(ALONE),
            plain: flag(PLAIN),
            kind: byte >> KIND & 3,
            first: flag(FIRST),
            last: flag(LAST),
        }
    }
}

type Key = [u8; 32];

/// A new secret key is nothing but 32 random bytes, which is just as good for other purposes.
fn random() -> Key {
    *Curve25519SecretKey::new().to_bytes()
}

/// This device in one call.
pub struct Identity {
    call: CallId,
    seat: SeatId,
    secret: Curve25519SecretKey,
    public: String,
}

/// What only two devices know.
pub struct Pair {
    to_them: Key,
    from_them: Key,
}

impl Identity {
    pub fn new(call: CallId, seat: SeatId) -> Self {
        let secret = Curve25519SecretKey::new();
        let public = Curve25519PublicKey::from(&secret).to_base64();
        Self { call, seat, secret, public }
    }

    /// The half that everybody may know.
    pub fn public(&self) -> &str {
        &self.public
    }

    pub fn meet(&self, seat: SeatId, public: &str) -> Option<Pair> {
        let theirs = Curve25519PublicKey::from_base64(public).ok()?;
        let shared = self.secret.diffie_hellman(&theirs)?;
        let key = |from: (SeatId, &str), to: (SeatId, &str)| -> Key {
            let mut hash = Sha256::new();
            for part in [PURPOSE, shared.as_bytes(), self.call.as_bytes(), from.0.as_bytes(), to.0.as_bytes()] {
                hash.update((part.len() as u32).to_be_bytes());
                hash.update(part);
            }
            hash.update(from.1);
            hash.update(to.1);
            hash.finalize().into()
        };
        let (me, them) = ((self.seat, self.public.as_str()), (seat, public));
        Some(Pair { to_them: key(me, them), from_them: key(them, me) })
    }
}

impl Pair {
    /// Wraps the key for my packets, for the other one alone.
    fn wrap(&self, epoch: u8, key: &Key) -> Option<String> {
        let mut nonce = [0; 24];
        nonce.copy_from_slice(&random()[..24]);
        let cipher = XChaCha20Poly1305::new(&self.to_them.into());
        let sealed = cipher.encrypt(&XNonce::from(nonce), Payload { msg: key, aad: &[epoch] }).ok()?;
        Some(BASE64_STANDARD.encode([nonce.as_slice(), &sealed].concat()))
    }

    fn unwrap(&self, epoch: u8, wrapped: &str) -> Option<Key> {
        let bytes = BASE64_STANDARD.decode(wrapped).ok()?;
        let (nonce, sealed) = bytes.split_first_chunk::<24>()?;
        let cipher = XChaCha20Poly1305::new(&self.from_them.into());
        cipher.decrypt(&XNonce::from(*nonce), Payload { msg: sealed, aad: &[epoch] }).ok()?.try_into().ok()
    }
}

/// Encrypts what this device sends.
pub struct Sealer {
    epoch: u8,
    key: Key,
    /// The next number for every place in the call. No number is ever used twice with the same key.
    next: [u64; 4],
}

impl Sealer {
    pub fn new() -> Self {
        Self { epoch: 0, key: random(), next: [0; 4] }
    }

    /// From now on with another key. Whoever has only the old one is out.
    pub fn renew(&mut self) {
        *self = Self { epoch: self.epoch.wrapping_add(1), ..Self::new() };
    }

    /// The key for somebody, and its number.
    pub fn key_for(&self, pair: &Pair) -> Option<(u8, String)> {
        Some((self.epoch, pair.wrap(self.epoch, &self.key)?))
    }

    /// `at` is when it was recorded, in microseconds on the clock of this device.
    pub fn seal(&mut self, label: Label, at: f64, content: &[u8]) -> Option<Vec<u8>> {
        let number = &mut self.next[usize::from(label.slot & 3)];
        let head = head(label.byte(), self.epoch, *number);
        *number += 1;
        let mut plain = Vec::with_capacity(TIME + content.len());
        plain.extend_from_slice(&at.to_be_bytes());
        plain.extend_from_slice(content);
        let cipher = ChaCha20Poly1305::new(&self.key.into());
        let sealed = cipher.encrypt(&nonce(&head), Payload { msg: &plain, aad: &head }).ok()?;
        Some([head.as_slice(), &sealed].concat())
    }
}

fn head(label: u8, epoch: u8, number: u64) -> [u8; HEAD] {
    let mut head = [0; HEAD];
    head[0] = label;
    head[1] = epoch;
    head[2..].copy_from_slice(&number.to_be_bytes());
    head
}

fn nonce(head: &[u8; HEAD]) -> Nonce {
    let mut nonce = [0; 12];
    nonce[..HEAD].copy_from_slice(head);
    nonce.into()
}

/// A packet that somebody else has sent.
#[derive(Debug, PartialEq)]
pub struct Opened {
    pub label: Label,
    pub at: f64,
    /// Packets before this one are missing.
    pub gap: bool,
    pub content: Vec<u8>,
}

/// Opens what one other device sends.
#[derive(Default)]
pub struct Opener {
    /// The latest two: a packet may still be on its way while the next key is already here.
    keys: Vec<Known>,
    /// Which of them opened the last packet of every place in the call.
    last: [Option<u8>; 4],
}

struct Known {
    epoch: u8,
    key: Key,
    /// The numbers that come next. Nothing is opened a second time.
    next: [u64; 4],
}

impl Opener {
    pub fn learn(&mut self, pair: &Pair, epoch: u8, wrapped: &str) -> bool {
        let Some(key) = pair.unwrap(epoch, wrapped) else { return false };
        // They may say it again after a broken connection.
        if self.keys.iter().all(|known| (known.epoch, known.key) != (epoch, key)) {
            self.keys.retain(|known| known.epoch != epoch);
            self.keys.push(Known { epoch, key, next: [0; 4] });
            if self.keys.len() > 2 {
                self.keys.remove(0);
            }
        }
        true
    }

    /// Nothing for packets that are not from them, or that come a second time.
    pub fn open(&mut self, packet: &[u8]) -> Option<Opened> {
        let (head, sealed) = packet.split_first_chunk::<HEAD>()?;
        let (label, epoch) = (Label::read(head[0]), head[1]);
        let number = u64::from_be_bytes(head[2..].try_into().ok()?);
        let slot = usize::from(label.slot);
        let known = self.keys.iter_mut().find(|known| known.epoch == epoch)?;
        if number < known.next[slot] {
            return None;
        }
        let cipher = ChaCha20Poly1305::new(&known.key.into());
        let plain = cipher.decrypt(&nonce(head), Payload { msg: sealed, aad: head }).ok()?;
        let (at, content) = plain.split_first_chunk::<TIME>()?;
        let gap = number != known.next[slot] || self.last[slot] != Some(epoch);
        known.next[slot] = number.checked_add(1)?;
        self.last[slot] = Some(epoch);
        Some(Opened { label, at: f64::from_be_bytes(*at), gap, content: content.to_vec() })
    }
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::Uuid;

    use super::*;

    fn two() -> ((Identity, Pair), (Identity, Pair)) {
        let (call, a, b) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let (ann, ben) = (Identity::new(call, a), Identity::new(call, b));
        let (with_ben, with_ann) = (ann.meet(b, ben.public()).unwrap(), ben.meet(a, ann.public()).unwrap());
        ((ann, with_ben), (ben, with_ann))
    }

    #[test]
    fn what_one_seals_the_other_opens() {
        let ((_, with_ben), (_, with_ann)) = two();
        let (mut ann, mut ben) = (Sealer::new(), Opener::default());
        let (epoch, key) = ann.key_for(&with_ben).unwrap();
        assert!(ben.learn(&with_ann, epoch, &key));

        let label = Label { last: false, ..Label::picture(1, true, 1) };
        let packet = ann.seal(label, 12.5, b"a picture").unwrap();
        assert!(!packet.windows(9).any(|w| w == b"a picture"));
        assert!(!hubbub_protocol::call::is_sound(packet[0]), "the server can tell what may be dropped");
        let opened = ben.open(&packet).unwrap();
        assert_eq!((opened.label, opened.at, opened.content.as_slice()), (label, 12.5, b"a picture".as_slice()));
        assert_eq!(ben.open(&packet), None, "not a second time");

        let sound = Label::sound(0, true);
        let packets: Vec<_> = (0..5).map(|i| ann.seal(sound, f64::from(i), b"hm").unwrap()).collect();
        assert!(ben.open(&packets[0]).unwrap().gap, "the first one says nothing about what was before");
        assert!(!ben.open(&packets[1]).unwrap().gap, "every place counts for itself");
        assert!(ben.open(&packets[3]).unwrap().gap, "one is missing");
        assert_eq!(ben.open(&packets[2]), None, "too late");
        assert!(!ben.open(&packets[4]).unwrap().gap);
        assert!(hubbub_protocol::call::is_sound(packets[0][0]));

        let mut changed = ann.seal(sound, 9.0, b"hm").unwrap();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(ben.open(&changed), None);
        changed = ann.seal(sound, 9.0, b"hm").unwrap();
        changed[0] ^= PLAIN;
        assert_eq!(ben.open(&changed), None, "the label is protected too");
        assert_eq!(ben.open(b""), None);
    }

    #[test]
    fn whoever_leaves_hears_no_more() {
        let ((_, with_ben), (_, with_ann)) = two();
        let (mut ann, mut ben) = (Sealer::new(), Opener::default());
        let (epoch, key) = ann.key_for(&with_ben).unwrap();
        assert!(ben.learn(&with_ann, epoch, &key));
        let late = ann.seal(Label::sound(0, false), 0.0, b"before").unwrap();
        ann.renew();
        let new = ann.seal(Label::sound(0, false), 1.0, b"after").unwrap();
        assert_eq!(ben.open(&new), None);

        let (epoch, key) = ann.key_for(&with_ben).unwrap();
        assert!(!ben.learn(&with_ann, epoch.wrapping_add(1), &key), "a key belongs to its number");
        assert!(ben.learn(&with_ann, epoch, &key));
        assert_eq!(ben.open(&late).unwrap().content, b"before", "still on its way when the key changed");
        assert_eq!(ben.open(&new).unwrap().content, b"after");
        assert!(ben.learn(&with_ann, epoch, &key));
        assert_eq!((ben.open(&late), ben.open(&new)), (None, None), "nobody can play it back to them");
    }

    #[test]
    fn nobody_else_gets_the_key() {
        let ((ann, with_ben), _) = two();
        let call = Uuid::from_u128(1);
        let sealer = Sealer::new();
        let (epoch, key) = sealer.key_for(&with_ben).unwrap();
        // Somebody with a key of their own, in the seat of Ben.
        let eve = Identity::new(call, Uuid::from_u128(3));
        let with_ann = eve.meet(Uuid::from_u128(2), ann.public()).unwrap();
        assert!(!Opener::default().learn(&with_ann, epoch, &key));
        // And what Ann wrapped for Ben is not good for the way back.
        assert!(!Opener::default().learn(&with_ben, epoch, &key));
        assert!(ann.meet(Uuid::from_u128(3), "nonsense").is_none());
        let zero = BASE64_STANDARD_NO_PAD.encode([0; 32]);
        assert!(ann.meet(Uuid::from_u128(3), &zero).is_none(), "a key that would give the secret away");
    }
}
