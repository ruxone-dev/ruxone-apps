// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxonectl` against the fake service on a private bus: output, JSON and
//! exit codes. Skipped when `dbus-daemon` is missing.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::{Command, Output};
use std::time::Duration;

use ruxone_fake_service::{
    Behaviour, CallLog, FakeService, FixedService, Kernel, TestBus, Versions, cable, scenario,
};

fn ctl(bus: &TestBus, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ruxonectl"))
        .arg("--address")
        .arg(&bus.address)
        .arg("--no-ask")
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn serve(bus: &TestBus, name: &str, behaviour: Behaviour) -> FakeService {
    let svc = FakeService::start(Some(&bus.address), scenario(name).unwrap(), behaviour).unwrap();
    until_served(bus, name);
    svc
}

/// As [`serve`], with a kernel driver that has only some features.
fn serve_kernel(bus: &TestBus, name: &str, kernel: Kernel) -> FakeService {
    let initial = scenario(name).unwrap();
    let svc = FakeService::start_kernel(Some(&bus.address), initial, Behaviour::default(), kernel)
        .unwrap();
    until_served(bus, name);
    svc
}

/// The first snapshot is published by the backend thread: wait for it.
fn until_served(bus: &TestBus, name: &str) {
    let want = scenario(name).unwrap();
    let client =
        ruxone_client::Client::connect(&ruxone_client::Bus::Address(bus.address.clone())).unwrap();
    let start = std::time::Instant::now();
    while !client.status().is_ok_and(|s| {
        s.receiver()
            .is_some_and(|r| r.state == want.receiver.state.as_str())
            && s.controllers().count() == want.controllers.len()
    }) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "fake service did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn error(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Every command with a kernel driver that only pairs, sends input and
/// rumbles: what it lacks fails with the reason, without asking the service.
#[test]
fn a_reduced_driver_is_not_asked_for_what_it_lacks() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve_kernel(&bus, "two-pads", Kernel::reduced());
    let log = CallLog::start(&bus.address).unwrap();
    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(s["backend"], "ruxone");
    assert_eq!(
        s["features"],
        serde_json::json!(["pairing", "input", "rumble", "serial", "names"])
    );
    let id = s["receivers"][0]["controllers"][0]["id"].as_str().unwrap();
    let pad = &id[..8];
    let o = ctl(&bus, &["status"]);
    assert_eq!(code(&o), 0, "{o:?}");
    assert!(text(&o).contains("Pairing      off"), "{}", text(&o));
    assert!(!text(&o).contains("Battery"), "{}", text(&o));

    for (args, why) in [
        (vec!["disconnect", pad], "cannot turn controllers off"),
        (vec!["trigger-rumble", pad], "rumble on the triggers"),
        (vec!["trigger-rumble", pad, "on"], "rumble on the triggers"),
        (vec!["chatpad", pad], "cannot let a Chatpad type"),
        (vec!["chatpad", pad, "on"], "cannot let a Chatpad type"),
        (vec!["profile", pad], "keeps no profiles"),
        (vec!["profile", pad, "add", "Racing"], "keeps no profiles"),
        (vec!["profile", pad, "next"], "keeps no profiles"),
        (vec!["remap", pad, "a=b"], "cannot remap buttons"),
        (vec!["remap", pad, "--reset"], "cannot remap buttons"),
        (vec!["tune", pad, "left-inner=10"], "keeps no tuning"),
        (vec!["tune", pad, "--reset"], "keeps no tuning"),
        (vec!["wake", "off"], "this driver cannot do it"),
        (vec!["idle", "30"], "does not switch idle controllers off"),
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 1, "{args:?}: {o:?}");
        assert!(error(&o).contains(why), "{args:?}: {o:?}");
    }
    assert_eq!(log.calls(), [], "nothing was asked for");
    // What it can say about them is still shown.
    assert!(text(&ctl(&bus, &["wake"])).contains("unsupported"));
    let never = "never switched off (this driver does not switch idle controllers off, or was started that way)";
    assert!(text(&ctl(&bus, &["idle"])).contains(never));
    assert!(text(&ctl(&bus, &["status"])).contains("Idle off     Never (fixed)\n"));
    assert!(text(&ctl(&bus, &["tune", pad])).contains("keeps no tuning"));

    // What it has works.
    for args in [
        vec!["rumble", pad],
        vec!["identify", pad],
        vec!["rename", pad, "Couch"],
        vec!["pair"],
        vec!["stop-pairing"],
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 0, "{args:?}: {o:?}");
    }
    let methods: Vec<String> = log.calls().into_iter().map(|c| c.method).collect();
    assert_eq!(
        methods,
        [
            "TestRumble",
            "Identify",
            "Rename",
            "StartPairing",
            "StopPairing"
        ]
    );
    assert_eq!(log.refused(), []);
}

/// A driver with nothing: every action is refused here, and the status
/// has no line about pairing.
#[test]
fn a_driver_without_features_is_asked_for_nothing() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve_kernel(&bus, "two-pads", Kernel::new("ruxone_c", &[]));
    let log = CallLog::start(&bus.address).unwrap();
    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(s["features"], serde_json::json!([]));
    let c = &s["receivers"][0]["controllers"][0];
    assert_eq!(c["id_stable"], false);
    let pad = &c["id"].as_str().unwrap()[..8];
    assert!(!text(&ctl(&bus, &["status"])).contains("Pairing"));
    for args in [
        vec!["pair"],
        vec!["pair", "--wait"],
        vec!["stop-pairing"],
        vec!["rumble", pad],
        vec!["identify", pad],
        vec!["rename", pad, "Couch"],
        vec!["disconnect", pad],
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 1, "{args:?}: {o:?}");
        assert!(error(&o).contains("this driver"), "{args:?}: {o:?}");
    }
    assert_eq!(log.calls(), []);
}

/// The rumble strength alone is missing, and wake is fixed.
#[test]
fn one_missing_word_refuses_only_its_own() {
    let Some(bus) = TestBus::start() else { return };
    let list: Vec<&str> = ruxone_client::features::ALL
        .into_iter()
        .filter(|f| !["rumble-strength", "wake"].contains(f))
        .collect();
    let _svc = FixedService::listing(&bus.address, &list).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let o = ctl(&bus, &["tune", "couch", "left-inner=5", "rumble=50"]);
    assert_eq!(code(&o), 1, "{o:?}");
    assert!(error(&o).contains("rumble: this driver cannot change the rumble strength"));
    let o = ctl(&bus, &["wake", "off"]);
    assert_eq!(code(&o), 1, "{o:?}");
    assert!(error(&o).contains("the wake setting cannot be changed: it was fixed"));
    assert_eq!(log.calls(), []);
    assert_eq!(code(&ctl(&bus, &["tune", "couch", "left-inner=5"])), 0);
    assert!(log.called("SetTuning"));
}

/// A service from before the feature list is asked for everything.
#[test]
fn a_service_without_a_feature_list_works_as_before() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = FixedService::older(&bus.address).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(s["interface_version"], "1.9");
    assert!(s["features"].is_null());
    for args in [
        vec!["stop-pairing"],
        vec!["rename", "couch", "Desk"],
        vec!["rumble", "couch"],
        vec!["disconnect", "couch"],
        vec!["trigger-rumble", "couch", "on"],
        vec!["profile", "couch", "next"],
        vec!["remap", "couch", "a=b"],
        vec!["tune", "couch", "rumble=50"],
        vec!["wake", "off"],
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 0, "{args:?}: {o:?}");
    }
    // Identify came later than this service.
    let o = ctl(&bus, &["identify", "couch"]);
    assert_eq!(code(&o), 1, "{o:?}");
    assert!(error(&o).contains("too old"), "{o:?}");
    // So did the Chatpad and the idle time.
    for args in [vec!["chatpad", "couch"], vec!["chatpad", "couch", "on"]] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 1, "{o:?}");
        assert!(error(&o).contains("too old"), "{o:?}");
    }
    for args in [vec!["idle"], vec!["idle", "30"]] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 1, "{o:?}");
        assert!(error(&o).contains("too old for the idle time"), "{o:?}");
    }
    assert!(!text(&ctl(&bus, &["status"])).contains("Idle off"));
    let methods: Vec<String> = log.calls().into_iter().map(|c| c.method).collect();
    assert_eq!(
        methods,
        [
            "StopPairing",
            "Rename",
            "TestRumble",
            "Disconnect",
            "SetTriggerRumble",
            "SelectProfile",
            "SetButtonMap",
            "SetTuning",
            "SetControllerWake"
        ]
    );
    assert_eq!(log.refused(), []);
}

#[test]
fn no_service_exit_code() {
    let Some(bus) = TestBus::start() else { return };
    let o = ctl(&bus, &["status"]);
    assert_eq!(code(&o), 5, "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("not running"));
    let o = ctl(&bus, &["--json", "list"]);
    assert_eq!(code(&o), 5);
    let err: serde_json::Value = serde_json::from_slice(&o.stderr).unwrap();
    assert_eq!(err["exit_code"], 5);
}

#[test]
fn status_list_and_rename() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus, "two-pads", Behaviour::default());
    let o = ctl(&bus, &[]);
    assert_eq!(code(&o), 0, "{o:?}");
    let out = text(&o);
    assert!(
        out.contains("Receiver     Ready · 045e:02fe · channel 165"),
        "{out}"
    );
    assert!(out.contains("Controllers  2"), "{out}");
    assert!(out.contains("Battery normal (charging)"), "{out}");

    let o = ctl(&bus, &["--json", "list"]);
    let list: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = list[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 32);
    assert!(list[0].get("path").is_none());
    assert_eq!(list[0]["battery_level"], "normal");
    assert_eq!(list[0]["charging_state"], "charging");

    let o = ctl(&bus, &["rename", &id[..6], "Couch"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let o = ctl(&bus, &["ls"]);
    assert!(text(&o).contains("Couch"), "{}", text(&o));
    assert_eq!(code(&ctl(&bus, &["rumble", "couch"])), 0);
    let o = ctl(&bus, &["identify", "couch"]);
    assert_eq!(code(&o), 0, "{o:?}");
    assert_eq!(text(&o), "Couch rumbles and blinks now\n");

    // Disconnect needs the whole name; rumble takes its start.
    assert_eq!(code(&ctl(&bus, &["disconnect", "cou"])), 7);
    // A closed stdout after a successful action is not an error.
    let o = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "(sleep 0.2; '{}' --address '{}' --no-ask rumble couch) | true",
            env!("CARGO_BIN_EXE_ruxonectl"),
            bus.address
        ))
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&o.stderr).contains("panicked"),
        "{o:?}"
    );

    // Not found, ambiguous and slot numbers: exit 7.
    assert_eq!(code(&ctl(&bus, &["rumble", "nobody"])), 7);
    assert_eq!(code(&ctl(&bus, &["rumble", "1"])), 7);
    // Invalid name: usage (2).
    assert_eq!(code(&ctl(&bus, &["rename", "couch", " x"])), 2);
    // Usage error from clap.
    assert_eq!(code(&ctl(&bus, &["rename"])), 2);
}

#[test]
fn trigger_rumble_setting() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus, "two-pads", Behaviour::default());
    let o = ctl(&bus, &["--json", "list"]);
    let list: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = |n: usize| list[n]["id"].as_str().unwrap()[..8].to_owned();
    let (a, b) = (id(0), id(1));
    let state = |id: &str| text(&ctl(&bus, &["--json", "trigger-rumble", id]));
    assert_eq!(state(&a), "{\"trigger_rumble\":\"off\"}\n");
    let o = ctl(&bus, &["trigger-rumble", &a, "on"]);
    assert_eq!(code(&o), 0, "{o:?}");
    assert_eq!(state(&a), "{\"trigger_rumble\":\"on\"}\n");
    assert_eq!(state(&b), "{\"trigger_rumble\":\"off\"}\n");
    assert!(text(&ctl(&bus, &["trigger-rumble", &a])).ends_with(": on\n"));
    assert_eq!(code(&ctl(&bus, &["trigger-rumble", "nobody", "on"])), 7);
}

#[test]
fn chatpad_setting() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus, "two-pads", Behaviour::default());
    let o = ctl(&bus, &["--json", "list"]);
    let list: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = |n: usize| list[n]["id"].as_str().unwrap()[..8].to_owned();
    let (a, b) = (id(0), id(1));
    assert_eq!(list[0]["chatpad"], "off");
    let state = |id: &str| text(&ctl(&bus, &["--json", "chatpad", id]));
    assert_eq!(state(&a), "{\"chatpad\":\"off\"}\n");
    // On says what that means, off does not need to.
    let o = ctl(&bus, &["chatpad", &a, "on"]);
    assert_eq!(code(&o), 0, "{o:?}");
    assert!(text(&o).starts_with(ruxone_client::wording::CHATPAD_RISK));
    assert!(text(&o).ends_with(": on, it can type\n"), "{o:?}");
    assert_eq!(state(&a), "{\"chatpad\":\"on\"}\n");
    assert_eq!(state(&b), "{\"chatpad\":\"off\"}\n");
    assert!(text(&ctl(&bus, &["chatpad", &a])).ends_with(": on\n"));
    let o = ctl(&bus, &["chatpad", &a, "off"]);
    assert!(!text(&o).contains("serial number"), "{o:?}");
    assert_eq!(state(&a), "{\"chatpad\":\"off\"}\n");
    assert_eq!(code(&ctl(&bus, &["chatpad", "nobody", "on"])), 7);
}

#[test]
fn profiles_and_remap() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus, "two-pads", Behaviour::default());
    let o = ctl(&bus, &["--json", "list"]);
    let list: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = |n: usize| list[n]["id"].as_str().unwrap()[..8].to_owned();
    let (a, b) = (id(0), id(1));
    assert_eq!(list[0]["profiles"], serde_json::json!(["Default"]));
    assert_eq!(list[0]["active_profile"], "Default");
    let profiles = |id: &str| -> serde_json::Value {
        serde_json::from_slice(&ctl(&bus, &["--json", "profile", id]).stdout).unwrap()
    };
    assert_eq!(code(&ctl(&bus, &["profile", &a, "add", "Racing"])), 0);
    assert_eq!(
        code(&ctl(&bus, &["profile", &a, "add", "Racing"])),
        2,
        "taken"
    );
    assert_eq!(code(&ctl(&bus, &["profile", &a, "add", " x"])), 2);
    assert_eq!(
        profiles(&a),
        serde_json::json!({"profiles": ["Default", "Racing"], "active": "Default", "button": "off"})
    );
    assert_eq!(code(&ctl(&bus, &["profile", &a, "next"])), 0);
    assert_eq!(profiles(&a)["active"], "Racing");
    assert_eq!(
        profiles(&b)["active"],
        "Default",
        "the other pad keeps its own"
    );
    let o = ctl(&bus, &["remap", &a, "a=b", "b=a", "p1=off"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let map = |id: &str| -> serde_json::Value {
        serde_json::from_slice(&ctl(&bus, &["--json", "remap", id]).stdout).unwrap()
    };
    assert_eq!(
        map(&a),
        serde_json::json!({"profile": "Racing", "button_map": {"a": "b", "b": "a", "p1": "off"}})
    );
    assert!(text(&ctl(&bus, &["remap", &a])).contains("  a -> b\n"));
    assert_eq!(code(&ctl(&bus, &["remap", &a, "a=z"])), 2);
    assert_eq!(code(&ctl(&bus, &["remap", &a, "a"])), 2);
    // The Default profile still sends every button as it is.
    assert_eq!(code(&ctl(&bus, &["profile", &a, "use", "Default"])), 0);
    assert_eq!(map(&a)["button_map"], serde_json::json!({}));
    assert_eq!(code(&ctl(&bus, &["profile", &a, "select", "Racing"])), 0);
    assert_eq!(code(&ctl(&bus, &["remap", &a, "--reset"])), 0);
    assert_eq!(map(&a)["button_map"], serde_json::json!({}));
    assert_eq!(
        code(&ctl(&bus, &["profile", &a, "rename", "Racing", "Couch"])),
        0
    );
    let button = |args: &[&str]| ctl(&bus, &[&["profile", &a, "button"], args].concat());
    assert_eq!(button(&[]).stdout, b"off\n");
    assert_eq!(code(&button(&["guide"])), 2);
    assert_eq!(code(&button(&["view"])), 0);
    assert_eq!(button(&[]).stdout, b"view\n");
    assert_eq!(code(&ctl(&bus, &["profile", &a, "remove", "Default"])), 2);
    assert_eq!(code(&ctl(&bus, &["profile", &a, "remove", "Couch"])), 0);
    assert_eq!(
        profiles(&a),
        serde_json::json!({"profiles": ["Default"], "active": "Default", "button": "view"})
    );
    assert_eq!(code(&ctl(&bus, &["profile", "nobody"])), 7);
}

#[test]
fn idle_time() {
    let Some(bus) = TestBus::start() else { return };
    let svc = serve(&bus, "ready", Behaviour::default());
    assert!(text(&ctl(&bus, &["status"])).contains("Idle off     After 15 min\n"));
    let o = ctl(&bus, &["idle", "90"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let shown = "Idle controllers: switched off after 1 h 30 min\n";
    assert_eq!(text(&o), shown);
    assert_eq!(text(&ctl(&bus, &["idle"])), shown);
    let o = ctl(&bus, &["--json", "idle"]);
    assert_eq!(text(&o), "{\"idle_power_off\":90}\n");
    for never in ["never", "0"] {
        assert_eq!(code(&ctl(&bus, &["idle", "1440"])), 0);
        assert_eq!(code(&ctl(&bus, &["idle", never])), 0);
        assert!(text(&ctl(&bus, &["idle"])).ends_with(": never switched off\n"));
    }
    for wrong in ["1441", "-1", "soon", "1.5", ""] {
        let o = ctl(&bus, &["idle", wrong]);
        assert_eq!(code(&o), 2, "{wrong}: {o:?}");
    }
    drop(svc);

    // Fixed when the driver was started: shown, not changed.
    let fixed = Behaviour {
        idle_fixed: Some(20),
        ..Behaviour::default()
    };
    let _svc = serve(&bus, "ready", fixed);
    let log = CallLog::start(&bus.address).unwrap();
    let shown = text(&ctl(&bus, &["idle"]));
    assert!(
        shown.ends_with("after 20 min (it was fixed when the driver was started)\n"),
        "{shown}"
    );
    let o = ctl(&bus, &["idle", "30"]);
    assert_eq!(code(&o), 1, "{o:?}");
    assert!(error(&o).contains("the idle time cannot be changed: it was fixed"));
    assert_eq!(log.calls(), []);
}

#[test]
fn wake_setting() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(&bus, "ready", Behaviour::default());
    assert!(text(&ctl(&bus, &["status"])).contains("On (Guide button)"));
    let o = ctl(&bus, &["wake", "off"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let o = ctl(&bus, &["--json", "wake"]);
    assert_eq!(text(&o), "{\"controller_wake\":\"off\"}\n");
    assert_eq!(code(&ctl(&bus, &["wake", "on"])), 0);
    assert!(text(&ctl(&bus, &["wake"])).ends_with(": on\n"));
    assert_eq!(code(&ctl(&bus, &["wake", "maybe"])), 2);
}

#[test]
fn pair_wait_and_not_ready() {
    let Some(bus) = TestBus::start() else { return };
    let svc = serve(
        &bus,
        "ready",
        Behaviour {
            pair_after: Some(Duration::from_millis(300)),
            step: Duration::from_millis(50),
            ..Behaviour::default()
        },
    );
    let o = ctl(&bus, &["--json", "pair", "--wait", "--timeout", "10"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let paired: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(paired["event"], "paired");
    assert_eq!(paired["controller"]["state"], "connected");

    // Nobody answers a 1 s window: exit 1, soon after it timed out, with
    // a JSON error on stderr.
    svc.set_behaviour(Behaviour::default());
    let start = std::time::Instant::now();
    let o = ctl(&bus, &["--json", "pair", "--wait", "-t", "1"]);
    assert_eq!(code(&o), 1, "{o:?}");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    let err: serde_json::Value = serde_json::from_slice(&o.stderr).unwrap();
    assert_eq!(err["exit_code"], 1);
    drop(svc);

    let _svc = serve(&bus, "no-firmware", Behaviour::default());
    let o = ctl(&bus, &["status"]);
    assert!(text(&o).contains("Firmware needed"), "{}", text(&o));
    let o = ctl(&bus, &["pair"]);
    assert_eq!(code(&o), 1, "{o:?}");
}

#[test]
fn status_right_after_pair_and_stop() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = serve(
        &bus,
        "ready",
        Behaviour {
            react_after: Duration::from_millis(300),
            ..Behaviour::default()
        },
    );
    assert_eq!(code(&ctl(&bus, &["pair"])), 0);
    let out = text(&ctl(&bus, &["status"]));
    assert!(out.contains("Pairing      on, "), "{out}");
    assert_eq!(code(&ctl(&bus, &["stop-pairing"])), 0);
    let out = text(&ctl(&bus, &["status"]));
    assert!(out.contains("Pairing      off"), "{out}");
}

#[test]
fn status_while_a_controller_is_identified() {
    let Some(bus) = TestBus::start() else { return };
    let svc = serve(&bus, "two-pads", Behaviour::default());
    svc.update(|s| s.controllers[0].id = None);
    let start = std::time::Instant::now();
    loop {
        let out = text(&ctl(&bus, &["status"]));
        if out.contains("  Identifying… (Xbox One controller)") {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{out}");
    }
}

#[test]
fn several_receivers_are_shown_and_named() {
    let Some(bus) = TestBus::start() else { return };
    let svc = serve(&bus, "ready", Behaviour::default());
    let mut second = scenario("two-pads").unwrap();
    second.receiver.channel = 36;
    for c in &mut second.controllers {
        c.key += 100;
    }
    let other = svc.add_receiver(1, second).unwrap();
    let client =
        ruxone_client::Client::connect(&ruxone_client::Bus::Address(bus.address.clone())).unwrap();
    let start = std::time::Instant::now();
    while client.status().map_or(0, |s| s.controllers().count()) != 2 {
        assert!(start.elapsed() < Duration::from_secs(5), "second receiver");
        std::thread::sleep(Duration::from_millis(10));
    }
    let o = ctl(&bus, &["status"]);
    let out = text(&o);
    assert!(out.contains("Receiver 0 "), "{out}");
    assert!(out.contains("Receiver 1 "), "{out}");
    assert!(out.contains("channel 36"), "{out}");
    let o = ctl(&bus, &["--json", "status"]);
    let status: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(status["receivers"][1]["name"], "receiver1");
    // Two are ready: pairing needs a choice.
    let o = ctl(&bus, &["pair"]);
    assert_eq!(code(&o), 2, "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("--receiver"));
    // None is pairing: nothing to stop, and no choice needed.
    let o = ctl(&bus, &["stop-pairing"]);
    assert_eq!(code(&o), 0, "{o:?}");
    assert!(svc.commands().is_empty() && other.try_command().is_none());
    let o = ctl(&bus, &["pair", "--receiver", "1", "-t", "30"]);
    assert_eq!(code(&o), 0, "{o:?}");
    let start = std::time::Instant::now();
    let command = loop {
        if let Some(c) = other.try_command() {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no command");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(format!("{command:?}"), "StartPairing { seconds: 30 }");
    assert!(svc.commands().is_empty());
    assert_eq!(code(&ctl(&bus, &["pair", "--receiver", "7"])), 2);
}

#[test]
fn status_shows_versions_and_a_link_without_encryption() {
    let Some(bus) = TestBus::start() else { return };
    let versions = Versions {
        firmware: "5.23.6.0",
        hardware: "5.1.0.0",
        authenticated: false,
    };
    let service = FixedService::versions(Some(&bus.address), versions).unwrap();
    let out = text(&ctl(&bus, &["status"]));
    assert!(
        out.contains("    Firmware 5.23.6.0 · hardware 5.1.0.0\n"),
        "{out}"
    );
    assert!(out.contains("the link is not encrypted"), "{out}");
    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let c = &s["receivers"][0]["controllers"][0];
    assert_eq!(c["firmware_version"], "5.23");
    assert_eq!(c["firmware_version_full"], "5.23.6.0");
    assert_eq!(c["hardware_version"], "5.1.0.0");
    assert_eq!(c["authenticated"], false);
    assert!(!out.contains("Newer version"), "{out}");
    drop(service);

    let old = Versions {
        firmware: "5.17.3202.0",
        ..versions
    };
    let service = FixedService::versions(Some(&bus.address), old).unwrap();
    let out = text(&ctl(&bus, &["status"]));
    assert!(out.contains("    Newer version known: "), "{out}");
    drop(service);

    let _older = FixedService::older(&bus.address).unwrap();
    let out = text(&ctl(&bus, &["status"]));
    assert!(!out.contains("Firmware"), "{out}");
    assert!(!out.contains("encrypted"), "{out}");
    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let c = &s["receivers"][0]["controllers"][0];
    assert!(c["authenticated"].is_null(), "not known");
}

#[test]
fn status_shows_the_warning_of_a_ready_receiver() {
    let Some(bus) = TestBus::start() else { return };
    let mut initial = scenario("ready").unwrap();
    initial.receiver.detail = "the radio seems to send no beacons".into();
    let address = Some(bus.address.as_str());
    let _svc = FakeService::start(address, initial, Behaviour::default()).unwrap();
    until_served(&bus, "ready");
    let out = text(&ctl(&bus, &["status"]));
    let warning = "             The radio seems to send no beacons.\n";
    assert!(out.contains(warning), "{out}");
}

/// Only `ruxone-pads`, with two controllers on a cable.
#[test]
fn controllers_on_a_cable_without_a_driver() {
    let Some(bus) = TestBus::start() else { return };
    let svc = FakeService::start_pads(Some(&bus.address), cable(), Behaviour::default()).unwrap();
    let client =
        ruxone_client::Client::connect(&ruxone_client::Bus::Address(bus.address.clone())).unwrap();
    let start = std::time::Instant::now();
    while !client.status().is_ok_and(|s| s.controllers().count() == 2) {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    let o = ctl(&bus, &["status"]);
    let t = text(&o);
    assert_eq!(code(&o), 0, "{o:?}");
    assert!(t.contains("Receiver     Not needed for the cable"), "{t}");
    assert!(t.contains("Cable        ruxone-pads "), "{t}");
    assert!(t.contains("Controllers  2"), "{t}");
    assert!(
        !t.contains("not running") && !t.contains("No receiver"),
        "{t}"
    );
    let t = text(&ctl(&bus, &["list"]));
    assert_eq!(
        t.lines().filter(|l| l.contains(" cable ")).count(),
        2,
        "{t}"
    );

    let o = ctl(&bus, &["--json", "status"]);
    let s: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(s["backend"], "");
    assert_eq!(s["pads"]["backend"], "ruxone-pads");
    let c = &s["without_receiver"][0];
    assert_eq!(
        (&c["connection"], &c["driver"]),
        (&"cable".into(), &"xpad".into())
    );
    let id = |i: usize| {
        let c = &s["without_receiver"][i];
        c["id"].as_str().unwrap()[..8].to_owned()
    };
    let (series, elite) = (id(0), id(1));
    for args in [
        vec!["rename", &series, "Desk"],
        vec!["tune", "Desk", "left-inner=10"],
        vec!["remap", "Desk", "a=b"],
        vec!["profile", "Desk", "add", "Racing"],
        vec!["rumble", "Desk"],
        vec!["identify", "Desk"],
        vec!["rename", &elite, "Elite"],
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 0, "{args:?}: {o:?}");
    }
    for (args, why) in [
        (
            vec!["tune", "Elite", "left-inner=10"],
            "cannot be tuned on a cable yet",
        ),
        (
            vec!["disconnect", "Desk"],
            "on a cable cannot be turned off",
        ),
        (vec!["chatpad", "Desk", "on"], "cannot let a Chatpad type"),
    ] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 1, "{args:?}: {o:?}");
        assert!(error(&o).contains(why), "{args:?}: {o:?}");
    }
    // What needs the driver's service says that it is missing.
    for args in [vec!["pair"], vec!["wake", "on"], vec!["idle", "5"]] {
        let o = ctl(&bus, &args);
        assert_eq!(code(&o), 5, "{args:?}: {o:?}");
    }
    // Nothing plugged in: now the driver is worth a word.
    svc.update(|s| s.controllers.clear());
    let start = std::time::Instant::now();
    while !text(&ctl(&bus, &["status"])).contains("Driver       not running") {
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
