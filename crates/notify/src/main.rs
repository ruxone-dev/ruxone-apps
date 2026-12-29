// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxone-notify`: desktop notifications for the ruxone drivers, run as a
//! systemd user service. Follows `org.ruxone.Manager1` on the system bus
//! and sends `org.freedesktop.Notifications` on the session bus, whether or
//! not an app is open. Settings: `~/.config/ruxone/notify.toml`.

mod action;
mod rules;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use clap::Parser;
use ruxone_client::{Bus, Client, ClientError, Status, exit, wording};
use zbus::blocking::Connection;
use zbus::zvariant::Value;

use crate::rules::{Config, Kind, Note, Rules};

#[derive(Parser)]
#[command(
    name = "ruxone-notify",
    version,
    about = "Desktop notifications for the ruxone Xbox wireless receiver drivers"
)]
struct Cli {
    /// Follow the driver on the session bus (development).
    #[arg(long, conflicts_with = "address")]
    session: bool,
    /// Follow the driver on the bus at this address (tests).
    #[arg(long, hide = true)]
    address: Option<String>,
    /// Send notifications to the bus at this address instead of the
    /// session bus (tests).
    #[arg(long, hide = true)]
    notify_address: Option<String>,
    /// Settings file (default `$XDG_CONFIG_HOME/ruxone/notify.toml`).
    #[arg(long)]
    config: Option<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config = match load_config(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ruxone-notify: {e}");
            return ExitCode::from(exit::USAGE);
        }
    };
    let bus = if let Some(a) = &cli.address {
        Bus::Address(a.clone())
    } else if cli.session {
        Bus::Session
    } else {
        Bus::System
    };
    let client = match Client::connect(&bus) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ruxone-notify: {}", category(&e));
            return ExitCode::from(e.exit_code());
        }
    };
    // Delivery runs on its own thread: a slow or missing notification
    // server never holds up following the driver.
    let (tx, rx) = mpsc::channel();
    let address = cli.notify_address;
    if let Err(e) = std::thread::Builder::new()
        .name("ruxone-deliver".into())
        .spawn(move || {
            let mut desktop = Desktop::new(address);
            deliver(|note| desktop.notify(note), &rx);
        })
    {
        eprintln!("ruxone-notify: cannot start: {e}");
        return ExitCode::from(exit::ERROR);
    }
    let mut rules = Rules::new(config);
    loop {
        match client.watch() {
            Ok(mut watcher) => {
                // The state now: only lasting problems not yet reported.
                rules.resync();
                let start = ruxone_client::events::diff(None, watcher.current());
                let notes = rules.notes(&start, rules::clock_us(), Instant::now());
                send(&tx, offer_download(notes, watcher.current()));
                send(&tx, rules.battery(watcher.current(), Instant::now()));
                loop {
                    match watcher.next(Some(Duration::from_secs(1))) {
                        Ok(events) => {
                            let now = rules::clock_us();
                            let notes = rules.notes(&events, now, Instant::now());
                            send(&tx, offer_download(notes, watcher.current()));
                            send(&tx, rules.tick(now));
                            send(&tx, rules.battery(watcher.current(), Instant::now()));
                        }
                        Err(e) => {
                            eprintln!("ruxone-notify: {}; following again in 5 s", category(&e));
                            break;
                        }
                    }
                }
            }
            Err(ClientError::UnknownMajor(n)) => {
                eprintln!(
                    "ruxone-notify: the driver speaks interface version {n}; update ruxone-apps"
                );
                return ExitCode::from(exit::UNKNOWN_MAJOR);
            }
            Err(e) => eprintln!("ruxone-notify: {}; trying again in 5 s", category(&e)),
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Missing firmware that the service can install: the desktop app has the
/// download.
fn offer_download(mut notes: Vec<Note>, status: Option<&Status>) -> Vec<Note> {
    let can = status.is_some_and(|s| {
        s.receivers
            .iter()
            .any(|r| wording::can_install_firmware(s, r))
    });
    for n in &mut notes {
        n.download = can && n.kind == Kind::FirmwareMissing;
    }
    notes
}

/// A short, fixed description of an error for the log: no text from the
/// remote side (it could carry anything).
fn category(e: &ClientError) -> &'static str {
    match e {
        ClientError::NoService => "driver service not running",
        ClientError::UnknownMajor(_) => "unknown interface version",
        ClientError::NotAuthorized(_) => "not authorized",
        ClientError::NotFound(_) => "object gone",
        ClientError::NotReady(_) => "not ready",
        ClientError::NotSupported(_) => "not supported",
        ClientError::InvalidArgs(_) => "invalid arguments",
        ClientError::Bus(_) => "bus connection failed",
        ClientError::Failed(_) => "driver call failed",
    }
}

fn send(tx: &Sender<Note>, notes: Vec<Note>) {
    for n in notes {
        let _ = tx.send(n);
    }
}

fn config_path(given: Option<&std::path::Path>) -> Option<PathBuf> {
    if let Some(p) = given {
        return Some(p.to_owned());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("ruxone/notify.toml"))
}

/// The settings; defaults when the default file does not exist. A given
/// file must exist; a file that does not parse is an error either way.
/// Errors name the file and the problem, never the file's content.
fn load_config(given: Option<&std::path::Path>) -> Result<Config, String> {
    let Some(path) = config_path(given) else {
        return Ok(Config::default());
    };
    let config = match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str::<Config>(&text).map_err(|e| {
            let line = e
                .span()
                .map(|s| text[..s.start.min(text.len())].lines().count().max(1));
            let what = config_problem(e.message());
            match line {
                Some(l) => format!("{}, line {l}: {what}", path.display()),
                None => format!("{}: {what}", path.display()),
            }
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && given.is_none() => Config::default(),
        Err(e) => return Err(format!("{}: {}", path.display(), e.kind())),
    };
    config
        .validate()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(config)
}

/// The parser's message without the value it found (which could be
/// anything the user pasted): "invalid value, expected a boolean".
fn config_problem(message: &str) -> String {
    if message.starts_with("unknown field") {
        // Only the list of known keys, which helps fix it.
        return match message.rsplit_once(", expected ") {
            Some((_, known)) => format!("unknown setting; known: {}", known.trim()),
            None => "unknown setting".into(),
        };
    }
    // The last one: the value before it could hold the word too.
    if let Some((_, expected)) = message.rsplit_once("expected ") {
        return format!("invalid value, expected {}", expected.trim());
    }
    "the file is not valid TOML".into()
}

/// Notes that still matter later: delivered when the notification server
/// appears (at login it may start after us).
fn lasting(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::FirmwareMissing | Kind::DriverError | Kind::BatteryLow | Kind::BatteryCritical
    )
}

/// How long a lasting note is retried.
const KEEP: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_secs(5);

fn deliver(mut notify: impl FnMut(&Note) -> Result<(), &'static str>, rx: &Receiver<Note>) {
    let mut waiting: Vec<(Note, Instant)> = Vec::new();
    loop {
        let next = if waiting.is_empty() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(RETRY)
        };
        match next {
            Ok(note) => {
                // An older one still waiting must not replace it later.
                waiting.retain(|(n, _)| n.key() != note.key());
                if let Err(e) = notify(&note) {
                    eprintln!("ruxone-notify: cannot send {}: {e}", note.kind.as_str());
                    if lasting(note.kind) {
                        waiting.push((note, Instant::now()));
                    }
                    // The others would fail as well now.
                    continue;
                }
                eprintln!("ruxone-notify: sent {}", note.kind.as_str());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        waiting.retain(|(_, since)| since.elapsed() < KEEP);
        let mut still = Vec::new();
        for (note, since) in waiting.drain(..) {
            match notify(&note) {
                Ok(()) => eprintln!("ruxone-notify: sent {} (late)", note.kind.as_str()),
                Err(_) => still.push((note, since)),
            }
        }
        waiting = still;
    }
}

/// The notification server, connected on first use and again after it
/// went away.
struct Desktop {
    address: Option<String>,
    conn: Option<Connection>,
    /// The server instance (unique name) the replacement IDs belong to.
    server: String,
    /// The last notification by [`Note::key`], replaced by the next one so
    /// they do not pile up.
    last: HashMap<(&'static str, String), u32>,
    offers: action::Offers,
}

/// A notification server that does not answer within this holds nothing up.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

impl Desktop {
    fn new(address: Option<String>) -> Self {
        Self {
            address,
            conn: None,
            server: String::new(),
            last: HashMap::new(),
            offers: action::Offers::default(),
        }
    }

    fn connection(&mut self) -> Result<Connection, &'static str> {
        if let Some(c) = &self.conn {
            return Ok(c.clone());
        }
        let builder = match &self.address {
            Some(a) => zbus::blocking::connection::Builder::address(a.as_str()),
            None => zbus::blocking::connection::Builder::session(),
        }
        .map_err(|_| "no session bus")?;
        let conn = builder
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(|_| "no session bus")?;
        if self.offers.follow(&conn).is_err() {
            eprintln!("ruxone-notify: buttons on notifications will not work");
        }
        self.conn = Some(conn.clone());
        Ok(conn)
    }

    fn notify(&mut self, note: &Note) -> Result<(), &'static str> {
        let conn = self.connection()?;
        // Replacement IDs mean nothing to another server instance.
        let owner = zbus::blocking::fdo::DBusProxy::new(&conn)
            .ok()
            .and_then(|d| {
                d.get_name_owner(zbus::names::BusName::try_from(NOTIFICATIONS).ok()?)
                    .ok()
            })
            .map(|o| o.as_str().to_owned());
        let Some(owner) = owner else {
            return Err("no notification server");
        };
        if owner != self.server {
            self.server = owner;
            self.last.clear();
            self.offers.server(&self.server);
        }
        let (kind, about) = note.key();
        let key = (kind, about.to_owned());
        let replaces = self.last.get(&key).copied().unwrap_or(0);
        let download =
            note.download && action::server_has_buttons(&conn) && action::app_available(&conn);
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(note.urgency as u8));
        hints.insert("category", Value::from(category_hint(note.kind)));
        let reply = conn.call_method(
            Some(self.server.as_str()),
            NOTIFICATIONS_PATH,
            Some(NOTIFICATIONS),
            "Notify",
            &(
                "ruxone",
                replaces,
                "input-gaming",
                note.summary.as_str(),
                note.body.as_str(),
                if download {
                    action::DOWNLOAD.to_vec()
                } else {
                    Vec::new()
                },
                hints,
                -1_i32,
            ),
        );
        match reply {
            Ok(m) => {
                let id: u32 = m.body().deserialize().map_err(|_| "bad reply")?;
                self.last.insert(key, id);
                self.offers.set(id, download);
                Ok(())
            }
            // No answer in time. The bus is fine: a new connection would
            // leave this one behind with its thread for the buttons.
            Err(zbus::Error::InputOutput(e)) if e.kind() == std::io::ErrorKind::TimedOut => {
                Err("notification server does not answer")
            }
            Err(zbus::Error::InputOutput(_)) => {
                // The session bus went away: reconnect next time.
                self.conn = None;
                Err("session bus lost")
            }
            Err(_) => Err("notification server failed"),
        }
    }
}

fn category_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Paired | Kind::Connected => "device.added",
        Kind::ReceiverRemoved | Kind::Disconnected => "device.removed",
        Kind::FirmwareMissing | Kind::DriverError | Kind::AuthFailed | Kind::PairingTimeout => {
            "device.error"
        }
        Kind::BatteryLow | Kind::BatteryCritical => "device",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// One try for a note that just failed; the next ones come later. A note
    /// that arrives brings the ones waiting along.
    #[test]
    fn a_failed_note_waits_for_its_next_try() {
        let note = |kind, about: &str| Note {
            kind,
            summary: String::new(),
            body: String::new(),
            urgency: rules::Urgency::Normal,
            about: about.into(),
            download: false,
        };
        let (tx, rx) = mpsc::channel();
        for about in ["a", "b", "c"] {
            tx.send(note(Kind::BatteryLow, about)).unwrap();
        }
        drop(tx);
        let mut tried = String::new();
        deliver(
            |n| {
                tried.push_str(&n.about);
                if n.about == "c" || tried.contains('c') {
                    Ok(())
                } else {
                    Err("no notification server")
                }
            },
            &rx,
        );
        assert_eq!(tried, "abcab");
    }

    #[test]
    fn a_config_problem_does_not_repeat_what_was_typed() {
        for (text, told) in [
            ("paired = \"secret\"", "invalid value, expected a boolean"),
            (
                "paired = \"expected secret\"",
                "invalid value, expected a boolean",
            ),
            ("\"secret, expected secret\" = 1", "unknown setting"),
            ("paired = secret", "expected"),
            ("secret", "expected"),
        ] {
            let e = toml::from_str::<Config>(text).unwrap_err();
            let problem = config_problem(e.message());
            assert!(problem.contains(told), "{problem}");
            assert!(!problem.contains("secret"), "{problem}");
        }
    }
}
