//! The rules of Cleaning Mode: when it ends. Times are seconds on any steady clock.
//!
//! It always ends by itself, so a blocked keyboard and trackpad can never lock anyone
//! out. Ending early takes two particular keys held together, and nothing else: a cloth
//! wiped across the keyboard presses neighbours too and doesn't count.

use std::collections::BTreeSet;

use super::Choices;

pub const LOCK_POINTER: &str = "cleaning.pointer";
pub const SECONDS: &str = "cleaning.seconds";

/// How long the two exit keys must be held.
pub const HOLD_SECONDS: f64 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The user held the exit keys.
    Held,
    TimeUp,
}

#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub locks_pointer: bool,
    ends_at: f64,
    held_since: Option<f64>,
}

impl Session {
    pub fn new(choices: &Choices, now: f64) -> Session {
        let [lock, seconds] = super::Id::Cleaning.info().controls else { unreachable!("two controls") };
        Session {
            locks_pointer: lock.value(choices) != 0,
            ends_at: now + f64::from(seconds.value(choices)),
            held_since: None,
        }
    }

    /// Reports whether exactly the two exit keys are down.
    pub fn exit_keys(&mut self, held: bool, now: f64) {
        self.held_since = match (held, self.held_since) {
            (true, since) => since.or(Some(now)),
            (false, _) => None,
        };
    }

    /// How far through the hold, from 0 to 1.
    pub fn hold_progress(&self, now: f64) -> f64 {
        self.held_since.map_or(0.0, |since| ((now - since) / HOLD_SECONDS).clamp(0.0, 1.0))
    }

    /// Whole seconds until it ends by itself.
    pub fn remaining(&self, now: f64) -> u32 {
        (self.ends_at - now).max(0.0).ceil() as u32
    }

    pub fn finished(&self, now: f64) -> Option<End> {
        if self.held_since.is_some_and(|since| now - since >= HOLD_SECONDS) {
            Some(End::Held)
        } else if now >= self.ends_at {
            Some(End::TimeUp)
        } else {
            None
        }
    }
}

/// "0:45", "5:00".
pub fn countdown(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The keys currently down, by the platform's key codes.
#[derive(Debug, Default)]
pub struct Keys(BTreeSet<u32>);

impl Keys {
    pub fn set(&mut self, code: u32, down: bool) {
        if down {
            self.0.insert(code);
        } else {
            self.0.remove(&code);
        }
    }

    /// Nothing but `wanted` is down, and all of it is.
    pub fn exactly(&self, wanted: &[u32]) -> bool {
        self.0.len() == wanted.len() && wanted.iter().all(|k| self.0.contains(k))
    }

    pub fn contains(&self, code: u32) -> bool {
        self.0.contains(&code)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(seconds: u32) -> Session {
        Session::new(&Choices::from([(SECONDS.to_owned(), seconds)]), 100.0)
    }

    #[test]
    fn ends_by_itself() {
        let s = session(30);
        assert!(!s.locks_pointer);
        assert_eq!(s.remaining(100.2), 30);
        assert_eq!(s.finished(129.9), None);
        assert_eq!(s.finished(130.0), Some(End::TimeUp));
        assert_eq!(s.remaining(200.0), 0);
    }

    #[test]
    fn ends_when_the_exit_keys_are_held_long_enough() {
        let mut s = session(60);
        s.exit_keys(true, 101.0);
        s.exit_keys(true, 102.0);
        assert!((s.hold_progress(102.5) - 0.5).abs() < 1e-9);
        assert_eq!(s.finished(103.9), None);
        assert_eq!(s.finished(104.0), Some(End::Held));
    }

    #[test]
    fn letting_go_starts_over() {
        let mut s = session(60);
        s.exit_keys(true, 101.0);
        s.exit_keys(false, 103.0);
        assert_eq!(s.hold_progress(103.0), 0.0);
        s.exit_keys(true, 103.5);
        assert_eq!(s.finished(105.0), None);
    }

    #[test]
    fn extra_keys_do_not_count() {
        let mut keys = Keys::default();
        keys.set(160, true);
        assert!(!keys.exactly(&[160, 161]));
        keys.set(161, true);
        assert!(keys.exactly(&[160, 161]));
        keys.set(32, true);
        assert!(!keys.exactly(&[160, 161]));
        keys.set(32, false);
        keys.set(160, false);
        keys.set(161, false);
        assert!(keys.is_empty());
    }

    #[test]
    fn counts_down_in_minutes_and_seconds() {
        assert_eq!(countdown(45), "0:45");
        assert_eq!(countdown(300), "5:00");
    }
}
