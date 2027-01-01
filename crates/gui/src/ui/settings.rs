// SPDX-License-Identifier: GPL-2.0-or-later
//! The settings of all controllers, and help: diagnostics, the event log and
//! what this app is.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use ruxone_client::desktop::APP_ID;
use ruxone_client::diagnostics::{self, Diagnostics};
use ruxone_client::wording;
use ruxone_client::{Link, Status, features, idle};

use super::Ui;
use super::widgets::{local_time, named, off_row, page, page_body, value_row};

/// How many events the log shows, the newest first.
const LOG_SHOWN: usize = 200;

impl Ui {
    pub(super) fn settings_page(self: &Rc<Self>) -> gtk::Widget {
        let body = page_body();
        let m = self.model.borrow();
        let all = m.status.as_ref().and_then(|s| self.settings_group(s));
        body.append(&all.unwrap_or_else(|| {
            let why = if m.status.as_ref().is_some_and(Status::driver_runs) {
                "This driver is too old for settings of all controllers."
            } else {
                "Waking the PC and switching off idle controllers are settings of the driver for \
                 the Xbox Wireless Adapter, which is not running."
            };
            adw::PreferencesGroup::builder()
                .title("All controllers")
                .description(why)
                .build()
        }));
        let help = adw::PreferencesGroup::builder().title("Help").build();
        self.diagnostics_rows(&help, m.exported.as_ref());
        let more = |title: &str, text: &str, name: &str, run: fn(&Rc<Self>)| {
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(text)
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let me = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if let Some(ui) = me.upgrade() {
                    run(&ui);
                }
            });
            help.add(&named(row, name));
        };
        more(
            "Event log",
            "What happened since the app started",
            "log",
            Self::show_log,
        );
        more(
            "About ruxone",
            concat!(
                "Version ",
                env!("CARGO_PKG_VERSION"),
                ", licence and website"
            ),
            "about",
            Self::show_about,
        );
        body.append(&help);
        page(&body)
    }

    fn show_log(self: &Rc<Self>) {
        let text = gtk::Label::builder()
            .xalign(0.0)
            .yalign(0.0)
            .selectable(true)
            .wrap(true)
            .css_classes(["monospace", "event-log"])
            .build();
        self.log_view.set(Some(&text));
        self.update_log();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        // It has the focus: the text would be selected with it.
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .focusable(true)
            .child(&text)
            .build();
        view.set_content(Some(&scrolled));
        let dialog = adw::Dialog::builder()
            .title("Event log")
            .content_width(600)
            .content_height(480)
            .child(&view)
            .build();
        adw::prelude::AdwDialogExt::set_focus(&dialog, Some(&scrolled));
        dialog.present(Some(&self.window));
    }

    /// The open event log, if any, follows what happens.
    pub(super) fn update_log(&self) {
        let Some(view) = self.log_view.upgrade() else {
            return;
        };
        let m = self.model.borrow();
        let lines = m.log.iter().rev().take(LOG_SHOWN);
        let lines: Vec<String> = lines.map(|l| format!("{}  {}", l.time, l.text)).collect();
        let text = if lines.is_empty() {
            "Nothing yet.".to_owned()
        } else {
            lines.join("\n")
        };
        // Setting it again would take a selection away.
        if view.label() != text {
            view.set_label(&text);
        }
    }

    fn show_about(self: &Rc<Self>) {
        adw::AboutDialog::builder()
            .application_name("ruxone Controllers")
            .application_icon(APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name("ruxone contributors")
            .license_type(gtk::License::Gpl20)
            .website("https://www.ruxone.org")
            .issue_url("https://github.com/ruxone-dev/ruxone-apps/issues")
            .comments(
                "An independent project. Microsoft has no part in it and does not endorse it.",
            )
            .build()
            .present(Some(&self.window));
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
    pub(super) fn diagnostics_rows(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        exported: Option<&PathBuf>,
    ) {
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
    use ruxone_fake_service::{Behaviour, CallLog, FakeService, TestBus, scenario};

    use super::super::Ui;
    use super::super::tests::{IDLE, exports, rest, turn};
    use crate::select::Page;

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
        ui.open_page(Page::Settings);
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
        ui.open_page(Page::Settings);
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
        turn("the service to go", || ui.says("ruxone-us, no adapter"));
        ui.open_page(Page::Settings);
        let text = export();
        assert!(text.contains("driver: not reachable (NoService)"), "{text}");
        assert!(text.contains("Driver service stopped"), "{text}");
        assert_eq!(*ui.toasted.borrow().last().unwrap(), "Diagnostics exported");
        std::fs::remove_dir_all(exports()).unwrap();
        // The log follows while it is open.
        ui.row("Event log").emit_by_name::<()>("activated", &[]);
        turn("the log", || ui.window.visible_dialog().is_some());
        assert!(ui.says("Driver service stopped"));
        rest(Duration::from_millis(300));
        let pads = scenario("two-pads").unwrap();
        let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
        turn("the new line", || ui.says("Driver service started"));
        ui.window.visible_dialog().unwrap().close();
        turn("the end", || ui.window.visible_dialog().is_none());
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
