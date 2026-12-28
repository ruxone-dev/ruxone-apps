// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxone-tui` on a terminal of its own that goes away. Skipped when
//! `dbus-daemon` is missing.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{SpecialCodeIndex, Winsize, tcgetattr, tcsetwinsize};
use ruxone_client::{Bus, Client, GuideLightSetting};
use ruxone_fake_service::{Behaviour, FakeService, TestBus, scenario};

const PATIENCE: Duration = Duration::from_secs(5);

/// The app, killed at the end even when the test fails.
struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl App {
    /// How it ended; `None` when it is still running after [`PATIENCE`].
    fn end(&mut self) -> Option<ExitStatus> {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if let Some(status) = self.0.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
}

/// The app on a new terminal, once it has drawn the controllers. Dropping
/// the returned file closes the terminal.
fn start(bus: &TestBus) -> (App, File) {
    // CLOEXEC: a copy in the app itself would keep the terminal open.
    let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
    grantpt(&terminal).unwrap();
    unlockpt(&terminal).unwrap();
    let size = Winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&terminal, size).unwrap();
    let name = ptsname(&terminal, Vec::new()).unwrap();
    let side = File::options()
        .read(true)
        .write(true)
        .open(name.to_str().unwrap())
        .unwrap();
    let app = Command::new(env!("CARGO_BIN_EXE_ruxone-tui"))
        .args(["--address", &bus.address])
        .stdin(side.try_clone().unwrap())
        .stdout(side.try_clone().unwrap())
        .stderr(side)
        .spawn()
        .unwrap();
    let app = App(app);
    let mut terminal = File::from(terminal);
    let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
    let start = Instant::now();
    // It writes at least once a second, so the read does not block for long.
    while !String::from_utf8_lossy(&seen).contains("0.1.0-fake") {
        assert!(start.elapsed() < PATIENCE, "nothing drawn");
        let n = terminal.read(&mut buffer).unwrap();
        seen.extend_from_slice(&buffer[..n]);
    }
    (app, terminal)
}

fn serve(bus: &TestBus) -> FakeService {
    let two = scenario("two-pads").unwrap();
    FakeService::start(Some(&bus.address), two, Behaviour::default()).unwrap()
}

/// Closing the terminal window: the terminal goes and SIGHUP arrives. The
/// app once kept running and used a whole CPU core.
#[test]
fn a_closed_terminal_ends_the_app() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus);
    let (mut app, terminal) = start(&bus);
    drop(terminal);
    // It may have noticed by itself already.
    let pid = Pid::from_raw(app.0.id().try_into().unwrap()).unwrap();
    let _ = kill_process(pid, Signal::HUP);
    let status = app.end().expect("still running without its terminal");
    // An exit of its own (whether the signal or the error came first), not
    // a crash.
    assert!(matches!(status.code(), Some(0 | 1)), "{status}");
}

/// The signal goes only to the terminal's foreground programs; without it
/// the app has to notice by itself.
#[test]
fn a_closed_terminal_ends_the_app_without_a_signal() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus);
    let (mut app, terminal) = start(&bus);
    drop(terminal);
    let status = app.end().expect("still running without its terminal");
    assert_eq!(status.code(), Some(1), "{status}");
}

/// Alt+[ sends the start of a longer key sequence. The app once waited for
/// the rest without drawing or looking at signals.
#[test]
fn an_incomplete_key_sequence_does_not_stop_the_app() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus);
    let (mut app, mut terminal) = start(&bus);
    terminal.write_all(b"\x1b[").unwrap();
    // Time to read it: the signal must find the app past that.
    std::thread::sleep(Duration::from_millis(300));
    let pid = Pid::from_raw(app.0.id().try_into().unwrap()).unwrap();
    kill_process(pid, Signal::TERM).unwrap();
    let status = app.end().expect("still waiting for the rest");
    assert_eq!(status.code(), Some(0), "{status}");
    // The shell gets its terminal back as it was.
    let after = tcgetattr(&terminal).unwrap();
    assert_eq!(after.special_codes[SpecialCodeIndex::VMIN], 1);
}

/// Quick changes wait for the call before them; quitting does not lose the
/// last one.
#[test]
fn the_last_change_is_kept_when_the_app_quits() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus);
    let (mut app, mut terminal) = start(&bus);
    // Guide light, four times brighter; then close the dialog and quit.
    terminal.write_all(b"g++++qq").unwrap();
    let status = app.end().expect("still running");
    assert_eq!(status.code(), Some(0), "{status}");
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let status = client.status().unwrap();
    let brightest = GuideLightSetting {
        level: 9,
        ..GuideLightSetting::AT_CONNECT
    };
    let mut kept = status.controllers().map(|c| c.tuning.guide);
    assert!(kept.any(|g| g == Some(brightest.mode_and_brightness())));
}
