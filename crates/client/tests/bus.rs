// SPDX-License-Identifier: GPL-2.0-or-later
//! The client against the real `org.ruxone.Manager1` server with a scripted
//! backend on a private `dbus-daemon` (skipped when it is not installed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use ruxone_client::follow::{Link, Update, follow};
use ruxone_client::resolve::find_controller;
use ruxone_client::{Bus, Client, ClientError, Event, GuideLight, GuideLightSetting, exit};
use ruxone_fake_service::{
    Behaviour, Call, CallLog, FakeService, FixedService, Kernel, TestBus, Versions, cable,
    connected, on_cable, scenario,
};
use ruxone_ipc::{Command, ControllerState, ReceiverState};

const WAIT: Duration = Duration::from_secs(9);

fn setup(name: &str, behaviour: Behaviour) -> Option<(TestBus, FakeService, Client)> {
    let bus = TestBus::start()?;
    let service =
        FakeService::start(Some(&bus.address), scenario(name).unwrap(), behaviour).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    Some((bus, service, client))
}

/// Poll the client until `check` holds on a fresh status.
fn eventually(client: &Client, what: &str, check: impl Fn(&ruxone_client::Status) -> bool) {
    let start = Instant::now();
    loop {
        if client.status().is_ok_and(|s| check(&s)) {
            return;
        }
        assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn reads_status() {
    let Some((_bus, _svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let s = client.status().unwrap();
    assert_eq!(s.backend, "ruxone-us");
    assert_eq!(
        s.interface_version,
        format!("1.{}", ruxone_ipc::VERSION_MINOR)
    );
    assert_eq!(s.supported_products, vec![0x02fe]);
    let r = s.receiver().unwrap();
    assert_eq!(r.state(), Some(ReceiverState::Ready));
    assert_eq!(
        (r.vendor_id, r.product_id, r.channel),
        (0x045e, 0x02fe, 165)
    );
    let models: Vec<&str> = s.controllers().map(|c| c.model.as_str()).collect();
    assert_eq!(
        models,
        ["Xbox One controller", "Xbox Series X|S controller"]
    );
    assert!(s.controllers().all(|c| c.id.len() == 32 && c.id_stable));
    assert_eq!(s.controllers().next().unwrap().firmware_version, "5.23");
}

#[test]
fn no_service_and_unknown_major() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let e = client.status().unwrap_err();
    assert_eq!(e, ClientError::NoService);
    assert_eq!(e.exit_code(), exit::NO_SERVICE);

    // Only a future major version runs: refuse, do not guess.
    let other = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name("org.ruxone.Manager2")
        .unwrap()
        .build()
        .unwrap();
    let e = client.status().unwrap_err();
    assert_eq!(e, ClientError::UnknownMajor(2));
    assert_eq!(e.exit_code(), exit::UNKNOWN_MAJOR);
    drop(other);
}

#[test]
fn methods_reach_the_backend() {
    let Some((_bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let s = client.status().unwrap();
    let r = s.receiver().unwrap();
    client.start_pairing(r, 0).unwrap();
    eventually(&client, "pairing open", |s| s.receiver().unwrap().pairing);
    client.stop_pairing(r).unwrap();
    eventually(&client, "pairing closed", |s| {
        !s.receiver().unwrap().pairing
    });

    let first = s.controllers().next().unwrap();
    let short = first.short_id().to_owned();
    client.rename(first, "Couch").unwrap();
    eventually(&client, "name", |s| {
        s.controllers().any(|c| c.name == "Couch")
    });
    let s = client.status().unwrap();
    assert_eq!(find_controller(&s, "couch").unwrap().short_id(), short);
    // Rejected locally, before the bus.
    assert!(matches!(
        client.rename(first, " x"),
        Err(ClientError::InvalidArgs(_))
    ));

    let second = s.controllers().nth(1).unwrap().clone();
    client.test_rumble(&second).unwrap();
    client
        .set_guide_light(
            &second,
            GuideLightSetting::AT_CONNECT.with_light(GuideLight::Blinking),
        )
        .unwrap();
    client
        .set_guide_light(&second, GuideLightSetting::AT_CONNECT.step(true))
        .unwrap();
    client
        .set_guide_light(
            &second,
            GuideLightSetting::AT_CONNECT.with_light(GuideLight::Off),
        )
        .unwrap();
    client.set_controller_wake(&s, false).unwrap();
    eventually(&client, "wake off", |s| s.controller_wake == "off");
    assert_eq!(s.idle_power_off, Some(15));
    client.set_idle_power_off(&s, 0).unwrap();
    eventually(&client, "never", |s| s.idle_power_off == Some(0));
    assert!(matches!(
        client.set_idle_power_off(&s, 1441),
        Err(ClientError::InvalidArgs(_))
    ));
    client.disconnect(&second).unwrap();
    eventually(&client, "one controller", |s| s.controllers().count() == 1);
    let cmds = svc.commands();
    assert!(
        cmds.contains(&Command::StartPairing { seconds: 60 }),
        "{cmds:?}"
    );
    assert!(cmds.contains(&Command::StopPairing));
    assert!(cmds.iter().any(|c| matches!(c, Command::TestRumble { .. })));
    assert!(cmds.iter().any(|c| matches!(c, Command::Disconnect { .. })));
    let leds: Vec<(u8, u8)> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::SetGuideLed {
                mode, brightness, ..
            } => Some((*mode, *brightness)),
            _ => None,
        })
        .collect();
    assert_eq!(leds, [(3, 20), (1, 26), (0, 0)]);

    // The controller is gone: calls on its object fail as not found.
    let e = client.test_rumble(&second).unwrap_err();
    assert_eq!(e.exit_code(), exit::NOT_FOUND, "{e:?}");
}

/// The service accepts a request before the driver acts on it; a read right
/// after the call must still show what was asked for.
#[test]
fn a_read_after_pairing_calls_shows_them() {
    let slow = Behaviour {
        react_after: Duration::from_millis(300),
        ..Behaviour::default()
    };
    let Some((_bus, svc, client)) = setup("ready", slow) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    let r = client.status().unwrap().receivers[0].clone();
    let window = || {
        let s = client.status().unwrap();
        let r = s.receiver().unwrap();
        (r.pairing, r.pairing_ends_at)
    };
    client.start_pairing(&r, 30).unwrap();
    let (open, first_end) = window();
    assert!(open);
    // Restarted while open: the new end, not the old one.
    client.start_pairing(&r, 60).unwrap();
    let (open, second_end) = window();
    assert!(open && second_end > first_end + 20_000_000);
    client.stop_pairing(&r).unwrap();
    assert_eq!(window(), (false, 0));
    // Nothing to stop: no wait.
    let start = Instant::now();
    client.stop_pairing(&r).unwrap();
    assert!(start.elapsed() < Duration::from_millis(250));

    // A driver that does not act in time: accepted, and the wait ends.
    svc.set_behaviour(Behaviour {
        react_after: Duration::from_secs(60),
        ..Behaviour::default()
    });
    let start = Instant::now();
    client.start_pairing(&r, 0).unwrap();
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(!window().0);
}

/// The service goes away while the call waits: accepted, no hang.
#[test]
fn pairing_wait_ends_with_the_service() {
    let slow = Behaviour {
        react_after: Duration::from_secs(60),
        ..Behaviour::default()
    };
    let Some((_bus, svc, client)) = setup("ready", slow) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    let r = client.status().unwrap().receivers[0].clone();
    let start = Instant::now();
    let call = std::thread::spawn(move || client.start_pairing(&r, 0));
    std::thread::sleep(Duration::from_millis(200));
    drop(svc);
    call.join().unwrap().unwrap();
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn not_ready_is_reported() {
    let Some((_bus, _svc, client)) = setup("busy", Behaviour::default()) else {
        return;
    };
    eventually(&client, "busy", |s| {
        s.receiver().unwrap().state() == Some(ReceiverState::Busy)
    });
    let s = client.status().unwrap();
    let e = client.start_pairing(s.receiver().unwrap(), 0).unwrap_err();
    assert!(matches!(e, ClientError::NotReady(_)), "{e:?}");
    assert_eq!(
        s.receiver().unwrap().state_detail,
        "receiver bound to mt76x2u"
    );
}

#[test]
fn watch_follows_pairing_and_service() {
    let behaviour = Behaviour {
        pair_after: Some(Duration::from_millis(200)),
        step: Duration::from_millis(50),
        ..Behaviour::default()
    };
    let Some((bus, svc, client)) = setup("ready", behaviour) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    let mut watch = client.watch().unwrap();
    assert!(watch.current().is_some());
    let r = client.status().unwrap().receivers[0].clone();
    client.start_pairing(&r, 30).unwrap();

    let mut seen = Vec::new();
    let start = Instant::now();
    while !seen
        .iter()
        .any(|e| matches!(e, Event::ControllerIdentified { .. }))
    {
        assert!(start.elapsed() < WAIT, "events so far: {seen:#?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    let kinds: Vec<&str> = seen
        .iter()
        .map(|e| match e {
            Event::PairingStarted { .. } => "pairing-started",
            Event::PairingStopped { .. } => "pairing-stopped",
            Event::ControllerAdded { .. } => "added",
            Event::ControllerState { .. } => "state",
            Event::Paired { .. } => "paired",
            Event::ControllerIdentified { .. } => "identified",
            _ => "other",
        })
        .collect();
    for k in [
        "pairing-started",
        "pairing-stopped",
        "added",
        "paired",
        "identified",
    ] {
        assert!(kinds.contains(&k), "{k} missing in {kinds:?}");
    }
    let paired = seen.iter().find_map(|e| match e {
        Event::Paired { controller, .. } => Some(controller),
        _ => None,
    });
    assert_eq!(paired.unwrap().state(), Some(ControllerState::Connected));

    // The service stops and comes back.
    drop(svc);
    let mut seen = Vec::new();
    let start = Instant::now();
    while !seen.contains(&Event::ServiceStopped) {
        assert!(start.elapsed() < WAIT, "{seen:?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    assert!(watch.current().is_none());
    let _svc = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let mut seen = Vec::new();
    let start = Instant::now();
    while seen
        .iter()
        .filter(|e| matches!(e, Event::ControllerAdded { .. }))
        .count()
        < 2
    {
        assert!(start.elapsed() < WAIT, "{seen:?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    assert!(
        seen.iter()
            .any(|e| matches!(e, Event::ServiceStarted { .. }))
    );
}

fn watch_threads() -> usize {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
        .filter(|c| c.trim() == "ruxone-watch")
        .count()
}

#[test]
fn dropping_a_watcher_ends_its_threads() {
    let Some((_bus, _svc, client)) = setup("ready", Behaviour::default()) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    // Other tests run in parallel threads of this process: compare our
    // own watchers' effect only, retrying for a moment.
    let watchers: Vec<_> = (0..3).map(|_| client.watch().unwrap()).collect();
    // A thread gets its name only once it runs.
    let start = Instant::now();
    while watch_threads() < 6 {
        assert!(start.elapsed() < WAIT, "{}", watch_threads());
        std::thread::sleep(Duration::from_millis(10));
    }
    let with = watch_threads();
    drop(watchers);
    let start = Instant::now();
    while watch_threads() > with - 6 {
        assert!(
            start.elapsed() < WAIT,
            "listener threads still running: {}",
            watch_threads()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn restart_is_seen_and_stale_objects_refused() {
    let Some((bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let mut watch = client.watch().unwrap();
    let old = client.status().unwrap();
    let stale = old.controllers().nth(1).unwrap().clone();
    // Restart faster than a settle window: still reported as stop + start.
    drop(svc);
    let _svc = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    eventually(&client, "back", |s| s.controllers().count() == 2);
    let mut seen = Vec::new();
    let start = Instant::now();
    while !seen
        .iter()
        .any(|e| matches!(e, Event::ServiceStarted { .. }))
    {
        assert!(start.elapsed() < WAIT, "{seen:?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    assert!(seen.contains(&Event::ServiceStopped), "{seen:?}");
    // The same path exists again, but belongs to the new instance.
    let e = client.disconnect(&stale).unwrap_err();
    assert_eq!(e.exit_code(), exit::NO_SERVICE, "{e:?}");
}

/// ruxone-us stops with its last receiver, most often before the watcher
/// reads again: every receiver is still reported as removed, and first.
#[test]
fn receivers_that_go_with_the_service_are_reported() {
    let Some((_bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    let second = svc
        .add_receiver(1, scenario("ready").unwrap())
        .expect("a second receiver");
    eventually(&client, "both receivers", |s| {
        s.controllers().count() == 2 && s.receivers.iter().filter(|r| r.is_ready()).count() == 2
    });
    let mut watch = client.watch().unwrap();
    second.retire();
    svc.update(|s| *s = scenario("absent").unwrap());
    // The watcher reads only after the service is gone.
    eventually(&client, "both unplugged", |s| {
        s.receivers.len() == 1 && s.receivers[0].state() == Some(ReceiverState::Absent)
    });
    drop(svc);
    eventually_gone(&client);
    let mut seen = Vec::new();
    let start = Instant::now();
    while !seen.contains(&Event::ServiceStopped) {
        assert!(start.elapsed() < WAIT, "{seen:?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    let mut removed: Vec<&str> = seen
        .iter()
        .take_while(|e| **e != Event::ServiceStopped)
        .filter_map(|e| match e {
            Event::ReceiverState {
                receiver, state, ..
            } if state == "absent" => Some(receiver.as_str()),
            _ => None,
        })
        .collect();
    removed.sort_unstable();
    assert_eq!(removed, ["receiver0", "receiver1"], "{seen:?}");
    let pads = |e: &&Event| matches!(e, Event::ControllerRemoved { .. });
    assert_eq!(seen.iter().filter(pads).count(), 2, "{seen:?}");
}

/// The same while the watcher is about to read because of another change:
/// the removal comes just before, during or after that read.
#[test]
fn a_removal_beside_a_read_is_reported() {
    for ms in (20..44).step_by(3) {
        let Some((_bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
            return;
        };
        eventually(&client, "two controllers", |s| s.controllers().count() == 2);
        let mut watch = client.watch().unwrap();
        let follower = std::thread::spawn(move || {
            let mut seen = Vec::new();
            let start = Instant::now();
            while !seen.contains(&Event::ServiceStopped) {
                assert!(start.elapsed() < WAIT, "{seen:?}");
                seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
            }
            seen
        });
        svc.update(|s| s.receiver.channel = 36);
        std::thread::sleep(Duration::from_millis(ms));
        svc.update(|s| *s = scenario("absent").unwrap());
        eventually(&client, "unplugged", |s| {
            s.receiver().unwrap().state() == Some(ReceiverState::Absent)
        });
        drop(svc);
        let seen = follower.join().unwrap();
        let removed =
            |e: &&Event| matches!(e, Event::ReceiverState { state, .. } if state == "absent");
        assert_eq!(seen.iter().filter(removed).count(), 1, "{ms} ms: {seen:?}");
    }
}

/// A service that only stops says nothing of its receivers.
#[test]
fn a_stop_is_no_removal() {
    let Some((_bus, svc, client)) = setup("ready", Behaviour::default()) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    let mut watch = client.watch().unwrap();
    drop(svc);
    eventually_gone(&client);
    let seen = watch.next(Some(WAIT)).unwrap();
    assert_eq!(seen, [Event::ServiceStopped]);
}

fn eventually_gone(client: &Client) {
    let start = Instant::now();
    while client.status().is_ok() {
        assert!(start.elapsed() < WAIT, "the service still answers");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn paired_from_another_sender_is_ignored() {
    let Some((bus, _svc, client)) = setup("ready", Behaviour::default()) else {
        return;
    };
    eventually(&client, "ready", |s| s.receiver().unwrap().is_ready());
    let mut watch = client.watch().unwrap();
    let rogue = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .unwrap();
    let path = zbus::zvariant::ObjectPath::try_from("/org/ruxone/Manager1/controller9").unwrap();
    rogue
        .emit_signal(
            None::<&str>,
            "/org/ruxone/Manager1/receiver0",
            "org.ruxone.Manager1.Receiver",
            "Paired",
            &(path,),
        )
        .unwrap();
    let mut seen = Vec::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        seen.extend(watch.next(Some(Duration::from_millis(100))).unwrap());
    }
    assert!(
        !seen.iter().any(|e| matches!(e, Event::Paired { .. })),
        "{seen:?}"
    );
}

#[test]
fn tuning_is_read_changed_and_reset() {
    use ruxone_client::{Curve, Setting, TuneValue};
    let Some((_bus, _svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "tuning", |s| {
        s.controllers().next().is_some_and(|c| c.has_tuning())
    });
    let s = client.status().unwrap();
    let c = s.controllers().next().unwrap().clone();
    assert!(c.tuning.is_default(), "{:?}", c.tuning);
    client
        .set_tuning(
            &c,
            &[
                (Setting::LeftInner, TuneValue::Percent(15)),
                (Setting::RightCurve, TuneValue::Curve(Curve::Smooth)),
                (Setting::RightCurveStrength, TuneValue::Percent(35)),
                (Setting::LeftInvertY, TuneValue::Switch(true)),
                (Setting::Rumble, TuneValue::Percent(70)),
            ],
        )
        .unwrap();
    eventually(&client, "tuned", |s| {
        let t = &s.controller_by_path(&c.path).unwrap().tuning;
        t.get(Setting::LeftInner) == TuneValue::Percent(15)
            && t.get(Setting::RightCurve) == TuneValue::Curve(Curve::Smooth)
            && t.get(Setting::RightCurveStrength) == TuneValue::Percent(35)
            && t.get(Setting::LeftInvertY) == TuneValue::Switch(true)
            && t.get(Setting::Rumble) == TuneValue::Percent(70)
    });
    // Out of range: the service refuses it and nothing changes.
    let e = client
        .set_tuning(&c, &[(Setting::LeftOuter, TuneValue::Percent(20))])
        .unwrap_err();
    assert!(matches!(e, ClientError::InvalidArgs(_)), "{e:?}");
    client.reset_tuning(&c).unwrap();
    eventually(&client, "defaults", |s| {
        s.controller_by_path(&c.path).unwrap().tuning.is_default()
    });
}

/// The app tests rely on this: a service with fewer features refuses what
/// it does not list, and the log shows both kinds of call.
#[test]
fn a_reduced_service_refuses_what_it_does_not_list() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = FakeService::start_kernel(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
        Kernel::reduced(),
    )
    .unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let s = client.status().unwrap();
    assert_eq!(s.controller_wake, "unsupported");
    assert_eq!(s.idle_power_off, Some(0));
    let e = client.set_idle_power_off(&s, 5).unwrap_err();
    assert!(matches!(e, ClientError::NotSupported(_)), "{e:?}");
    let c = s.controllers().next().unwrap();
    assert!(c.id_stable && !c.has_tuning() && c.profiles.is_empty());
    assert_eq!(c.battery_type, "unknown");
    let log = CallLog::start(&bus.address).unwrap();
    client.test_rumble(c).unwrap();
    let e = client.disconnect(c).unwrap_err();
    assert!(matches!(e, ClientError::NotSupported(_)), "{e:?}");
    let refused = Call {
        method: "Disconnect".into(),
        error: Some("org.ruxone.Manager1.Error.NotSupported".into()),
    };
    assert_eq!(log.refused(), [refused]);
    assert!(log.called("TestRumble"));
}

/// The Tune views' live preview: samples arrive while it runs, it stops
/// when dropped, and a service without it reads as unsupported.
#[test]
fn stick_preview() {
    use ruxone_client::{PreviewState, StickPreview};
    let Some((_bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "tuning", |s| {
        s.controllers().count() == 2 && s.controllers().all(|c| c.has_tuning())
    });
    let s = client.status().unwrap();
    let c = s.controllers().next().unwrap().clone();
    let mut p = StickPreview::start(&client, &s, &c);
    let start = Instant::now();
    let mut moved = 0;
    while moved < 3 {
        assert!(
            start.elapsed() < WAIT,
            "no preview samples: {:?}",
            p.state()
        );
        if p.poll() && p.live().is_some_and(|r| r.left != (0, 0)) {
            moved += 1;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(p.state(), PreviewState::Live);
    drop(p);
    // A controller of an older service, and one without tuning.
    let seven = ruxone_client::Status {
        interface_version: "1.7".into(),
        features: None,
        ..s.clone()
    };
    let old = StickPreview::start(&client, &seven, &c);
    assert!(matches!(old.state(), PreviewState::Unsupported(_)));
    // Started again once the service reports what was missing.
    assert!(old.outdated(&s, &c, Duration::from_secs(3)));
    assert!(!old.outdated(&seven, &c, Duration::from_secs(3)));
    let mut bare = c.clone();
    bare.features = None;
    bare.tuning = ruxone_client::Tuning::default();
    let nine = ruxone_client::Status {
        interface_version: "1.9".into(),
        ..seven
    };
    let bare = StickPreview::start(&client, &nine, &bare);
    assert!(matches!(bare.state(), PreviewState::Unsupported(_)));
    // With a list the word decides, not the tuning.
    let mut untuned = c.clone();
    untuned.tuning = ruxone_client::Tuning::default();
    let listed = StickPreview::start(&client, &s, &untuned);
    assert!(!matches!(listed.state(), PreviewState::Unsupported(_)));
    drop(svc);
}

#[test]
fn versions_and_authentication() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let read = || {
        client
            .status()
            .unwrap()
            .controllers()
            .next()
            .unwrap()
            .clone()
    };

    let versions = Versions {
        firmware: "5.23.6.0",
        hardware: "5.1.0.0",
        authenticated: false,
    };
    let service = FixedService::versions(Some(&bus.address), versions).unwrap();
    let c = read();
    assert_eq!(c.firmware_version, "5.23");
    assert_eq!(c.firmware(), "5.23.6.0");
    assert_eq!(c.hardware_version, "5.1.0.0");
    assert_eq!(c.authenticated, Some(false));
    assert!(c.is_unencrypted());
    drop(service);

    // Too old to say: unknown, which is not the same as not encrypted.
    let _older = FixedService::older(&bus.address).unwrap();
    let c = read();
    assert_eq!((c.firmware(), c.hardware_version.as_str()), ("", ""));
    assert_eq!(c.authenticated, None);
    assert!(!c.is_unencrypted());
}

/// The same against the real server, where they arrive while it runs.
#[test]
fn the_real_service_sends_all_numbers() {
    let Some((_bus, svc, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two numbers", |s| {
        s.controllers().count() == 2 && s.controllers().all(|c| c.firmware() == "5.23")
    });
    svc.update(|s| {
        s.controllers[0].firmware_full = Some([5, 23, 6, 0]);
        s.controllers[0].hardware = Some([5, 1, 0, 0]);
    });
    eventually(&client, "four numbers", |s| {
        let c = s.controllers().next().unwrap();
        c.firmware() == "5.23.6.0" && c.hardware_version == "5.1.0.0"
    });
}

/// Unplugging the receiver ends the driver while the apps read it. The bus
/// then answers "no reply", which is no failed connection.
#[test]
fn a_service_that_leaves_during_a_read_is_not_running() {
    let Some(bus) = TestBus::start() else { return };
    let service = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(ruxone_ipc::BUS_NAME)
        .unwrap()
        .build()
        .unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let reader = std::thread::spawn(move || client.status());
    // The first call it gets is the read; it leaves without an answer.
    let calls = zbus::blocking::MessageIterator::from(service.clone());
    for message in calls {
        if message
            .unwrap()
            .header()
            .member()
            .is_some_and(|m| m == "GetAll")
        {
            break;
        }
    }
    service.close().unwrap();
    assert_eq!(reader.join().unwrap().unwrap_err(), ClientError::NoService);
}

/// A failed read is told and tried again, for as long as it takes.
#[test]
fn following_goes_on_after_an_error() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    follow(client, move |update| tx.send(update).is_ok());
    let next = || rx.recv_timeout(WAIT).unwrap();
    assert!(matches!(next(), Update::State(_, None)));
    drop(bus);
    for _ in 0..2 {
        assert!(matches!(next(), Update::Down(Link::Lost(_))));
    }
}

fn pads(bus: &TestBus) -> FakeService {
    FakeService::start_pads(Some(&bus.address), cable(), Behaviour::default()).unwrap()
}

/// Everything that comes until `done`, or a failure after a while.
fn events_until(
    watch: &mut ruxone_client::Watcher,
    done: impl Fn(&[Event], Option<&ruxone_client::Status>) -> bool,
) -> Vec<Event> {
    let mut seen = Vec::new();
    let start = Instant::now();
    while !done(&seen, watch.current()) {
        assert!(start.elapsed() < WAIT, "{seen:?}");
        seen.extend(watch.next(Some(Duration::from_millis(200))).unwrap());
    }
    // And what follows at once.
    seen.extend(watch.next(Some(Duration::from_millis(300))).unwrap());
    seen
}

fn count(s: Option<&ruxone_client::Status>) -> usize {
    s.map_or(0, |s| s.controllers().count())
}

#[test]
fn controllers_of_both_services_are_one_list() {
    use ruxone_client::{Setting, TuneValue};
    let Some((bus, driver, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    let pads = pads(&bus);
    eventually(&client, "four controllers", |s| {
        s.controllers().count() == 4
    });
    let s = client.status().unwrap();
    assert_eq!(s.backend, "ruxone-us");
    assert_eq!(s.pads.as_ref().unwrap().backend, "ruxone-pads");
    let how: Vec<&str> = s.controllers().map(|c| c.connection.as_str()).collect();
    assert_eq!(how, ["receiver", "receiver", "cable", "cable"]);
    let c = s.without_receiver[0].clone();
    assert_eq!(c.driver, "xpad");

    // Each call goes to the service that has the controller.
    client.rename(&c, "Desk").unwrap();
    client
        .set_tuning(&c, &[(Setting::LeftInner, TuneValue::Percent(12))])
        .unwrap();
    client.test_rumble(&c).unwrap();
    eventually(&client, "tuned", |s| {
        let c = s.controller_by_path(&c.path).unwrap();
        c.name == "Desk" && c.tuning.get(Setting::LeftInner) == TuneValue::Percent(12)
    });
    assert_eq!(find_controller(&s, c.short_id()).unwrap().path, c.path);
    eventually(&client, "rumble", |_| !pads.commands().is_empty());
    assert!(driver.commands().is_empty());
    // What it cannot do is refused, and known before.
    assert!(client.disconnect(&c).is_err());
    assert!(!s.for_controller(&c).offers("power-off"));
    let e = client
        .set_tuning(
            &s.without_receiver[1],
            &[(Setting::LeftInner, TuneValue::Percent(12))],
        )
        .unwrap_err();
    assert!(matches!(e, ClientError::NotSupported(_)), "{e:?}");
}

#[test]
fn each_service_comes_and_goes_alone() {
    let Some((bus, driver, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let mut watch = client.watch().unwrap();
    let of_driver = |e: &Event| matches!(e, Event::ServiceStopped | Event::ServiceStarted { .. });
    let of_pads = |e: &Event| matches!(e, Event::PadsStopped | Event::PadsStarted { .. });

    let first = pads(&bus);
    let seen = events_until(&mut watch, |_, s| count(s) == 4);
    assert!(matches!(seen[0], Event::PadsStarted { .. }), "{seen:?}");
    assert!(!seen.iter().any(of_driver), "{seen:?}");

    // It stops: those on the receiver stay, without a word about them.
    drop(first);
    let seen = events_until(&mut watch, |_, s| count(s) == 2);
    assert_eq!(seen, [Event::PadsStopped]);

    // The driver stops: those on a cable stay.
    let second = pads(&bus);
    events_until(&mut watch, |_, s| count(s) == 4);
    drop(driver);
    let seen = events_until(&mut watch, |_, s| count(s) == 2);
    assert_eq!(seen, [Event::ServiceStopped]);
    let s = watch.current().unwrap();
    assert!(!s.driver_runs() && s.does_without_receiver());
    assert_eq!(Link::after_read(Some(s)), Link::Up);
    let e = client.set_controller_wake(s, true).unwrap_err();
    assert_eq!(e, ClientError::NoService);

    // It is back, while the other one runs.
    let _driver = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let seen = events_until(&mut watch, |_, s| count(s) == 4);
    assert!(matches!(seen[0], Event::ServiceStarted { .. }), "{seen:?}");
    assert!(!seen.iter().any(of_pads), "{seen:?}");

    // A restart within one read: its objects have the same paths.
    let stale = watch.current().unwrap().without_receiver[0].clone();
    drop(second);
    let _third = pads(&bus);
    let seen = events_until(&mut watch, |seen, s| {
        seen.contains(&Event::PadsStopped) && count(s) == 4
    });
    assert!(!seen.iter().any(of_driver), "{seen:?}");
    let e = client.rename(&stale, "x").unwrap_err();
    assert_eq!(e, ClientError::NoService);
}

#[test]
fn only_controllers_on_a_cable() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let mut watch = client.watch().unwrap();
    assert!(watch.current().is_none());
    let service = pads(&bus);
    events_until(&mut watch, |_, s| count(s) == 2);
    // The last one is unplugged; the service stays.
    service.update(|s| s.controllers.clear());
    let seen = events_until(&mut watch, |_, s| count(s) == 0);
    let removed = |e: &&Event| matches!(e, Event::ControllerRemoved { .. });
    assert_eq!(seen.iter().filter(removed).count(), 2, "{seen:?}");
    assert_eq!(Link::after_read(watch.current()), Link::NoController);
    drop(service);
    let seen = events_until(&mut watch, |_, s| s.is_none());
    assert_eq!(seen, [Event::PadsStopped]);
}

/// Right after it got a cable, a controller can still be on its receiver.
#[test]
fn a_controller_on_cable_and_receiver_is_one() {
    let Some((bus, driver, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let mut watch = client.watch().unwrap();
    let mut both = cable();
    both.controllers = vec![on_cable(connected(2, 0, 0x0b12), true)];
    let service = FakeService::start_pads(Some(&bus.address), both, Behaviour::default()).unwrap();
    events_until(&mut watch, |seen, _| {
        seen.iter()
            .any(|e| matches!(e, Event::ControllerAdded { .. }))
    });
    let how = |s: Option<&ruxone_client::Status>| -> Vec<String> {
        s.unwrap()
            .controllers()
            .map(|c| c.connection.clone())
            .collect()
    };
    assert_eq!(how(watch.current()), ["receiver", "cable"]);
    // It leaves the receiver, which changes nothing.
    driver.update(|s| s.controllers.retain(|c| c.key != 2));
    assert!(
        watch
            .next(Some(Duration::from_millis(500)))
            .unwrap()
            .is_empty()
    );
    // Without the cable it is on the receiver again.
    driver.update(|s| s.controllers.push(connected(2, 2, 0x0b12)));
    service.update(|s| s.controllers.clear());
    events_until(&mut watch, |_, s| how(s) == ["receiver", "receiver"]);
}

/// A service that has its name but never answers.
#[test]
fn a_hanging_service_for_cables_does_not_hide_the_driver() {
    let Some((bus, _driver, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    eventually(&client, "two controllers", |s| s.controllers().count() == 2);
    let _silent = zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name("org.ruxone.Pads1")
        .unwrap()
        .build()
        .unwrap();
    let silent = zbus::blocking::MessageIterator::from(&_silent);
    let start = Instant::now();
    let s = client.status().unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    assert_eq!((s.controllers().count(), s.pads), (2, None));
    drop(silent);
}

/// Takes the name `name` on the bus and answers nothing.
fn silent(bus: &TestBus, name: &str) -> zbus::blocking::Connection {
    zbus::blocking::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(name.to_owned())
        .unwrap()
        .build()
        .unwrap()
}

#[test]
fn a_hanging_driver_does_not_hide_controllers_on_a_cable() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let service = pads(&bus);
    eventually(&client, "two on a cable", |s| count(Some(s)) == 2);
    let mut watch = client.watch().unwrap();
    let hanging = silent(&bus, "org.ruxone.Manager1");
    let seen = events_until(&mut watch, |_, s| {
        s.is_some_and(|s| s.driver_problem.is_some())
    });
    assert_eq!(seen, []);
    let s = watch.current().unwrap();
    assert!(!s.driver_runs() && count(Some(s)) == 2);
    assert_eq!(Link::after_read(Some(s)), Link::Up);
    // It is known to hang, so a change on the cable does not wait for it.
    let start = Instant::now();
    service.update(|s| s.controllers.truncate(1));
    events_until(&mut watch, |_, s| count(s) == 1);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    drop(hanging);
    events_until(&mut watch, |_, s| {
        s.is_some_and(|s| s.driver_problem.is_none())
    });
    assert_eq!(count(watch.current()), 1);
}

#[test]
fn a_driver_of_a_newer_interface_does_not_hide_controllers_on_a_cable() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let service = pads(&bus);
    let _newer = silent(&bus, "org.ruxone.Manager2");
    eventually(&client, "two on a cable", |s| count(Some(s)) == 2);
    let s = client.status().unwrap();
    assert_eq!(s.driver_problem, Some(ClientError::UnknownMajor(2)));
    service.update(|s| s.controllers.clear());
    eventually(&client, "nobody", |s| count(Some(s)) == 0);
    let s = client.status().unwrap();
    assert_eq!(Link::after_read(Some(&s)), Link::UnknownMajor(2));
}

/// Not a test of its own: `ruxone-pads` in a process that can be paused.
#[test]
#[ignore = "started by a_service_that_pauses_keeps_its_controllers"]
fn pads_in_a_process() {
    let Ok(address) = std::env::var("RUXONE_TEST_BUS") else {
        return;
    };
    let _pads = FakeService::start_pads(Some(&address), cable(), Behaviour::default()).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
#[ignore = "started by a_driver_that_pauses_keeps_its_controllers"]
fn driver_in_a_process() {
    let Ok(address) = std::env::var("RUXONE_TEST_BUS") else {
        return;
    };
    let initial = scenario("two-pads").unwrap();
    let _driver = FakeService::start(Some(&address), initial, Behaviour::default()).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

/// It still has its name, so its controllers did not leave.
#[test]
fn a_service_that_pauses_keeps_its_controllers() {
    let Some((bus, driver, client)) = setup("two-pads", Behaviour::default()) else {
        return;
    };
    let mut process = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--ignored", "pads_in_a_process"])
        .env("RUXONE_TEST_BUS", &bus.address)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let signal = |what: &str| {
        let pid = process.id().to_string();
        let kill = std::process::Command::new("kill")
            .args([what, &pid])
            .status();
        assert!(kill.unwrap().success());
    };
    eventually(&client, "all four", |s| count(Some(s)) == 4);
    let mut watch = client.watch().unwrap();
    let first = watch
        .current()
        .unwrap()
        .controllers()
        .next()
        .unwrap()
        .clone();
    signal("-STOP");
    let name = |name: &str| client.rename(&first, name).unwrap();
    let has = |s: Option<&ruxone_client::Status>, name: &str| {
        s.is_some_and(|s| s.controllers().any(|c| c.name == name))
    };
    name("Couch");
    let seen = events_until(&mut watch, |_, s| has(s, "Couch"));
    assert_eq!(count(watch.current()), 4);
    // The next change does not wait for it.
    let start = Instant::now();
    name("Desk");
    let more = events_until(&mut watch, |_, s| has(s, "Desk"));
    assert!(start.elapsed() < Duration::from_secs(2));
    let of_pads = |e: &Event| matches!(e, Event::PadsStopped | Event::PadsStarted { .. });
    assert!(!seen.iter().chain(&more).any(of_pads), "{seen:?} {more:?}");
    assert!(watch.current().unwrap().pads.as_ref().unwrap().stale);
    // One of its controllers lost the cable and is on the receiver now: what
    // the driver says is newer.
    let on_cable = cable().controllers[0].clone();
    let mut moved = connected(9, 3, on_cable.product_id);
    moved.id = on_cable.id;
    driver.update(|s| s.controllers.push(moved));
    events_until(&mut watch, |_, s| {
        s.is_some_and(|s| s.without_receiver.len() == 1 && count(Some(s)) == 4)
    });
    signal("-CONT");
    process.kill().unwrap();
    process.wait().unwrap();
    let seen = events_until(&mut watch, |_, s| count(s) == 3);
    assert_eq!(seen, [Event::PadsStopped]);
}

/// The driver alone, for longer than a read may take.
#[test]
fn a_driver_that_pauses_keeps_its_controllers() {
    let Some(bus) = TestBus::start() else { return };
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let mut process = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--ignored", "driver_in_a_process"])
        .env("RUXONE_TEST_BUS", &bus.address)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    eventually(&client, "both", |s| count(Some(s)) == 2);
    let mut watch = client.watch().unwrap();
    let pid = process.id().to_string();
    let signal = |what: &str| {
        let kill = std::process::Command::new("kill")
            .args([what, &pid])
            .status();
        assert!(kill.unwrap().success());
    };
    signal("-STOP");
    // Any change on the bus makes it read.
    let service = pads(&bus);
    let slow = |s: Option<&ruxone_client::Status>| s.is_some_and(|s| s.driver_problem.is_some());
    let seen = events_until(&mut watch, |_, s| slow(s));
    assert!(!seen.contains(&Event::ServiceStopped), "{seen:?}");
    drop(service);
    let seen = events_until(&mut watch, |_, s| slow(s) && count(s) == 2);
    assert!(!seen.contains(&Event::ServiceStopped), "{seen:?}");
    assert!(watch.current().unwrap().pads.is_none());
    // It answers again, and is asked without a signal.
    signal("-CONT");
    events_until(&mut watch, |_, s| !slow(s));
    assert_eq!(count(watch.current()), 2);
    process.kill().unwrap();
    process.wait().unwrap();
    events_until(&mut watch, |_, s| s.is_none());
}
