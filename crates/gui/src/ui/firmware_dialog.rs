// SPDX-License-Identifier: GPL-2.0-or-later
//! The question about the receiver's firmware, and its installation.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use ruxone_client::wording;
use ruxone_client::{ClientError, Receiver as Rcv, Status};

use super::widgets::{named, pill};
use super::{Msg, Ui};
use crate::firmware::{self, Work};

/// A question asked for from outside waits this long for the service.
const WANTED_FOR: Duration = Duration::from_secs(30);

impl Ui {
    /// "Download firmware…" for a receiver that waits for it, where the
    /// service can install it. Not while one is being installed.
    pub(super) fn firmware_button(self: &Rc<Self>, s: &Status, r: &Rcv) -> Option<gtk::Button> {
        if !wording::can_install_firmware(s, r) {
            return None;
        }
        let button = named(pill("Download firmware…", ""), "firmware");
        button.set_sensitive(self.model.borrow().firmware.is_none());
        let me = Rc::downgrade(self);
        let name = r.name().to_owned();
        button.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.ask_firmware(&name);
            }
        });
        Some(button)
    }

    /// The receiver `name`, if it still waits for firmware that the service
    /// can install.
    fn wants_firmware(&self, name: &str) -> Option<Rcv> {
        let m = self.model.borrow();
        let s = m.status.as_ref()?;
        let r = s.receivers.iter().find(|r| r.name() == name)?;
        wording::can_install_firmware(s, r).then(|| r.clone())
    }

    fn ask_firmware(self: &Rc<Self>, receiver: &str) {
        if self.firmware.borrow().is_some() || self.wants_firmware(receiver).is_none() {
            return;
        }
        let me = Rc::downgrade(self);
        let dialog = firmware::dialog(move |accepted| {
            let Some(ui) = me.upgrade() else { return };
            // Empty when the app closed it: that is no answer.
            let Some((name, _)) = ui.firmware.borrow_mut().take() else {
                return;
            };
            if accepted.is_some() && ui.model.borrow().status.is_none() {
                // Not remembered as asked: the question comes back with the
                // service.
                ui.toast("The driver service does not answer. Nothing was downloaded.");
                return;
            }
            ui.firmware_asked.set();
            if let Some(accepted) = accepted {
                ui.install_firmware(&name, accepted);
            }
        });
        dialog.present(Some(&self.window));
        *self.firmware.borrow_mut() = Some((receiver.to_owned(), dialog));
    }

    fn install_firmware(self: &Rc<Self>, name: &str, accepted: bool) {
        let Some(r) = self.wants_firmware(name) else {
            return;
        };
        let receiver = name.to_owned();
        let started = self.start_call(move |cl| {
            let result = cl.install_firmware(&r, accepted);
            Msg::Firmware(receiver, result)
        });
        if !started {
            return;
        }
        self.set_firmware(Some(Work::started(name)));
        self.refresh();
    }

    /// Shown on the page, which is not rebuilt for it otherwise.
    fn set_firmware(&self, work: Option<Work>) {
        let mut m = self.model.borrow_mut();
        m.firmware = work;
        m.shown = None;
    }

    pub(super) fn firmware_done(&self, receiver: &str, result: Result<(), ClientError>) {
        match result {
            Ok(()) => {
                self.set_firmware(Some(Work::installed(receiver)));
                self.toast("Firmware installed");
            }
            Err(e) => {
                self.set_firmware(None);
                let dialog = adw::AlertDialog::builder()
                    .heading("The firmware was not installed")
                    .body(wording::firmware_failed(&e))
                    .close_response("close")
                    .build();
                dialog.add_responses(&[("close", "Close")]);
                dialog.present(Some(&self.window));
            }
        }
    }

    /// Ask once when firmware is missing, take the question back when it is
    /// not any more, and offer the download again if the receiver did not
    /// start after an installation.
    pub(super) fn update_firmware(self: &Rc<Self>) {
        // Counts once, whatever comes of it: a question may be open or a
        // download running, or the receiver has its firmware by now.
        let known = self.model.borrow().status.is_some();
        let wanted = known
            && self
                .firmware_wanted
                .take()
                .is_some_and(|at| at.elapsed() < WANTED_FOR);
        let open = self
            .firmware
            .borrow()
            .as_ref()
            .map(|(name, _)| name.clone());
        if let Some(name) = open {
            // A service that is away for a moment does not take it back.
            if known && self.wants_firmware(&name).is_none() {
                // Taken first: closing runs the dialog's own handler.
                let taken = self.firmware.borrow_mut().take();
                if let Some((_, dialog)) = taken {
                    dialog.force_close();
                }
            }
            return;
        }
        let work = self.model.borrow().firmware.clone();
        if let Some(work) = work {
            if work.over() {
                self.set_firmware(None);
                self.refresh();
            }
            return;
        }
        if self.firmware_asked.get() && !wanted {
            return;
        }
        let first = {
            let m = self.model.borrow();
            let r = m.status.as_ref().and_then(|s| {
                let waiting = |r: &&Rcv| wording::can_install_firmware(s, r);
                let waits = wanted.then(|| s.receivers.iter().find(waiting)).flatten();
                waits.or_else(|| s.receiver())
            });
            r.map(|r| r.name().to_owned())
        };
        if let Some(name) = first {
            self.ask_firmware(&name);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::rc::Rc;
    use std::time::Duration;

    use adw::prelude::*;
    use gtk::glib;
    use ruxone_client::desktop::DOWNLOAD_FIRMWARE;
    use ruxone_client::wording;
    use ruxone_client::{Bus, Client};
    use ruxone_fake_service::{Behaviour, CallLog, FakeService, Installer, TestBus, scenario};

    use super::super::Ui;
    use super::super::tests::{all, asked, installed, rest, turn};
    use crate::firmware::Asked;
    use crate::select::Page;

    impl Ui {
        fn open_with_firmware_missing(
            app: &adw::Application,
            bus: &TestBus,
            asked: Asked,
        ) -> Rc<Self> {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            let ui = Self::open(app, client, asked, None, installed());
            turn("the state", || ui.says("Firmware needed"));
            rest(Duration::from_millis(200));
            ui
        }

        fn firmware_dialog(&self) -> Option<adw::AlertDialog> {
            self.firmware.borrow().as_ref().map(|(_, d)| d.clone())
        }

        /// "Not now", as Escape does it. The content is on the screen a few
        /// frames after the dialog; closing it earlier does nothing.
        fn close_question(&self) {
            let dialog = self.firmware_dialog().unwrap();
            turn("the question to open", || self.accept_box().is_mapped());
            dialog.close();
            turn("the answer", || self.firmware_dialog().is_none());
        }

        /// Without a browser.
        fn open_terms(&self) {
            let mut all = self.widgets().into_iter();
            let link = all
                .find_map(|w| w.downcast::<gtk::LinkButton>().ok())
                .unwrap();
            link.connect_activate_link(|_| glib::Propagation::Stop);
            link.emit_clicked();
        }

        /// In the open question: one that was just answered may still be
        /// closing in the window.
        fn accept_box(&self) -> gtk::CheckButton {
            let mut found = Vec::new();
            all(self.firmware_dialog().unwrap().upcast_ref(), &mut found);
            found
                .into_iter()
                .find(|w| w.widget_name() == "rx-firmware-accept")
                .and_then(|w| w.downcast().ok())
                .unwrap()
        }
    }

    fn missing_firmware(bus: &TestBus, answer: Option<&'static str>) -> FakeService {
        let behaviour = Behaviour {
            installer: answer.map(|answer| Installer {
                takes: Duration::from_millis(300),
                answer,
            }),
            ..Behaviour::default()
        };
        let initial = scenario("no-firmware").unwrap();
        FakeService::start(Some(&bus.address), initial, behaviour).unwrap()
    }

    pub fn firmware_is_asked_for_once(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, Some("ok"));
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        // The first start asks. Nothing is accepted beforehand, and Enter
        // is "Not now".
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active());
        assert!(!dialog.is_response_enabled("download"));
        assert_eq!(dialog.default_response().as_deref(), Some("later"));
        let link = ui
            .widgets()
            .into_iter()
            .find_map(|w| w.downcast::<gtk::LinkButton>().ok())
            .unwrap();
        assert_eq!(link.uri(), wording::FIRMWARE_TERMS);
        assert!(!ui.accept_box().is_sensitive(), "the terms come first");
        ui.open_terms();
        assert!(ui.accept_box().is_sensitive());
        assert!(!ui.accept_box().is_active(), "opening is not accepting");
        ui.accept_box().set_active(true);
        assert!(dialog.is_response_enabled("download"));
        ui.accept_box().set_active(false);
        assert!(!dialog.is_response_enabled("download"));

        // No: nothing is called, nothing asks again, the button stays.
        ui.close_question();
        rest(Duration::from_millis(300));
        assert!(ui.firmware_dialog().is_none());
        assert_eq!(log.calls(), []);
        assert!(ui.says(wording::FIRMWARE_OFFER));
        ui.window.close();
        let ui = {
            let name = format!("ruxone-gui-asked-{}", std::process::id());
            let before = Asked::load(std::env::temp_dir().join(name));
            assert!(before.get(), "remembered for the next start");
            Ui::open_with_firmware_missing(app, &bus, before)
        };
        assert!(ui.firmware_dialog().is_none());

        // Later, with the button: the box is empty again.
        ui.button("Download firmware…").emit_clicked();
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active() && !dialog.is_response_enabled("download"));
        ui.accept_box().set_active(true);
        dialog.emit_by_name::<()>("response", &[&"download"]);
        assert!(ui.says(wording::FIRMWARE_RUNNING));
        assert!(!ui.button("Download firmware…").is_sensitive());
        turn("the installation", || ui.says(wording::FIRMWARE_INSTALLED));
        assert_eq!(*ui.toasted.borrow(), ["Firmware installed"]);
        turn("the receiver", || {
            !ui.says("Firmware needed") && ui.says("Ready")
        });
        let calls: Vec<_> = log.calls().into_iter().map(|c| c.method).collect();
        assert_eq!(calls, ["InstallFirmware"]);
        assert_eq!(log.refused(), []);
        ui.window.close();
    }

    /// A notification's button asks again, and accepts nothing.
    pub fn firmware_is_asked_for_from_outside(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(true));
        assert!(ui.firmware_dialog().is_none());
        let press = || {
            let name = format!("win.{DOWNLOAD_FIRMWARE}");
            WidgetExt::activate_action(&ui.window, &name, None).unwrap();
            // Until the app dealt with it. One left over would ask again
            // after the question was answered.
            turn("the request", || ui.firmware_wanted.get().is_none());
        };
        press();
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active() && !dialog.is_response_enabled("download"));
        // Again while it is open: the same question, once.
        press();
        assert_eq!(ui.firmware_dialog().as_ref(), Some(&dialog));
        ui.close_question();
        rest(Duration::from_millis(100));
        assert!(ui.firmware_dialog().is_none());
        // Too late: nothing to ask, now or when it is missing again.
        svc.update(|s| s.receiver = ruxone_fake_service::ready_receiver());
        turn("the receiver", || !ui.says("Firmware needed"));
        press();
        assert!(ui.firmware_dialog().is_none() && ui.firmware_wanted.get().is_none());
        assert_eq!(log.calls(), []);
        ui.window.close();
    }

    pub fn firmware_errors_are_shown(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, Some("error download"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(true));
        // Advanced has the button too.
        ui.open_page(Page::Advanced);
        ui.button("Download firmware…").emit_clicked();
        ui.accept_box().set_active(true);
        let dialog = ui.firmware_dialog().unwrap();
        dialog.emit_by_name::<()>("response", &[&"download"]);
        turn("the reason", || {
            ui.says("The download from Microsoft failed; check the internet connection")
        });
        assert!(ui.button("Download firmware…").is_sensitive(), "try again");
        ui.window.close();
    }

    /// As before: the text names the driver's own fetcher.
    pub fn firmware_without_an_installer(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, None);
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        assert!(ui.firmware_dialog().is_none());
        assert!(ui.says("firmware fetcher"));
        let labels = ui.widgets().into_iter().filter_map(|w| w.downcast().ok());
        let mut labels = labels.filter_map(|b: gtk::Button| b.label());
        assert!(!labels.any(|l| l.contains("Download")));
        ui.window.close();
    }

    /// The file appears by other means while the question is open.
    pub fn firmware_question_goes_with_its_reason(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        assert!(ui.firmware_dialog().is_some());
        svc.update(|s| s.receiver = ruxone_fake_service::ready_receiver());
        turn("the question to go", || ui.firmware_dialog().is_none());
        rest(Duration::from_millis(100));
        assert!(!ui.firmware_asked.get(), "it was not answered");
        ui.window.close();
    }

    /// "Download" while the service is away: said, and asked again later.
    pub fn firmware_answer_without_the_service(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        ui.open_terms();
        ui.accept_box().set_active(true);
        let dialog = ui.firmware_dialog().unwrap();
        drop(svc);
        turn("the outage", || ui.model.borrow().status.is_none());
        assert!(ui.firmware_dialog().is_some(), "the question stays");
        dialog.emit_by_name::<()>("response", &[&"download"]);
        dialog.force_close();
        let toasted = ui.toasted.borrow().clone();
        let told = toasted
            .iter()
            .filter(|t| t.contains("Nothing was downloaded"));
        assert_eq!(told.count(), 1, "{toasted:?}");
        assert!(!ui.firmware_asked.get());
        let _svc = missing_firmware(&bus, Some("ok"));
        turn("the question again", || ui.firmware_dialog().is_some());
        assert!(!ui.accept_box().is_active());
        ui.window.close();
    }
}
