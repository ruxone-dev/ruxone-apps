// SPDX-License-Identifier: GPL-2.0-or-later
//! The app's state against the fake service on a private bus: a receiver
//! session restart, as after resume. Skipped when `dbus-daemon` is missing.

#![allow(clippy::unwrap_used)]

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::KeyCode;
use ruxone_client::{Bus, Client, Event, PreviewState, Setting, TuneValue, Watcher};
use ruxone_fake_service::{
    Behaviour, CallLog, FakeService, FixedService, Kernel, RawSticks, Sticks, TestBus, scenario,
};

use crate::Msg;
use crate::app::tests::key;
use crate::app::{Action, App, Dialog, Level, TuneRow, View};
use crate::ui::tests::render;

const WAIT: Duration = Duration::from_secs(5);

/// The app fed by a watcher, as `main` does it, with every event kept.
struct Run {
    app: App,
    watch: Watcher,
    events: Vec<Event>,
}

impl Run {
    fn step(&mut self) {
        let events = self.watch.next(Some(Duration::from_millis(50))).unwrap();
        self.app.on_events(
            &events,
            self.watch.current().cloned(),
            "12:00:00",
            Instant::now(),
        );
        self.events.extend(events);
    }

    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
            self.step();
        }
    }

    fn all_identified(&mut self, n: usize) {
        self.until("identified controllers", |app| {
            let c = app.controllers();
            c.len() == n && c.iter().all(|c| !c.id.is_empty())
        });
    }
}

/// Both controllers have a name and the one called `selected` is chosen.
/// The receiver restarts, both come back (in the other order if `reversed`)
/// as new objects with swapped input nodes, connected before they are
/// identified.
fn restart_with(selected: &str, reversed: bool) {
    let Some(bus) = TestBus::start() else { return };
    let mut initial = scenario("two-pads").unwrap();
    // Nodes that do not exist: which one the reader is for is checked here,
    // not what it reads.
    let nodes = ["/nonexistent/event20", "/nonexistent/event21"];
    for (c, node) in initial.controllers.iter_mut().zip(nodes) {
        c.input_device = node.into();
    }
    let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let watch = client.watch().unwrap();
    let mut run = Run {
        app: App::new(),
        watch,
        events: Vec::new(),
    };
    run.step();
    run.all_identified(2);
    for (at, name) in ["Couch", "Desk"].into_iter().enumerate() {
        client.rename(run.app.controllers()[at], name).unwrap();
    }
    run.until("names", |app| {
        app.controllers().iter().all(|c| !c.name.is_empty())
    });

    if selected == "Desk" {
        run.app.on_key(key(KeyCode::Down), Instant::now());
    }
    run.app.on_key(key(KeyCode::Char('3')), Instant::now());
    assert_eq!(run.app.view, View::Test);
    let before = run.app.selected_controller().unwrap().clone();
    assert_eq!(before.name, selected);
    let reader = run.app.input.as_ref().unwrap();
    assert_eq!(reader.controller, before.path);
    assert_eq!(reader.node.as_os_str(), before.input_device.as_str());
    let owner = run.app.status.as_ref().unwrap().owner.clone();
    run.events.clear();

    let pads = svc.restart_session();
    run.until("the receiver starting", |app| {
        app.receiver().unwrap().state == "starting" && app.controllers().is_empty()
    });
    assert!(run.app.input.is_none(), "the old reader is closed");

    // Each controller gets the other one's node.
    let mut order: Vec<_> = pads.iter().zip(nodes.into_iter().rev()).collect();
    if reversed {
        order.reverse();
    }
    let back: Vec<_> = order
        .into_iter()
        .map(|(p, node)| (svc.reassociate(p, node), p.id.clone()))
        .collect();
    run.until("both controllers", |app| app.controllers().len() == 2);
    // Connected, not identified: neither a wrong name nor the model as one.
    for view in ['1', '2', '3', '4'] {
        run.app.on_key(key(KeyCode::Char(view)), Instant::now());
        let screen = render(&run.app, 110, 40);
        assert!(screen.contains("Identifying…"), "{screen}");
        // The events from before may name the models: that depends on whether
        // the controllers were identified before the first look at them.
        let screen = screen
            .replace("Xbox One controller connected", "")
            .replace("Xbox Series X|S controller connected", "");
        for line in screen.lines().filter(|l| !l.contains("Model")) {
            assert!(!line.contains("Xbox One"), "{screen}");
            assert!(!line.contains("Xbox Series"), "{screen}");
        }
    }
    run.app.on_key(key(KeyCode::Char('3')), Instant::now());

    // The IDs follow one by one.
    for (key, id) in back {
        svc.identify(key, id);
        for _ in 0..3 {
            run.step();
        }
    }
    run.all_identified(2);
    let after = run.app.selected_controller().unwrap().clone();
    assert_eq!(after.name, selected);
    assert_eq!(after.id, before.id);
    assert_ne!(after.path, before.path);
    assert_ne!(after.input_device, before.input_device);
    let reader = run.app.input.as_ref().unwrap();
    assert_eq!(reader.controller, after.path);
    assert_eq!(reader.node.as_os_str(), after.input_device.as_str());
    let names: Vec<&str> = run
        .app
        .controllers()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    let order = if reversed {
        ["Desk", "Couch"]
    } else {
        ["Couch", "Desk"]
    };
    assert_eq!(names, order);

    assert_eq!(run.app.status.as_ref().unwrap().owner, owner);
    assert!(
        !run.events
            .iter()
            .any(|e| matches!(e, Event::Paired { .. } | Event::ServiceStopped)),
        "{:?}",
        run.events
    );
}

#[test]
fn restart_with_the_first_controller_selected() {
    restart_with("Couch", true);
    restart_with("Couch", false);
}

#[test]
fn restart_with_the_second_controller_selected() {
    restart_with("Desk", true);
    // Not the first one on the way back: only its ID finds it again.
    restart_with("Desk", false);
}

/// The app as `main` runs it, actions included, without a terminal.
struct Session {
    run: Run,
    client: Client,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Every toast shown.
    toasts: Vec<(Level, String)>,
}

impl Session {
    fn start(bus: &TestBus, controllers: usize) -> Self {
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let mut app = App::new();
        app.client = Some(client.clone());
        let (tx, rx) = mpsc::channel();
        let mut session = Self {
            run: Run {
                app,
                watch: client.watch().unwrap(),
                events: Vec::new(),
            },
            client,
            tx,
            rx,
            toasts: Vec::new(),
        };
        session.settle(|app| app.controllers().len() == controllers);
        session
    }

    fn pass(&mut self) {
        self.run.step();
        while let Ok(msg) = self.rx.try_recv() {
            if let Msg::Done(action, result) = msg {
                self.run.app.on_result(&action, result, Instant::now());
                while let Some(next) = self.run.app.next_change() {
                    crate::start(next, &self.client, &self.tx, &mut self.run.app);
                }
            }
        }
        self.run.app.tick(Instant::now());
        if let Some(t) = self.run.app.toast.take() {
            self.toasts.push((t.level, t.text));
        }
    }

    /// Until `done`, no action runs and the preview has its answer.
    fn settle(&mut self, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        loop {
            self.pass();
            let app = &self.run.app;
            let asking = app
                .preview
                .as_ref()
                .is_some_and(|p| p.state() == PreviewState::Starting);
            if done(app) && app.pending.is_empty() && !asking {
                return;
            }
            assert!(start.elapsed() < WAIT, "timed out: {:?}", self.toasts);
        }
    }

    fn press(&mut self, code: KeyCode) {
        if let Some(action) = self.run.app.on_key(key(code), Instant::now()) {
            crate::start(action, &self.client, &self.tx, &mut self.run.app);
        }
        self.settle(|_| true);
    }

    /// Every key that acts, in the view where it does.
    fn press_everything(&mut self) {
        for view in ['1', '2', '3', '4'] {
            self.press(KeyCode::Char(view));
        }
        self.press(KeyCode::Char('2'));
        for _ in TuneRow::all() {
            self.press(KeyCode::Right);
            self.press(KeyCode::Char('0'));
            self.press(KeyCode::Char('u'));
            self.press(KeyCode::Down);
        }
        self.press(KeyCode::Char('1'));
        for c in ['p', 'r', 'i', 't', 'o', 'w'] {
            self.press(KeyCode::Char(c));
        }
        // These open a dialog, unless the driver has no use for them.
        for (c, then) in [
            ('g', KeyCode::Char('b')),
            ('n', KeyCode::Enter),
            ('c', KeyCode::Char('y')),
            ('x', KeyCode::Char('y')),
        ] {
            self.press(KeyCode::Char(c));
            if self.run.app.dialog.is_some() {
                self.press(then);
                self.run.app.dialog = None;
            }
        }
        for code in [KeyCode::Char('s'), KeyCode::Right, KeyCode::Enter] {
            self.press(code);
        }
    }
}

fn methods(log: &CallLog) -> Vec<String> {
    let mut m: Vec<String> = log.calls().into_iter().map(|c| c.method).collect();
    m.sort();
    m.dedup();
    m
}

/// A kernel driver that pairs, sends input and rumbles, and one that does
/// nothing: whatever is pressed, the app calls only what they offer.
#[test]
fn a_reduced_driver_is_not_asked_for_what_it_lacks() {
    for (kernel, allowed) in [
        (
            Kernel::reduced(),
            &["Identify", "Rename", "StartPairing", "TestRumble"][..],
        ),
        (Kernel::new("ruxone_c", &[]), &[][..]),
    ] {
        let Some(bus) = TestBus::start() else { return };
        let initial = scenario("two-pads").unwrap();
        let _svc =
            FakeService::start_kernel(Some(&bus.address), initial, Behaviour::default(), kernel)
                .unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let mut session = Session::start(&bus, 2);
        // At start and in every view: nothing asked for, nothing to say.
        for view in ['1', '2', '3', '4', '1'] {
            session.press(KeyCode::Char(view));
        }
        assert_eq!(log.calls(), [], "opening the views calls nothing");
        let bad = |t: &&(Level, String)| matches!(t.0, Level::Warn | Level::Bad);
        assert_eq!(session.toasts.iter().find(bad), None);

        session.press_everything();
        assert_eq!(methods(&log), allowed);
        assert_eq!(log.refused(), []);
        // What is missing was said here, as a warning and not as an error.
        let said = |what: &str| {
            session
                .toasts
                .iter()
                .any(|(l, t)| *l == Level::Warn && t.contains(what))
        };
        for what in [
            "keeps no tuning",
            "rumble on the triggers",
            "keeps no profiles",
            "cannot set the Guide light",
            "This driver cannot turn controllers off",
            "No wake setting: this driver cannot do it",
            "No idle time: this driver does not switch idle controllers off",
        ] {
            assert!(said(what), "{what}: {:?}", session.toasts);
        }
        assert!(
            !session.toasts.iter().any(|(l, _)| *l == Level::Bad),
            "{:?}",
            session.toasts
        );
    }
}

/// With everything offered, the chosen idle time reaches the service and
/// comes back from it.
#[test]
fn the_idle_time_is_set() {
    let Some(bus) = TestBus::start() else { return };
    let initial = scenario("two-pads").unwrap();
    let _svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let mut session = Session::start(&bus, 2);
    for code in [KeyCode::Char('s'), KeyCode::Right, KeyCode::Enter] {
        session.press(code);
    }
    session.settle(|app| app.status.as_ref().unwrap().idle_power_off == Some(30));
    assert_eq!(methods(&log), ["SetIdlePowerOff"]);
    assert_eq!(log.refused(), []);
    let text = "Idle controllers: switched off after 30 min".to_owned();
    assert!(session.toasts.contains(&(Level::Good, text)));
}

/// A service from before the feature list (1.9) is asked for everything.
#[test]
fn a_service_without_a_feature_list_works_as_before() {
    let Some(bus) = TestBus::start() else { return };
    let _svc = FixedService::older(&bus.address).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let mut session = Session::start(&bus, 1);
    session.press_everything();
    assert_eq!(
        methods(&log),
        [
            "Disconnect",
            "PreviewInput",
            "Rename",
            "SelectProfile",
            "SetControllerWake",
            "SetGuideLed",
            "SetTriggerRumble",
            "SetTuning",
            "StartPairing",
            "TestRumble"
        ]
    );
    assert_eq!(log.refused(), []);
}

/// What the real server lists for a driver without serials: a preview but
/// no tuning, and trigger rumble that cannot be kept.
#[test]
fn a_driver_without_serials_previews_but_keeps_nothing() {
    let Some(bus) = TestBus::start() else { return };
    let initial = scenario("two-pads").unwrap();
    let kernel = Kernel::new("ruxone", &["input", "rumble-strength", "trigger-rumble"]);
    let _svc = FakeService::start_kernel(Some(&bus.address), initial, Behaviour::default(), kernel)
        .unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let mut session = Session::start(&bus, 2);
    assert!(session.run.app.key_off("t").is_some());
    session.press_everything();
    assert_eq!(methods(&log), ["PreviewInput"]);
    assert_eq!(log.refused(), []);
}

/// The rumble strength alone is missing: every other setting is sent.
#[test]
fn only_the_rumble_strength_is_missing() {
    let Some(bus) = TestBus::start() else { return };
    let list: Vec<&str> = ruxone_client::features::ALL
        .into_iter()
        .filter(|f| *f != "rumble-strength")
        .collect();
    let _svc = FixedService::listing(&bus.address, &list).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let mut session = Session::start(&bus, 1);
    session.press(KeyCode::Char('2'));
    session.run.app.tune_row = TuneRow::all()
        .iter()
        .position(|r| *r == TuneRow::Setting(ruxone_client::Setting::Rumble))
        .unwrap();
    session.press(KeyCode::Left);
    assert!(!log.called("SetTuning"));
    session.run.app.tune_row = 0;
    session.press(KeyCode::Right);
    assert!(log.called("SetTuning"));
}

/// A dialog is open when the service is replaced by one with a driver that
/// lacks the feature, whose controller has the same object path.
#[test]
fn a_dialog_does_not_reach_the_next_service() {
    for (open, then) in [
        ('x', KeyCode::Char('y')),
        ('g', KeyCode::Char('b')),
        ('n', KeyCode::Enter),
        ('s', KeyCode::Enter),
    ] {
        let Some(bus) = TestBus::start() else { return };
        let pads = || scenario("two-pads").unwrap();
        let address = Some(bus.address.as_str());
        let first = FakeService::start(address, pads(), Behaviour::default()).unwrap();
        let mut session = Session::start(&bus, 2);
        session.press(KeyCode::Char(open));
        assert!(session.run.app.dialog.is_some(), "{open}");
        if open == 's' {
            session.press(KeyCode::Right);
        }
        let path = session.run.app.selected.clone();
        let log = CallLog::start(&bus.address).unwrap();
        drop(first);
        let ruxone_c = Kernel::new("ruxone_c", &[]);
        let _next =
            FakeService::start_kernel(address, pads(), Behaviour::default(), ruxone_c).unwrap();
        session.settle(|app| {
            app.status.as_ref().is_some_and(|s| s.backend == "ruxone_c")
                && app.controllers().len() == 2
        });
        assert_eq!(session.run.app.selected, path, "the same path");
        session.press(then);
        assert_eq!(log.calls(), [], "{open}");
    }
}

/// After resume the controller is a new object: its battery is unknown until
/// it reports, and the chosen controller is still the one that identifies.
#[test]
fn a_controller_back_after_resume_is_the_one_identified() {
    let Some(bus) = TestBus::start() else { return };
    let initial = scenario("low-battery").unwrap();
    let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let mut session = Session::start(&bus, 2);
    session.press(KeyCode::Down);
    let chosen = |app: &App| app.selected_controller().cloned();
    let before = chosen(&session.run.app).unwrap();
    assert_eq!(
        ruxone_client::wording::battery_value(&before),
        "low (charging)"
    );
    let pads = svc.restart_session();
    session.settle(|app| app.controllers().is_empty());
    // They come back in the other order, nothing reported yet.
    let mut keys = Vec::new();
    for pad in pads.iter().rev() {
        let mut unread = pad.clone();
        unread.battery = None;
        let key = svc.reassociate(&unread, "");
        svc.identify(key, pad.id.clone());
        keys.push(key);
    }
    session.settle(|app| chosen(app).is_some_and(|c| c.id == before.id && c.path != before.path));
    let now = chosen(&session.run.app).unwrap();
    assert_eq!(ruxone_client::wording::battery_value(&now), "unknown");
    session.press(KeyCode::Char('i'));
    let start = Instant::now();
    let blinks = |key| {
        svc.commands().iter().any(|c| {
            matches!(c, ruxone_fake_service::Command::SetGuideLed { controller, mode: 3, .. } if *controller == key)
        })
    };
    while !blinks(keys[0]) {
        assert!(start.elapsed() < WAIT, "{:?}", svc.commands());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!blinks(keys[1]), "only the chosen one");
    assert_eq!(
        session.toasts.last().map(|t| t.1.as_str()),
        Some("Xbox Series X|S controller rumbles and blinks now")
    );
}

/// `m` in Tune: measure, look at the suggestion, set both, undo both.
#[test]
fn deadzones_are_measured_then_set() {
    let Some(bus) = TestBus::start() else { return };
    let sticks = |left_x, right_y| Behaviour {
        sticks: Sticks::At(RawSticks {
            left_x,
            right_y,
            ..RawSticks::default()
        }),
        ..Behaviour::default()
    };
    let initial = scenario("two-pads").unwrap();
    let svc = FakeService::start(Some(&bus.address), initial, sticks(0, 0)).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let mut app = App::new();
    app.client = Some(client.clone());
    let watch = client.watch().unwrap();
    let mut run = Run {
        app,
        watch,
        events: Vec::new(),
    };
    run.step();
    run.all_identified(2);
    let press = |run: &mut Run, code| run.app.on_key(key(code), Instant::now());
    let shows = |run: &mut Run, text: &str| {
        let start = Instant::now();
        loop {
            run.app.tick(Instant::now());
            let screen = render(&run.app, 100, 30);
            if screen.contains(text) {
                return;
            }
            assert!(start.elapsed() < WAIT * 2, "no {text}: {screen}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    press(&mut run, KeyCode::Char('2'));
    let start = Instant::now();
    while run.app.preview.as_ref().unwrap().state() != PreviewState::Live {
        assert!(start.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(5));
    }
    // From the last row, the Guide light.
    run.app.tune_row = TuneRow::all().len() - 1;
    press(&mut run, KeyCode::Char('m'));
    shows(&mut run, "Push both sticks far out");
    assert_eq!(press(&mut run, KeyCode::Enter), None);
    assert!(run.app.dialog.is_some(), "too early to set anything");
    svc.set_behaviour(sticks(30000, 30000));
    shows(&mut run, "Let go of both sticks");
    svc.set_behaviour(sticks(-2000, 500));
    shows(&mut run, "Do not touch the sticks");
    assert!(run.app.measuring());
    shows(&mut run, "Left stick: 0 % → 10 %");
    shows(&mut run, "Right stick: 0 % → 5 %");
    assert!(render(&run.app, 100, 30).contains("enter  set"));

    let changes = |a: Option<Action>| match a {
        Some(Action::Tune(_, changes)) => changes,
        other => panic!("{other:?}"),
    };
    let set = press(&mut run, KeyCode::Enter);
    assert!(run.app.dialog.is_none());
    run.app
        .on_result(set.as_ref().unwrap(), Ok(String::new()), Instant::now());
    let pair = |l, r| {
        vec![
            (Setting::LeftInner, TuneValue::Percent(l)),
            (Setting::RightInner, TuneValue::Percent(r)),
        ]
    };
    assert_eq!(changes(set), pair(10, 5));
    let undo = press(&mut run, KeyCode::Char('u'));
    assert_eq!(changes(undo), pair(0, 0));
    assert_eq!(run.app.tune_row, 0, "the cursor shows what was undone");

    // The live input ends with the view; the dialog says so and sets nothing.
    press(&mut run, KeyCode::Char('m'));
    assert!(matches!(run.app.dialog, Some(Dialog::Deadzones { .. })));
    run.app.preview = None;
    assert!(render(&run.app, 100, 30).contains("live input of the controller ended"));
    assert_eq!(press(&mut run, KeyCode::Enter), None);
    // Not back yet: `m` keeps it open to try again, then starts anew.
    press(&mut run, KeyCode::Char('m'));
    assert!(run.app.dialog.is_some());
    shows(&mut run, "live input of the controller ended");
    let start = Instant::now();
    while run.app.preview.as_ref().unwrap().state() != PreviewState::Live {
        assert!(start.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(5));
    }
    press(&mut run, KeyCode::Char('m'));
    shows(&mut run, "Push both sticks far out");
    // Another controller is selected meanwhile: it is not measured instead.
    let other = run.app.controllers()[1].path.clone();
    let first = run.app.selected.replace(other);
    press(&mut run, KeyCode::Char('m'));
    assert!(run.app.dialog.is_none());
    run.app.selected = first;
    run.app.tick(Instant::now());
    run.app.dialog = Some(Dialog::Deadzones {
        path: "/gone".into(),
        label: "Couch".into(),
    });
    let screen = render(&run.app, 100, 30);
    assert!(screen.contains("The controller went away."), "{screen}");
    assert!(!screen.contains("measure again"), "{screen}");
    press(&mut run, KeyCode::Esc);
    assert!(run.app.dialog.is_none());
}
