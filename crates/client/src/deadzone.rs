// SPDX-License-Identifier: GPL-2.0-or-later
//! Where a controller's sticks come to rest, and the deadzone that covers
//! it. The person moves both sticks once, so that there is live input and
//! they spring back by themselves, and lets go; after a moment to settle the
//! farthest distance from the centre counts for a few seconds.
//!
//! The input is the one before tuning ([`crate::preview`]), so a deadzone
//! already set does not hide anything. The service sends a sample only when
//! something moved: until the next one, the sticks are where the last said.

use std::time::{Duration, Instant};

use crate::preview::{RawInput, STICK_FULL, Stick};
use crate::tuning::{Setting, TuneValue, Tuning};

/// Both sticks were moved once they were this far out.
const MOVED: f64 = 0.5;
/// Farther out than this, somebody still holds the stick.
const HELD: f64 = 0.3;
/// From letting go to the first sample that counts.
const SETTLES: Duration = Duration::from_secs(1);
/// How long the resting sticks are watched.
const WATCHED: Duration = Duration::from_secs(4);
/// Percentage points above what was seen: a stick does not come back to
/// the same place each time.
const MARGIN: u8 = 3;
/// A suggestion above this is more than usual for a stick nobody touches.
const USUAL: u8 = 15;

/// Where a measurement stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RestStep {
    /// Waiting until each stick was moved; whether left and right were.
    Move {
        left: bool,
        right: bool,
    },
    /// Both were moved; at least one is still held.
    LetGo,
    /// Both rest: how much of the time has passed (0 … 1).
    Watching(f64),
    Done(Suggestion),
}

/// The deadzones to set, in percent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Suggestion {
    pub left: u8,
    pub right: u8,
}

impl Suggestion {
    pub fn of(self, s: Stick) -> u8 {
        match s {
            Stick::Left => self.left,
            Stick::Right => self.right,
        }
    }

    /// More than usual: the stick was touched, or is worn.
    pub fn unusual(self) -> bool {
        self.left.max(self.right) > USUAL
    }

    /// What it changes in `now`.
    pub fn changes(self, now: &Tuning) -> Vec<(Setting, TuneValue)> {
        [
            (Setting::LeftInner, self.left),
            (Setting::RightInner, self.right),
        ]
        .into_iter()
        .map(|(s, n)| (s, TuneValue::Percent(n)))
        .filter(|(s, v)| now.get(*s) != *v)
        .collect()
    }
}

/// One measurement.
#[derive(Clone, Debug, Default)]
pub struct Rest {
    moved: [bool; 2],
    /// Where the sticks are now.
    at: [f64; 2],
    /// Since when both rest, once both were moved.
    since: Option<Instant>,
    /// The farthest seen since they settled.
    farthest: [f64; 2],
    done: Option<Suggestion>,
}

impl Rest {
    /// A sample that arrived at `now`.
    pub fn sample(&mut self, raw: RawInput, now: Instant) {
        // What was there until now counts up to now.
        self.step(now);
        if self.done.is_some() {
            return;
        }
        self.at = [Stick::Left, Stick::Right].map(|s| distance(raw.stick(s)));
        for (moved, at) in self.moved.iter_mut().zip(self.at) {
            *moved |= at >= MOVED;
        }
        if self.moved != [true; 2] || self.at.iter().any(|d| *d > HELD) {
            self.since = None;
        } else if self.since.is_none() {
            self.since = Some(now);
            self.farthest = [0.0; 2];
        }
        self.step(now);
    }

    /// Where it stands at `now`, also when nothing moved since.
    pub fn step(&mut self, now: Instant) -> RestStep {
        if let Some(done) = self.done {
            return RestStep::Done(done);
        }
        let Some(since) = self.since else {
            let [left, right] = self.moved;
            return if left && right {
                RestStep::LetGo
            } else {
                RestStep::Move { left, right }
            };
        };
        let rested = now.saturating_duration_since(since);
        if rested >= SETTLES {
            for (far, at) in self.farthest.iter_mut().zip(self.at) {
                *far = far.max(at);
            }
        }
        let all = SETTLES + WATCHED;
        if rested >= all {
            let [left, right] = self.farthest.map(suggested);
            let done = Suggestion { left, right };
            self.done = Some(done);
            return RestStep::Done(done);
        }
        RestStep::Watching(rested.as_secs_f64() / all.as_secs_f64())
    }
}

/// From the centre, as a share of full deflection: what the driver compares
/// with the deadzone.
fn distance((x, y): (i16, i16)) -> f64 {
    f64::from(x).hypot(f64::from(y)) / STICK_FULL
}

/// The deadzone for a stick that rests up to `farthest` from the centre.
fn suggested(farthest: f64) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let seen = (farthest.clamp(0.0, HELD) * 100.0).ceil() as u8;
    seen + MARGIN
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(left: (f64, f64), right: (f64, f64)) -> RawInput {
        #[allow(clippy::cast_possible_truncation)]
        let raw = |(x, y): (f64, f64)| ((x * STICK_FULL) as i16, (y * STICK_FULL) as i16);
        RawInput {
            left: raw(left),
            right: raw(right),
            triggers: (0, 0),
        }
    }

    const OUT: (f64, f64) = (0.0, -0.9);
    const MS: Duration = Duration::from_millis(1);

    /// Moved and let go at the returned time.
    fn let_go(left: (f64, f64), right: (f64, f64)) -> (Rest, Instant) {
        let t = Instant::now();
        let mut r = Rest::default();
        r.sample(at(OUT, OUT), t);
        r.sample(at(left, right), t + 100 * MS);
        (r, t + 100 * MS)
    }

    #[test]
    fn both_sticks_are_moved_first() {
        let t = Instant::now();
        let mut r = Rest::default();
        let step = |left, right| RestStep::Move { left, right };
        assert_eq!(r.step(t), step(false, false));
        // Resting sticks alone say nothing: a driver without input so far
        // reports the centre.
        r.sample(at((0.0, 0.0), (0.0, 0.0)), t);
        assert_eq!(r.step(t + 60_000 * MS), step(false, false));
        r.sample(at(OUT, (0.0, 0.0)), t);
        assert_eq!(r.step(t), step(true, false));
        r.sample(at((0.0, 0.0), OUT), t);
        assert_eq!(r.step(t + 60_000 * MS), RestStep::LetGo);
        r.sample(at((0.0, 0.0), (0.0, 0.0)), t);
        assert_eq!(r.step(t), RestStep::Watching(0.0));
    }

    #[test]
    fn a_stick_that_sends_nothing_more_counts_where_it_is() {
        // 5 % from the centre in both directions together.
        let (mut r, t) = let_go((0.03, -0.04), (0.0, 0.0));
        assert_eq!(r.step(t + 2500 * MS), RestStep::Watching(0.5));
        let done = Suggestion { left: 8, right: 3 };
        assert_eq!(r.step(t + 5000 * MS), RestStep::Done(done));
        assert!(!done.unusual());
        // It stays, whatever moves later.
        r.sample(at(OUT, OUT), t + 6000 * MS);
        assert_eq!(r.step(t + 6000 * MS), RestStep::Done(done));
    }

    #[test]
    fn the_farthest_after_settling_counts() {
        let (mut r, t) = let_go((0.2, 0.0), (0.0, 0.0));
        // Still springing back.
        r.sample(at((0.02, 0.0), (0.0, 0.0)), t + 500 * MS);
        r.sample(at((0.0, 0.069), (0.01, 0.0)), t + 2000 * MS);
        r.sample(at((0.02, 0.0), (0.0, 0.0)), t + 2040 * MS);
        assert_eq!(
            r.step(t + 5000 * MS),
            RestStep::Done(Suggestion { left: 10, right: 4 })
        );
    }

    #[test]
    fn a_stick_held_again_starts_the_time_anew() {
        let (mut r, t) = let_go((0.25, 0.0), (0.0, 0.0));
        r.sample(at((0.4, 0.0), (0.0, 0.0)), t + 3000 * MS);
        assert_eq!(r.step(t + 9000 * MS), RestStep::LetGo);
        let t = t + 9000 * MS;
        r.sample(at((0.01, 0.0), (0.0, 0.0)), t);
        assert!(matches!(r.step(t + 4900 * MS), RestStep::Watching(_)));
        assert_eq!(
            r.step(t + 5000 * MS),
            RestStep::Done(Suggestion { left: 4, right: 3 })
        );
    }

    #[test]
    fn a_suggestion_centres_what_was_seen_and_can_be_set() {
        for tenths in 0..=300 {
            let d = f64::from(tenths) / 1000.0;
            let n = suggested(d);
            assert!(Setting::LeftInner.parse_value(&n.to_string()).is_ok());
            // Below every outer edge.
            assert!(n < 50);
            let raw = at((d, 0.0), (0.0, 0.0));
            let get = |s: Setting| match s {
                Setting::LeftInner => TuneValue::Percent(n),
                other => other.default_value(),
            };
            let (x, y) = raw.left;
            assert_eq!(crate::preview::shape_stick(get, Stick::Left, x, y), (0, 0));
        }
        assert!(Suggestion { left: 3, right: 16 }.unusual());
        let mut now = Tuning::default();
        now.values.insert(Setting::LeftInner, TuneValue::Percent(8));
        assert_eq!(
            Suggestion { left: 8, right: 5 }.changes(&now),
            [(Setting::RightInner, TuneValue::Percent(5))]
        );
    }
}
