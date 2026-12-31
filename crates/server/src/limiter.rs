//! Rate limits as token buckets: every key starts with some tries and gets them back over time.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::error::{ApiError, ApiResult};

#[derive(Clone, Copy)]
pub struct Rule {
    pub name: &'static str,
    /// How many tries can be used at once.
    pub burst: u32,
    /// How long an empty bucket takes to fill up.
    pub refill: Duration,
}

impl Rule {
    const fn new(name: &'static str, burst: u32, refill_secs: u64) -> Self {
        Self { name, burst, refill: Duration::from_secs(refill_secs) }
    }
}

pub const LOGIN_BY_IP: Rule = Rule::new("login-ip", 30, 600);
/// Stops guessing one person's password from many addresses.
pub const LOGIN_BY_NAME: Rule = Rule::new("login-name", 10, 600);
pub const SIGNUP: Rule = Rule::new("signup", 10, 3_600);
pub const SEND: Rule = Rule::new("send", 40, 20);
pub const TYPING: Rule = Rule::new("typing", 10, 10);
pub const UPLOAD: Rule = Rule::new("upload", 60, 120);
pub const SEARCH: Rule = Rule::new("search", 40, 30);
pub const AI: Rule = Rule::new("ai", 20, 60);
pub const PLUGIN: Rule = Rule::new("plugin", 60, 30);
/// Games and drawings in widgets save often.
pub const WIDGET: Rule = Rule::new("widget", 150, 30);
/// What one bot says in one chat.
pub const BOT: Rule = Rule::new("bot", 20, 30);
pub const CREATE: Rule = Rule::new("create", 30, 600);
pub const CALL: Rule = Rule::new("call", 20, 60);
/// Every message in a secret chat is followed by a note that it was read.
pub const SECRET: Rule = Rule::new("secret", 90, 20);
/// Eight devices that all have to find each other talk a lot at first.
pub const SIGNAL: Rule = Rule::new("signal", 400, 30);

struct Bucket {
    tokens: f64,
    at: Instant,
}

pub struct Limiter {
    buckets: Mutex<HashMap<(&'static str, String), Bucket>>,
    unlimited: bool,
}

impl Limiter {
    pub fn new(unlimited: bool) -> Self {
        Self { buckets: Mutex::default(), unlimited }
    }

    pub fn check(&self, rule: Rule, key: impl ToString) -> ApiResult<()> {
        if self.unlimited {
            return Ok(());
        }
        self.take(rule, key.to_string(), Instant::now())
            .map_err(|wait| ApiError::too_many(wait.as_secs_f64().ceil() as u64))
    }

    fn take(&self, rule: Rule, key: String, now: Instant) -> Result<(), Duration> {
        let per_second = f64::from(rule.burst) / rule.refill.as_secs_f64();
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = buckets.entry((rule.name, key)).or_insert(Bucket { tokens: f64::from(rule.burst), at: now });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * per_second).min(f64::from(rule.burst));
        bucket.at = now;
        if bucket.tokens < 1.0 {
            return Err(Duration::from_secs_f64((1.0 - bucket.tokens) / per_second));
        }
        bucket.tokens -= 1.0;
        Ok(())
    }

    /// Forgets keys that were not used for a while, so memory does not grow forever.
    pub fn sweep(&self) {
        let now = Instant::now();
        self.buckets
            .lock()
            .unwrap()
            .retain(|_, bucket| now.saturating_duration_since(bucket.at) < Duration::from_secs(7_200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_the_burst_then_recovers() {
        let limiter = Limiter::new(false);
        let rule = Rule::new("test", 3, 30);
        let start = Instant::now();
        for _ in 0..3 {
            assert!(limiter.take(rule, "a".into(), start).is_ok());
        }
        let wait = limiter.take(rule, "a".into(), start).unwrap_err();
        assert!((9..=10).contains(&wait.as_secs()), "{wait:?}");
        assert!(limiter.take(rule, "b".into(), start).is_ok(), "others are not affected");

        let later = start + Duration::from_secs(11);
        assert!(limiter.take(rule, "a".into(), later).is_ok());
        assert!(limiter.take(rule, "a".into(), later).is_err());
    }
}
