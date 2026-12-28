// SPDX-License-Identifier: GPL-2.0-or-later
//! What a controller drawing shows: the named parts
//! that are lit and where the sticks are, from live input. The TUI and the
//! GUI draw it each in their own way.

use std::collections::BTreeSet;

use crate::input::{
    ABS_HAT0X, ABS_HAT0Y, ABS_RX, ABS_RY, ABS_RZ, ABS_X, ABS_Y, ABS_Z, Axis, BTN_A, BTN_B,
    BTN_GRIPL, BTN_GRIPL2, BTN_GRIPR, BTN_GRIPR2, BTN_MODE, BTN_SELECT, BTN_START, BTN_THUMBL,
    BTN_THUMBR, BTN_TL, BTN_TR, BTN_X, BTN_Y, InputView, KEY_RECORD,
};

/// Parts of the drawing.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Part {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Ls,
    Rs,
    Up,
    Down,
    Left,
    Right,
    Dpad,
    View,
    Menu,
    Guide,
    Share,
    /// Elite paddles (the remap names p1 to p4).
    P1,
    P2,
    P3,
    P4,
}

/// The Elite paddles, as the remap names them.
pub const PADDLES: [(Part, u16); 4] = [
    (Part::P1, BTN_GRIPR),
    (Part::P2, BTN_GRIPR2),
    (Part::P3, BTN_GRIPL),
    (Part::P4, BTN_GRIPL2),
];

/// What the drawing shows: lit parts and stick positions (−1 … 1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose {
    pub lit: BTreeSet<Part>,
    pub left: (f64, f64),
    pub right: (f64, f64),
    /// Trigger pulls, 0 … 1.
    pub triggers: (f64, f64),
    /// Series X|S: Share button. Xbox One hides it.
    pub share: bool,
    /// Elite controllers: the paddles P1 to P4.
    pub elite: bool,
}

/// A trigger counts as pressed past this pull.
const TRIGGER_LIT: f64 = 0.2;

impl Pose {
    /// The resting drawing of a controller model.
    pub fn idle(model: &str) -> Self {
        Self {
            share: !model.contains("One"),
            elite: model.contains("Elite"),
            ..Self::default()
        }
    }

    /// The drawing for live input from the controller's evdev node.
    pub fn from_input(v: &InputView, model: &str) -> Self {
        let mut p = Self::idle(model);
        if v.has.contains(&KEY_RECORD) {
            p.share = true;
        }
        if PADDLES.iter().any(|(_, code)| v.has.contains(code)) {
            p.elite = true;
        }
        for (part, code) in PADDLES {
            if v.pressed.contains(&code) {
                p.lit.insert(part);
            }
        }
        for (code, part) in [
            (BTN_A, Part::A),
            (BTN_B, Part::B),
            (BTN_X, Part::X),
            (BTN_Y, Part::Y),
            (BTN_TL, Part::Lb),
            (BTN_TR, Part::Rb),
            (BTN_SELECT, Part::View),
            (BTN_START, Part::Menu),
            (BTN_MODE, Part::Guide),
            (BTN_THUMBL, Part::Ls),
            (BTN_THUMBR, Part::Rs),
            (KEY_RECORD, Part::Share),
        ] {
            if v.pressed.contains(&code) {
                p.lit.insert(part);
            }
        }
        let axis = |code| v.axes.get(&code).copied();
        let pull = |code| axis(code).as_ref().map_or(0.0, Axis::fraction);
        p.triggers = (pull(ABS_Z), pull(ABS_RZ));
        for (v, part) in [(p.triggers.0, Part::Lt), (p.triggers.1, Part::Rt)] {
            if v > TRIGGER_LIT {
                p.lit.insert(part);
            }
        }
        let hat = |code| axis(code).map_or(0, |a| a.value.signum());
        for (on, part) in [
            (hat(ABS_HAT0Y) < 0, Part::Up),
            (hat(ABS_HAT0Y) > 0, Part::Down),
            (hat(ABS_HAT0X) < 0, Part::Left),
            (hat(ABS_HAT0X) > 0, Part::Right),
        ] {
            if on {
                p.lit.insert(part);
                p.lit.insert(Part::Dpad);
            }
        }
        let n = |code| axis(code).as_ref().map_or(0.0, Axis::normalized);
        p.left = (n(ABS_X), n(ABS_Y));
        p.right = (n(ABS_RX), n(ABS_RY));
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_lights_parts_and_moves_sticks() {
        let mut v = InputView::default();
        v.pressed.insert(BTN_A);
        let ax = |value| Axis {
            value,
            min: -100,
            max: 100,
        };
        v.axes.insert(ABS_HAT0X, ax(-1));
        v.axes.insert(
            ABS_Z,
            Axis {
                value: 600,
                min: 0,
                max: 1023,
            },
        );
        v.axes.insert(ABS_X, ax(100));
        let pose = Pose::from_input(&v, "Xbox One");
        assert!(pose.lit.contains(&Part::A));
        assert!(pose.lit.contains(&Part::Left) && pose.lit.contains(&Part::Dpad));
        assert!(pose.lit.contains(&Part::Lt) && !pose.lit.contains(&Part::Rt));
        assert!((pose.left.0 - 1.0).abs() < 1e-9);
        assert!(pose.triggers.0 > 0.5 && !pose.share && !pose.elite);
        v.has.insert(BTN_GRIPL);
        v.pressed.insert(BTN_GRIPL);
        let pose = Pose::from_input(&v, "Xbox One");
        assert!(pose.elite && pose.lit.contains(&Part::P3));
        assert!(Pose::idle("Xbox Elite Series 2").elite);
    }
}
