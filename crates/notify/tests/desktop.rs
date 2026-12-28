// SPDX-License-Identifier: GPL-2.0-or-later
//! The real `ruxone-notify` binary against the fake driver service and a
//! fake notification server, both on a private bus.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ruxone_client::{Bus, Client};
use ruxone_fake_service::{Behaviour, FakeService, Installer, TestBus, scenario};
use zbus::interface;

#[derive(Clone, Default)]
struct Shown(Arc<Mutex<Vec<(String, u32)>>>);

/// Each notification's buttons, in the same order.
type Buttons = Arc<Mutex<Vec<Vec<String>>>>;

const DOWNLOAD: &str = "io.github.ruxone_dev.download-firmware";

struct Server {
    /// Answers the first notification only after this long.
    stall: Duration,
    shown: Shown,
    buttons: Buttons,
    capabilities: Vec<String>,
    next: u32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        _app: String,
        replaces: u32,
        _icon: String,
        summary: String,
        _body: String,
        actions: Vec<String>,
        _hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        // First: a test waits for `shown`.
        self.buttons.lock().unwrap().push(actions);
        self.shown.0.lock().unwrap().push((summary, replaces));
        std::thread::sleep(std::mem::take(&mut self.stall));
        self.next += 1;
        self.next
    }

    fn get_capabilities(&self) -> Vec<String> {
        self.capabilities.clone()
    }
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(shown: &Shown, what: &str) {
    let start = Instant::now();
    while !shown.0.lock().unwrap().iter().any(|(s, _)| s == what) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no {what:?}; shown: {:?}",
            shown.0.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn notifies_pairing_and_driver_stop() {
    let Some(bus) = TestBus::start() else { return };
    let behaviour = Behaviour {
        pair_after: Some(Duration::from_millis(200)),
        step: Duration::from_millis(50),
        ..Behaviour::default()
    };
    let svc =
        FakeService::start(Some(&bus.address), scenario("ready").unwrap(), behaviour).unwrap();
    let shown = Shown::default();
    let _desktop = serve_desktop(&bus.address, &shown);
    let dir = std::env::temp_dir().join(format!("ruxone-notify-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("notify.toml");
    std::fs::write(&config, "connected = true\n").unwrap();
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .arg("--config")
            .arg(&config)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let start = Instant::now();
    let receiver = loop {
        if let Ok(s) = client.status()
            && s.receiver().is_some_and(|r| r.is_ready())
        {
            break s.receivers[0].clone();
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    };
    // Give the notifier time to subscribe before anything happens.
    std::thread::sleep(Duration::from_millis(500));
    client.start_pairing(&receiver, 30).unwrap();
    wait_for(&shown, "Xbox Series X|S controller paired");
    // connected = true in the settings file.
    wait_for(&shown, "Xbox Series X|S controller connected");
    drop(svc);
    wait_for(&shown, "Controller driver stopped");
    let _ = std::fs::remove_dir_all(&dir);
}

/// After resume the same controllers come back as new objects, identified a
/// little later: they connect, but nothing was paired.
#[test]
fn a_session_restart_is_not_a_pairing() {
    let Some(bus) = TestBus::start() else { return };
    let svc = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let shown = Shown::default();
    let _desktop = serve_desktop(&bus.address, &shown);
    let dir = std::env::temp_dir().join(format!("ruxone-notify-restart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("notify.toml");
    std::fs::write(&config, "connected = true\ndisconnected = true\n").unwrap();
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .arg("--config")
            .arg(&config)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // Give the notifier time to subscribe before anything happens.
    std::thread::sleep(Duration::from_millis(800));
    let pads = svc.restart_session();
    wait_for(&shown, "Xbox One controller disconnected");
    wait_for(&shown, "Xbox Series X|S controller disconnected");
    let back: Vec<_> = pads
        .iter()
        .rev()
        .map(|p| (svc.reassociate(p, ""), p.id.clone()))
        .collect();
    wait_for(&shown, "Xbox One controller connected");
    wait_for(&shown, "Xbox Series X|S controller connected");
    for (key, id) in back {
        svc.identify(key, id);
    }
    std::thread::sleep(Duration::from_millis(500));
    let shown = shown.0.lock().unwrap();
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(!shown.iter().any(|(s, _)| s.contains("paired")));
    let _ = std::fs::remove_dir_all(&dir);
}

fn serve_desktop(address: &str, shown: &Shown) -> zbus::blocking::Connection {
    serve_desktop_with(
        address,
        shown,
        &Buttons::default(),
        &["body"],
        Duration::ZERO,
    )
}

fn serve_desktop_with(
    address: &str,
    shown: &Shown,
    buttons: &Buttons,
    capabilities: &[&str],
    stall: Duration,
) -> zbus::blocking::Connection {
    zbus::blocking::connection::Builder::address(address)
        .unwrap()
        .name("org.freedesktop.Notifications")
        .unwrap()
        .serve_at(
            "/org/freedesktop/Notifications",
            Server {
                stall,
                shown: shown.clone(),
                buttons: buttons.clone(),
                capabilities: capabilities.iter().map(|&c| c.into()).collect(),
                next: 0,
            },
        )
        .unwrap()
        .build()
        .unwrap()
}

/// Batteries: low at start, the other one later, each its own notification;
/// back after a session restart with nothing reported yet, nothing is new.
#[test]
fn notifies_low_batteries() {
    let Some(bus) = TestBus::start() else { return };
    let svc = FakeService::start(
        Some(&bus.address),
        scenario("low-battery").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let shown = Shown::default();
    let _desktop = serve_desktop(&bus.address, &shown);
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .args(["--config", "/dev/null"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let first = "Xbox One controller: battery low";
    let second = "Xbox Series X|S controller: battery low";
    wait_for(&shown, first);
    // The other one is low too, but it charges until now.
    svc.update(|s| {
        if let Some(b) = &mut s.controllers[1].battery {
            b.charging_state = "discharging".into();
        }
    });
    wait_for(&shown, second);
    let pads = svc.restart_session();
    std::thread::sleep(Duration::from_millis(300));
    for pad in &pads {
        let mut unread = pad.clone();
        unread.battery = None;
        let key = svc.reassociate(&unread, "");
        svc.identify(key, pad.id.clone());
    }
    std::thread::sleep(Duration::from_millis(300));
    svc.update(|s| {
        for (now, before) in s.controllers.iter_mut().zip(&pads) {
            now.battery.clone_from(&before.battery);
        }
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        *shown.0.lock().unwrap(),
        [(first.to_owned(), 0), (second.to_owned(), 0)],
        "one each, neither replaces the other"
    );
}

#[test]
fn late_notification_server_still_gets_lasting_notices() {
    let (Some(system), Some(session)) = (TestBus::start(), TestBus::start()) else {
        return;
    };
    let _svc = FakeService::start(
        Some(&system.address),
        scenario("no-firmware").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args([
                "--address",
                &system.address,
                "--notify-address",
                &session.address,
            ])
            .args(["--config", "/dev/null"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    // The desktop's notification server starts a few seconds later.
    std::thread::sleep(Duration::from_secs(2));
    let shown = Shown::default();
    let _desktop = serve_desktop(&session.address, &shown);
    wait_for(&shown, "The receiver needs firmware");
}

/// An action the desktop app was asked for, and its token.
type Asked = (String, Option<String>);

/// The desktop app: what it was asked for.
#[derive(Clone, Default)]
struct DesktopApp(Arc<Mutex<Vec<Asked>>>);

#[interface(name = "org.freedesktop.Application")]
impl DesktopApp {
    fn activate_action(
        &self,
        name: String,
        parameter: Vec<zbus::zvariant::OwnedValue>,
        platform: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    ) {
        assert!(parameter.is_empty());
        let token = platform
            .get("activation-token")
            .and_then(|t| t.downcast_ref::<String>().ok());
        self.0.lock().unwrap().push((name, token));
    }
}

fn serve_app(address: &str, app: &DesktopApp) -> zbus::blocking::Connection {
    zbus::blocking::connection::Builder::address(address)
        .unwrap()
        .name(ruxone_client::desktop::APP_ID)
        .unwrap()
        .serve_at(ruxone_client::desktop::APP_PATH, app.clone())
        .unwrap()
        .build()
        .unwrap()
}

/// What the notification about missing firmware offers.
fn firmware_buttons(service: bool, capabilities: &[&str], app: bool) -> Option<Vec<String>> {
    let bus = TestBus::start()?;
    let behaviour = Behaviour {
        installer: service.then_some(Installer {
            takes: Duration::ZERO,
            answer: "ok",
        }),
        ..Behaviour::default()
    };
    let initial = scenario("no-firmware").unwrap();
    let _svc = FakeService::start(Some(&bus.address), initial, behaviour).unwrap();
    let (shown, buttons) = (Shown::default(), Buttons::default());
    let _desktop = serve_desktop_with(&bus.address, &shown, &buttons, capabilities, Duration::ZERO);
    let _app = app.then(|| serve_app(&bus.address, &DesktopApp::default()));
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .args(["--config", "/dev/null"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(&shown, "The receiver needs firmware");
    let buttons = buttons.lock().unwrap();
    Some(buttons[0].clone())
}

#[test]
fn download_is_offered_only_where_it_works() {
    let Some(all) = firmware_buttons(true, &["body", "actions"], true) else {
        return;
    };
    assert_eq!(all, [DOWNLOAD, "Download firmware…"]);
    for (service, capabilities, app) in [
        (false, &["body", "actions"][..], true),
        (true, &["body"][..], true),
        (true, &["body", "actions"][..], false),
    ] {
        let none = firmware_buttons(service, capabilities, app).unwrap();
        assert!(
            none.is_empty(),
            "{service} {capabilities:?} {app}: {none:?}"
        );
    }
}

#[test]
fn download_opens_the_desktop_app() {
    let Some(bus) = TestBus::start() else { return };
    let behaviour = Behaviour {
        installer: Some(Installer {
            takes: Duration::ZERO,
            answer: "ok",
        }),
        ..Behaviour::default()
    };
    let initial = scenario("no-firmware").unwrap();
    let _svc = FakeService::start(Some(&bus.address), initial, behaviour).unwrap();
    let shown = Shown::default();
    let desktop = serve_desktop_with(
        &bus.address,
        &shown,
        &Buttons::default(),
        &["actions"],
        Duration::ZERO,
    );
    let app = DesktopApp::default();
    let _app = serve_app(&bus.address, &app);
    let _notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .args(["--config", "/dev/null"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(&shown, "The receiver needs firmware");
    // Give the notifier time to read the ID it was given.
    std::thread::sleep(Duration::from_millis(300));
    let signal = |name: &str, id: u32, text: &str| {
        let path = "/org/freedesktop/Notifications";
        let interface = "org.freedesktop.Notifications";
        desktop
            .emit_signal(None::<&str>, path, interface, name, &(id, text))
            .unwrap();
    };
    // Another program that pretends, another program's notification, another button, then ours: the token
    // of another one is not passed on.
    let other = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .unwrap();
    other
        .emit_signal(
            None::<&str>,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(1_u32, DOWNLOAD),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    signal("ActionInvoked", 7, DOWNLOAD);
    signal("ActionInvoked", 1, "default");
    signal("ActivationToken", 7, "other");
    signal("ActionInvoked", 1, DOWNLOAD);
    signal("ActivationToken", 1, "token");
    signal("ActionInvoked", 1, DOWNLOAD);
    let start = Instant::now();
    while app.0.lock().unwrap().len() < 2 {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let action = || ruxone_client::desktop::DOWNLOAD_FIRMWARE.to_owned();
    assert_eq!(
        *app.0.lock().unwrap(),
        [(action(), None), (action(), Some("token".into()))]
    );
}

/// A notification server that hangs for a while: tried again on the same
/// connection, with one thread for its buttons.
#[test]
fn a_slow_server_leaves_no_threads_behind() {
    let Some(bus) = TestBus::start() else { return };
    let initial = scenario("no-firmware").unwrap();
    let _svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let shown = Shown::default();
    let stall = Duration::from_secs(6);
    let _desktop = serve_desktop_with(&bus.address, &shown, &Buttons::default(), &[], stall);
    let notify = Kill(
        Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
            .args(["--address", &bus.address, "--notify-address", &bus.address])
            .args(["--config", "/dev/null"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while shown.0.lock().unwrap().len() < 2 {
        assert!(start.elapsed() < Duration::from_secs(20), "not tried again");
        std::thread::sleep(Duration::from_millis(50));
    }
    let threads = std::fs::read_dir(format!("/proc/{}/task", notify.0.id())).unwrap();
    let actions = threads
        .filter_map(|t| std::fs::read_to_string(t.unwrap().path().join("comm")).ok())
        .filter(|name| name.trim() == "ruxone-actions")
        .count();
    assert_eq!(actions, 1);
}

#[test]
fn config_errors_do_not_echo_the_file() {
    let dir = std::env::temp_dir().join(format!("ruxone-notify-cfg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("notify.toml");
    std::fs::write(&config, "paired = \"0a0b0c0d0e0f\"\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
        .args(["--address", "unix:path=/nonexistent"])
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("line 1"), "{err}");
    assert!(!err.contains("0a0b0c"), "{err}");
    std::fs::write(&config, "driver_error_interval_minutes = 1\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_ruxone-notify"))
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}
