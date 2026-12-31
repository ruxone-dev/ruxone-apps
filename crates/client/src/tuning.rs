// SPDX-License-Identifier: GPL-2.0-or-later
//! Per-controller tuning (interface 1.8): stick deadzones and curves,
//! trigger ranges and rumble strength, as the `Tuning` property reports
//! them and `SetTuning` changes them (ruxone-us `docs/dbus.md`, Tuning).
//!
//! [`Setting`] lists them in the order and with the names every app shows;
//! [`Tuning`] holds one controller's values. A key the service does not
//! report reads as its default, and a key this version does not know is
//! ignored.

use std::collections::BTreeMap;

use serde::Serialize;
use zbus::zvariant::{OwnedValue, Value as ZValue};

use crate::model::Props;

/// The interface minor version that has the strength of a curve.
pub const CURVE_STRENGTH_SINCE: u32 = 18;
/// The one that can swap the sticks.
pub const SWAP_STICKS_SINCE: u32 = 19;

/// A stick's response curve after the deadzones.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Curve {
    Linear,
    /// Finer near the centre.
    Smooth,
    /// Quicker near the centre.
    Aggressive,
}

impl Curve {
    pub const ALL: [Curve; 3] = [Curve::Linear, Curve::Smooth, Curve::Aggressive];

    pub fn as_str(self) -> &'static str {
        match self {
            Curve::Linear => "linear",
            Curve::Smooth => "smooth",
            Curve::Aggressive => "aggressive",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// As people read it: "Linear", …
    pub fn label(self) -> &'static str {
        match self {
            Curve::Linear => "Linear",
            Curve::Smooth => "Smooth",
            Curve::Aggressive => "Aggressive",
        }
    }
}

/// One setting's value, typed as on D-Bus (`y`, `s`, `b`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum TuneValue {
    Percent(u8),
    Curve(Curve),
    Switch(bool),
}

impl TuneValue {
    fn to_variant(self) -> ZValue<'static> {
        match self {
            TuneValue::Percent(n) => ZValue::U8(n),
            TuneValue::Curve(c) => ZValue::from(c.as_str()),
            TuneValue::Switch(on) => ZValue::Bool(on),
        }
    }

    pub fn percent(self) -> Option<u8> {
        match self {
            TuneValue::Percent(n) => Some(n),
            _ => None,
        }
    }

    /// As a settings row shows it: "15 %", "Smooth", "on".
    pub fn text(self) -> String {
        match self {
            TuneValue::Percent(n) => format!("{n} %"),
            TuneValue::Curve(c) => c.label().into(),
            TuneValue::Switch(on) => if on { "on" } else { "off" }.into(),
        }
    }
}

impl Serialize for Setting {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// The settings group a [`Setting`] is shown in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Group {
    LeftStick,
    RightStick,
    BothSticks,
    Triggers,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::LeftStick => "Left stick",
            Group::RightStick => "Right stick",
            Group::BothSticks => "Both sticks",
            Group::Triggers => "Triggers and rumble",
        }
    }

    /// For narrow titles (the TUI's side panel).
    pub fn short_title(self) -> &'static str {
        match self {
            Group::Triggers => "Triggers",
            other => other.title(),
        }
    }
}

/// One tuning key, in the order apps show them.
/// Serialized as its `SetTuning` key.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Setting {
    LeftInner,
    LeftOuter,
    LeftCurve,
    LeftCurveStrength,
    LeftInvertY,
    RightInner,
    RightOuter,
    RightCurve,
    RightCurveStrength,
    RightInvertY,
    SwapSticks,
    LeftTriggerStart,
    LeftTriggerEnd,
    RightTriggerStart,
    RightTriggerEnd,
    Rumble,
}

impl Setting {
    pub const ALL: [Setting; 16] = [
        Setting::LeftInner,
        Setting::LeftOuter,
        Setting::LeftCurve,
        Setting::LeftCurveStrength,
        Setting::LeftInvertY,
        Setting::RightInner,
        Setting::RightOuter,
        Setting::RightCurve,
        Setting::RightCurveStrength,
        Setting::RightInvertY,
        Setting::SwapSticks,
        Setting::LeftTriggerStart,
        Setting::LeftTriggerEnd,
        Setting::RightTriggerStart,
        Setting::RightTriggerEnd,
        Setting::Rumble,
    ];

    /// The `SetTuning` key.
    pub fn key(self) -> &'static str {
        match self {
            Setting::LeftInner => "left-inner",
            Setting::LeftOuter => "left-outer",
            Setting::LeftCurve => "left-curve",
            Setting::LeftCurveStrength => "left-curve-strength",
            Setting::LeftInvertY => "left-invert-y",
            Setting::RightInner => "right-inner",
            Setting::RightOuter => "right-outer",
            Setting::RightCurve => "right-curve",
            Setting::RightCurveStrength => "right-curve-strength",
            Setting::RightInvertY => "right-invert-y",
            Setting::SwapSticks => "swap-sticks",
            Setting::LeftTriggerStart => "left-trigger-start",
            Setting::LeftTriggerEnd => "left-trigger-end",
            Setting::RightTriggerStart => "right-trigger-start",
            Setting::RightTriggerEnd => "right-trigger-end",
            Setting::Rumble => "rumble",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// A value as typed (`15`, `15%`, `smooth`, `on`), checked against the
    /// setting's kind and range.
    pub fn parse_value(self, text: &str) -> Result<TuneValue, String> {
        let text = text.trim();
        let key = self.key();
        if let Some((lo, hi)) = self.range() {
            let n: u8 =
                text.trim_end_matches('%').trim().parse().map_err(|_| {
                    format!("{key}: {text:?} is not a percentage from {lo} to {hi}")
                })?;
            if !(lo..=hi).contains(&n) {
                return Err(format!("{key}: {n} is outside {lo} to {hi}"));
            }
            return Ok(TuneValue::Percent(n));
        }
        if self.is_curve() {
            return Curve::parse(&text.to_lowercase())
                .map(TuneValue::Curve)
                .ok_or_else(|| format!("{key}: use linear, smooth or aggressive"));
        }
        match text.to_lowercase().as_str() {
            "on" | "true" | "yes" | "1" => Ok(TuneValue::Switch(true)),
            "off" | "false" | "no" | "0" => Ok(TuneValue::Switch(false)),
            _ => Err(format!("{key}: use on or off")),
        }
    }

    pub fn group(self) -> Group {
        use Setting::*;
        match self {
            LeftInner | LeftOuter | LeftCurve | LeftCurveStrength | LeftInvertY => Group::LeftStick,
            RightInner | RightOuter | RightCurve | RightCurveStrength | RightInvertY => {
                Group::RightStick
            }
            SwapSticks => Group::BothSticks,
            _ => Group::Triggers,
        }
    }

    /// The row's name within its group.
    pub fn label(self) -> &'static str {
        use Setting::*;
        match self {
            LeftInner | RightInner => "Deadzone",
            LeftOuter | RightOuter => "Outer edge",
            LeftCurve | RightCurve => "Response curve",
            LeftCurveStrength | RightCurveStrength => "Curve strength",
            LeftInvertY | RightInvertY => "Invert Y",
            SwapSticks => "Swap sticks",
            LeftTriggerStart => "Left trigger start",
            LeftTriggerEnd => "Left trigger end",
            RightTriggerStart => "Right trigger start",
            RightTriggerEnd => "Right trigger end",
            Rumble => "Rumble strength",
        }
    }

    /// One line on what it does.
    pub fn help(self) -> &'static str {
        use Setting::*;
        match self {
            LeftInner | RightInner => "Closer to the centre than this reads as centred",
            LeftOuter | RightOuter => "From here on the stick reads as fully pushed",
            LeftCurve | RightCurve => "How quickly the stick reaches full speed",
            LeftCurveStrength | RightCurveStrength => {
                "How strong the curve is; no effect with Linear"
            }
            LeftInvertY | RightInvertY => "Up reads as down",
            SwapSticks => {
                "Games get the left stick as the right one and the other way round, without the clicks"
            }
            LeftTriggerStart | RightTriggerStart => "Travel ignored at the start of the pull",
            LeftTriggerEnd | RightTriggerEnd => "From here on the trigger reads as fully pulled",
            Rumble => "Strength of a game's rumble",
        }
    }

    pub fn default_value(self) -> TuneValue {
        use Setting::*;
        match self {
            LeftInner | RightInner | LeftTriggerStart | RightTriggerStart => TuneValue::Percent(0),
            LeftOuter | RightOuter | LeftCurveStrength | RightCurveStrength | LeftTriggerEnd
            | RightTriggerEnd | Rumble => TuneValue::Percent(100),
            LeftCurve | RightCurve => TuneValue::Curve(Curve::Linear),
            LeftInvertY | RightInvertY | SwapSticks => TuneValue::Switch(false),
        }
    }

    /// The bounds of a percentage; `None` for a curve or a switch.
    pub fn range(self) -> Option<(u8, u8)> {
        use Setting::*;
        match self {
            LeftInner | RightInner | LeftTriggerStart | RightTriggerStart => Some((0, 50)),
            LeftOuter | RightOuter | LeftTriggerEnd | RightTriggerEnd => Some((50, 100)),
            LeftCurveStrength | RightCurveStrength | Rumble => Some((0, 100)),
            _ => None,
        }
    }

    /// The interface minor version it came with, if not with tuning
    /// itself. An older service acts as if it had its default.
    pub(crate) fn since(self) -> u32 {
        match self {
            Setting::LeftCurveStrength | Setting::RightCurveStrength => CURVE_STRENGTH_SINCE,
            Setting::SwapSticks => SWAP_STICKS_SINCE,
            _ => 0,
        }
    }

    fn is_curve(self) -> bool {
        matches!(self, Setting::LeftCurve | Setting::RightCurve)
    }

    /// The other end of a range that must stay apart from this one: an
    /// inner deadzone below its outer edge, a trigger start below its end.
    /// The first of the pair is the lower one.
    fn partner(self) -> Option<(Setting, bool)> {
        use Setting::*;
        Some(match self {
            LeftInner => (LeftOuter, true),
            LeftOuter => (LeftInner, false),
            RightInner => (RightOuter, true),
            RightOuter => (RightInner, false),
            LeftTriggerStart => (LeftTriggerEnd, true),
            LeftTriggerEnd => (LeftTriggerStart, false),
            RightTriggerStart => (RightTriggerEnd, true),
            RightTriggerEnd => (RightTriggerStart, false),
            _ => return None,
        })
    }
}

/// One controller's tuning as the service reports it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Tuning {
    pub values: BTreeMap<Setting, TuneValue>,
    /// The kept Guide light (`guide-mode`, `guide-brightness`), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide: Option<(u8, u8)>,
}

impl Tuning {
    /// The driver keeps no tuning (kernel driver, older service).
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn get(&self, s: Setting) -> TuneValue {
        self.values.get(&s).copied().unwrap_or(s.default_value())
    }

    /// Whether every setting is at its default.
    pub fn is_default(&self) -> bool {
        Setting::ALL
            .iter()
            .all(|s| self.get(*s) == s.default_value())
    }

    /// The bounds a percentage may take now: its range, kept below (or
    /// above) the other end of its pair. `None` for a curve or a switch.
    pub fn bounds(&self, s: Setting) -> Option<(u8, u8)> {
        let (mut lo, mut hi) = s.range()?;
        if let Some((other, below)) = s.partner()
            && let Some(o) = self.get(other).percent()
        {
            if below {
                hi = hi.min(o.saturating_sub(1));
            } else {
                lo = lo.max(o.saturating_add(1));
            }
        }
        Some((lo, hi.max(lo)))
    }

    /// The value one step on from the current one (`by` percentage points
    /// for a percentage, the next curve, the other switch state), kept in
    /// bounds and apart from its partner; `None` when it would not change.
    pub fn step(&self, s: Setting, up: bool, by: u8) -> Option<TuneValue> {
        let now = self.get(s);
        let next = match now {
            TuneValue::Percent(n) => {
                let (lo, hi) = self.bounds(s)?;
                let n = if up {
                    n.saturating_add(by)
                } else {
                    n.saturating_sub(by)
                };
                TuneValue::Percent(n.clamp(lo, hi))
            }
            TuneValue::Curve(c) => {
                let at = Curve::ALL.iter().position(|x| *x == c).unwrap_or(0);
                let len = Curve::ALL.len();
                let at = if up {
                    (at + 1) % len
                } else {
                    (at + len - 1) % len
                };
                TuneValue::Curve(Curve::ALL[at])
            }
            TuneValue::Switch(on) => TuneValue::Switch(!on),
        };
        (next != now).then_some(next)
    }

    /// The `SetTuning` argument for these changes.
    pub(crate) fn arguments(
        changes: &[(Setting, TuneValue)],
    ) -> Vec<(&'static str, ZValue<'static>)> {
        changes
            .iter()
            .map(|(s, v)| (s.key(), v.to_variant()))
            .collect()
    }

    /// From the `Tuning` property (`a{sv}`).
    pub(crate) fn from_props(p: &Props) -> Self {
        let map: std::collections::HashMap<String, OwnedValue> = crate::model::prop(p, "Tuning");
        let mut t = Tuning::default();
        let byte = |k: &str| {
            map.get(k)
                .and_then(|v| v.try_clone().ok())
                .and_then(|v| u8::try_from(v).ok())
        };
        for (key, value) in &map {
            let Some(s) = Setting::from_key(key) else {
                continue;
            };
            let Ok(v) = value.try_clone() else { continue };
            let parsed = if s.range().is_some() {
                u8::try_from(v).ok().map(TuneValue::Percent)
            } else if s.is_curve() {
                String::try_from(v)
                    .ok()
                    .and_then(|c| Curve::parse(&c))
                    .map(TuneValue::Curve)
            } else {
                bool::try_from(v).ok().map(TuneValue::Switch)
            };
            if let Some(parsed) = parsed {
                t.values.insert(s, parsed);
            }
        }
        if let (Some(mode), Some(brightness)) = (byte("guide-mode"), byte("guide-brightness")) {
            t.guide = Some((mode, brightness));
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuned(pairs: &[(Setting, TuneValue)]) -> Tuning {
        Tuning {
            values: pairs.iter().copied().collect(),
            guide: None,
        }
    }

    #[test]
    fn defaults_match_the_interface() {
        for s in Setting::ALL {
            assert_eq!(Setting::from_key(s.key()), Some(s));
        }
        let t = Tuning::default();
        assert_eq!(t.get(Setting::LeftInner), TuneValue::Percent(0));
        assert_eq!(t.get(Setting::RightOuter), TuneValue::Percent(100));
        assert_eq!(t.get(Setting::Rumble), TuneValue::Percent(100));
        assert_eq!(t.get(Setting::LeftCurve), TuneValue::Curve(Curve::Linear));
        assert_eq!(
            t.get(Setting::LeftCurveStrength),
            TuneValue::Percent(100),
            "the full curve, as before there was a strength"
        );
        assert_eq!(t.get(Setting::RightInvertY), TuneValue::Switch(false));
        assert!(t.is_default());
        assert_eq!(
            Setting::LeftInner.parse_value("15 %"),
            Ok(TuneValue::Percent(15))
        );
        assert!(Setting::LeftOuter.parse_value("20").is_err());
        assert_eq!(
            Setting::RightCurve.parse_value("Smooth"),
            Ok(TuneValue::Curve(Curve::Smooth))
        );
        assert_eq!(
            Setting::LeftInvertY.parse_value("on"),
            Ok(TuneValue::Switch(true))
        );
    }

    #[test]
    fn steps_stay_in_bounds_and_apart() {
        let t = tuned(&[(Setting::LeftInner, TuneValue::Percent(48))]);
        assert_eq!(
            t.step(Setting::LeftInner, true, 5),
            Some(TuneValue::Percent(50))
        );
        assert_eq!(
            t.step(Setting::LeftInner, false, 50),
            Some(TuneValue::Percent(0))
        );
        let t = tuned(&[
            (Setting::LeftTriggerStart, TuneValue::Percent(50)),
            (Setting::LeftTriggerEnd, TuneValue::Percent(51)),
        ]);
        assert_eq!(t.step(Setting::LeftTriggerStart, true, 1), None);
        assert_eq!(t.step(Setting::LeftTriggerEnd, false, 1), None);
        assert_eq!(t.step(Setting::Rumble, true, 5), None);
        let t = Tuning::default();
        assert_eq!(
            t.step(Setting::LeftCurve, false, 1),
            Some(TuneValue::Curve(Curve::Aggressive))
        );
        assert_eq!(
            t.step(Setting::LeftInvertY, true, 1),
            Some(TuneValue::Switch(true))
        );
    }
}
