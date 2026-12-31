//! The keys of this device, and the two sides of a secret chat. All of the actual cryptography is Olm, the audited
//! implementation that Matrix uses.

use hubbub_protocol::{
    UserId,
    secret::{Offer, Reply},
};
use sha2::{Digest, Sha512};
use vodozemac::{
    Curve25519PublicKey,
    olm::{Account, AccountPickle, OlmMessage, Session, SessionConfig, SessionPickle},
};

/// Something did not fit together. There is nothing people could do about the details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The keys of this device.
pub struct Keys(Account);

impl Keys {
    pub fn new() -> Self {
        Self(Account::new())
    }

    pub fn load(saved: &str) -> Option<Self> {
        serde_json::from_str::<AccountPickle>(saved).ok().map(|pickle| Self(Account::from_pickle(pickle)))
    }

    pub fn save(&self) -> String {
        serde_json::to_string(&self.0.pickle()).expect("keys always turn into JSON")
    }

    pub fn identity(&self) -> String {
        self.0.curve25519_key().to_base64()
    }

    /// Invites another device. The second key is made for this one chat.
    pub fn offer(&mut self) -> Offer {
        self.0.generate_one_time_keys(1);
        let once = self.0.one_time_keys().into_values().next().expect("one was just made").to_base64();
        self.0.mark_keys_as_published();
        Offer { identity: self.identity(), once }
    }

    /// Answers an invitation.
    pub fn accept(&self, offer: &Offer) -> Result<(Line, Reply), Unreadable> {
        let session = self
            .0
            .create_outbound_session(SessionConfig::version_1(), key(&offer.identity)?, key(&offer.once)?)
            .map_err(|_| Unreadable)?;
        let mut line = Line(session);
        let hello = line.seal("hello")?;
        Ok((line, Reply { identity: self.identity(), hello }))
    }

    /// Takes the answer to an invitation of mine.
    pub fn complete(&mut self, reply: &Reply) -> Result<Line, Unreadable> {
        let OlmMessage::PreKey(hello) = serde_json::from_str(&reply.hello).map_err(|_| Unreadable)? else {
            return Err(Unreadable);
        };
        let made = self
            .0
            .create_inbound_session(SessionConfig::version_1(), key(&reply.identity)?, &hello)
            .map_err(|_| Unreadable)?;
        if made.plaintext == b"hello" { Ok(Line(made.session)) } else { Err(Unreadable) }
    }
}

fn key(text: &str) -> Result<Curve25519PublicKey, Unreadable> {
    Curve25519PublicKey::from_base64(text).map_err(|_| Unreadable)
}

/// One side of a secret chat. Its keys change with every message, so an old key opens nothing new, and a new one nothing old.
pub struct Line(Session);

impl Line {
    pub fn load(saved: &str) -> Option<Self> {
        serde_json::from_str::<SessionPickle>(saved).ok().map(|pickle| Self(Session::from_pickle(pickle)))
    }

    pub fn save(&self) -> String {
        serde_json::to_string(&self.0.pickle()).expect("keys always turn into JSON")
    }

    pub fn seal(&mut self, text: &str) -> Result<String, Unreadable> {
        let sealed = self.0.encrypt(text).map_err(|_| Unreadable)?;
        serde_json::to_string(&sealed).map_err(|_| Unreadable)
    }

    pub fn open(&mut self, sealed: &str) -> Result<String, Unreadable> {
        let sealed: OlmMessage = serde_json::from_str(sealed).map_err(|_| Unreadable)?;
        let plain = self.0.decrypt(&sealed).map_err(|_| Unreadable)?;
        String::from_utf8(plain).map_err(|_| Unreadable)
    }
}

/// Sixty digits that are the same on both devices, unless somebody swapped the keys on the way. Made like Signal does it.
pub fn digits(one: (UserId, &str), other: (UserId, &str)) -> String {
    let half = |(user, key): (UserId, &str)| -> String {
        let mut hash = Sha512::digest([user.as_bytes().as_slice(), key.as_bytes()].concat());
        // Slow on purpose: nobody should be able to try billions of keys.
        for _ in 0..5_200 {
            hash = Sha512::new().chain_update(hash).chain_update(key.as_bytes()).finalize();
        }
        hash.chunks(5)
            .take(6)
            .map(|part| part.iter().fold(0u64, |n, b| n << 8 | u64::from(*b)) % 100_000)
            .map(|n| format!("{n:05}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (one, other) = (half(one), half(other));
    if one < other { format!("{one} {other}") } else { format!("{other} {one}") }
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::Uuid;

    use super::*;

    fn pair() -> (Line, Line) {
        let (mut ann, ben) = (Keys::new(), Keys::new());
        let offer = ann.offer();
        let (bens, reply) = ben.accept(&offer).unwrap();
        (ann.complete(&reply).unwrap(), bens)
    }

    #[test]
    fn two_devices_understand_each_other() {
        let (mut ann, mut ben) = pair();
        for text in ["Can you read this?", "Trà đá không?", ""] {
            let sealed = ann.seal(text).unwrap();
            assert!(text.is_empty() || !sealed.contains(text));
            assert_eq!(ben.open(&sealed).unwrap(), text);
            assert_eq!(ben.open(&sealed), Err(Unreadable), "a message opens only once");
            assert_eq!(ann.open(&ben.seal(text).unwrap()).unwrap(), text);
        }
        // Some take longer than others, and a reload in between does no harm.
        let sealed: Vec<String> = (0..4).map(|n| ann.seal(&n.to_string()).unwrap()).collect();
        let mut ben = Line::load(&ben.save()).unwrap();
        assert_eq!([2, 0, 3, 1].map(|n| ben.open(&sealed[n]).unwrap()), ["2", "0", "3", "1"]);
        assert_eq!(ben.open("nonsense"), Err(Unreadable));
    }

    #[test]
    fn nobody_else_can_take_part() {
        let (mut ann, ben, mut eve) = (Keys::new(), Keys::new(), Keys::new());
        let offer = ann.offer();
        let (mut bens, reply) = ben.accept(&offer).unwrap();
        assert!(eve.complete(&reply).is_err(), "the answer is for somebody else");
        let forged = Reply { identity: eve.identity(), hello: reply.hello.clone() };
        assert!(ann.complete(&forged).is_err(), "the key does not belong to the message");
        let mut ann = Keys::load(&ann.save()).unwrap();
        let mut anns = ann.complete(&reply).unwrap();
        assert!(ann.complete(&reply).is_err(), "the second key works only once");
        let (_, mut other) = pair();
        let sealed = bens.seal("for Ann").unwrap();
        assert_eq!(other.open(&sealed), Err(Unreadable));
        assert_eq!(anns.open(&sealed).unwrap(), "for Ann");
    }

    #[test]
    fn both_see_the_same_digits() {
        let (ann, ben) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let seen = digits((ann, "key a"), (ben, "key b"));
        assert_eq!(seen, digits((ben, "key b"), (ann, "key a")));
        assert_eq!((seen.len(), seen.split(' ').count()), (71, 12));
        assert_ne!(seen, digits((ann, "key a"), (ben, "key x")));
    }
}
