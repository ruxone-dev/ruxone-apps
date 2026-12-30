// SPDX-License-Identifier: GPL-2.0-or-later
//! Tuning changes made in an app and not yet reported by the service. The
//! rows show them over the service's values (and keep a range apart from its
//! partner with them), and they go out as one `SetTuning` call at a time per
//! controller: changes made while one runs wait and then go together. A
//! deadzone raised and an outer edge lowered in quick succession so reach the
//! service as one consistent call, never as two calls in an order it may
//! refuse.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::model::{Controller, Status};
use crate::tuning::{Setting, TuneValue, Tuning};

/// One `SetTuning` call's changes.
pub type Changes = Vec<(Setting, TuneValue)>;

/// How long after a change of the profile its values may take to arrive.
const PROFILE_ARRIVES: Duration = Duration::from_secs(1);

/// The same for a setting. If the service then reports another value, another
/// app has changed it: reports may skip values in between.
pub(crate) const SETTING_ARRIVES: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct Edits {
    /// What the person set, by controller path, until the service reports it.
    wanted: HashMap<String, BTreeMap<Setting, TuneValue>>,
    /// What was sent of it and not reported yet.
    sent: HashMap<String, BTreeMap<Setting, TuneValue>>,
    /// The service instance of each controller (its unique bus name), by
    /// controller path.
    owners: HashMap<String, String>,
    /// The profile each controller used at the last report, by path.
    profiles: HashMap<String, String>,
    /// Controllers with a `SetTuning` call running.
    running: HashSet<String>,
    /// When the last call for a controller that worked ended.
    ended: HashMap<String, Instant>,
    /// Controllers whose profile is being changed, and until when at most;
    /// `None` while the call for it runs.
    leaving: HashMap<String, Option<Instant>>,
}

impl Edits {
    pub fn want(&mut self, path: &str, s: Setting, v: TuneValue) {
        self.wanted.entry(path.to_owned()).or_default().insert(s, v);
    }

    /// Whether this controller has changes not reported yet.
    pub fn waiting(&self, path: &str) -> bool {
        self.wanted.contains_key(path)
    }

    /// Controllers with changes not reported yet.
    pub fn paths(&self) -> Vec<String> {
        self.wanted.keys().cloned().collect()
    }

    /// The controller's tuning with the changes not yet reported.
    pub fn tuning(&self, c: &Controller) -> Tuning {
        let mut t = c.tuning.clone();
        if let Some(w) = self.wanted.get(&c.path) {
            t.values.extend(w.iter().map(|(s, v)| (*s, *v)));
        }
        t
    }

    /// The controller as the page shows it: with [`Edits::tuning`].
    pub fn shown(&self, c: &Controller) -> Controller {
        let mut c = c.clone();
        c.tuning = self.tuning(&c);
        c
    }

    /// The next call for this controller: every change not sent yet, in
    /// one call; `None` while one runs or when nothing is left to send.
    pub fn next(&mut self, path: &str) -> Option<Changes> {
        if self.running.contains(path) {
            return None;
        }
        let sent = self.sent.get(path);
        let changes: Changes = self
            .wanted
            .get(path)?
            .iter()
            .filter(|(s, v)| sent.and_then(|m| m.get(s)) != Some(*v))
            .map(|(s, v)| (*s, *v))
            .collect();
        if changes.is_empty() {
            return None;
        }
        self.sent
            .entry(path.to_owned())
            .or_default()
            .extend(changes.iter().copied());
        self.running.insert(path.to_owned());
        self.ended.remove(path);
        Some(changes)
    }

    /// Whether a call runs for any controller.
    pub fn saving(&self) -> bool {
        !self.running.is_empty()
    }

    /// Whether a call runs for this controller.
    pub fn running(&self, path: &str) -> bool {
        self.running.contains(path)
    }

    /// A change of the profile begins: see [`Edits::leaving`].
    pub fn leave(&mut self, path: &str) {
        self.leaving.insert(path.to_owned(), None);
    }

    /// The call for it ended.
    pub fn left(&mut self, path: &str, ok: bool, now: Instant) {
        if !ok {
            self.leaving.remove(path);
        } else if let Some(until) = self.leaving.get_mut(path) {
            *until = Some(now + PROFILE_ARRIVES);
        }
    }

    /// Whether the values shown may be those of the profile the controller
    /// leaves. A change made to them would go into the next one.
    pub fn leaving(&self, path: &str, now: Instant) -> bool {
        self.leaving
            .get(path)
            .is_some_and(|until| until.is_none_or(|t| now < t))
    }

    /// A call ended. Refused: its changes go, the service's values show.
    pub fn done(&mut self, path: &str, changes: &[(Setting, TuneValue)], ok: bool, now: Instant) {
        self.running.remove(path);
        if ok {
            self.ended.insert(path.to_owned(), now);
            return;
        }
        if let Some(w) = self.wanted.get_mut(path) {
            w.retain(|s, v| !changes.contains(&(*s, *v)));
        }
        if let Some(m) = self.sent.get_mut(path) {
            m.retain(|s, v| !changes.contains(&(*s, *v)));
            // An earlier call may still wait for its report.
            if !m.is_empty() {
                self.ended.insert(path.to_owned(), now);
            }
        }
        self.wanted.retain(|_, w| !w.is_empty());
    }

    /// Changes sent [`SETTING_ARRIVES`] ago and still not reported were
    /// replaced by another app: the service's values show again. Returns
    /// whether there were any. One not sent yet stays.
    pub fn expire(&mut self, now: Instant) -> bool {
        let mut replaced = false;
        let (sent, wanted) = (&mut self.sent, &mut self.wanted);
        self.ended.retain(|path, at| {
            if now.saturating_duration_since(*at) < SETTING_ARRIVES {
                return true;
            }
            if let Some((sent, wanted)) = sent.remove(path).zip(wanted.get_mut(path)) {
                let before = wanted.len();
                wanted.retain(|s, v| sent.get(s) != Some(v));
                replaced |= wanted.len() != before;
            }
            false
        });
        self.wanted.retain(|_, w| !w.is_empty());
        replaced
    }

    /// Back to the defaults: changes not sent yet are dropped.
    pub fn forget(&mut self, path: &str) {
        self.wanted.remove(path);
        self.sent.remove(path);
    }

    /// The service reported a status: what it reports needs no overlay any
    /// more, unless another value for the same setting is still on its way
    /// (the report may be from before it). Gone controllers are dropped.
    pub fn reported(&mut self, status: Option<&Status>) {
        let Some(status) = status else {
            self.wanted.clear();
            self.sent.clear();
            self.leaving.clear();
            return;
        };
        // Another instance may use the same paths for other controllers. The
        // two services have paths of their own, and one goes on without the
        // other.
        for c in status.controllers() {
            let before = self.owners.insert(c.path.clone(), c.owner.clone());
            if before.is_some_and(|owner| owner != c.owner) {
                self.forget(&c.path);
                self.leaving.remove(&c.path);
            }
        }
        let has = |p: &String| status.controller_by_path(p).is_some();
        self.wanted.retain(|p, _| has(p));
        self.sent.retain(|p, _| has(p));
        self.profiles.retain(|p, _| has(p));
        self.owners.retain(|p, _| has(p));
        self.leaving.retain(|p, _| has(p));
        for c in status.controllers() {
            // The changes were for the profile used until now.
            let active = c.active_profile.clone();
            let before = self.profiles.insert(c.path.clone(), active);
            if before.is_some_and(|p| p != c.active_profile) {
                self.forget(&c.path);
                self.leaving.remove(&c.path);
            }
            let sent = self.sent.get(&c.path);
            if let Some(w) = self.wanted.get_mut(&c.path) {
                w.retain(|s, v| {
                    let in_flight = sent.and_then(|m| m.get(s)).is_some_and(|x| x != v);
                    c.tuning.get(*s) != *v || in_flight
                });
            }
            if let Some(m) = self.sent.get_mut(&c.path) {
                m.retain(|s, v| c.tuning.get(*s) != *v);
            }
        }
        self.wanted.retain(|_, w| !w.is_empty());
        self.sent.retain(|_, m| !m.is_empty());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use Setting::{LeftInner, LeftOuter};
    use TuneValue::Percent;

    const P: &str = "/c/0";

    fn pad(pairs: &[(Setting, TuneValue)]) -> Controller {
        Controller {
            path: P.into(),
            tuning: Tuning {
                values: pairs.iter().copied().collect(),
                guide: None,
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_deadzone_and_its_outer_edge_go_as_one_call() {
        // Outer edge 100 → 50 and deadzone 0 → 49 within one pause.
        let c = pad(&[(LeftInner, Percent(0)), (LeftOuter, Percent(100))]);
        let mut e = Edits::default();
        e.want(P, LeftOuter, Percent(50));
        // The deadzone row's bounds follow the new outer edge.
        assert_eq!(e.tuning(&c).bounds(LeftInner), Some((0, 49)));
        e.want(P, LeftInner, Percent(49));
        assert_eq!(e.tuning(&c).bounds(LeftOuter), Some((50, 100)));
        let call = e.next(P).unwrap();
        assert_eq!(call, [(LeftInner, Percent(49)), (LeftOuter, Percent(50))]);
        assert!(e.next(P).is_none(), "nothing left");
    }

    #[test]
    fn changes_while_a_call_runs_wait_and_go_together() {
        let c = pad(&[]);
        let mut e = Edits::default();
        e.want(P, LeftInner, Percent(5));
        let first = e.next(P).unwrap();
        e.want(P, LeftOuter, Percent(80));
        e.want(P, LeftInner, Percent(10));
        assert!(e.next(P).is_none(), "one call at a time");
        e.done(P, &first, true, Instant::now());
        assert_eq!(
            e.next(P).unwrap(),
            [(LeftInner, Percent(10)), (LeftOuter, Percent(80))]
        );
        assert_eq!(e.tuning(&c).get(LeftInner), Percent(10));
    }

    #[test]
    fn refused_changes_show_the_service_again() {
        let c = pad(&[(LeftInner, Percent(3))]);
        let mut e = Edits::default();
        e.want(P, LeftInner, Percent(7));
        let call = e.next(P).unwrap();
        e.done(P, &call, false, Instant::now());
        assert_eq!(e.tuning(&c).get(LeftInner), Percent(3));
        assert!(e.next(P).is_none());
    }

    #[test]
    fn changes_do_not_reach_another_service() {
        let mut e = Edits::default();
        let mut s = Status::default();
        s.receivers.push(Default::default());
        s.receivers[0].controllers.push(pad(&[]));
        s.receivers[0].controllers[0].owner = ":1.1".into();
        e.reported(Some(&s));
        e.want(P, LeftInner, Percent(5));
        let running = e.next(P).unwrap();
        e.want(P, LeftOuter, Percent(80));
        s.receivers[0].controllers[0].owner = ":1.2".into();
        e.reported(Some(&s));
        e.done(P, &running, false, Instant::now());
        assert!(e.next(P).is_none());
    }

    #[test]
    fn changes_outlive_the_other_service() {
        let mut e = Edits::default();
        let mut s = Status {
            without_receiver: vec![pad(&[])],
            owner: ":1.1".into(),
            ..Status::default()
        };
        s.without_receiver[0].owner = ":1.5".into();
        e.reported(Some(&s));
        e.want(P, LeftInner, Percent(5));
        s.owner = ":1.2".into();
        e.reported(Some(&s));
        assert_eq!(e.next(P).unwrap(), [(LeftInner, Percent(5))]);
    }

    #[test]
    fn changes_do_not_reach_another_profile() {
        let mut e = Edits::default();
        let mut s = Status::default();
        s.receivers.push(Default::default());
        s.receivers[0].controllers.push(pad(&[]));
        s.receivers[0].controllers[0].active_profile = "Default".into();
        e.reported(Some(&s));
        e.want(P, LeftInner, Percent(7));
        e.reported(Some(&s));
        assert_eq!(e.paths(), [P], "the same profile: still wanted");
        s.receivers[0].controllers[0].active_profile = "Racing".into();
        e.reported(Some(&s));
        assert!(e.paths().is_empty() && e.next(P).is_none());
    }

    #[test]
    fn a_report_ends_the_overlay_unless_a_newer_value_is_on_its_way() {
        let mut e = Edits::default();
        e.want(P, LeftInner, Percent(5));
        let call = e.next(P).unwrap();
        e.done(P, &call, true, Instant::now());
        e.want(P, LeftInner, Percent(9));
        let late = e.next(P).unwrap();
        // The report of 5 arrives while 9 is on its way: 9 still shows.
        let mut s = Status::default();
        s.receivers.push(Default::default());
        s.receivers[0]
            .controllers
            .push(pad(&[(LeftInner, Percent(5))]));
        e.reported(Some(&s));
        assert_eq!(
            e.tuning(&s.receivers[0].controllers[0]).get(LeftInner),
            Percent(9)
        );
        e.done(P, &late, true, Instant::now());
        s.receivers[0].controllers[0] = pad(&[(LeftInner, Percent(9))]);
        e.reported(Some(&s));
        assert!(e.wanted.is_empty() && e.sent.is_empty());
    }

    #[test]
    fn a_value_from_another_app_shows_though_ours_was_never_reported() {
        let now = Instant::now();
        let later = now + SETTING_ARRIVES;
        let mut e = Edits::default();
        let mut s = Status::default();
        s.receivers.push(Default::default());
        s.receivers[0]
            .controllers
            .push(pad(&[(LeftInner, Percent(5))]));
        e.want(P, LeftInner, Percent(9));
        let call = e.next(P).unwrap();
        assert!(!e.expire(later), "the call still runs");
        e.done(P, &call, true, now);
        // The other app's 5 came right after our 9; one report for both.
        e.reported(Some(&s));
        assert!(!e.expire(now), "ours may still be reported");
        e.want(P, LeftOuter, Percent(80));
        assert!(e.expire(later));
        let c = &s.receivers[0].controllers[0];
        assert_eq!(e.tuning(c).get(LeftInner), Percent(5));
        assert!(!e.expire(later), "once");
        // What was not sent yet stays, and 9 can be set again.
        e.want(P, LeftInner, Percent(9));
        assert_eq!(
            e.next(P).unwrap(),
            [(LeftInner, Percent(9)), (LeftOuter, Percent(80))]
        );
    }

    #[test]
    fn a_refused_call_does_not_keep_an_earlier_value() {
        let now = Instant::now();
        let mut e = Edits::default();
        for (setting, ok) in [(LeftInner, true), (LeftOuter, false)] {
            e.want(P, setting, Percent(9));
            let call = e.next(P).unwrap();
            e.done(P, &call, ok, now);
        }
        assert!(!e.expire(now));
        assert!(e.expire(now + SETTING_ARRIVES));
        assert!(e.wanted.is_empty());
    }

    #[test]
    fn a_profile_is_left_until_the_next_one_is_reported() {
        let now = Instant::now();
        let report = |profile: &str| {
            let mut c = pad(&[]);
            c.active_profile = profile.into();
            Status {
                receivers: vec![crate::model::Receiver {
                    controllers: vec![c],
                    ..Default::default()
                }],
                ..Default::default()
            }
        };
        let mut edits = Edits::default();
        edits.reported(Some(&report("Default")));
        assert!(!edits.leaving(P, now));
        edits.leave(P);
        // A report from before it, then the answer, then the values.
        edits.reported(Some(&report("Default")));
        assert!(edits.leaving(P, now + PROFILE_ARRIVES * 9));
        edits.left(P, true, now);
        assert!(edits.leaving(P, now));
        edits.reported(Some(&report("Racing")));
        assert!(!edits.leaving(P, now));
        // The answer after the values.
        edits.leave(P);
        edits.reported(Some(&report("Default")));
        edits.left(P, true, now);
        assert!(!edits.leaving(P, now));
        // Refused, and worked without another profile to report.
        edits.leave(P);
        edits.left(P, false, now);
        assert!(!edits.leaving(P, now));
        edits.leave(P);
        edits.left(P, true, now);
        assert!(!edits.leaving(P, now + PROFILE_ARRIVES));
    }
}
