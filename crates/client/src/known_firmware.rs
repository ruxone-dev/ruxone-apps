// SPDX-License-Identifier: GPL-2.0-or-later
//! Controller firmware versions known to exist, to say when a controller
//! has an older one. The list ships with the apps and nobody is asked, so
//! it goes stale: it can show that a newer version exists, never that a
//! controller is up to date.
//!
//! To add or raise an entry, name its source and the day it was checked. A
//! model without a source stays out.

use crate::model::Controller;

/// The newest version known for one model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Known {
    pub vendor_id: u16,
    pub product_id: u16,
    pub version: [u16; 4],
    /// The day it was checked, `YYYY-MM-DD`.
    pub checked: &'static str,
}

const KNOWN: &[Known] = &[
    // Xbox One S controller. One of our test controllers reports it.
    Known {
        vendor_id: 0x045e,
        product_id: 0x02ea,
        version: [5, 23, 6, 0],
        checked: "2026-12-23",
    },
    // Xbox Series X|S controller. Microsoft's update package for it is named
    // MERL_045E_0B12_v_5_23_6_0 (https://xboxctl.bb441db.dev/protocol/), and
    // one of our test controllers reports it.
    Known {
        vendor_id: 0x045e,
        product_id: 0x0b12,
        version: [5, 23, 6, 0],
        checked: "2026-12-24",
    },
];

impl Known {
    /// The version as controllers' versions are written: `5.23.6.0`.
    pub fn text(&self) -> String {
        self.version.map(|n| n.to_string()).join(".")
    }
}

/// The newest version known for this controller, if its own is older.
pub fn newer(c: &Controller) -> Option<&'static Known> {
    newer_in(KNOWN, c)
}

fn newer_in<'a>(known: &'a [Known], c: &Controller) -> Option<&'a Known> {
    let own = numbers(c.firmware())?;
    known
        .iter()
        .find(|k| (k.vendor_id, k.product_id) == (c.vendor_id, c.product_id))
        // Only the numbers the controller's version has: 5.23 may be any
        // 5.23.x, and so is not older than 5.23.6.0.
        .filter(|k| own.as_slice() < &k.version[..own.len()])
}

/// The two to four numbers of a version; `None` for anything else.
fn numbers(text: &str) -> Option<Vec<u16>> {
    let numbers: Vec<u16> = text
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    (2..=4).contains(&numbers.len()).then_some(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &[Known] = &[Known {
        vendor_id: 0x045e,
        product_id: 0x0b12,
        version: [5, 23, 6, 0],
        checked: "2026-12-24",
    }];

    fn pad(product_id: u16, short: &str, full: &str) -> Controller {
        Controller {
            vendor_id: 0x045e,
            product_id,
            firmware_version: short.into(),
            firmware_version_full: full.into(),
            ..Controller::default()
        }
    }

    #[test]
    fn only_an_older_version_is_told() {
        for (short, full, older) in [
            ("5.23", "5.23.5.0", true),
            ("5.23", "5.23.5", true),
            ("5.9", "5.9.2709.0", true),
            ("4.99", "4.99.9.9", true),
            ("5.23", "5.23.6.0", false),
            ("5.23", "5.23.6", false),
            ("5.23", "5.23.6.1", false),
            ("5.24", "5.24.0.0", false),
            ("6.0", "6.0.0.0", false),
            // An older service: two numbers can be enough.
            ("5.17", "", true),
            ("5.23", "", false),
            // Not known, or not a version.
            ("", "", false),
            ("5", "", false),
            ("5.23", "5.23.x.0", false),
            ("5.23", "5.1.2.3.4", false),
        ] {
            let c = pad(0x0b12, short, full);
            assert_eq!(newer_in(TABLE, &c).is_some(), older, "{short} {full}");
        }
    }

    #[test]
    fn a_model_without_an_entry_is_left_alone() {
        assert_eq!(newer_in(TABLE, &pad(0x0b00, "1.0", "1.0.0.0")), None);
        let mut other = pad(0x0b12, "1.0", "1.0.0.0");
        other.vendor_id = 0x1234;
        assert_eq!(newer_in(TABLE, &other), None);
    }

    #[test]
    fn the_table_has_one_dated_entry_for_each_model() {
        for (i, k) in KNOWN.iter().enumerate() {
            let model = (k.vendor_id, k.product_id);
            let again = |o: &Known| (o.vendor_id, o.product_id) == model;
            assert!(!KNOWN[i + 1..].iter().any(again), "{model:04x?} twice");
            assert_eq!(k.checked.len(), "YYYY-MM-DD".len());
        }
    }
}
