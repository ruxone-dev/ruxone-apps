// SPDX-License-Identifier: GPL-2.0-or-later
//! The buttons that can be remapped, as `ButtonMap` names them (ruxone-us
//! `docs/dbus.md`), and what the apps call them.

/// Buttons in the order the apps show them, with their labels.
pub const REMAP: &[(&str, &str)] = &[
    ("a", "A"),
    ("b", "B"),
    ("x", "X"),
    ("y", "Y"),
    ("lb", "LB"),
    ("rb", "RB"),
    ("view", "View"),
    ("menu", "Menu"),
    ("guide", "Guide"),
    ("ls", "Left stick press"),
    ("rs", "Right stick press"),
    ("share", "Share"),
    ("up", "D-pad up"),
    ("down", "D-pad down"),
    ("left", "D-pad left"),
    ("right", "D-pad right"),
    ("p1", "P1 (Elite)"),
    ("p2", "P2 (Elite)"),
    ("p3", "P3 (Elite)"),
    ("p4", "P4 (Elite)"),
];

/// The paddles in [`REMAP`]: rows only for Elite controllers.
pub const PADDLES: [&str; 4] = ["p1", "p2", "p3", "p4"];
