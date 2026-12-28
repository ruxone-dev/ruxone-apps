// SPDX-License-Identifier: GPL-2.0-or-later
//! The times the apps offer for switching idle controllers off. The service
//! takes any minute up to [`IDLE_MAX_MINUTES`]; `ruxonectl idle` sets those.

pub use ruxone_ipc::idle::{IDLE_MAX_MINUTES, parse_minutes};

/// Minutes, 0 (never) last: it is the longest time.
const OFFERED: [u32; 8] = [5, 10, 15, 30, 60, 120, 240, 0];

const fn length(minutes: u32) -> u32 {
    if minutes == 0 { u32::MAX } else { minutes }
}

/// The times to choose from, `current` in its place among them.
pub fn choices(current: u32) -> Vec<u32> {
    let mut list = OFFERED.to_vec();
    if !list.contains(&current) {
        list.push(current);
        list.sort_by_key(|m| length(*m));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_set_elsewhere_has_its_place() {
        assert_eq!(choices(15), OFFERED);
        assert_eq!(choices(0), OFFERED);
        assert_eq!(choices(1), [1, 5, 10, 15, 30, 60, 120, 240, 0]);
        assert_eq!(choices(45), [5, 10, 15, 30, 45, 60, 120, 240, 0]);
        assert_eq!(
            choices(IDLE_MAX_MINUTES),
            [5, 10, 15, 30, 60, 120, 240, 1440, 0]
        );
    }
}
