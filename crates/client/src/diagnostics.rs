// SPDX-License-Identifier: GPL-2.0-or-later
//! Diagnostics export for bug reports: what the driver reports and the
//! event log, redacted. No MAC addresses (the interface has none), no
//! serial numbers (never exported by the driver), no controller IDs and no
//! names the user gave. The app keeps the event log and says which it is.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::{Controller, Event, Status, wording};

/// What an app knows when it exports.
#[derive(Clone, Debug)]
pub struct Diagnostics<'a> {
    /// The app and its version: "ruxone-tui 0.1.0".
    pub app: &'a str,
    /// Local time with its offset.
    pub created: &'a str,
    /// The driver's state, or why there is none in fixed words: the text of
    /// an error could carry anything.
    pub driver: Result<&'a Status, String>,
    /// Time and text of each event, oldest first, made from events that
    /// went through [`redact`].
    pub events: Vec<(&'a str, &'a str)>,
}

pub fn text(d: &Diagnostics<'_>) -> String {
    let mut t = String::new();
    let _ = writeln!(
        t,
        "ruxone diagnostics (redacted: no MAC addresses, serials, controller IDs or names)"
    );
    let _ = writeln!(t, "created: {}", d.created);
    let _ = writeln!(t, "app: {}", d.app);
    match &d.driver {
        Ok(s) if !s.driver_runs() => {
            // Not the text of a problem: it could carry anything.
            let state = match s.driver_problem {
                Some(_) => "cannot be read",
                None => "not running",
            };
            let _ = writeln!(t, "driver: {state}");
            without_receiver(&mut t, s);
        }
        Ok(s) => {
            if s.driver_problem.is_some() {
                let _ = writeln!(t, "driver: does not answer; its last state:");
            }
            let products: Vec<String> = s
                .supported_products
                .iter()
                .map(|p| format!("045e:{p:04x}"))
                .collect();
            let _ = writeln!(
                t,
                "driver: {} {}, interface {}, supports {}",
                s.backend,
                s.backend_version,
                s.interface_version,
                products.join(" ")
            );
            let _ = writeln!(
                t,
                "features: {}",
                match &s.features {
                    Some(list) if list.is_empty() => "none".into(),
                    Some(list) => list.join(" "),
                    None => "not listed by this driver".to_owned(),
                }
            );
            let _ = writeln!(
                t,
                "idle power-off: {}",
                match s.idle_power_off {
                    Some(0) => "never".into(),
                    Some(minutes) => format!("{minutes} min"),
                    None => "not reported by this driver".to_owned(),
                }
            );
            for (i, r) in s.receivers.iter().enumerate() {
                let _ = writeln!(
                    t,
                    "receiver {i}: {:04x}:{:04x} state={} detail={:?} channel={} pairing={} firmware={:?} sha256={}",
                    r.vendor_id,
                    r.product_id,
                    r.state,
                    without_paths(&r.state_detail),
                    r.channel,
                    r.pairing,
                    firmware_name(&r.firmware_name),
                    if r.firmware_sha256.is_empty() {
                        "-"
                    } else {
                        &r.firmware_sha256
                    },
                );
                for c in &r.controllers {
                    controller(&mut t, c);
                }
            }
            without_receiver(&mut t, s);
        }
        Err(why) => {
            let _ = writeln!(t, "driver: not reachable ({why})");
        }
    }
    let _ = writeln!(t, "events (oldest first):");
    for (time, event) in &d.events {
        let _ = writeln!(t, "  {time} {event}");
    }
    t
}

/// `ruxone-pads` and its controllers, if it runs.
fn without_receiver(t: &mut String, s: &Status) {
    let Some(p) = &s.pads else { return };
    let _ = writeln!(
        t,
        "without a receiver: {} {}, interface {}, kernel {}",
        p.backend,
        p.backend_version,
        p.interface_version,
        kernel().as_deref().unwrap_or("-"),
    );
    if p.stale {
        let _ = writeln!(t, "  does not answer; its last state:");
    }
    for c in &s.without_receiver {
        controller(t, c);
        let _ = writeln!(
            t,
            "    connection={} driver={} features={}",
            or_dash(&c.connection),
            or_dash(&c.driver),
            c.features.as_deref().unwrap_or_default().join(","),
        );
    }
}

/// The kernel's version: its own drivers have no other.
fn kernel() -> Option<String> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
    Some(release.trim().to_owned())
}

fn controller(t: &mut String, c: &Controller) {
    let _ = writeln!(
        t,
        "  controller: {:?} {:04x}:{:04x} fw={} hw={} authenticated={} state={} slot={} connected={} named={} id_stable={} input_device={}",
        c.model,
        c.vendor_id,
        c.product_id,
        or_dash(c.firmware()),
        or_dash(&c.hardware_version),
        match c.authenticated {
            Some(true) => "yes",
            Some(false) => "no",
            None => "-",
        },
        c.state,
        c.slot,
        wording::duration_since(c.connected_since, wording::now_us()),
        if c.name.is_empty() { "no" } else { "yes" },
        c.id_stable,
        if c.input_device.is_empty() {
            "no"
        } else {
            "yes"
        },
    );
}

fn or_dash(text: &str) -> &str {
    if text.is_empty() { "-" } else { text }
}

/// `$XDG_STATE_HOME/ruxone` (default `~/.local/state/ruxone`).
pub fn directory() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("ruxone"))
}

/// Write the export into `dir`, which is made if needed; the file's path.
/// `stamp` is the local time for its name.
pub fn write(dir: &Path, stamp: &str, d: &Diagnostics<'_>) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("diagnostics-{stamp}.txt"));
    std::fs::write(&path, text(d))?;
    Ok(path)
}

/// The event with user-given names and the controller ID removed.
pub fn redact(event: &Event) -> Event {
    let anon = |c: &Controller| Controller {
        name: String::new(),
        // Not the ID, only that there is one (it decides the wording).
        id: if c.id.is_empty() { "" } else { "(id)" }.into(),
        ..c.clone()
    };
    match event {
        Event::ControllerAdded { controller } => Event::ControllerAdded {
            controller: anon(controller),
        },
        Event::ControllerRemoved { controller } => Event::ControllerRemoved {
            controller: anon(controller),
        },
        Event::ControllerState {
            controller,
            previous,
        } => Event::ControllerState {
            controller: anon(controller),
            previous: previous.clone(),
        },
        Event::ControllerIdentified { controller } => Event::ControllerIdentified {
            controller: anon(controller),
        },
        Event::ControllerRenamed { controller, .. } => Event::ControllerRenamed {
            controller: Controller {
                name: "(name)".into(),
                ..anon(controller)
            },
            previous: String::new(),
        },
        Event::Paired {
            receiver,
            controller,
        } => Event::Paired {
            receiver: receiver.clone(),
            controller: anon(controller),
        },
        Event::ReceiverState {
            receiver,
            state,
            previous,
            detail,
            channel,
        } => Event::ReceiverState {
            receiver: receiver.clone(),
            state: state.clone(),
            previous: previous.clone(),
            detail: without_paths(detail),
            channel: *channel,
        },
        other => other.clone(),
    }
}

/// Where the system keeps its files: no one's name in it.
const SYSTEM: [&str; 3] = ["/usr/", "/sys/", "/dev/"];

/// A driver's text without paths outside the system folders. It names the
/// firmware file it was given, which may lie in someone's home.
fn without_paths(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(slash) = rest.find('/') {
        let start = rest[..slash]
            .rfind(|c: char| c.is_whitespace() || "\"'(".contains(c))
            .map_or(0, |i| i + 1);
        let path = &rest[start..];
        // A name may have spaces; the reason follows after a colon.
        let system = SYSTEM.iter().any(|s| path.starts_with(s)) && !path.contains("/../");
        let end = if system {
            path.find(char::is_whitespace)
        } else {
            path.find(": ")
        }
        .unwrap_or(path.len());
        out.push_str(&rest[..start]);
        out.push_str(if system { &path[..end] } else { "(path)" });
        rest = &path[end..];
    }
    out + rest
}

/// The name of a firmware file as Microsoft or the fetcher gives it; any
/// other was chosen by a person.
fn firmware_name(name: &str) -> &str {
    let known = ["xone_dongle_", "FW_ACC_"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .and_then(|n| n.strip_suffix(".bin"))
            .is_some_and(|n| n.len() <= 4 && n.chars().all(|c| c.is_ascii_alphanumeric()))
    });
    if known || name.is_empty() {
        name
    } else {
        "(custom)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Receiver;

    #[test]
    fn paths_go_but_the_reason_stays() {
        for (text, shown) in [
            ("", ""),
            ("permission denied", "permission denied"),
            (
                "/home/lea/my files/fw.bin: No such file (os error 2)",
                "(path): No such file (os error 2)",
            ),
            ("cannot read lea/fw.bin", "cannot read (path)"),
            (
                "/usr/lib/firmware/xone_dongle_02fe.bin: denied, see /home/lea",
                "/usr/lib/firmware/xone_dongle_02fe.bin: denied, see (path)",
            ),
            ("/usr/../home/lea/fw.bin: gone", "(path): gone"),
        ] {
            assert_eq!(without_paths(text), shown);
        }
    }

    #[test]
    fn versions_and_authentication_are_exported() {
        let line = |c: Controller| {
            let status = Status {
                receivers: vec![Receiver {
                    controllers: vec![c],
                    ..Receiver::default()
                }],
                ..Status::default()
            };
            text(&Diagnostics {
                app: "test",
                created: "now",
                driver: Ok(&status),
                events: Vec::new(),
            })
        };
        let t = line(Controller {
            firmware_version: "5.23".into(),
            firmware_version_full: "5.23.6.0".into(),
            hardware_version: "5.1.0.0".into(),
            authenticated: Some(false),
            ..Controller::default()
        });
        assert!(
            t.contains("fw=5.23.6.0 hw=5.1.0.0 authenticated=no "),
            "{t}"
        );
        let t = line(Controller::default());
        assert!(t.contains("fw=- hw=- authenticated=- "), "{t}");
    }

    #[test]
    fn a_chosen_firmware_file_is_not_named() {
        let receiver = Receiver {
            state: "no-firmware".into(),
            state_detail: "/home/lea/lea.bin: denied".into(),
            firmware_name: "lea.bin".into(),
            ..Receiver::default()
        };
        let event = redact(&Event::ReceiverState {
            receiver: "receiver0".into(),
            state: receiver.state.clone(),
            previous: String::new(),
            detail: receiver.state_detail.clone(),
            channel: 0,
        });
        let event = wording::event_text(&event);
        let status = Status {
            receivers: vec![receiver],
            ..Status::default()
        };
        let t = text(&Diagnostics {
            app: "test",
            created: "now",
            driver: Ok(&status),
            events: vec![("10:00:00", &event)],
        });
        assert!(!t.contains("lea"), "{t}");
        assert!(t.contains("idle power-off: not reported by this driver\n"));
        assert!(t.contains("(path): denied"), "{t}");
        assert!(t.contains("(custom)"), "{t}");
        for name in ["", "xone_dongle_02fe.bin", "FW_ACC_00U.bin"] {
            assert_eq!(firmware_name(name), name);
        }
    }
}
