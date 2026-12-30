// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxone-fake-service [SCENARIO] [--address ADDR] [--backend NAME]
//! [--features LIST]`: serve
//! `org.ruxone.Manager1` with a scripted backend on the session bus (or at
//! ADDR) until Ctrl-C, for trying the apps without a receiver:
//!
//! ```sh
//! ruxone-fake-service two-pads &
//! ruxonectl --session status
//! ```
//!
//! While pairing is open, a new Series X|S controller pairs after 3 s.
//! `cycle` steps the receiver through every state every 6 s.
//!
//! `--backend ruxone --features pairing,input,rumble,serial,names` serves as
//! the kernel service would with a driver that has only these features.
//!
//! `no-firmware` offers the firmware download and answers it after 3 s;
//! nothing is downloaded or written. `--install` chooses the answer, `none`
//! is a service without it.
//!
//! `versions` serves one controller that cannot be changed, with interface
//! 1.15: an old firmware, a hardware version and a link without encryption.
//!
//! `--idle-power-off MINUTES` fixes the idle time, as the option of
//! `ruxone-usd` does.
//!
//! `cable` serves `org.ruxone.Pads1` instead, as `ruxone-pads` does, with two
//! controllers on a cable. Start another one beside it for the receiver.
//!
//! `--resting` moves the sticks only now and then, to try measuring the
//! deadzones.

use std::process::ExitCode;
use std::time::Duration;

use ruxone_fake_service::{
    Behaviour, FakeService, FixedService, Installer, Kernel, SCENARIOS, Sticks, Versions, cable,
    connected, ready_receiver, scenario,
};
use ruxone_ipc::idle::{IDLE_MAX_MINUTES, parse_minutes};
use ruxone_ipc::server::StartError;
use ruxone_ipc::{ReceiverInfo, ReceiverState, exit, features};

const USAGE: &str = "usage: ruxone-fake-service [SCENARIO|cycle|versions|cable] [--address ADDR] [--backend ruxone|ruxone_c] [--features LIST] [--install ok|download|mismatch|exists|none] [--idle-power-off MINUTES] [--resting]";

/// The firmware download of the `no-firmware` scenario.
const INSTALLER: Installer = Installer {
    takes: Duration::from_secs(3),
    answer: "ok",
};

const fn failing(answer: &'static str) -> Installer {
    Installer {
        answer,
        ..INSTALLER
    }
}

/// The kernel driver of `--backend` and `--features`; `None` without both,
/// which is `ruxone-us` with everything.
fn kernel(backend: Option<&str>, list: Option<&str>) -> Result<Option<Kernel>, String> {
    let backend = match (backend, list) {
        (None | Some("ruxone-us"), None) => return Ok(None),
        (Some("ruxone-us"), Some(_)) => {
            return Err("--features needs a kernel backend (ruxone or ruxone_c)".into());
        }
        (None, Some(_)) => "ruxone",
        (Some(name @ ("ruxone" | "ruxone_c")), _) => name,
        (Some(other), _) => return Err(format!("unknown backend {other}")),
    };
    let words: Vec<&str> = match list {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .collect(),
        None => features::ALL.to_vec(),
    };
    if let Some(word) = words.iter().find(|w| !features::ALL.contains(w)) {
        return Err(format!(
            "unknown feature {word}; there are {}",
            features::ALL.join(", ")
        ));
    }
    Ok(Some(Kernel::new(backend, &words)))
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut name = "two-pads".to_owned();
    let mut address = None;
    let mut backend = None;
    let mut list = None;
    let mut installer = Some(INSTALLER);
    let mut idle_fixed = None;
    let mut sticks = Sticks::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--address" => address = args.next(),
            "--backend" | "--features" => {
                let Some(value) = args.next() else {
                    eprintln!("{arg} needs a value\n{USAGE}");
                    return ExitCode::from(exit::USAGE);
                };
                if arg == "--backend" {
                    backend = Some(value);
                } else {
                    list = Some(value);
                }
            }
            "--install" => {
                installer = match args.next().as_deref() {
                    Some("none") => None,
                    Some("ok") => Some(INSTALLER),
                    Some("download") => Some(failing("error download")),
                    Some("mismatch") => Some(failing("error mismatch")),
                    Some("exists") => Some(failing("error exists")),
                    _ => {
                        eprintln!("--install needs one of its words\n{USAGE}");
                        return ExitCode::from(exit::USAGE);
                    }
                }
            }
            "--idle-power-off" => {
                idle_fixed = args.next().as_deref().and_then(parse_minutes);
                if idle_fixed.is_none() {
                    eprintln!("{arg} needs 0 to {IDLE_MAX_MINUTES}\n{USAGE}");
                    return ExitCode::from(exit::USAGE);
                }
            }
            "--resting" => sticks = Sticks::Resting,
            "-h" | "--help" => {
                println!(
                    "{USAGE}\nscenarios: {}, cycle, versions, cable\nfeatures: {}",
                    SCENARIOS.join(", "),
                    features::ALL.join(", ")
                );
                return ExitCode::SUCCESS;
            }
            other => name = other.to_owned(),
        }
    }
    if name == "versions" {
        let versions = Versions {
            firmware: "5.17.3202.0",
            hardware: "5.1.0.0",
            authenticated: false,
        };
        let _service = match FixedService::versions(address.as_deref(), versions) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cannot serve: {e}");
                return ExitCode::from(exit::ERROR);
            }
        };
        eprintln!("fake org.ruxone.Manager1 (versions) serving; Ctrl-C stops it");
        loop {
            std::thread::park();
        }
    }
    let on_cable = name == "cable";
    let cycle = name == "cycle";
    let initial = if on_cable {
        Some(cable())
    } else {
        scenario(if cycle { "two-pads" } else { &name })
    };
    let Some(initial) = initial else {
        eprintln!("unknown scenario {name}; try --help");
        return ExitCode::from(exit::USAGE);
    };
    let behaviour = Behaviour {
        pair_after: Some(Duration::from_secs(3)),
        step: Duration::from_millis(700),
        installer: installer.filter(|_| !on_cable),
        idle_fixed,
        sticks,
        ..Behaviour::default()
    };
    let kernel = match kernel(backend.as_deref(), list.as_deref()) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(exit::USAGE);
        }
    };
    let address = address.as_deref();
    let started = match kernel {
        _ if on_cable => FakeService::start_pads(address, initial, behaviour),
        Some(k) => FakeService::start_kernel(address, initial, behaviour, k),
        None => FakeService::start(address, initial, behaviour),
    };
    let service = match started {
        Ok(s) => s,
        Err(StartError::NameTaken) => {
            eprintln!("another service owns the bus name");
            return ExitCode::from(exit::NAME_TAKEN);
        }
        Err(e) => {
            eprintln!("cannot serve: {e}");
            return ExitCode::from(exit::ERROR);
        }
    };
    let bus_name = if name == "cable" {
        "org.ruxone.Pads1"
    } else {
        "org.ruxone.Manager1"
    };
    eprintln!("fake {bus_name} ({name}) serving; Ctrl-C stops it");
    let states = [
        ReceiverState::Ready,
        ReceiverState::Absent,
        ReceiverState::Starting,
        ReceiverState::Busy,
        ReceiverState::NoFirmware,
        ReceiverState::NoAccess,
        ReceiverState::Error,
    ];
    let mut i = 0;
    loop {
        std::thread::sleep(Duration::from_secs(6));
        if !cycle {
            continue;
        }
        i = (i + 1) % states.len();
        let state = states[i];
        service.update(|s| {
            if state == ReceiverState::Ready {
                s.receiver = ready_receiver();
                s.controllers = vec![connected(1, 1, 0x02ea), connected(2, 2, 0x0b12)];
            } else {
                s.receiver = ReceiverInfo {
                    state,
                    detail: match state {
                        ReceiverState::Busy => "receiver bound to mt76x2u".into(),
                        ReceiverState::NoFirmware => "firmware file not found".into(),
                        ReceiverState::NoAccess => "permission denied".into(),
                        ReceiverState::Error => "firmware start timed out".into(),
                        _ => String::new(),
                    },
                    ..ReceiverInfo::default()
                };
                s.controllers.clear();
            }
        });
    }
}
