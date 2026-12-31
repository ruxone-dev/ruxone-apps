// SPDX-License-Identifier: GPL-2.0-or-later
//! Find a controller by what the user typed: its name or its stable ID
//! (full, or a unique prefix of at least 4 digits), or, for harmless
//! commands, the start of its name. Never by slot: slots swap between
//! sessions (docs/dbus.md).

use crate::error::ClientError;
use crate::model::{Controller, Status};
use crate::wording;

/// Shortest ID prefix accepted.
pub const MIN_ID_PREFIX: usize = 4;

/// Order: exact ID, exact name, name ignoring case, ID prefix, name
/// prefix ignoring case. Each step must match exactly one controller;
/// several matches are an error that lists them.
pub fn find_controller<'a>(status: &'a Status, query: &str) -> Result<&'a Controller, ClientError> {
    find(status, query, true)
}

/// As [`find_controller`] without name prefixes, for commands that act on
/// the controller (disconnect): "Cou" must not turn off "Courtney" because
/// "Couch" has already left.
pub fn find_controller_exact<'a>(
    status: &'a Status,
    query: &str,
) -> Result<&'a Controller, ClientError> {
    find(status, query, false)
}

fn find<'a>(status: &'a Status, query: &str, prefix: bool) -> Result<&'a Controller, ClientError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(ClientError::NotFound("no controller given".into()));
    }
    let all: Vec<&Controller> = status.controllers().collect();
    let lower = query.to_lowercase();
    let steps: [&dyn Fn(&Controller) -> bool; 5] = [
        &|c| !c.id.is_empty() && c.id == lower,
        &|c| !c.name.is_empty() && c.name == query,
        &|c| !c.name.is_empty() && c.name.to_lowercase() == lower,
        &|c| {
            query.len() >= MIN_ID_PREFIX
                && query.bytes().all(|b| b.is_ascii_hexdigit())
                && c.id.starts_with(&lower)
        },
        &|c| prefix && !c.name.is_empty() && c.name.to_lowercase().starts_with(&lower),
    ];
    for step in steps {
        let hits: Vec<&Controller> = all.iter().copied().filter(|c| step(c)).collect();
        match hits.as_slice() {
            [] => {}
            [one] => return Ok(one),
            // One model without serial numbers.
            [first, rest @ ..] if rest.iter().all(|c| c.id == first.id) => {
                return Err(ClientError::NotFound(format!(
                    "{} controllers \"{query}\" have no serial number and cannot be told apart; \
                     unplug all but one. They share their settings",
                    hits.len()
                )));
            }
            many => {
                let names: Vec<String> = many
                    .iter()
                    .map(|c| format!("{} ({})", wording::controller_label(c), c.short_id()))
                    .collect();
                return Err(ClientError::NotFound(format!(
                    "\"{query}\" matches several controllers: {}; give the full name or more of the ID",
                    names.join(", ")
                )));
            }
        }
    }
    // Labels only: the error may end up in a log, IDs stay out of it.
    let known: Vec<String> = all.iter().map(|c| wording::controller_title(c)).collect();
    Err(ClientError::NotFound(if known.is_empty() {
        format!("no controller \"{query}\": none connected")
    } else {
        format!(
            "no controller \"{query}\"; connected: {}. One without a name goes by its ID, which \
             `ruxonectl list` shows",
            known.join(", ")
        )
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::model::Receiver;

    fn pad(n: u64, id: &str, name: &str) -> Controller {
        Controller {
            path: format!("/c{n}"),
            id: id.into(),
            id_stable: true,
            name: name.into(),
            model: "Xbox One controller".into(),
            slot: n as u8,
            ..Controller::default()
        }
    }

    fn status() -> Status {
        Status {
            receivers: vec![Receiver {
                controllers: vec![
                    pad(1, &format!("1234abcd{}", "0".repeat(24)), "Couch"),
                    pad(2, &format!("1234ffff{}", "0".repeat(24)), "couch"),
                    pad(3, &format!("9999{}", "1".repeat(28)), ""),
                    pad(4, "", "Desk"),
                ],
                ..Receiver::default()
            }],
            ..Status::default()
        }
    }

    #[test]
    fn by_id_name_and_prefix() {
        let s = status();
        let full = format!("1234ABCD{}", "0".repeat(24));
        assert_eq!(find_controller(&s, &full).unwrap().path, "/c1");
        assert_eq!(find_controller(&s, "Couch").unwrap().path, "/c1");
        assert_eq!(find_controller(&s, "couch").unwrap().path, "/c2");
        assert_eq!(find_controller(&s, "desk").unwrap().path, "/c4");
        assert_eq!(find_controller(&s, "9999").unwrap().path, "/c3");
        assert_eq!(find_controller(&s, "1234ab").unwrap().path, "/c1");
        assert_eq!(find_controller(&s, "de").unwrap().path, "/c4");
        assert!(find_controller(&s, "cou").is_err()); // two name prefixes
        assert!(find_controller_exact(&s, "de").is_err());
        assert_eq!(find_controller_exact(&s, "desk").unwrap().path, "/c4");
    }

    #[test]
    fn ambiguous_short_and_slot_refused() {
        let s = status();
        let e = find_controller(&s, "1234").unwrap_err();
        assert!(e.to_string().contains("several"), "{e}");
        assert_eq!(e.exit_code(), ruxone_ipc::exit::NOT_FOUND);
        assert!(find_controller(&s, "COUCH").is_err()); // two case-insensitive hits
        assert!(find_controller(&s, "999").is_err()); // prefix too short
        assert!(find_controller(&s, "1").is_err()); // a slot is not an address
        assert!(find_controller(&s, " ").is_err());
    }
}
