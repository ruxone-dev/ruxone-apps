// SPDX-License-Identifier: GPL-2.0-or-later
//! The Drivers page: the adapter, what is installed, the commands for it, and the install
//! button with the root helper behind it.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::installer::{self, InstallError, Phase, Preview, Progress};
use ruxone_client::setup::{self, Begun, Facts};
use ruxone_client::{Client, Receiver as Rcv, Status, wording};

use super::widgets::{dim, marked, named, page, page_body, text_row};
use super::{Msg, Ui, receiver};
use crate::install::{self, Agreed};
use crate::select::Page;

/// How often the installed drivers are looked up while a page shows them.
const FACTS_AGAIN: Duration = Duration::from_secs(3);

/// Links in a line that wraps.
fn links(links: &[setup::Link]) -> gtk::Label {
    let all: Vec<String> = links
        .iter()
        .map(|l| {
            let (url, label) = (
                glib::markup_escape_text(l.url),
                glib::markup_escape_text(l.label),
            );
            format!("<a href=\"{url}\">{label}</a>")
        })
        .collect();
    gtk::Label::builder()
        .label(all.join("  ·  "))
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .build()
}

impl Ui {
    /// Read again what is installed, while a page depends on it: the person
    /// may be installing a driver.
    pub(super) fn update_facts(&self) {
        let used = {
            let m = self.model.borrow();
            let runs = m.status.as_ref().is_some_and(Status::driver_runs);
            !runs || *m.selection.page() == Page::Drivers
        };
        if !used
            || self
                .facts_at
                .get()
                .is_none_or(|at| at.elapsed() < FACTS_AGAIN)
        {
            return;
        }
        let root = self.root.clone();
        let read = self.start_call(move |_| Msg::Facts(Box::new(Facts::read(&root))));
        self.facts_at.set((!read).then(Instant::now));
    }

    /// Follow the root helper: once at the start, then while it works.
    pub(super) fn update_install(&self) {
        let (due, known) = {
            let m = self.model.borrow();
            let used = m.facts.has_installer() && !m.install.calling;
            (used && m.install.due(), m.install.available.is_some())
        };
        if !due {
            return;
        }
        if known {
            self.ask_progress();
            return;
        }
        // Until the answer.
        self.model.borrow_mut().install.available = Some(false);
        self.start_call(|cl| Msg::Helper(installer::available(cl.connection())));
    }

    pub(super) fn ask_progress(&self) {
        if let Ok(mut m) = self.model.try_borrow_mut() {
            m.install.asked();
        }
        self.start_call(|cl| Msg::Progress(installer::progress(cl.connection())));
    }

    pub(super) fn install_progress(&self, answer: Result<Progress, InstallError>) {
        let told;
        {
            let m = &mut *self.model.borrow_mut();
            // It ends when it is not needed; a call starts it again.
            let Ok(progress) = answer else { return };
            if m.install.progress() == Some(&progress) {
                return;
            }
            let ran = m.install.follows();
            told = m.install.told(progress);
            if ran && !m.install.follows() {
                // The steps by hand are done, or others count now.
                m.begun = Begun::default();
                m.facts = Facts::read(&self.root);
            }
            m.shown = None;
        }
        if let Some(text) = told {
            self.toast_result(&text, true);
        }
    }

    /// A button of the setup page that has the helper do something.
    fn helper_button(
        self: &Rc<Self>,
        label: &str,
        name: &str,
        call: impl Fn(&Client) -> Msg + Clone + Send + 'static,
    ) -> gtk::Button {
        let button = named(gtk::Button::with_label(label), name);
        button.set_valign(gtk::Align::Center);
        button.set_sensitive(self.model.borrow().install.free());
        let me = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(ui) = me.upgrade() else { return };
            if !ui.model.borrow().install.free() || !ui.start_call(call.clone()) {
                return;
            }
            let m = &mut *ui.model.borrow_mut();
            m.install.calling = true;
            m.shown = None;
        });
        button
    }

    fn install_button(self: &Rc<Self>, driver: setup::Driver, label: &str) -> gtk::Button {
        let name = format!("install-{}", driver.name());
        self.helper_button(label, &name, move |cl| {
            Msg::Preview(driver, installer::preview(cl.connection(), driver))
        })
    }

    pub(super) fn install_preview(
        self: &Rc<Self>,
        driver: setup::Driver,
        seen: Result<Preview, InstallError>,
    ) {
        {
            let m = &mut *self.model.borrow_mut();
            m.install.calling = false;
            m.shown = None;
        }
        let seen = match seen.map(|s| s.refused.map_or(Ok(s), Err)) {
            Ok(Ok(seen)) => seen,
            Ok(Err(reason)) => return self.toast_result(reason.text(), false),
            Err(e) => return self.toast_result(&e.to_string(), false),
        };
        let me = Rc::downgrade(self);
        let removes = seen.removes.clone();
        let dialog = install::dialog(driver, &seen, move |agreed: Agreed| {
            let Some(ui) = me.upgrade() else { return };
            let removes = removes.clone();
            let started = ui.start_call(move |cl| {
                let conn = cl.connection();
                let Agreed { terms, wifi } = agreed;
                Msg::Begun(installer::install(conn, driver, terms, wifi, &removes))
            });
            let m = &mut *ui.model.borrow_mut();
            m.install.calling = started;
            m.shown = None;
        });
        dialog.present(Some(&self.window));
        #[cfg(test)]
        self.install_dialog.replace(Some(dialog));
    }

    /// How far the helper is, or what is left for the person.
    fn install_group(self: &Rc<Self>) -> Option<adw::PreferencesGroup> {
        let m = self.model.borrow();
        let p = m.install.progress()?.clone();
        let running = m.install.running();
        drop(m);
        let driver = p.driver.map_or("The driver", setup::Driver::name);
        let title = match p.phase {
            Phase::Removing => format!("Removing {driver}"),
            Phase::Failed => format!("{driver}: not finished"),
            Phase::RemoveFailed => format!("{driver}: not removed"),
            _ if running || p.phase == Phase::Continuing => format!("Installing {driver}"),
            _ => driver.to_owned(),
        };
        let g = adw::PreferencesGroup::builder().title(title).build();
        let row = text_row(p.text(), "");
        row.set_widget_name("rx-install-progress");
        row.set_title_lines(0);
        if running {
            row.set_subtitle("You can close this window. The work goes on.");
            let spinner = gtk::Spinner::builder().spinning(true).build();
            row.add_prefix(&spinner);
        } else {
            if p.phase.wants_restart() {
                let restart = self.helper_button("Restart", "install-restart", |cl| {
                    Msg::Begun(installer::restart(cl.connection()))
                });
                restart.add_css_class("suggested-action");
                row.add_suffix(&restart);
            }
            if let Some(driver) = p.driver
                && matches!(p.phase, Phase::Failed | Phase::TermsNeeded)
            {
                row.add_suffix(&self.install_button(driver, "Try again"));
            }
            let close = named(gtk::Button::with_label("Close"), "install-close");
            close.set_valign(gtk::Align::Center);
            let me = Rc::downgrade(self);
            close.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    let m = &mut *ui.model.borrow_mut();
                    m.install.dismiss();
                    m.shown = None;
                }
            });
            row.add_suffix(&close);
        }
        g.add(&row);
        Some(g)
    }

    /// The adapter, what is installed, which driver fits, and the commands to
    /// install it. What is wrong comes first.
    pub(super) fn drivers_page(self: &Rc<Self>, facts: &Facts) -> gtk::Widget {
        let body = page_body();
        let group = |title: &str, text: &str| {
            adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(title))
                .description(marked(text))
                .build()
        };
        if let Some(progress) = self.install_group() {
            body.append(&progress);
        }
        self.add_link_problem(&body);
        let (advice, helper, status) = {
            let m = self.model.borrow();
            (
                Some(m.begun.advice(facts)),
                m.install.available == Some(true) && facts.has_installer(),
                m.status.clone(),
            )
        };
        let mut offer = facts.offer().filter(|_| helper);
        let receivers: Vec<(&Status, &Rcv)> = status
            .iter()
            .flat_map(|s| s.receivers.iter().map(move |r| (s, r)))
            .collect();
        for (s, r) in &receivers {
            if wording::can_install_firmware(s, r) {
                // One button for it is enough.
                offer = None;
            }
        }
        // One button also takes the adapter from the Wi-Fi driver; the
        // command for it then comes after.
        let wrong = |r: &Rcv| receiver::is_wrong(r) && offer.is_none();
        for (s, r) in receivers.iter().filter(|(_, r)| wrong(r)) {
            self.add_receiver(&body, s, r);
        }
        // A driver that answers is installed, whatever was read before.
        let runs = status.as_ref().is_some_and(Status::driver_runs);
        let advice = advice.filter(|_| !(runs && facts.nothing_installed()));
        let advice = advice.unwrap_or_default();
        let first = group(&advice.title, &advice.text);
        if !advice.links.is_empty() {
            first.add(&links(&advice.links));
        }
        first.set_visible(!advice.title.is_empty());
        body.append(&first);
        if let Some((driver, label)) = offer {
            let button = self.install_button(driver, label);
            button.add_css_class("suggested-action");
            button.add_css_class("pill");
            button.set_halign(gtk::Align::Center);
            body.append(&button);
            if !advice.steps.is_empty() {
                body.append(&dim("Or do it by hand:"));
            }
        }
        for (at, step) in advice.steps.iter().enumerate() {
            let g = group(&format!("{}. {}", at + 1, step.title), &step.text);
            if !step.links.is_empty() {
                g.add(&links(&step.links));
            }
            if let Some(command) = &step.command {
                g.add(&self.command_card(command, &format!("copy-{at}"), &step.title));
            }
            body.append(&g);
        }
        for (s, r) in receivers.iter().filter(|(_, r)| !wrong(r)) {
            self.add_receiver(&body, s, r);
        }
        if let Some(s) = &status {
            self.add_services(&body, s);
        }
        let g = group("This computer", "");
        for (title, value) in facts.computer() {
            g.add(&text_row(title, &value));
        }
        body.append(&g);
        let g = group("Installed drivers", "");
        for (name, what, state) in facts.drivers() {
            let row = text_row(&format!("{name}: {state}"), what);
            if let Some(driver) = setup::Driver::parse(name).filter(|_| helper) {
                if facts.has(driver) {
                    let name = format!("remove-{name}");
                    row.add_suffix(&self.helper_button("Remove", &name, move |cl| {
                        Msg::Begun(installer::remove(cl.connection(), driver))
                    }));
                } else if facts.refuses(driver).is_none() {
                    row.add_suffix(&self.install_button(driver, "Install"));
                }
            }
            g.add(&row);
        }
        body.append(&g);
        let g = group("Other ways to connect a controller", "");
        for (how, driver, link) in setup::OTHERS {
            let row = text_row(how, driver);
            if let Some(link) = link {
                let button = gtk::LinkButton::with_label(link.url, link.label);
                button.set_valign(gtk::Align::Center);
                row.add_suffix(&named(button, link.label));
            }
            g.add(&row);
        }
        body.append(&g);
        page(&body)
    }

    /// Commands over the whole width, with a button that copies them all.
    fn command_card(self: &Rc<Self>, command: &str, name: &str, what: &str) -> gtk::Widget {
        let card = self.command_box(command);
        card.set_halign(gtk::Align::Fill);
        card.set_margin_top(6);
        if let Some(label) = card.first_child().and_downcast::<gtk::Label>() {
            label.set_hexpand(true);
            label.set_xalign(0.0);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
        if let Some(copy) = card.last_child() {
            copy.set_widget_name(&format!("rx-{name}"));
            copy.update_property(&[gtk::accessible::Property::Label(&format!(
                "Copy the commands of: {what}"
            ))]);
        }
        card
    }

    /// A command to run in a terminal, with a button that copies it.
    pub(super) fn command_box(self: &Rc<Self>, command: &str) -> gtk::Widget {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.add_css_class("card");
        line.add_css_class("command");
        line.set_halign(gtk::Align::Center);
        line.append(
            &gtk::Label::builder()
                .label(command)
                .selectable(true)
                .wrap(true)
                // One line for the usual ones, also in a narrow window.
                .width_chars(i32::try_from(command.len().min(28)).unwrap_or(28))
                .css_classes(["monospace"])
                .build(),
        );
        let copy = named(
            gtk::Button::builder()
                .label("Copy")
                .valign(gtk::Align::Center)
                .build(),
            "copy",
        );
        let me = Rc::downgrade(self);
        let command = command.to_owned();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&command);
            if let Some(ui) = me.upgrade() {
                ui.toast_result("Command copied", true);
            }
        });
        line.append(&copy);
        line.upcast()
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::Duration;

    use adw::prelude::*;
    use ruxone_client::installer::Phase;
    use ruxone_client::setup;
    use ruxone_client::{Bus, Client};
    use ruxone_fake_service::{Behaviour, FakeInstaller, FakeService, TestBus, scenario};

    use super::super::Ui;
    use super::super::tests::{all, asked, rest, turn};
    use super::FACTS_AGAIN;

    /// Without a service: setup by itself only on a computer without a driver
    /// of ours, today's page with a way to it otherwise.
    pub fn setup_opens_without_a_driver(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let root = std::env::temp_dir().join(format!("ruxone-gui-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["etc", "usr/bin", "sys/firmware", "proc/sys/kernel"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let os = "ID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora <45>\"\n";
        std::fs::write(root.join("etc/os-release"), os).unwrap();
        std::fs::write(root.join("proc/sys/kernel/osrelease"), "7.3.10\n").unwrap();
        let open = || {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            Ui::open(app, client, asked(true), None, root.clone())
        };
        let ui = open();
        // The name has what would be markup.
        turn("the setup page", || {
            ui.says("Install ruxone") && ui.says("Fedora <45>")
        });
        assert!(ui.says("None installed"));
        assert!(!ui.says("The driver runs only while"));
        ui.button("Copy").emit_clicked();
        assert_eq!(ui.toasted.borrow().last().unwrap(), "Command copied");
        assert!(ui.split.shows_content(), "also in a narrow window");
        // Its row leads here, and the settings stay in reach.
        ui.press_row("nav-drivers");
        assert!(ui.says("Install ruxone"));
        ui.press_row("nav-settings");
        assert!(ui.says("Event log") && ui.says("which is not running"));
        ui.press_row("nav-nobody");
        assert!(ui.says("No controller connected") && !ui.says("Event log"));
        ui.button("Open Drivers").emit_clicked();
        assert!(ui.says("Install ruxone"));

        // The driver gets installed while the page is open.
        std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
        // The other steps still count, so they stay.
        turn("the driver to be seen", || {
            ui.says("ruxone-us, not running")
        });
        assert!(ui.says("Install ruxone") && ui.says("ruxone-us: Installed, not running"));
        assert!(!ui.says("The driver runs only while"));
        ui.window.close();
        // The next start finds it installed.
        let ui = open();
        turn("today's page", || ui.says("The driver runs only while"));
        assert!(ui.says("ruxone-us, no adapter"));
        ui.button("Adapter plugged in already?").emit_clicked();
        turn("setup, opened", || ui.says("ruxone-us is installed"));
        // Opened by the person, it stays beside the first controller.
        let two = scenario("two-pads").unwrap();
        let svc = FakeService::start(Some(&bus.address), two, Behaviour::default()).unwrap();
        turn("the controllers", || ui.says("Pair a controller"));
        rest(Duration::from_millis(300));
        assert!(ui.says("ruxone-us is installed"));
        ui.window.close();

        // Installed so fast that the app never read it before the service
        // answered: when that goes, the install steps do not come back.
        drop(svc);
        std::fs::remove_file(root.join("usr/bin/ruxone-usd")).unwrap();
        let ui = open();
        turn("the setup page", || ui.says("Install ruxone"));
        std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
        let two = scenario("two-pads").unwrap();
        let svc = FakeService::start(Some(&bus.address), two, Behaviour::default()).unwrap();
        turn("the controllers", || ui.model.borrow().status.is_some());
        // As if read just before the installation.
        ui.model.borrow_mut().facts.ruxone_us = setup::Service::Missing;
        drop(svc);
        turn("today's page", || ui.says("The driver runs only while"));
        rest(FACTS_AGAIN * 2);
        assert!(!ui.says("Install ruxone"));
        ui.window.close();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The button, against a helper that only says what it is told.
    pub fn one_button_installs(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let root = std::env::temp_dir().join(format!("ruxone-gui-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["etc", "usr/bin", "sys/firmware", "proc/sys/kernel"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let os = "ID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora 45\"\n";
        std::fs::write(root.join("etc/os-release"), os).unwrap();
        std::fs::write(root.join("proc/sys/kernel/osrelease"), "7.3.10\n").unwrap();
        let helper = FakeInstaller::start(&bus.address).unwrap();
        helper.script().preview = (vec!["xone".into()], true, false, String::new());
        let open = || {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            Ui::open(app, client, asked(true), None, root.clone())
        };
        let ui = open();
        let has = |ui: &Ui, name: &str| {
            let name = format!("rx-{name}");
            ui.widgets().into_iter().find(|w| w.widget_name() == name)
        };
        turn("the button", || has(&ui, "install-ruxone").is_some());
        assert!(ui.says("Or do it by hand"));
        let press = |ui: &Ui, name: &str| {
            has(ui, name)
                .and_downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
        };
        press(&ui, "install-ruxone");
        turn("the summary", || ui.install_dialog.borrow().is_some());
        let dialog = ui.install_dialog.take().unwrap();
        assert!(dialog.body().contains("adapter: xone."));
        // Not before the terms are accepted, which nobody does for them.
        assert!(!dialog.is_response_enabled("install"));
        let extra = dialog.extra_child().unwrap();
        let mut inside = Vec::new();
        all(&extra, &mut inside);
        let accept = inside
            .into_iter()
            .find_map(|w| w.downcast::<gtk::CheckButton>().ok())
            .unwrap();
        assert!(!accept.is_active() && !accept.is_sensitive());
        accept.set_active(true);
        assert!(dialog.is_response_enabled("install"));
        dialog.emit_by_name::<()>("response", &[&"install"]);
        turn("the call", || !helper.script().calls.is_empty());
        assert_eq!(helper.script().calls, ["install ruxone true false xone"]);
        turn("the work", || ui.says(Phase::Checking.text()));
        helper.at("installing", "ruxone", "");
        turn("the next step", || {
            ui.says("Installing ruxone") && ui.says(Phase::Installing.text())
        });
        assert!(!has(&ui, "install-ruxone").unwrap().is_sensitive());
        // It goes on without the window, and a new one finds it.
        ui.window.close();
        let ui = open();
        turn("the work again", || ui.says(Phase::Installing.text()));
        helper.at("failed", "ruxone", "transaction");
        turn("the failure", || ui.says("ruxone: not finished"));
        press(&ui, "install-close");
        turn("it to go", || !ui.says("not finished"));
        ui.window.close();
        // A removal that failed is not tried again by an installation.
        helper.at("remove-failed", "ruxone", "transaction");
        let ui = open();
        turn("the failure", || ui.says("ruxone: not removed"));
        assert!(!ui.widgets().iter().any(|w| {
            let b = w.downcast_ref::<gtk::Button>();
            b.and_then(|b| b.label()).is_some_and(|l| l == "Try again")
        }));
        ui.window.close();
        // Updates first: any restart installs them.
        helper.at("restart-to-update", "ruxone", "");
        let ui = open();
        turn("the restart", || ui.says("installs the updates"));
        assert!(has(&ui, "install-restart").is_some() && has(&ui, "install-close").is_some());
        ui.window.close();
        // After it, the app follows without being asked.
        helper.at("continuing", "ruxone", "");
        let ui = open();
        turn("the wait", || ui.says("goes on in a moment"));
        // Done while the app is open: said once, and today's page is back.
        helper.at("starting", "ruxone", "");
        turn("the last step", || ui.says(Phase::Starting.text()));
        std::fs::write(root.join("usr/bin/ruxoned"), "").unwrap();
        helper.at("plug-in", "ruxone", "");
        turn("today's page", || ui.says("The driver runs only while"));
        assert_eq!(
            *ui.toasted.borrow().last().unwrap(),
            format!("ruxone: {}", Phase::PlugIn.text())
        );
        ui.window.close();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
