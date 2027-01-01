// SPDX-License-Identifier: GPL-2.0-or-later
//! The receiver's page: its data, settings, event log and diagnostics.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::diagnostics::{self, Diagnostics};
use ruxone_client::wording::{self, now_us};
use ruxone_client::{Link, Receiver as Rcv, Status, features, idle};

use super::widgets::{copy_row, local_time, named, off_row, page, value_row};
use super::{Ui, blocking};
use crate::firmware::Work;
use crate::select::Page;

/// What to do about the receiver's state; here the app can do more about
/// missing firmware than the shared text says.
pub(super) fn receiver_help(s: &Status, r: &Rcv, work: Option<&Work>) -> Option<String> {
    if !wording::can_install_firmware(s, r) {
        return wording::receiver_help(r);
    }
    let work = work.filter(|w| w.receiver == r.name());
    Some(work.map_or_else(|| wording::firmware_offer(r), |w| w.text().to_owned()))
}

impl Ui {
    pub(super) fn advanced_page(self: &Rc<Self>) -> gtk::Widget {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
        body.set_margin_top(24);
        body.set_margin_bottom(24);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let m = self.model.borrow();
        if let Some(s) = &m.status {
            if let Some(g) = self.settings_group(s) {
                body.append(&g);
            }
            for r in &s.receivers {
                let title = if s.receivers.len() > 1 {
                    format!("Receiver {}", r.name().trim_start_matches("receiver"))
                } else {
                    "Receiver".into()
                };
                let g = adw::PreferencesGroup::builder().title(&title).build();
                g.add(&copy_row(
                    "Adapter",
                    &format!("{:04x}:{:04x}", r.vendor_id, r.product_id),
                ));
                let needed = r.is_present() || !s.does_without_receiver();
                let state = if needed {
                    wording::receiver_title(r)
                } else {
                    wording::RECEIVER_NOT_NEEDED
                };
                g.add(&value_row("State", state));
                if !needed {
                    body.append(&g);
                    continue;
                }
                if let Some(help) =
                    receiver_help(s, r, m.firmware.as_ref()).or_else(|| wording::receiver_note(r))
                {
                    g.set_description(Some(&glib::markup_escape_text(&help)));
                }
                if let Some(button) = self.firmware_button(s, r) {
                    button.set_valign(gtk::Align::Center);
                    g.set_header_suffix(Some(&button));
                }
                g.add(&value_row(
                    "Channel",
                    &if r.channel == 0 {
                        "—".into()
                    } else {
                        r.channel.to_string()
                    },
                ));
                g.add(&copy_row(
                    "Firmware",
                    if r.firmware_name.is_empty() {
                        "—"
                    } else {
                        &r.firmware_name
                    },
                ));
                if r.is_ready() && s.offers(features::PAIRING) {
                    g.add(&value_row("Pairing", &wording::pairing_text(r, now_us())));
                }
                for c in &r.controllers {
                    g.add(&value_row(
                        &format!("Slot {}", c.slot),
                        &wording::controller_title(c),
                    ));
                }
                body.append(&g);
                if let Some(help) = wording::receiver_help(r)
                    && let Some(command) = wording::command_in(&help)
                {
                    body.append(&self.command_box(command));
                }
            }
            if let Some(p) = &s.pads {
                let g = adw::PreferencesGroup::builder()
                    .title("Without a receiver")
                    .build();
                for c in &s.without_receiver {
                    g.add(&value_row(
                        &format!("{}, driver {}", wording::connection(c), c.driver),
                        &wording::controller_title(c),
                    ));
                }
                g.add(&copy_row(
                    "Service",
                    &format!("{} {}", p.backend, p.backend_version),
                ));
                if p.stale {
                    g.set_description(Some(wording::PADS_STALE));
                }
                g.add(&value_row(
                    "Interface",
                    &format!("org.ruxone.Pads1 {}", p.interface_version),
                ));
                body.append(&g);
            }
            if s.driver_runs() {
                let g = adw::PreferencesGroup::builder().title("Driver").build();
                g.add(&copy_row(
                    "Name",
                    &format!("{} {}", s.backend, s.backend_version),
                ));
                g.add(&value_row(
                    "Interface",
                    &format!("org.ruxone.Manager1 {}", s.interface_version),
                ));
                body.append(&g);
            }
            if let Some(e) = &s.driver_problem {
                let g = adw::PreferencesGroup::builder()
                    .title("Driver problem")
                    .description(glib::markup_escape_text(&e.to_string()))
                    .build();
                body.append(&g);
            }
        }
        if m.link != Link::Up
            && let Some((title, text)) = blocking(&m)
        {
            let g = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(&title))
                .description(glib::markup_escape_text(&text))
                .build();
            body.append(&g);
        }
        let g = adw::PreferencesGroup::new();
        let row = adw::ActionRow::builder()
            .title("Driver setup")
            .subtitle("What is installed, and which driver fits this computer")
            .build();
        let open = named(
            gtk::Button::builder()
                .label("Open")
                .valign(gtk::Align::Center)
                .build(),
            "setup",
        );
        self.opens(&open, Page::Setup);
        row.add_suffix(&open);
        g.add(&row);
        body.append(&g);
        body.append(&self.diagnostics_group(m.exported.as_ref()));
        let g = adw::PreferencesGroup::builder().title("Event log").build();
        let log = gtk::Label::builder()
            .xalign(0.0)
            .selectable(true)
            .wrap(true)
            .css_classes(["monospace", "card", "event-log"])
            .build();
        log.set_margin_top(6);
        let text: Vec<String> = m
            .log
            .iter()
            .rev()
            .take(40)
            .map(|l| format!("{}  {}", l.time, l.text))
            .collect();
        let text = text.join("\n");
        log.set_label(if text.is_empty() {
            "Nothing yet."
        } else {
            &text
        });
        g.add(&log);
        body.append(&g);
        page(&body)
    }

    /// What applies to every controller; `None` with a driver too old for
    /// any of it.
    fn settings_group(self: &Rc<Self>, s: &Status) -> Option<adw::PreferencesGroup> {
        let g = adw::PreferencesGroup::builder()
            .title("All controllers")
            .build();
        let wake = wording::controller_wake_short(s);
        if matches!(s.controller_wake.as_str(), "on" | "off")
            && let Some(why) = wording::not_offered(s, features::WAKE)
        {
            // Fixed when the driver was started: shown, not a switch.
            let row = value_row("Guide button wakes the PC", wake.unwrap_or_default());
            row.set_subtitle(&wording::sentence(why));
            g.add(&named(row, "wake"));
        } else if let Some(wake) = wake {
            let row = adw::SwitchRow::builder()
                .title("Guide button wakes the PC")
                .subtitle(match s.controller_wake.as_str() {
                    // The switch says it.
                    "on" | "off" => "From sleep, with a paired controller",
                    _ => wake,
                })
                .active(s.controller_wake == "on")
                .sensitive(wording::no_wake_setting(s).is_none())
                .build();
            let row = named(row, "wake");
            let me = Rc::downgrade(self);
            let st = s.clone();
            row.connect_active_notify(move |r| {
                let on = r.is_active();
                if let Some(ui) = me.upgrade() {
                    let s = st.clone();
                    ui.call(move |cl| {
                        cl.set_controller_wake(&s, on)
                            .map(|()| wording::wake_set(on))
                    });
                }
            });
            g.add(&row);
        }
        if let Some(row) = self.idle_row(s) {
            g.add(&row);
        } else if wake.is_none() {
            return None;
        }
        Some(g)
    }

    /// When idle controllers are switched off; `None` with a driver too old
    /// to say.
    fn idle_row(self: &Rc<Self>, s: &Status) -> Option<adw::PreferencesRow> {
        const TITLE: &str = "Switch off idle controllers";
        let now = s.idle_power_off?;
        if let Some(why) = wording::no_idle_setting(s) {
            if now == 0 {
                return Some(off_row(TITLE, why).upcast());
            }
            // Fixed when the driver was started: shown, not a choice.
            let row = value_row(TITLE, &wording::idle_time(now));
            row.set_subtitle(&wording::sentence(why));
            return Some(named(row, "idle").upcast());
        }
        let choices = idle::choices(now);
        let labels: Vec<String> = choices.iter().map(|m| wording::idle_time(*m)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let at = choices.iter().position(|m| *m == now).unwrap_or(0);
        let row = adw::ComboRow::builder()
            .title(TITLE)
            .subtitle("Saves batteries. A change restarts the countdown")
            .model(&gtk::StringList::new(&labels))
            .selected(u32::try_from(at).unwrap_or(0))
            .build();
        let me = Rc::downgrade(self);
        let st = s.clone();
        row.connect_selected_notify(move |r| {
            let Some(ui) = me.upgrade() else { return };
            let at = usize::try_from(r.selected()).unwrap_or(usize::MAX);
            let Some(&minutes) = choices.get(at) else {
                return;
            };
            let s = st.clone();
            ui.call(move |cl| {
                cl.set_idle_power_off(&s, minutes)
                    .map(|()| wording::idle_set(minutes))
            });
        });
        Some(named(row, "idle").upcast())
    }

    /// The export for bug reports and, once there is one, where it is.
    fn diagnostics_group(self: &Rc<Self>, exported: Option<&PathBuf>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Diagnostics")
            .build();
        let button = |label: &str, name: &str, run: fn(&Rc<Self>)| {
            let b = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .build();
            let me = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    run(&ui);
                }
            });
            named(b, name)
        };
        let row = adw::ActionRow::builder()
            .title("Export diagnostics")
            .subtitle(wording::DIAGNOSTICS_HELP)
            .build();
        row.add_suffix(&button("Export", "export", Self::export_diagnostics));
        group.add(&row);
        if let Some(path) = exported {
            // A path is no markup.
            let row = adw::ActionRow::builder()
                .title("Last export")
                .use_markup(false)
                .subtitle_selectable(true)
                .build();
            row.set_subtitle(&path.display().to_string());
            row.add_suffix(&button(
                "Show in folder",
                "export-folder",
                Self::show_export,
            ));
            group.add(&row);
        }
        group
    }

    fn export_diagnostics(self: &Rc<Self>) {
        match self.write_diagnostics() {
            Ok(path) => {
                self.toast_result("Diagnostics exported", true);
                let mut m = self.model.borrow_mut();
                m.exported = Some(path);
                m.shown = None;
            }
            Err(e) => self.toast_result(&format!("The export failed: {e}"), false),
        }
        self.refresh();
    }

    fn write_diagnostics(&self) -> std::io::Result<PathBuf> {
        let dir = self
            .exports
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no HOME or XDG_STATE_HOME"))?;
        let m = self.model.borrow();
        let diagnostics = Diagnostics {
            app: concat!("ruxone-controllers ", env!("CARGO_PKG_VERSION")),
            created: &local_time("%Y-%m-%dT%H:%M:%S%:z"),
            driver: match (&m.link, &m.status) {
                (Link::Up | Link::NoController, Some(s)) => Ok(s),
                // `ruxone-pads` could be read.
                (_, Some(s)) if s.driver_problem.is_some() => Ok(s),
                (link, _) => Err(link.for_export()),
            },
            events: m
                .log
                .iter()
                .map(|l| (l.time.as_str(), l.redacted.as_str()))
                .collect(),
        };
        diagnostics::write(dir, &local_time("%Y%m%d-%H%M%S"), &diagnostics)
    }

    /// The file manager at the last export.
    fn show_export(self: &Rc<Self>) {
        let Some(path) = self.model.borrow().exported.clone() else {
            return;
        };
        let me = Rc::downgrade(self);
        gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(path))).open_containing_folder(
            Some(&self.window),
            gtk::gio::Cancellable::NONE,
            move |result| {
                if let (Err(e), Some(ui)) = (result, me.upgrade()) {
                    ui.toast(&format!("The folder could not be opened: {}", e.message()));
                }
            },
        );
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Duration;

    use adw::prelude::*;
    use ruxone_client::features;
    use ruxone_fake_service::{
        Behaviour, CallLog, FakeService, FixedService, TestBus, Versions, scenario,
    };

    use super::super::Ui;
    use super::super::tests::{IDLE, exports, rest, turn};
    use crate::select::Page;

    pub fn versions_are_shown(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let versions = Versions {
            firmware: "5.23.6.0",
            hardware: "5.1.0.0",
            authenticated: false,
        };
        let _svc = FixedService::versions(Some(&bus.address), versions).unwrap();
        let ui = Ui::open_for_test(app, &bus, 1);
        rest(Duration::from_millis(100));
        assert_eq!(ui.row("Firmware").subtitle().unwrap_or_default(), "");
        ui.row("Hardware version");
        assert!(ui.says("5.23.6.0") && ui.says("5.1.0.0"));
        assert!(ui.says("the link is not encrypted"));
        // An older service has two numbers and says nothing of the rest.
        {
            let m = &mut *ui.model.borrow_mut();
            let c = &mut m.status.as_mut().unwrap().receivers[0].controllers[0];
            c.firmware_version_full.clear();
            c.hardware_version.clear();
            c.authenticated = None;
        }
        ui.refresh();
        assert!(ui.says("5.23") && !ui.says("5.23.6.0"));
        assert!(!ui.says("Hardware version") && !ui.says("not encrypted"));
        {
            let m = &mut *ui.model.borrow_mut();
            let c = &mut m.status.as_mut().unwrap().receivers[0].controllers[0];
            c.firmware_version = "5.17".into();
        }
        ui.refresh();
        let note = ui.row("Firmware").subtitle().unwrap_or_default();
        assert!(note.starts_with("Newer version known: "), "{note}");
        ui.window.close();
    }

    pub fn idle_time(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let start = |idle_fixed| {
            let behaviour = Behaviour {
                idle_fixed,
                ..Behaviour::default()
            };
            let pads = scenario("two-pads").unwrap();
            FakeService::start(Some(&bus.address), pads, behaviour).unwrap()
        };
        let svc = start(None);
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.open_page(Page::Advanced);
        let choice = || ui.row(IDLE).downcast::<adw::ComboRow>().unwrap();
        let shown = || {
            let item = choice().selected_item().unwrap();
            item.downcast::<gtk::StringObject>().unwrap().string()
        };
        let reported = |minutes| {
            turn("the idle time", || {
                let m = ui.model.borrow();
                let s = m.status.as_ref();
                s.is_some_and(|s| s.idle_power_off == Some(minutes))
            });
        };
        assert_eq!(shown(), "After 15 min");
        assert!(!log.called("SetIdlePowerOff"), "looking changes nothing");
        choice().set_selected(4);
        reported(60);
        assert_eq!(shown(), "After 1 h");
        turn("the toast", || !ui.toasted.borrow().is_empty());
        assert_eq!(
            *ui.toasted.borrow(),
            ["Idle controllers: switched off after 1 h"]
        );
        // A time that only ruxonectl offers has its place in the list.
        let status = ui.model.borrow().status.clone().unwrap();
        ui.client.set_idle_power_off(&status, 45).unwrap();
        reported(45);
        assert_eq!(shown(), "After 45 min");
        choice().set_selected(choice().model().unwrap().n_items() - 1);
        reported(0);
        assert_eq!(shown(), "Never");
        let mut calls = log.calls();
        calls.retain(|c| c.method == "SetIdlePowerOff");
        assert_eq!(calls.len(), 3, "showing a new time sends nothing");
        assert_eq!(log.refused(), []);

        // Fixed when the driver was started. Offered all the same, the
        // service refuses it and the row shows the time in use again.
        drop(svc);
        let _svc = start(Some(20));
        reported(20);
        let list = |words: Vec<&str>| {
            let words = words.into_iter().map(str::to_owned).collect();
            ui.model.borrow_mut().status.as_mut().unwrap().features = Some(words);
            ui.refresh();
        };
        list(features::ALL.to_vec());
        assert_eq!(shown(), "After 20 min");
        ui.toasted.borrow_mut().clear();
        choice().set_selected(0);
        turn("the refusal", || !ui.toasted.borrow().is_empty());
        assert!(ui.toasted.borrow()[0].contains("command line"));
        assert_eq!(shown(), "After 20 min");
        list(vec![features::WAKE]);
        let row = ui.row(IDLE);
        assert!(!row.is::<adw::ComboRow>(), "shown, not a choice");
        assert!(ui.says("After 20 min") && ui.says("fixed when the driver was started"));
        ui.window.close();
    }

    /// The export has the driver and the events, also when the service is
    /// gone, and no names or IDs.
    pub fn diagnostics_are_exported(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(exports());
        let ui = Ui::open_for_test(app, &bus, 2);
        let pad = ui
            .model
            .borrow()
            .status
            .as_ref()
            .and_then(|s| s.controllers().next().cloned())
            .unwrap();
        ui.client.rename(&pad, "Lea's pad").unwrap();
        turn("the new name", || ui.says("Lea's pad"));
        ui.open_page(Page::Advanced);
        assert!(!ui.says("Last export"));
        let export = || {
            ui.button("Export").emit_clicked();
            let path = ui.model.borrow().exported.clone().unwrap();
            assert!(ui.says(&path.display().to_string()));
            let _ = ui.button("Show in folder");
            std::fs::read_to_string(path).unwrap()
        };
        let text = export();
        assert!(text.contains("app: ruxone-controllers "), "{text}");
        assert!(text.contains("named=yes"), "{text}");
        assert!(text.contains("(name)"), "{text}");
        assert!(!text.contains("Lea"), "{text}");
        assert!(!pad.id.is_empty() && !text.contains(&pad.id), "{text}");
        drop(svc);
        turn("the service to go", || ui.says("Driver not running"));
        ui.open_page(Page::Advanced);
        let text = export();
        assert!(text.contains("driver: not reachable (NoService)"), "{text}");
        assert!(text.contains("Driver service stopped"), "{text}");
        assert_eq!(*ui.toasted.borrow().last().unwrap(), "Diagnostics exported");
        std::fs::remove_dir_all(exports()).unwrap();
        // Nowhere to write: the reason, and no row for a file.
        ui.model.borrow_mut().exported = None;
        std::fs::write(exports(), "").unwrap();
        ui.button("Export").emit_clicked();
        std::fs::remove_file(exports()).unwrap();
        assert!(
            ui.toasted
                .borrow()
                .last()
                .unwrap()
                .starts_with("The export failed")
        );
        assert!(ui.model.borrow().exported.is_none());
        ui.window.close();
    }
}
