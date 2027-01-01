// SPDX-License-Identifier: GPL-2.0-or-later
//! The state of the drivers as one line, whether it needs the person, and
//! which page an app opens for it.

use ruxone_ipc::{ControllerState, ReceiverState};

use crate::follow::Link;
use crate::installer::{Phase, Progress};
use crate::model::{Controller, Receiver, Status};
use crate::setup::{Begun, Driver, Facts};
use crate::{ClientError, wording};

/// What the drivers are at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// The first read is not there yet.
    Connecting,
    /// The service cannot be read; that is tried again.
    Lost,
    /// The service is newer than this app.
    TooNew,
    NoneInstalled,
    /// Installed and the adapter is plugged in, but no service answers.
    NotRunning,
    /// As [`Self::NotRunning`], but it may only be about to start.
    Waiting,
    Unplugged,
    /// Only `ruxone-pads` runs; no adapter is plugged in.
    CableOnly,
    /// The adapter starts.
    Starting,
    Ready,
    Firmware,
    /// Another driver or program has the adapter.
    Taken,
    NoAccess,
    Error,
    /// A state this version does not know.
    Unknown,
}

/// The page that an app shows by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Opens {
    Controllers,
    Drivers,
    /// Whichever is open: it is over in a moment.
    Stay,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriverState {
    pub kind: Kind,
    pub opens: Opens,
    /// Nothing goes on, or not well, until the person does something.
    pub needs_person: bool,
    /// The state in a few words, as "ruxone, running".
    pub text: String,
}

impl Kind {
    fn opens(self) -> Opens {
        match self {
            Self::TooNew
            | Self::NoneInstalled
            | Self::NotRunning
            | Self::Firmware
            | Self::Taken
            | Self::NoAccess
            | Self::Error => Opens::Drivers,
            Self::Connecting | Self::Lost | Self::Waiting | Self::Starting | Self::Unknown => {
                Opens::Stay
            }
            Self::Unplugged | Self::CableOnly | Self::Ready => Opens::Controllers,
        }
    }

    fn of_receiver(r: &Receiver) -> Self {
        match r.state() {
            Some(ReceiverState::Absent) => Self::Unplugged,
            Some(ReceiverState::Starting) => Self::Starting,
            Some(ReceiverState::Ready) => Self::Ready,
            Some(ReceiverState::Busy) => Self::Taken,
            Some(ReceiverState::NoFirmware) => Self::Firmware,
            Some(ReceiverState::NoAccess) => Self::NoAccess,
            Some(ReceiverState::Error) => Self::Error,
            None => Self::Unknown,
        }
    }
}

impl DriverState {
    /// `status` is what `link` came with, and `work` what the installer does
    /// or how it ended. `settled`: a service that is missing beside a
    /// plugged-in adapter is not just about to start.
    pub fn of(
        link: &Link,
        status: Option<&Status>,
        facts: &Facts,
        begun: &Begun,
        work: Option<&Progress>,
        settled: bool,
    ) -> Self {
        let mut state = match status {
            Some(s) if s.driver_problem.is_some() => {
                Self::new(problem(s.driver_problem.as_ref()), "")
            }
            Some(s) if s.driver_runs() => Self::of_driver(s, facts),
            _ => Self::without_driver(link, status, facts, begun, settled),
        };
        if let Some(p) = work {
            state.opens = Opens::Drivers;
            state.needs_person = !p.phase.running() && p.phase != Phase::Continuing;
            state.text = installing(p);
        }
        // Whoever can play is not interrupted.
        let works = |c: &Controller| c.state() != Some(ControllerState::Failed);
        if status.is_some_and(|s| s.controllers().any(works)) {
            state.opens = Opens::Controllers;
        }
        state
    }

    fn new(kind: Kind, driver: &str) -> Self {
        let opens = kind.opens();
        let alone = match kind {
            Kind::Connecting => "Connecting…",
            Kind::Lost => "No connection",
            Kind::TooNew => "Update ruxone-apps",
            Kind::NoneInstalled => "None installed",
            Kind::CableOnly => wording::RECEIVER_NOT_NEEDED,
            Kind::Starting => "Adapter starting",
            Kind::Firmware => "Firmware needed",
            Kind::Taken => "Adapter used by another driver",
            Kind::NoAccess => "No access to the adapter",
            Kind::Error => "Adapter error",
            Kind::Unknown => "Unknown adapter state",
            Kind::NotRunning | Kind::Waiting | Kind::Unplugged | Kind::Ready => "",
        };
        let text = match kind {
            Kind::NotRunning => format!("{driver}, not running"),
            Kind::Waiting => format!("{driver}, starting"),
            Kind::Unplugged => format!("{driver}, no adapter"),
            Kind::Ready => format!("{driver}, running"),
            _ => alone.to_owned(),
        };
        Self {
            kind,
            opens,
            needs_person: opens == Opens::Drivers,
            text,
        }
    }

    /// The driver service answers.
    fn of_driver(s: &Status, facts: &Facts) -> Self {
        // As the packages and the setup page write it.
        let driver = s.backend.replace('_', "-");
        let of = |r: &Receiver| {
            let mut state = Self::new(Kind::of_receiver(r), &driver);
            if r.state_detail == "receiver bound to mt76x2u" && state.kind == Kind::Taken {
                // One button finishes it there.
                let finish = facts.has_installer();
                state.text = if finish {
                    "Not finished"
                } else {
                    "Adapter used by a Wi-Fi driver"
                }
                .into();
            }
            state
        };
        let all: Vec<Self> = s.present_receivers().into_iter().map(of).collect();
        let wrong = all.iter().find(|state| state.needs_person);
        let ready = all.iter().find(|state| state.kind == Kind::Ready);
        match (ready, wrong) {
            // One adapter is enough to play, but the other one is told.
            (Some(ready), Some(wrong)) => Self {
                needs_person: true,
                text: wrong.text.clone(),
                ..ready.clone()
            },
            (Some(state), None) | (None, Some(state)) => state.clone(),
            (None, None) => all
                .into_iter()
                .next()
                .unwrap_or_else(|| Self::new(Kind::Unplugged, &driver)),
        }
    }

    fn without_driver(
        link: &Link,
        status: Option<&Status>,
        facts: &Facts,
        begun: &Begun,
        settled: bool,
    ) -> Self {
        let plugged = !facts.receivers.is_empty();
        let driver = facts.in_use().map_or("ruxoned", Driver::name);
        let kind = match link {
            Link::Starting => Kind::Connecting,
            Link::Lost(_) => Kind::Lost,
            Link::UnknownMajor(_) => Kind::TooNew,
            Link::Up if !plugged => Kind::CableOnly,
            // `ruxone-pads` is there: with neither a driver nor an adapter,
            // only cables are used here.
            Link::NoController if !plugged && facts.nothing_installed() => Kind::CableOnly,
            Link::NoService if begun.stands_in(link) => Kind::NoneInstalled,
            // Read before something was installed, perhaps.
            Link::NoService if facts.nothing_installed() => Kind::Waiting,
            _ if facts.nothing_installed() => Kind::NoneInstalled,
            _ if !plugged => Kind::Unplugged,
            _ if !settled => Kind::Waiting,
            _ => Kind::NotRunning,
        };
        let mut state = Self::new(kind, driver);
        if kind == Kind::CableOnly && *link == Link::NoController {
            "None installed".clone_into(&mut state.text);
        }
        if kind == Kind::NoneInstalled && !facts.nothing_installed() {
            // The steps that were begun still count.
            state.text = format!("{driver}, not running");
        }
        if facts.nothing_installed() && kind == Kind::Waiting {
            "Not running".clone_into(&mut state.text);
        }
        debug_assert!(status.is_none_or(|s| !s.driver_runs()));
        state
    }
}

fn problem(e: Option<&ClientError>) -> Kind {
    match e {
        Some(ClientError::UnknownMajor(_)) => Kind::TooNew,
        _ => Kind::Lost,
    }
}

fn installing(p: &Progress) -> String {
    let driver = p.driver.map_or("the driver", Driver::name);
    match p.phase {
        Phase::Removing => format!("Removing {driver}…"),
        Phase::Continuing => "Goes on in a moment".into(),
        Phase::Restart | Phase::RestartToUpdate => "Restart to go on".into(),
        Phase::Replug => "Plug the adapter in again".into(),
        Phase::PlugIn => "Plug in the adapter".into(),
        Phase::TermsNeeded => "Firmware needed".into(),
        Phase::Failed => "Not installed".into(),
        Phase::RemoveFailed => "Not removed".into(),
        phase if phase.running() => format!("Installing {driver}…"),
        _ => format!("{driver}, installed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pads;
    use crate::setup::{Plugged, Service};

    fn facts(installed: bool, holder: Option<Option<&str>>) -> Facts {
        let mut facts = Facts::default();
        if installed {
            facts.ruxone_us = Service::Installed;
        }
        facts.receivers.extend(holder.map(|driver| Plugged {
            product: "02fe".into(),
            driver: driver.map(str::to_owned),
        }));
        facts
    }

    fn receivers(states: &[&str]) -> Status {
        Status {
            backend: "ruxone_c".into(),
            receivers: states
                .iter()
                .map(|state| Receiver {
                    state: (*state).into(),
                    ..Receiver::default()
                })
                .collect(),
            ..Status::default()
        }
    }

    fn state(link: &Link, status: Option<&Status>, facts: &Facts) -> DriverState {
        let mut begun = Begun::default();
        begun.follow(link, status, facts);
        DriverState::of(link, status, facts, &begun, None, true)
    }

    fn check(got: &DriverState, kind: Kind, opens: Opens, needs: bool, text: &str) {
        let want = DriverState {
            kind,
            opens,
            needs_person: needs,
            text: text.into(),
        };
        assert_eq!(*got, want);
    }

    /// The table "Where the app opens" of the design, without a service.
    #[test]
    fn without_a_service() {
        use Opens::{Controllers, Drivers, Stay};
        let none = Link::NoService;
        let plugged = Some(None);
        for (link, facts, kind, opens, needs, text) in [
            (
                &none,
                facts(false, None),
                Kind::NoneInstalled,
                Drivers,
                true,
                "None installed",
            ),
            (
                &none,
                facts(true, plugged),
                Kind::NotRunning,
                Drivers,
                true,
                "ruxone-us, not running",
            ),
            (
                &none,
                facts(true, None),
                Kind::Unplugged,
                Controllers,
                false,
                "ruxone-us, no adapter",
            ),
            (
                &Link::UnknownMajor(2),
                facts(true, plugged),
                Kind::TooNew,
                Drivers,
                true,
                "Update ruxone-apps",
            ),
            (
                &Link::Lost("x".into()),
                facts(true, plugged),
                Kind::Lost,
                Stay,
                false,
                "No connection",
            ),
            (
                &Link::Starting,
                facts(false, None),
                Kind::Connecting,
                Stay,
                false,
                "Connecting…",
            ),
        ] {
            check(&state(link, None, &facts), kind, opens, needs, text);
        }
        // Just plugged in: the service comes in a moment.
        let facts = facts(true, plugged);
        let soon = DriverState::of(&none, None, &facts, &Begun::default(), None, false);
        check(&soon, Kind::Waiting, Stay, false, "ruxone-us, starting");
    }

    /// The same table for each state of the adapter.
    #[test]
    fn with_a_service() {
        use Opens::{Controllers, Drivers, Stay};
        for (word, kind, opens, text) in [
            (
                "absent",
                Kind::Unplugged,
                Controllers,
                "ruxone-c, no adapter",
            ),
            ("starting", Kind::Starting, Stay, "Adapter starting"),
            ("ready", Kind::Ready, Controllers, "ruxone-c, running"),
            (
                "busy",
                Kind::Taken,
                Drivers,
                "Adapter used by another driver",
            ),
            ("no-firmware", Kind::Firmware, Drivers, "Firmware needed"),
            (
                "no-access",
                Kind::NoAccess,
                Drivers,
                "No access to the adapter",
            ),
            ("error", Kind::Error, Drivers, "Adapter error"),
            ("new", Kind::Unknown, Stay, "Unknown adapter state"),
        ] {
            let s = receivers(&[word]);
            let got = state(&Link::Up, Some(&s), &facts(true, None));
            check(&got, kind, opens, opens == Drivers, text);
        }
        let mut wifi = receivers(&["busy"]);
        wifi.receivers[0].state_detail = "receiver bound to mt76x2u".into();
        let got = state(&Link::Up, Some(&wifi), &facts(true, None));
        check(
            &got,
            Kind::Taken,
            Drivers,
            true,
            "Adapter used by a Wi-Fi driver",
        );

        // One that failed is no reason to stay with it.
        let mut failed = receivers(&["error"]);
        failed.receivers[0].controllers.push(Controller {
            state: "failed".into(),
            ..Controller::default()
        });
        let got = state(&Link::Up, Some(&failed), &facts(true, None));
        assert_eq!(got.opens, Drivers);
    }

    #[test]
    fn one_ready_adapter_is_enough() {
        let facts = facts(true, None);
        let s = receivers(&["no-firmware", "ready"]);
        let got = state(&Link::Up, Some(&s), &facts);
        let text = "Firmware needed";
        check(&got, Kind::Ready, Opens::Controllers, true, text);
        let s = receivers(&["starting", "error"]);
        let got = state(&Link::Up, Some(&s), &facts);
        check(&got, Kind::Error, Opens::Drivers, true, "Adapter error");
    }

    #[test]
    fn a_controller_on_a_cable_is_not_interrupted() {
        let mut s = receivers(&["busy"]);
        s.owner = ":1.1".into();
        s.pads = Some(Pads::default());
        s.without_receiver = vec![crate::Controller::default()];
        let busy = state(&Link::Up, Some(&s), &facts(true, None));
        assert!(busy.opens == Opens::Controllers && busy.needs_person);

        // No driver: of interest only with an adapter.
        s.owner.clear();
        s.receivers.clear();
        let without = |holder| state(&Link::Up, Some(&s), &facts(false, holder));
        let (kind, opens) = (Kind::CableOnly, Opens::Controllers);
        let text = wording::RECEIVER_NOT_NEEDED;
        check(&without(None), kind, opens, false, text);
        let text = "None installed";
        check(&without(Some(None)), Kind::NoneInstalled, opens, true, text);
        s.driver_problem = Some(ClientError::UnknownMajor(2));
        let newer = state(&Link::Up, Some(&s), &facts(true, None));
        check(&newer, Kind::TooNew, opens, true, "Update ruxone-apps");

        // Nobody is connected any more.
        s.driver_problem = None;
        s.without_receiver.clear();
        let alone = |holder| state(&Link::NoController, Some(&s), &facts(false, holder));
        let text = "None installed";
        check(&alone(None), Kind::CableOnly, opens, false, text);
        let installed = state(&Link::NoController, Some(&s), &facts(true, None));
        let text = "ruxone-us, no adapter";
        check(&installed, Kind::Unplugged, opens, false, text);
        assert_eq!(alone(Some(None)).opens, Opens::Drivers);
    }

    #[test]
    fn an_installation_comes_first() {
        let begun = Begun::default();
        let at = |phase: &str, status: Option<&Status>| {
            let p = Progress::from_words(phase, "ruxone", "");
            let link = Link::after_read(status);
            DriverState::of(&link, status, &facts(true, None), &begun, Some(&p), true)
        };
        for (phase, needs, text) in [
            ("installing", false, "Installing ruxone…"),
            ("removing", false, "Removing ruxone…"),
            ("continuing", false, "Goes on in a moment"),
            ("restart", true, "Restart to go on"),
            ("failed", true, "Not installed"),
            ("remove-failed", true, "Not removed"),
        ] {
            let got = at(phase, None);
            assert_eq!((got.needs_person, got.text.as_str()), (needs, text));
            assert_eq!(got.opens, Opens::Drivers);
        }
        let mut s = receivers(&["ready"]);
        assert_eq!(at("restart", Some(&s)).opens, Opens::Drivers);
        s.receivers[0]
            .controllers
            .push(crate::Controller::default());
        let got = at("restart", Some(&s));
        assert!(got.opens == Opens::Controllers && got.needs_person);
    }
}
