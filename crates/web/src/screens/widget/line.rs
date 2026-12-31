//! Which widget is starting right now.
//!
//! Browsers tend to run all widgets of a page in one process. One that hangs holds up all that start after it, so those
//! waiting behind it must not take the blame.

use std::cell::RefCell;

use hubbub_protocol::Uuid;

use crate::dom;

/// How long the first in line can take, in milliseconds.
const TURN: i64 = 8_000;
/// Remembers on the device who is first, in case the whole page has to be closed.
const STARTING: &str = "widget.starting";

#[derive(Default)]
struct Line {
    waiting: Vec<Uuid>,
    /// When the first one got its turn.
    since: i64,
    /// One hangs. Nobody behind it can do anything about that.
    hangs: bool,
}

impl Line {
    fn join(&mut self, id: Uuid, now: i64) {
        if self.waiting.is_empty() {
            self.since = now;
        }
        self.waiting.push(id);
    }

    fn leave(&mut self, id: Uuid, now: i64, runs: bool) {
        if self.waiting.first() == Some(&id) {
            self.since = now;
        }
        self.waiting.retain(|other| *other != id);
        self.hangs &= !runs;
    }

    /// Whether this is the one that holds up the others.
    fn blames(&mut self, id: Uuid, now: i64) -> bool {
        let guilty = !self.hangs && self.waiting.first() == Some(&id) && now - self.since >= TURN;
        self.hangs |= guilty;
        guilty
    }
}

thread_local! {
    static LINE: RefCell<Line> = {
        // The page was closed while this one was starting. It does not get to do that again by itself.
        if let Some(id) = dom::recall(STARTING) {
            dom::remember(&stuck_key(&id), "1");
            dom::forget(STARTING);
        }
        RefCell::default()
    };
}

fn stuck_key(id: &str) -> String {
    format!("widget.stuck.{id}")
}

fn with_line<T>(change: impl FnOnce(&mut Line, i64) -> T) -> T {
    LINE.with_borrow_mut(|line| {
        let done = change(line, dom::now());
        match line.waiting.first() {
            Some(id) => dom::remember(STARTING, &id.to_string()),
            None => dom::forget(STARTING),
        }
        done
    })
}

/// Whether it did not finish starting the last time.
pub fn is_stuck(id: Uuid) -> bool {
    LINE.with(|_| dom::recall(&stuck_key(&id.to_string())).is_some())
}

/// It gets another chance.
pub fn forgive(id: Uuid) {
    dom::forget(&stuck_key(&id.to_string()));
}

/// It starts now. If it never finishes, `hangs` hears about it.
pub fn join(id: Uuid, hangs: impl Fn() + 'static) {
    with_line(|line, now| line.join(id, now));
    watch(id, hangs);
}

fn watch(id: Uuid, hangs: impl Fn() + 'static) {
    dom::later(1_000, move || {
        if with_line(|line, now| line.blames(id, now)) {
            dom::remember(&stuck_key(&id.to_string()), "1");
            hangs();
        } else if LINE.with_borrow(|line| line.waiting.contains(&id)) {
            watch(id, hangs);
        }
    });
}

/// It runs, or it has left the screen.
pub fn leave(id: Uuid, runs: bool) {
    with_line(|line, now| line.leave(id, now, runs));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_one_that_hangs_is_blamed() {
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let mut line = Line::default();
        line.join(a, 0);
        line.join(b, 10);
        line.join(c, 20);
        line.leave(a, 5_000, true);
        assert!(!line.blames(b, 9_000), "its turn came only after the first one was done");
        assert!(!line.blames(c, 60_000), "it cannot do anything");
        assert!(line.blames(b, 13_000));
        line.leave(b, 13_000, false);
        assert!(!line.blames(c, 60_000), "the process still hangs");
        line.leave(c, 61_000, true);
        line.join(a, 70_000);
        assert!(line.blames(a, 78_000), "after a sign of life everything is as before");
    }
}
