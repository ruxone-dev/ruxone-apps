// SPDX-License-Identifier: GPL-2.0-or-later
//! The client against the real `org.ruxone.Manager1` server with a scripted
//! backend on a private `dbus-daemon` (skipped when it is not installed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use ruxone_client::follow::{Link, Update, follow};
use ruxone_client::resolve::find_controller;
use ruxone_client::{Bus, Client, ClientError, Event, GuideLight, GuideLightSetting, exit};
use ruxone_fake_service::{
    Behaviour, Call, CallLog, FakeService, FixedService, Kernel, TestBus, Versions, scenario,
};
use ruxone_ipc::{Command, ControllerState, ReceiverState};

const WAIT: Duration = Duration::from_secs(5);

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
