// SPDX-License-Identifier: GPL-2.0-or-later
//! Which events become desktop notifications. Pure, so it is tested
//! without a desktop.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ruxone_client::pairing;
use ruxone_client::wording::{self, BatteryAlarm, now_us};
use ruxone_client::{Controller, ControllerState, Event, ReceiverState, Status};
use serde::Deserialize;

/// `~/.config/ruxone/notify.toml`. Missing keys keep their default.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub paired: bool,
    pub pairing_timeout: bool,
    pub receiver_removed: bool,
    pub firmware_missing: bool,
    pub driver_error: bool,
    /// Off by default: the controller's own light already says it.
    pub connected: bool,
    pub disconnected: bool,
    pub auth_failed: bool,
    pub battery_low: bool,
    /// Only a driver that tells critical from low causes it; none does yet.
    pub battery_critical: bool,
    /// At most one driver-error notification per this many minutes.
    pub driver_error_interval_minutes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            paired: true,
            pairing_timeout: true,
            receiver_removed: true,
            firmware_missing: true,
            driver_error: true,
            connected: false,
            disconnected: false,
            auth_failed: true,
            battery_low: true,
            battery_critical: true,
            driver_error_interval_minutes: 10,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Paired,
    PairingTimeout,
    ReceiverRemoved,
    FirmwareMissing,
    DriverError,
    Connected,
    Disconnected,
    AuthFailed,
    BatteryLow,
    BatteryCritical,
}

impl Kind {
    /// For the log (no names in it).
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Paired => "paired",
            Kind::PairingTimeout => "pairing-timeout",
            Kind::ReceiverRemoved => "receiver-removed",
            Kind::FirmwareMissing => "firmware-missing",
            Kind::DriverError => "driver-error",
            Kind::Connected => "connected",
            Kind::Disconnected => "disconnected",
            Kind::AuthFailed => "auth-failed",
            Kind::BatteryLow => "battery-low",
            Kind::BatteryCritical => "battery-critical",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Urgency {
    Low = 0,
    Normal = 1,
    Critical = 2,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub kind: Kind,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    /// The controller a battery note is about, so that those of two do not
    /// replace each other. It may hold the ID: never for the log.
    pub about: String,
    /// Offer to open the desktop app at the firmware download.
    pub download: bool,
}

impl Note {
    /// A note replaces the last one with the same key on the desktop. The
    /// battery notes of one controller share theirs.
    pub fn key(&self) -> (&'static str, &str) {
        let kind = match self.kind {
            Kind::BatteryLow | Kind::BatteryCritical => "battery",
            other => other.as_str(),
        };
        (kind, &self.about)
    }
}

fn note(kind: Kind, summary: String, body: &str, urgency: Urgency) -> Note {
    Note {
        kind,
        summary,
        body: body.to_owned(),
        urgency,
        about: String::new(),
        download: false,
    }
}

/// Turns events into notes, remembering what it needs across calls.
#[derive(Debug, Default)]
pub struct Rules {
    pub config: Config,
    /// When each receiver's open pairing window was due to close (µs
    /// since epoch), by receiver name.
    pairing_ends_at: HashMap<String, u64>,
    /// Receivers whose current window saw a `Paired`.
    paired_in_window: std::collections::HashSet<String>,
    /// Per receiver, when its window closed at about its end (µs): a
    /// timeout, unless its `Paired` follows within [`ASSOCIATE_US`] (a
    /// request answered at the last moment closes the window too).
    timeout_pending: HashMap<String, u64>,
    /// Each receiver's state last seen, by name, kept across reconnects of
    /// the bus so a lasting problem is not reported again.
    receiver_state: HashMap<String, String>,
    /// Whether each receiver of the running service is plugged in.
    plugged: HashMap<String, bool>,
    last_driver_error: Option<Instant>,
    /// Batteries of the connected controllers, by service instance and
    /// object path.
    batteries: HashMap<(String, String), Battery>,
    /// The last battery note of each controller, by its ID (its path while
    /// it has none), kept while it is away.
    battery_told: HashMap<String, (BatteryAlarm, Instant)>,
    /// The first batch is the state at start: only lasting problems
    /// (firmware missing, driver error) are reported from it.
    started: bool,
}

/// One controller's battery, as [`Rules::battery`] follows it.
#[derive(Debug)]
struct Battery {
    since: Instant,
    /// What was last seen of it, told or not; `None` when it is fine.
    alarm: Option<BatteryAlarm>,
}

/// The same battery note about one controller comes at most this often: the
/// level of a battery at the edge goes up and down, and a controller may
/// reconnect.
pub const BATTERY_AGAIN: Duration = Duration::from_secs(3600);
/// How long a battery note waits for the ID, and with it the name, of a
/// controller that just connected.
const BATTERY_ID_WAIT: Duration = Duration::from_secs(5);

/// How long after a close at the deadline a `Paired` may still follow.
pub const ASSOCIATE_US: u64 = pairing::ASSOCIATE.as_secs() * 1_000_000;
/// The shortest allowed driver-error interval (design: at most one per
/// 10 minutes).
pub const DRIVER_ERROR_MIN_MINUTES: u64 = 10;

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.driver_error_interval_minutes < DRIVER_ERROR_MIN_MINUTES {
            return Err(format!(
                "driver_error_interval_minutes must be at least {DRIVER_ERROR_MIN_MINUTES}"
            ));
        }
        Ok(())
    }
}

impl Rules {
    /// A new watcher: its first batch is the state at that moment again.
    pub fn resync(&mut self) {
        self.started = false;
    }

    /// Timers only (call about once a second): a pairing timeout that was
    /// waiting for a late `Paired`.
    pub fn tick(&mut self, now_us: u64) -> Vec<Note> {
        let due: Vec<String> = self
            .timeout_pending
            .iter()
            .filter(|(_, at)| now_us >= at.saturating_add(ASSOCIATE_US))
            .map(|(receiver, _)| receiver.clone())
            .collect();
        due.iter()
            .map(|receiver| {
                self.timeout_pending.remove(receiver);
                Note {
                    kind: Kind::PairingTimeout,
                    summary: "No controller found".into(),
                    body: "Pairing timed out. Press the pair button on the controller \
                           while pairing is on, then try again."
                        .into(),
                    urgency: Urgency::Normal,
                    about: String::new(),
                    download: false,
                }
            })
            .collect()
    }

    pub fn new(config: Config) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// Notes for one batch of events (`now_us` µs since the epoch, `now`
    /// for the rate limit).
    pub fn notes(&mut self, events: &[Event], now_us: u64, now: Instant) -> Vec<Note> {
        let first = !self.started;
        self.started = true;
        let mut notes = Vec::new();
        for e in events.iter().filter(|e| !only_moved(e, events)) {
            if let Some(n) = self.note(e, first, now_us, now) {
                notes.push(n);
            }
        }
        notes
    }

    fn note(&mut self, e: &Event, first: bool, now_us: u64, now: Instant) -> Option<Note> {
        match e {
            Event::ServiceStarted { .. } => self.plugged.clear(),
            Event::ReceiverState {
                receiver, state, ..
            } => {
                self.plugged.insert(receiver.clone(), state != "absent");
            }
            _ => {}
        }
        let c = &self.config;
        match e {
            Event::PairingStarted { receiver, ends_at } => {
                self.pairing_ends_at.insert(receiver.clone(), *ends_at);
                self.paired_in_window.remove(receiver);
                self.timeout_pending.remove(receiver);
                None
            }
            Event::Paired {
                receiver,
                controller,
            } => {
                self.paired_in_window.insert(receiver.clone());
                self.timeout_pending.remove(receiver);
                c.paired.then(|| {
                    note(
                        Kind::Paired,
                        format!("{} paired", wording::controller_name_or_model(controller)),
                        "",
                        Urgency::Normal,
                    )
                })
            }
            Event::PairingStopped { receiver } => {
                let ends = self.pairing_ends_at.remove(receiver).unwrap_or_default();
                // Closed at about its scheduled end without a pairing: a
                // timeout, decided in `tick` once no late `Paired` came.
                // An earlier close is an answered pair request or a stop.
                let at_end = ends != 0 && now_us + 1_000_000 >= ends;
                if at_end && !self.paired_in_window.contains(receiver) && c.pairing_timeout {
                    self.timeout_pending.insert(receiver.clone(), now_us);
                }
                None
            }
            Event::ReceiverState {
                receiver,
                state,
                previous,
                ..
            } => self.receiver_note(receiver, state, previous, first, now),
            // The service goes with the last receiver: no problem of its own.
            Event::ServiceStopped if self.no_receiver_left() => None,
            Event::ServiceStopped => self.driver_error(
                "Controller driver stopped",
                "Controllers without a cable stop working until it runs again. If you unplugged \
                 the Xbox Wireless Adapter, this is normal.",
                now,
            ),
            // A controller may first appear already connected or failed.
            Event::ControllerState { controller, .. } | Event::ControllerAdded { controller }
                if !first =>
            {
                self.controller_note(controller)
            }
            // Only a controller that was connected is announced as gone.
            Event::ControllerRemoved { controller }
                if !first && controller.state() == Some(ControllerState::Connected) =>
            {
                c.disconnected.then(|| {
                    note(
                        Kind::Disconnected,
                        format!(
                            "{} disconnected",
                            wording::controller_name_or_model(controller)
                        ),
                        "",
                        Urgency::Low,
                    )
                })
            }
            _ => None,
        }
    }

    /// Every receiver seen was unplugged.
    fn no_receiver_left(&self) -> bool {
        !self.plugged.is_empty() && !self.plugged.values().any(|p| *p)
    }

    fn receiver_note(
        &mut self,
        receiver: &str,
        state: &str,
        previous: &str,
        first: bool,
        now: Instant,
    ) -> Option<Note> {
        let before = self
            .receiver_state
            .insert(receiver.to_owned(), state.to_owned())
            .unwrap_or_default();
        if before == state {
            return None;
        }
        let c = &self.config;
        match ReceiverState::parse(state) {
            Some(ReceiverState::Absent)
                if !first && !previous.is_empty() && previous != "absent" =>
            {
                c.receiver_removed.then(|| {
                    note(
                        Kind::ReceiverRemoved,
                        "Xbox Wireless Adapter removed".into(),
                        "Plug it in again to use controllers without a cable.",
                        Urgency::Normal,
                    )
                })
            }
            Some(ReceiverState::NoFirmware) => c.firmware_missing.then(|| {
                note(
                    Kind::FirmwareMissing,
                    "The receiver needs firmware".into(),
                    "Microsoft's firmware for the Xbox Wireless Adapter is \
                     missing. Download it in ruxone Controllers or with the \
                     driver's firmware fetcher.",
                    Urgency::Normal,
                )
            }),
            Some(ReceiverState::Error) => self.driver_error(
                "Receiver stopped responding",
                "The driver is restarting it.",
                now,
            ),
            _ => None,
        }
    }

    /// A controller that connected or failed to.
    fn controller_note(&self, controller: &Controller) -> Option<Note> {
        let c = &self.config;
        match controller.state() {
            Some(ControllerState::Failed) => c.auth_failed.then(|| {
                note(
                    Kind::AuthFailed,
                    format!(
                        "{} could not connect",
                        wording::controller_name_or_model(controller)
                    ),
                    "Authentication failed. Turn the controller off and on again.",
                    Urgency::Normal,
                )
            }),
            Some(ControllerState::Connected) => c.connected.then(|| {
                note(
                    Kind::Connected,
                    format!(
                        "{} connected",
                        wording::controller_name_or_model(controller)
                    ),
                    "",
                    Urgency::Low,
                )
            }),
            _ => None,
        }
    }

    fn driver_error(&mut self, summary: &str, body: &str, now: Instant) -> Option<Note> {
        if !self.config.driver_error {
            return None;
        }
        let minutes = self
            .config
            .driver_error_interval_minutes
            .max(DRIVER_ERROR_MIN_MINUTES);
        let interval = Duration::from_secs(minutes.saturating_mul(60));
        if self
            .last_driver_error
            .is_some_and(|at| now.duration_since(at) < interval)
        {
            return None;
        }
        self.last_driver_error = Some(now);
        Some(Note {
            kind: Kind::DriverError,
            summary: summary.into(),
            body: body.into(),
            urgency: Urgency::Normal,
            about: String::new(),
            download: false,
        })
    }

    /// Notes about the batteries in `status` (`None`: no service). Call it
    /// after every read and about once a second. A low battery is told also
    /// at start: it is a lasting problem.
    pub fn battery(&mut self, status: Option<&Status>, now: Instant) -> Vec<Note> {
        let connected: Vec<&Controller> = status
            .into_iter()
            .flat_map(Status::controllers)
            .filter(|c| c.state() == Some(ControllerState::Connected))
            .collect();
        let place = |c: &Controller| (c.owner.clone(), c.path.clone());
        self.batteries
            .retain(|at, _| connected.iter().any(|c| place(c) == *at));
        self.battery_told
            .retain(|_, (_, at)| now.duration_since(*at) < BATTERY_AGAIN);
        connected
            .into_iter()
            .filter_map(|c| {
                let battery = self.batteries.entry(place(c)).or_insert(Battery {
                    since: now,
                    alarm: None,
                });
                let alarm = wording::battery_alarm(c);
                // Not reported (yet) says nothing about the last level.
                if alarm.is_none() && wording::battery_value(c).starts_with("unknown") {
                    return None;
                }
                let waits = c.id.is_empty() && now.duration_since(battery.since) < BATTERY_ID_WAIT;
                if alarm <= battery.alarm {
                    battery.alarm = alarm;
                    return None;
                }
                if waits {
                    return None;
                }
                battery.alarm = alarm;
                self.battery_note(c, alarm?, now)
            })
            .collect()
    }

    fn battery_note(&mut self, c: &Controller, alarm: BatteryAlarm, now: Instant) -> Option<Note> {
        // Without the critical note, a critical battery is at least low.
        let alarm = match alarm {
            BatteryAlarm::Critical if self.config.battery_critical => alarm,
            _ if self.config.battery_low => BatteryAlarm::Low,
            _ => return None,
        };
        let who = if c.id.is_empty() { &c.path } else { &c.id };
        if self
            .battery_told
            .get(who)
            .is_some_and(|(told, _)| *told >= alarm)
        {
            return None;
        }
        self.battery_told.insert(who.clone(), (alarm, now));
        let (kind, urgency) = match alarm {
            BatteryAlarm::Low => (Kind::BatteryLow, Urgency::Normal),
            BatteryAlarm::Critical => (Kind::BatteryCritical, Urgency::Critical),
        };
        let (summary, body) = wording::battery_notice(c, alarm);
        Some(Note {
            about: who.clone(),
            ..note(kind, summary, body, urgency)
        })
    }
}

/// Whether `e` only says that a controller went from the receiver to the
/// cable, or back: it is gone and there again among the same `events`. When
/// the services tell of it further apart, both notes come.
fn only_moved(e: &Event, events: &[Event]) -> bool {
    let id = |c: &Controller| (c.id_stable && !c.id.is_empty()).then(|| c.id.clone());
    let (c, gone) = match e {
        Event::ControllerRemoved { controller } => (controller, true),
        Event::ControllerAdded { controller } => (controller, false),
        _ => return false,
    };
    let id_here = id(c);
    id_here.is_some()
        && events.iter().any(|other| match other {
            Event::ControllerAdded { controller } if gone => {
                id(controller) == id_here && controller.connection != c.connection
            }
            Event::ControllerRemoved { controller } if !gone => {
                id(controller) == id_here && controller.connection != c.connection
            }
            _ => false,
        })
}

/// Microseconds since the epoch, re-exported for `main`.
pub fn clock_us() -> u64 {
    now_us()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ruxone_client::Controller;

    fn pad(state: &str) -> Controller {
        Controller {
            path: "/c1".into(),
            state: state.into(),
            model: "Xbox Series X|S controller".into(),
            name: "Couch".into(),
            ..Controller::default()
        }
    }

    fn started() -> Rules {
        let mut r = Rules::new(Config::default());
        r.notes(&[], 0, Instant::now());
        r
    }

    fn kinds(notes: &[Note]) -> Vec<Kind> {
        notes.iter().map(|n| n.kind).collect()
    }

    #[test]
    fn defaults_and_toml() {
        let c: Config =
            toml::from_str("connected = true\ndriver_error_interval_minutes = 1").unwrap();
        assert!(c.connected && c.paired && !c.disconnected);
        assert_eq!(c.driver_error_interval_minutes, 1);
        assert!(c.validate().is_err(), "below the 10 min minimum");
        assert!(Config::default().validate().is_ok());
        let huge: Config =
            toml::from_str("driver_error_interval_minutes = 9223372036854775807").unwrap();
        assert!(huge.validate().is_ok());
        let mut r = Rules::new(huge);
        r.notes(&[], 0, Instant::now());
        assert_eq!(
            kinds(&r.notes(&[Event::ServiceStopped], 0, Instant::now())),
            [Kind::DriverError]
        );
        assert!(toml::from_str::<Config>("conected = true").is_err());
    }

    #[test]
    fn pairing_timeouts_are_per_receiver() {
        let now = Instant::now();
        let mut r = started();
        let window = |receiver: &str| {
            [
                Event::PairingStarted {
                    receiver: receiver.into(),
                    ends_at: 60_000_000,
                },
                Event::PairingStopped {
                    receiver: receiver.into(),
                },
            ]
        };
        // receiver0 times out; receiver1 opens and pairs in the meantime.
        assert!(r.notes(&window("receiver0"), 60_000_000, now).is_empty());
        let n = r.notes(
            &[
                Event::PairingStarted {
                    receiver: "receiver1".into(),
                    ends_at: 120_000_000,
                },
                Event::Paired {
                    receiver: "receiver1".into(),
                    controller: pad("connected"),
                },
            ],
            61_000_000,
            now,
        );
        assert_eq!(kinds(&n), [Kind::Paired]);
        assert_eq!(kinds(&r.tick(72_000_000)), [Kind::PairingTimeout]);
        // receiver1's window closes at its end after its pairing: quiet.
        let n = r.notes(
            &[Event::PairingStopped {
                receiver: "receiver1".into(),
            }],
            120_000_000,
            now,
        );
        assert!(n.is_empty());
        assert!(r.tick(140_000_000).is_empty());
    }

    #[test]
    fn pairing_done_and_timeout() {
        let now = Instant::now();
        let mut r = started();
        let n = r.notes(
            &[
                Event::PairingStarted {
                    receiver: "receiver0".into(),
                    ends_at: 60_000_000,
                },
                Event::PairingStopped {
                    receiver: "receiver0".into(),
                },
                Event::Paired {
                    receiver: "receiver0".into(),
                    controller: pad("connected"),
                },
            ],
            5_000_000,
            now,
        );
        assert_eq!(kinds(&n), [Kind::Paired]);
        assert_eq!(n[0].summary, "Couch paired");
        // Closed at its end, nothing follows: a timeout, once the late
        // window has passed.
        let started_at_end = [
            Event::PairingStarted {
                receiver: "receiver0".into(),
                ends_at: 60_000_000,
            },
            Event::PairingStopped {
                receiver: "receiver0".into(),
            },
        ];
        assert!(r.notes(&started_at_end, 60_000_000, now).is_empty());
        assert!(r.tick(65_000_000).is_empty());
        assert_eq!(kinds(&r.tick(72_000_000)), [Kind::PairingTimeout]);
        assert!(r.tick(80_000_000).is_empty());
        // Answered half a second before the end: the late Paired wins.
        assert!(r.notes(&started_at_end, 59_500_000, now).is_empty());
        let n = r.notes(
            &[Event::Paired {
                receiver: "receiver0".into(),
                controller: pad("connected"),
            }],
            63_000_000,
            now,
        );
        assert_eq!(kinds(&n), [Kind::Paired]);
        assert!(r.tick(90_000_000).is_empty());
        // Stopped early (by the user, or the request was answered): quiet.
        let early = [
            Event::PairingStarted {
                receiver: "receiver0".into(),
                ends_at: 60_000_000,
            },
            Event::PairingStopped {
                receiver: "receiver0".into(),
            },
        ];
        assert!(r.notes(&early, 10_000_000, now).is_empty());
        assert!(r.tick(99_000_000).is_empty());
    }

    #[test]
    fn reconnect_does_not_repeat_lasting_problems() {
        let now = Instant::now();
        let ev = |state: &str| Event::ReceiverState {
            receiver: "receiver0".into(),
            state: state.into(),
            previous: String::new(),
            detail: String::new(),
            channel: 0,
        };
        let mut r = Rules::new(Config::default());
        assert_eq!(
            kinds(&r.notes(&[ev("no-firmware")], 0, now)),
            [Kind::FirmwareMissing]
        );
        // The bus connection came back; the receiver still has no firmware
        // and a controller is connected: neither is news.
        r.resync();
        r.config.connected = true;
        let first_batch = [
            ev("no-firmware"),
            Event::ControllerAdded {
                controller: pad("connected"),
            },
        ];
        assert!(r.notes(&first_batch, 0, now).is_empty());
    }

    #[test]
    fn receivers_are_followed_one_by_one() {
        let now = Instant::now();
        let ev = |receiver: &str, state: &str, previous: &str| Event::ReceiverState {
            receiver: receiver.into(),
            state: state.into(),
            previous: previous.into(),
            detail: String::new(),
            channel: 0,
        };
        let mut r = started();
        assert!(
            r.notes(
                &[ev("receiver0", "ready", ""), ev("receiver1", "ready", "")],
                0,
                now
            )
            .is_empty()
        );
        // One goes; the other's state is not news.
        assert_eq!(
            kinds(&r.notes(&[ev("receiver1", "absent", "ready")], 0, now)),
            [Kind::ReceiverRemoved]
        );
        assert!(
            r.notes(&[ev("receiver0", "ready", "ready")], 0, now)
                .is_empty()
        );
    }

    #[test]
    fn receiver_states() {
        let now = Instant::now();
        let ev = |state: &str, previous: &str| Event::ReceiverState {
            receiver: "receiver0".into(),
            state: state.into(),
            previous: previous.into(),
            detail: String::new(),
            channel: 0,
        };
        // At start: an absent receiver is not news, missing firmware is.
        let mut r = Rules::new(Config::default());
        assert!(r.notes(&[ev("absent", "")], 0, now).is_empty());
        let mut r = Rules::new(Config::default());
        assert_eq!(
            kinds(&r.notes(&[ev("no-firmware", "")], 0, now)),
            [Kind::FirmwareMissing]
        );
        let mut r = started();
        assert_eq!(
            kinds(&r.notes(&[ev("absent", "ready")], 0, now)),
            [Kind::ReceiverRemoved]
        );
        // The service goes with the last receiver: no second notification.
        assert!(r.notes(&[Event::ServiceStopped], 0, now).is_empty());
        // The next service may name its receivers differently.
        let again = Event::ServiceStarted {
            backend: "ruxone-us".into(),
            backend_version: "1".into(),
        };
        let mut other = started();
        other.notes(&[ev("absent", "ready"), again], 0, now);
        assert!(!other.no_receiver_left());
        // Driver errors: at most one per interval.
        assert_eq!(
            kinds(&r.notes(&[ev("error", "ready")], 0, now)),
            [Kind::DriverError]
        );
        assert!(r.notes(&[Event::ServiceStopped], 0, now).is_empty());
        let later = now + Duration::from_secs(601);
        assert_eq!(
            kinds(&r.notes(&[Event::ServiceStopped], 0, later)),
            [Kind::DriverError]
        );
    }

    #[test]
    fn a_cable_is_no_disconnect() {
        let mut r = started();
        r.config.connected = true;
        r.config.disconnected = true;
        let on = |connection: &str| Controller {
            connection: connection.into(),
            id: "ab".repeat(16),
            id_stable: true,
            ..pad("connected")
        };
        let gone = Event::ControllerRemoved {
            controller: on("receiver"),
        };
        let there = Event::ControllerAdded {
            controller: on("cable"),
        };
        let now = Instant::now();
        assert!(r.notes(&[gone.clone(), there.clone()], 0, now).is_empty());
        assert_eq!(kinds(&r.notes(&[gone], 0, now)), [Kind::Disconnected]);
        assert_eq!(kinds(&r.notes(&[there], 0, now)), [Kind::Connected]);
    }

    /// Its controllers go on working, so its end is nobody's problem.
    #[test]
    fn the_service_for_cables_is_quiet() {
        let mut r = started();
        assert!(r.notes(&[Event::PadsStopped], 0, Instant::now()).is_empty());
    }

    #[test]
    fn controllers() {
        let now = Instant::now();
        let mut r = started();
        let failed = Event::ControllerState {
            controller: pad("failed"),
            previous: "authenticating".into(),
        };
        let connected = Event::ControllerState {
            controller: pad("connected"),
            previous: "authenticating".into(),
        };
        let removed = Event::ControllerRemoved {
            controller: pad("connected"),
        };
        let n = r.notes(
            &[failed.clone(), connected.clone(), removed.clone()],
            0,
            now,
        );
        assert_eq!(kinds(&n), [Kind::AuthFailed]);
        assert_eq!(n[0].summary, "Couch could not connect");
        r.config.connected = true;
        r.config.disconnected = true;
        assert_eq!(
            kinds(&r.notes(&[connected, removed], 0, now)),
            [Kind::Connected, Kind::Disconnected]
        );
        // Appearing already failed (one batch) still counts.
        assert_eq!(
            kinds(&r.notes(
                &[Event::ControllerAdded {
                    controller: pad("failed")
                }],
                0,
                now
            )),
            [Kind::AuthFailed]
        );
        // One that never connected is not announced as disconnected.
        assert!(
            r.notes(
                &[Event::ControllerRemoved {
                    controller: pad("connecting")
                }],
                0,
                now
            )
            .is_empty()
        );
        r.config.auth_failed = false;
        assert!(r.notes(&[failed], 0, now).is_empty());
    }

    /// `Couch` with a battery at `level`, connected as object `n`.
    fn powered(n: u64, level: &str) -> Status {
        let mut c = pad("connected");
        c.path = format!("/c{n}");
        c.owner = ":1.1".into();
        c.id = "ab".repeat(16);
        c.battery_type = "standard".into();
        c.battery_level = level.into();
        c.charging_state = "discharging".into();
        status(vec![c])
    }

    fn status(controllers: Vec<Controller>) -> Status {
        Status {
            receivers: vec![ruxone_client::Receiver {
                controllers,
                ..Default::default()
            }],
            ..Status::default()
        }
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn a_low_battery_is_told_once() {
        let t = Instant::now();
        let mut r = Rules::new(Config::default());
        assert!(r.battery(Some(&powered(1, "normal")), t).is_empty());
        let n = r.battery(Some(&powered(1, "low")), after(t, 10));
        assert_eq!(kinds(&n), [Kind::BatteryLow]);
        assert_eq!(n[0].summary, "Couch: battery low");
        assert_eq!(n[0].body, "Change the batteries soon.");
        assert_eq!(n[0].urgency, Urgency::Normal);
        assert!(!n[0].kind.as_str().contains("abab"), "no ID for the log");
        assert!(r.battery(Some(&powered(1, "low")), after(t, 11)).is_empty());
        // At the edge, not reported for a moment, back as a new object (the
        // PC slept), and with the service gone in between: not again.
        for (at, s) in [
            (20, Some(powered(1, "normal"))),
            (21, Some(powered(1, "low"))),
            (30, Some(powered(1, "unknown"))),
            (31, Some(powered(1, "low"))),
            (40, Some(status(vec![]))),
            (41, Some(powered(2, "low"))),
            (50, None),
            (51, Some(powered(1, "low"))),
        ] {
            assert!(r.battery(s.as_ref(), after(t, at)).is_empty(), "{at}");
        }
        // Connected again an hour later and still low: worth saying.
        assert!(r.battery(Some(&status(vec![])), after(t, 3700)).is_empty());
        let n = r.battery(Some(&powered(3, "low")), after(t, 3701));
        assert_eq!(kinds(&n), [Kind::BatteryLow]);
    }

    #[test]
    fn a_critical_battery_follows_a_low_one() {
        let t = Instant::now();
        let mut r = Rules::new(Config::default());
        let low = r.battery(Some(&powered(1, "low")), t);
        let critical = r.battery(Some(&powered(1, "critical")), after(t, 5));
        assert_eq!(kinds(&critical), [Kind::BatteryCritical]);
        assert_eq!(critical[0].urgency, Urgency::Critical);
        assert_eq!(critical[0].key(), low[0].key(), "it replaces the low one");
        // Back to low, and critical again: nothing new.
        for (at, level) in [(6, "low"), (7, "critical")] {
            let s = powered(1, level);
            assert!(r.battery(Some(&s), after(t, at)).is_empty(), "{at}");
        }

        // Each can be switched off; critical is low where only low is on.
        let run = |low, critical| {
            let mut r = Rules::new(Config {
                battery_low: low,
                battery_critical: critical,
                ..Config::default()
            });
            let mut n = r.battery(Some(&powered(1, "low")), t);
            n.extend(r.battery(Some(&powered(1, "critical")), after(t, 1)));
            kinds(&n)
        };
        assert_eq!(run(false, true), [Kind::BatteryCritical]);
        assert_eq!(run(true, false), [Kind::BatteryLow]);
        assert_eq!(run(false, false), []);
    }

    #[test]
    fn only_a_known_low_battery_that_does_not_charge() {
        let t = Instant::now();
        let with = |kind: &str, level: &str, charging: &str, state: &str| {
            let mut s = powered(1, level);
            let c = &mut s.receivers[0].controllers[0];
            c.battery_type = kind.into();
            c.charging_state = charging.into();
            c.state = state.into();
            Rules::new(Config::default()).battery(Some(&s), t)
        };
        let n = with("rechargeable", "low", "discharging", "connected");
        assert_eq!(n[0].body, "Charge it soon.");
        // The charge state may be missing or an error; low is still low.
        assert_eq!(with("standard", "low", "unknown", "connected").len(), 1);
        assert_eq!(with("rechargeable", "low", "error", "connected").len(), 1);
        for (kind, level, charging, state) in [
            ("rechargeable", "low", "charging", "connected"),
            ("standard", "unknown", "discharging", "connected"),
            ("unknown", "low", "unknown", "connected"),
            ("", "", "", "connected"),
            ("none", "unknown", "not-charging", "connected"),
            ("standard", "normal", "discharging", "connected"),
            ("standard", "low", "discharging", "authenticating"),
        ] {
            let n = with(kind, level, charging, state);
            assert!(n.is_empty(), "{kind} {level} {charging} {state}");
        }
    }

    #[test]
    fn a_battery_note_waits_for_the_name() {
        let t = Instant::now();
        let mut r = Rules::new(Config::default());
        let mut unnamed = powered(1, "low");
        let c = &mut unnamed.receivers[0].controllers[0];
        c.id.clear();
        c.name.clear();
        assert!(r.battery(Some(&unnamed), t).is_empty());
        let n = r.battery(Some(&powered(1, "low")), after(t, 1));
        assert_eq!(n[0].summary, "Couch: battery low");
        // The ID never comes: by its model, after a while, once.
        let mut r = Rules::new(Config::default());
        assert!(r.battery(Some(&unnamed), t).is_empty());
        assert!(r.battery(Some(&unnamed), after(t, 4)).is_empty());
        let n = r.battery(Some(&unnamed), after(t, 6));
        assert_eq!(n[0].summary, "Xbox Series X|S controller: battery low");
        assert!(r.battery(Some(&unnamed), after(t, 7)).is_empty());
    }

    #[test]
    fn two_low_batteries_do_not_replace_each_other() {
        let mut both = powered(1, "low");
        let mut other = both.receivers[0].controllers[0].clone();
        other.path = "/c2".into();
        other.id = "cd".repeat(16);
        both.receivers[0].controllers.push(other);
        let n = Rules::new(Config::default()).battery(Some(&both), Instant::now());
        assert_eq!(n.len(), 2);
        assert_ne!(n[0].key(), n[1].key());
    }
}
