// SPDX-License-Identifier: GPL-2.0-or-later
//! The window itself against services on a private bus. Needs a display
//! (`xvfb-run -a cargo test`); skipped without one, unless
//! `RUXONE_REQUIRE_DISPLAY` is set. The checks of a page are in its own file,
//! and the one test here calls them all.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::wording;
use ruxone_client::{Bus, Client, Link, PreviewState, ReceiverState, Setting, TuneValue, features};
use ruxone_fake_service::{
    Behaviour, CallLog, FakeService, FixedService, Kernel, TestBus, scenario,
};

use super::Ui;
use super::controller::tests::{
    chatpad_asks_before_it_types, guide_light_is_the_kept_one, rename_starts_in_the_field,
    versions_are_shown,
};
use super::driver_setup::tests::{one_button_installs, setup_opens_without_a_driver};
use super::firmware_dialog::tests::{
    firmware_answer_without_the_service, firmware_errors_are_shown,
    firmware_is_asked_for_from_outside, firmware_is_asked_for_once,
    firmware_question_goes_with_its_reason, firmware_without_an_installer,
};
use super::pairing_dialog::tests::{pairing_ends_with_its_service, pairing_says_how_it_ended};
use super::profiles::tests::profiles_are_managed;
use super::settings::tests::{diagnostics_are_exported, idle_time};
use super::sidebar::tests::the_sidebar_keeps_its_rows;
use super::tuning::tests::{deadzones_are_measured, the_last_change_is_saved};
use super::widgets::focus_name;
use crate::firmware::Asked;
use crate::select::Page;

const WAIT: Duration = Duration::from_secs(10);

pub(super) const IDLE: &str = "Switch off idle controllers";

pub(super) fn turn(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Run the main loop for a while: what the app does on its own.
pub(super) fn rest(time: Duration) {
    let start = Instant::now();
    turn("time to pass", || start.elapsed() >= time);
}

/// As at a first start, or as after the question was answered.
pub(super) fn asked(before: bool) -> Asked {
    let name = format!("ruxone-gui-asked-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let asked = Asked::load(dir);
    if before {
        asked.set();
    }
    asked
}

/// A system that has ruxone-us.
pub(super) fn installed() -> PathBuf {
    let root = std::env::temp_dir().join(format!("ruxone-gui-root-{}", std::process::id()));
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
    root
}

pub(super) fn exports() -> PathBuf {
    std::env::temp_dir().join(format!("ruxone-gui-exports-{}", std::process::id()))
}

pub(super) fn all(root: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    found.push(root.clone());
    let mut child = root.first_child();
    while let Some(c) = child {
        all(&c, found);
        child = c.next_sibling();
    }
}

impl Ui {
    pub(super) fn open_for_test(
        app: &adw::Application,
        bus: &TestBus,
        controllers: usize,
    ) -> Rc<Self> {
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let ui = Self::open(app, client, asked(true), Some(exports()), installed());
        turn("the controllers", || {
            let m = ui.model.borrow();
            m.status
                .as_ref()
                .is_some_and(|s| s.controllers().count() == controllers)
                && m.preview
                    .as_ref()
                    .is_some_and(|p| p.state() != PreviewState::Starting)
        });
        ui
    }

    pub(super) fn widgets(&self) -> Vec<gtk::Widget> {
        let mut found = Vec::new();
        all(self.window.upcast_ref(), &mut found);
        found
    }

    pub(super) fn row(&self, title: &str) -> adw::ActionRow {
        self.widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
            .find(|r| r.title() == title)
            .unwrap_or_else(|| panic!("no row {title}"))
    }

    pub(super) fn button(&self, label: &str) -> gtk::Button {
        self.widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|b| b.label().is_some_and(|l| l == label))
            .unwrap_or_else(|| panic!("no button {label}"))
    }

    /// The texts on the page and in the sidebar.
    pub(super) fn says(&self, text: &str) -> bool {
        self.widgets()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .any(|l| l.is_visible() && l.label().contains(text))
    }

    /// Open the row of that name in the sidebar.
    pub(super) fn press_row(&self, name: &str) {
        let name = format!("rx-{name}");
        let row = self.widgets().into_iter().find(|w| w.widget_name() == name);
        row.and_downcast::<gtk::ListBoxRow>()
            .unwrap_or_else(|| panic!("no row {name}"))
            .emit_activate();
    }
}

fn reduced_driver(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let initial = scenario("two-pads").unwrap();
    let _svc = FakeService::start_kernel(
        Some(&bus.address),
        initial,
        Behaviour::default(),
        Kernel::reduced(),
    )
    .unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    rest(Duration::from_millis(500));
    // Greyed, each with its reason.
    for (title, why) in [
        ("Battery", "This driver does not report the battery"),
        ("Guide light", "This driver cannot set the Guide light"),
        (
            "Trigger rumble in games",
            "This driver cannot play a game's rumble on the triggers",
        ),
        ("Chatpad may type", "This driver cannot let a Chatpad type"),
        ("Profile", "This driver keeps no profiles"),
        ("Button remapping", "This driver cannot remap buttons"),
    ] {
        let row = ui.row(title);
        assert!(!row.is_sensitive(), "{title}");
        assert_eq!(row.subtitle().unwrap_or_default(), why);
    }
    assert!(!ui.row("Rumble strength").is_sensitive());
    assert!(ui.says("Cannot tune: this driver keeps no tuning."));
    assert!(!ui.button("Turn off").is_sensitive());
    assert!(ui.says("This driver cannot turn controllers off."));
    // What it has can be used.
    assert!(ui.button("Test rumble").is_sensitive());
    assert!(ui.button("Rename…").is_sensitive());
    ui.open_page(Page::Settings);
    rest(Duration::from_millis(100));
    assert!(!ui.row("Guide button wakes the PC").is_sensitive());
    let idle = ui.row(IDLE);
    assert!(!idle.is_sensitive());
    assert_eq!(
        idle.subtitle().unwrap_or_default(),
        "This driver does not switch idle controllers off, or was started that way"
    );
    assert_eq!(log.calls(), [], "looking calls nothing");
    assert_eq!(*ui.toasted.borrow(), [""; 0], "no toast at start");

    let first = {
        let m = ui.model.borrow();
        let s = m.status.as_ref().unwrap();
        Page::Controller(s.controllers().next().unwrap().path.clone())
    };
    ui.open_page(first);
    ui.button("Test rumble").emit_clicked();
    turn("the rumble's toast", || !ui.toasted.borrow().is_empty());
    assert!(ui.toasted.borrow()[0].starts_with("Rumbling"));
    assert!(log.called("TestRumble"));
    // It has no light to blink, so Identify only rumbles.
    ui.button("Identify").emit_clicked();
    turn("Identify's toast", || ui.toasted.borrow().len() > 1);
    assert!(ui.toasted.borrow()[1].ends_with(" rumbles now"));
    assert!(log.called("Identify"));
    assert_eq!(log.refused(), []);
    ui.window.close();
}

/// Without any driver service, then with one beside it.
fn on_a_cable(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let address = Some(bus.address.as_str());
    let cable = ruxone_fake_service::cable();
    let pads = FakeService::start_pads(address, cable, Behaviour::default()).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    rest(Duration::from_millis(300));
    assert!(ui.says(wording::RECEIVER_NOT_NEEDED));
    assert!(!ui.says("not running") && !ui.says("No receiver"));
    let headings = || {
        let rows = (0..).map_while(|at| ui.nav.list.row_at_index(at));
        rows.filter_map(|row| Some(row.header()?.downcast::<gtk::Label>().ok()?.label()))
            .collect::<Vec<_>>()
    };
    assert_eq!(headings(), [""; 0], "one way to connect needs no heading");
    assert!(!ui.button("Turn off").is_sensitive());
    assert!(ui.button("Rename…").is_sensitive());
    assert!(ui.says("it reconnects once"));
    assert!(ui.row("Rumble strength").is_sensitive());
    // The second one is only listed.
    let second = {
        let m = ui.model.borrow();
        m.status.as_ref().unwrap().without_receiver[1].path.clone()
    };
    ui.open_page(Page::Controller(second.clone()));
    assert!(!ui.row("Rumble strength").is_sensitive());
    assert!(ui.says("cannot be tuned on a cable yet"));
    // A driver comes and goes: the page stays.
    let initial = scenario("two-pads").unwrap();
    let driver = FakeService::start(address, initial, Behaviour::default()).unwrap();
    let count = || {
        let m = ui.model.borrow();
        m.status.as_ref().map_or(0, |s| s.controllers().count())
    };
    turn("all four", || count() == 4);
    assert_eq!(headings(), ["Xbox Wireless Adapter", "USB cable"]);
    assert_eq!(
        *ui.model.borrow().selection.page(),
        Page::Controller(second)
    );
    // Its receiver is unplugged: nothing asks for it.
    driver.update(|s| {
        s.controllers.clear();
        s.receiver.state = ReceiverState::Absent;
    });
    turn("the receiver to go", || count() == 2);
    ui.open_page(Page::Drivers);
    assert!(!ui.says("No receiver") && !ui.says("Plug in"));
    drop(driver);
    turn("the driver to go", || {
        let m = ui.model.borrow();
        m.status.as_ref().is_some_and(|s| !s.driver_runs())
    });
    assert!(ui.says(wording::RECEIVER_NOT_NEEDED));
    ui.open_page(Page::Drivers);
    assert!(ui.says("Without an adapter") && ui.says("xpad"));
    // Nothing is left: what to do, for the cable first.
    pads.update(|s| s.controllers.clear());
    turn("nobody", || count() == 0);
    ui.press_row("nav-nobody");
    assert!(ui.says("Plug in the Xbox Wireless Adapter") && ui.says("with a USB cable"));
    assert_eq!(headings(), [""; 0]);
    assert!(log.refused().is_empty(), "{:?}", log.refused());
    ui.window.close();
}

fn driver_without_features(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let initial = scenario("two-pads").unwrap();
    let _svc = FakeService::start_kernel(
        Some(&bus.address),
        initial,
        Behaviour::default(),
        Kernel::new("ruxone_c", &[]),
    )
    .unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    rest(Duration::from_millis(300));
    for label in ["Identify", "Test rumble", "Rename…", "Turn off"] {
        assert!(!ui.button(label).is_sensitive(), "{label}");
    }
    assert!(ui.says("This driver cannot pair controllers"));
    // Tab goes round, although nothing beside the drawing can be used.
    let stops: Vec<_> = (0..24)
        .map(|_| {
            ui.window.child_focus(gtk::DirectionType::TabForward);
            gtk::prelude::GtkWindowExt::focus(&ui.window)
        })
        .collect();
    assert_eq!(stops.iter().flatten().count(), 24);
    assert!(stops.windows(2).all(|two| two[0] != two[1]));
    assert!(stops[..12].contains(&stops[23]), "back to the start");
    let pair = ui.nav.list.last_child().unwrap();
    assert!(!pair.is_sensitive());
    assert_eq!(log.calls(), []);
    assert_eq!(*ui.toasted.borrow(), [""; 0]);
    ui.window.close();
}

/// A preview without tuning, as a driver without serials has it.
fn driver_without_serials(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let _svc = FakeService::start_kernel(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
        Kernel::new("ruxone", &["input", "rumble-strength", "trigger-rumble"]),
    )
    .unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    rest(Duration::from_millis(300));
    assert!(
        ui.widgets()
            .iter()
            .any(|w| w.widget_name() == "rx-tune-preview")
    );
    assert!(!ui.row("Trigger rumble in games").is_sensitive());
    assert!(!ui.row("Rumble strength").is_sensitive());
    assert!(log.calls().iter().all(|c| c.method == "PreviewInput"));
    assert!(log.called("PreviewInput"));
    assert_eq!(log.refused(), []);
    assert_eq!(*ui.toasted.borrow(), [""; 0]);
    ui.window.close();
}

/// Another driver has the receiver: the command can be copied.
fn busy_receiver_shows_the_command(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let busy = scenario("busy").unwrap();
    let _svc = FakeService::start(Some(&bus.address), busy, Behaviour::default()).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let ui = Ui::open(app, client, asked(true), None, installed());
    turn("the state", || ui.says("Receiver used by another driver"));
    ui.button("Copy").emit_clicked();
    assert_eq!(ui.toasted.borrow().last().unwrap(), "Command copied");
    assert!(ui.says("045e:02fe"));
    ui.window.close();
}

/// 1.9 has no list: every row is there and works as before.
fn older_service(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let _svc = FixedService::older(&bus.address).unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 1);
    rest(Duration::from_millis(300));
    for title in [
        "Guide light",
        "Trigger rumble in games",
        "Profile",
        "Rumble strength",
    ] {
        assert!(ui.row(title).is_sensitive(), "{title}");
    }
    for label in ["Test rumble", "Rename…", "Turn off"] {
        assert!(ui.button(label).is_sensitive(), "{label}");
    }
    // Identify came later. It says so, and Tab passes it both ways.
    assert!(!ui.button("Identify").is_sensitive());
    assert!(ui.says("Identify: this driver is too old for it."));
    let tab = |direction| {
        ui.window.child_focus(direction);
        gtk::prelude::GtkWindowExt::focus(&ui.window)
    };
    let rumble = ui.button("Test rumble");
    assert!(rumble.grab_focus());
    for label in ["Rename…", "Turn off"] {
        let next = tab(gtk::DirectionType::TabForward);
        assert_eq!(next, Some(ui.button(label).upcast()), "{label}");
    }
    let below = tab(gtk::DirectionType::TabForward);
    assert!(below.is_some_and(|w| w != ui.button("Turn off")));
    assert!(rumble.grab_focus());
    let above = tab(gtk::DirectionType::TabBackward);
    assert!(above.is_some_and(|w| w != rumble));
    assert!(ui.says("What each button sends in profile Default"));
    // Of the settings only the profile button, the strength of the two
    // curves and the swapped sticks came later.
    assert!(!ui.row("Next profile with Guide and").is_sensitive());
    assert!(!ui.row("Curve strength").is_sensitive());
    assert!(!ui.row("Swap sticks").is_sensitive());
    let missing = ui.widgets().into_iter().filter_map(|w| {
        let label = w.downcast::<gtk::Label>().ok()?.label();
        label.contains("This driver").then_some(label)
    });
    assert_eq!(
        missing.collect::<Vec<_>>(),
        ["This driver is too old for it"; 4]
    );
    assert!(log.called("PreviewInput"), "the preview is asked for");
    assert_eq!(log.refused(), []);
    assert_eq!(*ui.toasted.borrow(), [""; 0]);
    ui.open_page(Page::Settings);
    let wake = ui.row("Guide button wakes the PC");
    assert!(wake.is_sensitive() && wake.is::<adw::SwitchRow>());
    assert!(!ui.says(IDLE), "too old to say");

    // The same service with a list that lacks only these three.
    let page = {
        let m = &mut *ui.model.borrow_mut();
        let s = m.status.as_mut().unwrap();
        let lacks = [features::WAKE, features::RUMBLE_STRENGTH, features::SERIAL];
        let list = features::ALL.iter().filter(|f| !lacks.contains(f));
        s.features = Some(list.map(|f| (*f).to_owned()).collect());
        Page::Controller(s.controllers().next().unwrap().path.clone())
    };
    ui.refresh();
    let wake = ui.row("Guide button wakes the PC");
    assert!(!wake.is::<adw::SwitchRow>(), "shown, not a switch");
    assert!(ui.says("On (Guide button)") && ui.says("fixed when the driver was started"));
    ui.open_page(page);
    let trigger = ui.row("Trigger rumble in games");
    assert!(!trigger.is_sensitive());
    assert!(trigger.subtitle().unwrap().contains("serial numbers"));
    assert!(ui.row("Guide light").is_sensitive());
    // A listed preview has its place without tuning or an input device.
    {
        let m = &mut *ui.model.borrow_mut();
        let s = m.status.as_mut().unwrap();
        s.receivers[0].controllers[0].tuning = ruxone_client::Tuning::default();
    }
    ui.refresh();
    assert!(
        ui.widgets()
            .iter()
            .any(|w| w.widget_name() == "rx-tune-preview")
    );
    ui.window.close();
}

/// A receiver that is ready can still carry a warning. It is shown and
/// blocks nothing.
fn ready_with_a_warning(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let mut initial = scenario("two-pads").unwrap();
    initial.receiver.detail = "the radio seems to send no beacons; if no controller \
         connects, unplug the receiver and plug it in again"
        .into();
    let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    assert!(ui.button("Test rumble").is_sensitive());
    ui.open_page(Page::Drivers);
    let warning = "The radio seems to send no beacons;";
    turn("the warning", || ui.says(warning));
    ui.row("Channel");
    svc.update(|s| s.receiver.detail.clear());
    turn("the warning to go", || !ui.says(warning));
    ui.window.close();
}

/// The service may still authenticate a controller that is in use.
fn encryption_can_come_later(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let mut initial = scenario("two-pads").unwrap();
    initial.controllers[0].authenticated = false;
    let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    turn("the note", || ui.says("the link is not encrypted"));
    svc.update(|s| s.controllers[0].authenticated = true);
    turn("the note to go", || !ui.says("the link is not encrypted"));
    ui.window.close();
}

/// The table "Where the app opens" of the design in the window, for every
/// state of the adapter. Those without a driver service are in
/// `setup_opens_without_a_driver` and `a_service_may_take_a_moment`, and all rows in `driver_state`.
fn the_state_opens_its_page(app: &adw::Application) {
    use ReceiverState::{Absent, Busy, Error, NoAccess, NoFirmware, Ready, Starting};
    let bus = TestBus::start().unwrap();
    let ready = scenario("ready").unwrap();
    let svc = FakeService::start(Some(&bus.address), ready, Behaviour::default()).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let ui = Ui::open(app, client, asked(true), None, installed());
    turn("the state", || ui.says("ruxone-us, running"));
    let page = || ui.model.borrow().selection.page().clone();
    let needs = || ui.widgets().iter().any(|w| w.has_css_class("needs-you"));
    let at = |state: ReceiverState, sub: &str, shows: Page| {
        svc.update(|s| s.receiver.state = state);
        turn(sub, || ui.says(sub));
        assert_eq!(page(), shows, "{sub}");
        let dot = matches!(state, Busy | NoFirmware | NoAccess | Error);
        assert_eq!(needs(), dot, "{sub}");
    };
    at(Absent, "ruxone-us, no adapter", Page::Controllers);
    assert!(ui.says("Plug in the Xbox Wireless Adapter"));
    at(NoFirmware, "Firmware needed", Page::Drivers);
    at(Starting, "Adapter starting", Page::Drivers);
    at(Ready, "ruxone-us, running", Page::Controllers);
    assert!(ui.says("No controller connected"));
    at(Starting, "Adapter starting", Page::Controllers);
    at(Busy, "Adapter used by another driver", Page::Drivers);
    at(NoAccess, "No access to the adapter", Page::Drivers);
    ui.button("Export");
    at(Error, "Adapter error", Page::Drivers);
    ui.button("Export");
    // What the person opened stays.
    ui.press_row("nav-settings");
    at(Busy, "Adapter used by another driver", Page::Settings);
    at(Ready, "ruxone-us, running", Page::Settings);

    // Nor does a dialog lose its page.
    ui.press_row("nav-nobody");
    ui.pair();
    turn("the dialog", || ui.window.visible_dialog().is_some());
    rest(Duration::from_millis(300));
    at(Error, "Adapter error", Page::Controllers);
    ui.window.visible_dialog().unwrap().close();
    turn("the page that waited", || page() == Page::Drivers);

    // A newer service.
    drop(svc);
    {
        let m = &mut *ui.model.borrow_mut();
        m.link = Link::UnknownMajor(2);
        m.status = None;
    }
    ui.refresh();
    assert_eq!(page(), Page::Drivers);
    assert!(ui.says("Update ruxone-apps") && needs());
    ui.model.borrow_mut().link = Link::Lost("x".into());
    ui.refresh();
    assert_eq!(page(), Page::Drivers, "it stays where it is");
    assert!(ui.says("No connection") && !needs());
    ui.window.close();
}

/// The adapter is plugged in, but no service answers: at once at the start,
/// and later only when it had the time to start.
fn a_service_may_take_a_moment(app: &adw::Application) {
    let root = std::env::temp_dir().join(format!("ruxone-gui-plugged-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let usb = root.join("sys/bus/usb/devices/1-2");
    for dir in [&usb, &root.join("usr/bin")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
    std::fs::write(usb.join("idVendor"), "045e\n").unwrap();
    std::fs::write(usb.join("idProduct"), "02fe\n").unwrap();
    let bus = TestBus::start().unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let ui = Ui::open(app, client, asked(true), None, root.clone());
    let page = || ui.model.borrow().selection.page().clone();
    turn("the state", || ui.says("ruxone-us, not running"));
    assert_eq!(page(), Page::Drivers);
    assert!(ui.says("although the adapter is plugged in"));
    let start = || {
        let ready = scenario("ready").unwrap();
        let svc = FakeService::start(Some(&bus.address), ready, Behaviour::default()).unwrap();
        turn("the service", || ui.says("ruxone-us, running"));
        assert_eq!(page(), Page::Controllers);
        svc
    };
    // It restarts: no other page meanwhile.
    drop(start());
    turn("the stop", || ui.says("ruxone-us, starting"));
    rest(super::STARTS_WITHIN / 2);
    assert_eq!(page(), Page::Controllers);
    assert!(ui.says("The driver starts"));
    // It stays away.
    drop(start());
    let stopped = Instant::now();
    turn("the other page", || page() == Page::Drivers);
    assert!(stopped.elapsed() >= super::STARTS_WITHIN);
    assert!(ui.says("ruxone-us, not running"));
    ui.window.close();
    std::fs::remove_dir_all(&root).unwrap();
}

/// A controller goes while its name is being typed.
fn a_dialog_keeps_its_controller(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let pads = scenario("two-pads").unwrap();
    let svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    ui.button("Rename…").emit_clicked();
    turn("the dialog", || ui.window.visible_dialog().is_some());
    rest(Duration::from_millis(300));
    svc.update(|s| {
        s.controllers.clear();
        s.receiver.state = ReceiverState::Error;
    });
    turn("the sidebar", || ui.says("Adapter error"));
    assert!(ui.says("Controllers appear here"));
    ui.button("Test rumble");
    ui.window.visible_dialog().unwrap().close();
    turn("the other page", || {
        *ui.model.borrow().selection.page() == Page::Drivers
    });
    assert!(!ui.says("Test rumble"));
    ui.window.close();
}

/// Each adapter has its data, and pairing names the one it uses.
fn several_adapters(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let pads = scenario("two-pads").unwrap();
    let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    ui.pair();
    turn("the dialog", || ui.window.visible_dialog().is_some());
    assert!(!ui.says("Pairs with"), "there is only one");
    // Closing does nothing before it is open.
    rest(Duration::from_millis(500));
    ui.close_pairing();
    turn("the end", || ui.window.visible_dialog().is_none());
    {
        let m = &mut *ui.model.borrow_mut();
        let all = &mut m.status.as_mut().unwrap().receivers;
        let mut second = all[0].clone();
        second.path = second.path.replace("receiver0", "receiver1");
        second.controllers.clear();
        all[0].state = "no-firmware".into();
        all.push(second);
    }
    ui.press_row("nav-drivers");
    assert!(ui.says("Xbox Wireless Adapter 0: Firmware needed"));
    assert!(ui.says("Xbox Wireless Adapter 1"));
    ui.pair();
    assert!(ui.says("Pairs with Xbox Wireless Adapter 1 (045e:02fe)"));
    ui.close_pairing();
    ui.window.close();
}

/// The page stays where the person scrolled it, in every frame, while
/// the service reports what they change.
fn page_stays_where_it_is(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let _svc = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    rest(Duration::from_millis(300));
    let adjustment = || {
        let page = ui.holder.child().unwrap();
        page.downcast::<gtk::ScrolledWindow>()
            .unwrap()
            .vadjustment()
    };
    let deadzone = || ui.row("Deadzone");
    let top = || {
        let b = deadzone().compute_bounds(&ui.holder).unwrap();
        f64::from(b.y())
    };
    // On a small display there is one pane.
    ui.split.set_show_content(true);
    turn("the first layout", || top() > 300.0);
    adjustment().set_value(adjustment().value() + top() - 200.0);
    rest(Duration::from_millis(200));
    let at = adjustment().value();
    // In a tall window the page ends before the row is that far up.
    let place = top();
    let end = adjustment().upper() - adjustment().page_size();
    assert!(
        at > 100.0 && ((place - 200.0).abs() < 1.0 || (at - end).abs() < 1.0),
        "{at} of {end}, {place}"
    );

    // Every position a frame was drawn at.
    let drawn = Rc::new(RefCell::new(Vec::new()));
    let clock = ui.window.frame_clock().unwrap();
    let (seen, holder) = (Rc::clone(&drawn), ui.holder.clone());
    let handler = clock.connect_after_paint(move |_| {
        let page = holder.child().and_downcast::<gtk::ScrolledWindow>();
        seen.borrow_mut().push(page.unwrap().vadjustment().value());
    });
    let stays = |what: &str| {
        rest(Duration::from_millis(500));
        let drawn = drawn.take();
        assert!(!drawn.is_empty(), "{what}: nothing was drawn");
        assert!(
            drawn.iter().all(|v| (v - at).abs() < 1.0),
            "{what}: the page moved from {at}: {drawn:?}"
        );
        assert!((top() - place).abs() < 1.0, "{what}: {}", top());
    };
    let value = || deadzone().downcast::<adw::SpinRow>().unwrap().value();
    let reported = |percent: u8| {
        turn("the deadzone", || {
            let m = ui.model.borrow();
            let c = m.status.as_ref().and_then(|s| s.controllers().next());
            c.is_some_and(|c| c.tuning.get(Setting::LeftInner) == TuneValue::Percent(percent))
        });
    };
    let has_focus = || focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));

    for n in 1..=3 {
        // The row's + button focuses its field and raises the value.
        assert!(deadzone().grab_focus());
        // Nothing here keeps the old page: its rows go with it.
        deadzone()
            .downcast::<adw::SpinRow>()
            .unwrap()
            .set_value(f64::from(n));
        reported(n);
        stays("+");
        assert!((value() - f64::from(n)).abs() < 0.1);
        assert_eq!(has_focus(), Some(deadzone().widget_name().to_string()));
    }
    // Reset cannot be used once it is done, so its focus has no place
    // to come back to.
    let reset = ui.button("Reset");
    assert!(reset.grab_focus());
    reset.emit_clicked();
    reported(0);
    stays("Reset");
    // Focus that scrolled out of view, as with the wheel, stays there.
    assert!(ui.button("Test rumble").grab_focus());
    rest(Duration::from_millis(500));
    adjustment().set_value(at);
    rest(Duration::from_millis(100));
    drawn.take();
    let pad = ui.selected().unwrap();
    ui.client.rename(&pad, "Lea's pad").unwrap();
    turn("the new name", || ui.says("Lea's pad"));
    stays("a report");
    assert_eq!(has_focus().as_deref(), Some("rx-rumble"));
    // Another page starts at its top.
    ui.open_page(Page::Settings);
    rest(Duration::from_millis(100));
    assert!(adjustment().value() < 1.0);
    clock.disconnect(handler);
    ui.window.close();
}

/// Quick changes: one call, and no queue of toasts to sit through.
fn toasts_keep_up(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let _svc = FakeService::start(
        Some(&bus.address),
        scenario("two-pads").unwrap(),
        Behaviour::default(),
    )
    .unwrap();
    let log = CallLog::start(&bus.address).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    ui.split.set_show_content(true);
    let level = || ui.row("Brightness").downcast::<adw::SpinRow>().unwrap();
    for n in [6, 7, 8, 9] {
        level().set_value(f64::from(n));
    }
    turn("the light's toast", || !ui.toasted.borrow().is_empty());
    rest(Duration::from_millis(400));
    assert_eq!(ui.toasted.borrow().len(), 1);
    let mut calls = log.calls();
    calls.retain(|c| c.method != "PreviewInput");
    assert_eq!(calls.len(), 1, "{calls:?}");

    // What is on the screen, or still leaving it.
    let shown = |text: &str| {
        let mut found = Vec::new();
        all(ui.toasts.upcast_ref(), &mut found);
        found
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .any(|l| l.is_mapped() && l.label() == text)
    };
    for n in 1..=5 {
        ui.toast_result(&format!("change {n}"), true);
    }
    let start = Instant::now();
    turn("the last change", || shown("change 5"));
    assert!(start.elapsed() < Duration::from_secs(2));
    // An error is not wiped away by the next result.
    ui.toast_result("refused", false);
    turn("the error", || shown("refused"));
    ui.toast_result("change 6", true);
    rest(Duration::from_millis(500));
    assert!(shown("refused") && !shown("change 6"));
    ui.window.close();
}

/// A page is rebuilt with every change of the service's state, so what
/// a rebuild leaves behind adds up for as long as the app runs.
fn old_pages_are_freed(app: &adw::Application) {
    let bus = TestBus::start().unwrap();
    let pads = scenario("two-pads").unwrap();
    let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
    let ui = Ui::open_for_test(app, &bus, 2);
    let freed = |what: &str, old: Vec<glib::WeakRef<gtk::Widget>>, except: &gtk::Widget| {
        rest(Duration::from_millis(300));
        let mut now = Vec::new();
        all(except, &mut now);
        let mut left: Vec<String> = old
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .filter(|w| !now.contains(w))
            .map(|w| format!("{} {}", w.type_(), w.widget_name()))
            .collect();
        left.sort();
        assert_eq!(left, [""; 0], "{what}");
    };
    let window = ui.window.clone().upcast::<gtk::Widget>();
    let weak = |widgets: Vec<gtk::Widget>| -> Vec<glib::WeakRef<gtk::Widget>> {
        widgets
            .iter()
            .map(gtk::prelude::ObjectExt::downgrade)
            .collect()
    };
    let shown = ui.model.borrow().selection.page().clone();
    for page in [shown, Page::Drivers, Page::Settings] {
        ui.open_page(page.clone());
        rest(Duration::from_millis(100));
        let old = weak(ui.widgets());
        ui.model.borrow_mut().shown = None;
        ui.refresh();
        freed(&format!("{page:?}"), old, &window);
    }
    ui.pair();
    turn("the pairing dialog", || ui.pairing.borrow().is_some());
    // Closing does nothing before it is open.
    rest(Duration::from_millis(500));
    let dialog = ui.pairing.borrow().as_ref().unwrap().dialog.clone();
    let mut old = Vec::new();
    all(dialog.upcast_ref(), &mut old);
    let old = weak(old);
    // With the focus inside, something in GTK or libadwaita keeps the
    // content of a closed dialog. Here only the app's own part counts.
    gtk::prelude::GtkWindowExt::set_focus(&ui.window, None::<&gtk::Widget>);
    dialog.close();
    drop(dialog);
    turn("the dialog to close", || {
        let mut now = Vec::new();
        all(&window, &mut now);
        !now.iter().any(|w| w.is::<adw::Dialog>())
    });
    freed("the pairing dialog", old, &window);
    ui.window.close();
}

/// One test: GTK belongs to the thread that started it.
#[test]
fn the_window_follows_the_feature_list() {
    if TestBus::start().is_none() {
        return;
    }
    if adw::init().is_err() {
        assert!(
            std::env::var_os("RUXONE_REQUIRE_DISPLAY").is_none(),
            "RUXONE_REQUIRE_DISPLAY is set but there is no display"
        );
        eprintln!("skipping: no display");
        return;
    }
    let app = adw::Application::builder()
        .application_id("io.github.ruxone_dev.Controllers.Test")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gtk::gio::Cancellable::NONE).unwrap();
    let settings = gtk::Settings::default().unwrap();
    settings.set_gtk_enable_animations(true);
    page_stays_where_it_is(&app);
    // No other test waits for frames that a busy computer draws late.
    settings.set_gtk_enable_animations(false);
    toasts_keep_up(&app);
    reduced_driver(&app);
    driver_without_features(&app);
    on_a_cable(&app);
    driver_without_serials(&app);
    pairing_ends_with_its_service(&app);
    pairing_says_how_it_ended(&app);
    rename_starts_in_the_field(&app);
    the_sidebar_keeps_its_rows(&app);
    profiles_are_managed(&app);
    busy_receiver_shows_the_command(&app);
    the_state_opens_its_page(&app);
    a_service_may_take_a_moment(&app);
    a_dialog_keeps_its_controller(&app);
    several_adapters(&app);
    setup_opens_without_a_driver(&app);
    one_button_installs(&app);
    older_service(&app);
    versions_are_shown(&app);
    deadzones_are_measured(&app);
    chatpad_asks_before_it_types(&app);
    encryption_can_come_later(&app);
    ready_with_a_warning(&app);
    idle_time(&app);
    guide_light_is_the_kept_one(&app);
    the_last_change_is_saved(&app);
    old_pages_are_freed(&app);
    firmware_is_asked_for_once(&app);
    firmware_is_asked_for_from_outside(&app);
    firmware_errors_are_shown(&app);
    firmware_without_an_installer(&app);
    firmware_question_goes_with_its_reason(&app);
    firmware_answer_without_the_service(&app);
    diagnostics_are_exported(&app);
}
