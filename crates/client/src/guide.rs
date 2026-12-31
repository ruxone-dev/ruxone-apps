// SPDX-License-Identifier: GPL-2.0-or-later
//! The Guide lights as the apps show them. The controller does not
//! acknowledge a light, so nobody can read it back: shown is the one set
//! here, else the one the service keeps for the controller (interface 1.8),
//! else what the driver sets at connect.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::client::GuideLightSetting;
use crate::edits::SETTING_ARRIVES;
use crate::model::{Controller, Status};

#[derive(Clone, Copy, Debug)]
struct Light {
    setting: GuideLightSetting,
    /// When its call ended: a report of another light is newer than it.
    settled: Option<Instant>,
}

/// Lights set in this app, by controller path.
#[derive(Debug, Default)]
pub struct GuideLights {
    set: HashMap<String, Light>,
    /// Controllers with a `SetGuideLed` call running.
    running: HashSet<String>,
}

impl GuideLights {
    /// The person chose this light; its call follows.
    pub fn want(&mut self, path: &str, setting: GuideLightSetting) {
        let light = Light {
            setting,
            settled: None,
        };
        self.set.insert(path.to_owned(), light);
    }

    /// The next call for this controller: the light chosen last, unless it
    /// was sent. `None` also while a call runs: of two at once, the older
    /// light could win.
    pub fn next(&mut self, path: &str) -> Option<GuideLightSetting> {
        if self.running.contains(path) {
            return None;
        }
        let light = self.set.get(path).filter(|l| l.settled.is_none())?;
        self.running.insert(path.to_owned());
        Some(light.setting)
    }

    /// Whether a call runs for this controller.
    pub fn running(&self, path: &str) -> bool {
        self.running.contains(path)
    }

    /// Controllers with a light that is not sent, or on its way.
    pub fn paths(&self) -> Vec<String> {
        let waiting = self.set.iter().filter(|(_, l)| l.settled.is_none());
        waiting.map(|(path, _)| path.clone()).collect()
    }

    /// The call for this light ended. One chosen meanwhile stays.
    pub fn done(&mut self, path: &str, setting: GuideLightSetting, ok: bool, now: Instant) {
        self.running.remove(path);
        let Some(light) = self.set.get_mut(path).filter(|l| l.setting == setting) else {
            return;
        };
        if ok {
            light.settled = Some(now);
        } else {
            self.set.remove(path);
        }
    }

    /// Back to the light at connect: one not sent yet is dropped.
    pub fn forget(&mut self, path: &str) {
        self.set.remove(path);
    }

    /// The light to show.
    pub fn shown(&self, c: &Controller) -> GuideLightSetting {
        self.set
            .get(&c.path)
            .map(|l| l.setting)
            .or_else(|| kept(c))
            .unwrap_or(GuideLightSetting::AT_CONNECT)
    }

    /// The service reported `new` after `old`. A light set here lasts as
    /// long as its controller's object, unless the service then keeps
    /// another one (set, or reset, in another app).
    pub fn reported(&mut self, old: Option<&Status>, new: Option<&Status>) {
        // Another instance may use the same paths for other controllers.
        let (Some(old), Some(new)) = (old, new) else {
            self.set.clear();
            return;
        };
        self.set.retain(|path, light| {
            let Some(now) = new.controller_by_path(path) else {
                return false;
            };
            let before = old.controller_by_path(path);
            if before.is_some_and(|c| c.owner != now.owner) {
                return false;
            }
            let before = before.and_then(|c| c.tuning.guide);
            let same = now.tuning.guide == before
                || now.tuning.guide == Some(light.setting.mode_and_brightness());
            same || light.settled.is_none()
        });
    }

    /// A light set here [`SETTING_ARRIVES`] ago, while the service keeps
    /// another one, was replaced by another app before it was reported.
    /// Returns whether there was any.
    pub fn expire(&mut self, status: Option<&Status>, now: Instant) -> bool {
        let before = self.set.len();
        self.set.retain(|path, light| {
            let kept = status
                .and_then(|s| s.controller_by_path(path))
                .and_then(|c| c.tuning.guide);
            let ours = kept.is_none_or(|k| k == light.setting.mode_and_brightness());
            let arrived = |at| now.saturating_duration_since(at) >= SETTING_ARRIVES;
            ours || !light.settled.is_some_and(arrived)
        });
        self.set.len() != before
    }
}

/// The light the service keeps for this controller, if any.
fn kept(c: &Controller) -> Option<GuideLightSetting> {
    let (mode, brightness) = c.tuning.guide?;
    Some(GuideLightSetting::from_mode(mode, brightness))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::GuideLight;
    use crate::model::Receiver;

    const P: &str = "/c1";

    fn status(owner: &str, guide: Option<(u8, u8)>) -> Status {
        let mut c = Controller {
            path: P.into(),
            owner: owner.into(),
            ..Controller::default()
        };
        c.tuning.guide = guide;
        Status {
            owner: owner.into(),
            receivers: vec![Receiver {
                controllers: vec![c],
                ..Receiver::default()
            }],
            ..Status::default()
        }
    }

    fn shown(lights: &GuideLights, s: &Status) -> GuideLightSetting {
        lights.shown(&s.receivers[0].controllers[0])
    }

    const OFF: GuideLightSetting = GuideLightSetting {
        light: GuideLight::Off,
        level: 7,
    };
    const BRIGHT: GuideLightSetting = GuideLightSetting {
        light: GuideLight::Steady,
        level: 9,
    };

    #[test]
    fn the_kept_light_shows_until_one_is_set_here() {
        let mut lights = GuideLights::default();
        let none = status(":1", None);
        assert_eq!(shown(&lights, &none), GuideLightSetting::AT_CONNECT);
        let kept = status(":1", Some(BRIGHT.mode_and_brightness()));
        assert_eq!(shown(&lights, &kept), BRIGHT);
        lights.want(P, OFF);
        assert_eq!(shown(&lights, &kept), OFF);
        // Refused: the kept one again.
        lights.done(P, OFF, false, Instant::now());
        assert_eq!(shown(&lights, &kept), BRIGHT);
    }

    #[test]
    fn a_light_from_another_app_replaces_the_one_set_here() {
        let mut lights = GuideLights::default();
        let (before, off) = (status(":1", None), status(":1", Some((0, 0))));
        lights.want(P, OFF);
        lights.done(P, OFF, true, Instant::now());
        lights.reported(Some(&before), Some(&off));
        assert_eq!(shown(&lights, &off).level, 7, "its own report");
        // A reset elsewhere.
        lights.reported(Some(&off), Some(&before));
        assert_eq!(shown(&lights, &before), GuideLightSetting::AT_CONNECT);
    }

    #[test]
    fn a_light_from_another_app_shows_though_ours_was_never_reported() {
        let now = Instant::now();
        let later = now + SETTING_ARRIVES;
        let kept = |light: GuideLightSetting| status(":1", Some(light.mode_and_brightness()));
        let (bright, off) = (kept(BRIGHT), kept(OFF));
        let mut lights = GuideLights::default();
        lights.want(P, OFF);
        assert!(!lights.expire(Some(&bright), later), "not sent yet");
        lights.done(P, OFF, true, now);
        // The other app's light is the one from before.
        lights.reported(Some(&bright), Some(&bright));
        assert!(!lights.expire(Some(&bright), now));
        assert!(!lights.expire(Some(&off), later), "the same light");
        assert!(
            !lights.expire(Some(&status(":1", None)), later),
            "none kept"
        );
        assert_eq!(shown(&lights, &bright), OFF);
        assert!(lights.expire(Some(&bright), later));
        assert_eq!(shown(&lights, &bright), BRIGHT);
    }

    #[test]
    fn a_late_report_does_not_undo_a_newer_choice() {
        let mut lights = GuideLights::default();
        let (before, off) = (status(":1", None), status(":1", Some((0, 0))));
        lights.want(P, OFF);
        assert_eq!(lights.next(P), Some(OFF));
        lights.want(P, BRIGHT);
        assert_eq!(lights.next(P), None, "one call at a time");
        assert!(lights.running(P));
        lights.done(P, OFF, true, Instant::now());
        lights.reported(Some(&before), Some(&off));
        assert_eq!(shown(&lights, &off), BRIGHT);
        assert_eq!(lights.paths(), [P]);
        assert_eq!(lights.next(P), Some(BRIGHT));
        lights.done(P, BRIGHT, true, Instant::now());
        assert_eq!(lights.next(P), None);
        assert!(lights.paths().is_empty());
    }

    #[test]
    fn lights_do_not_reach_another_service_or_controller() {
        let s = status(":1", None);
        for (old, new) in [
            (Some(&s), None),
            (None, Some(&s)),
            (Some(&s), Some(&status(":2", None))),
            (
                Some(&s),
                Some(&Status {
                    owner: ":1".into(),
                    ..Status::default()
                }),
            ),
        ] {
            let mut lights = GuideLights::default();
            lights.want(P, OFF);
            lights.done(P, OFF, true, Instant::now());
            lights.reported(old, new);
            assert_eq!(shown(&lights, &s), GuideLightSetting::AT_CONNECT);
        }
    }
}
