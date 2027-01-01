// SPDX-License-Identifier: GPL-2.0-or-later
//! The pairing dialog with its countdown.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use ruxone_client::pose::Pose;
use ruxone_client::wording::{self, now_us};
use ruxone_client::{
    Controller, ControllerState, Event, Receiver as Rcv, Status, features, pairing,
};

use super::widgets::{dim, pill};
use super::{Msg, Ui};

/// How to pair.
const PAIR_HOW: &str =
    "Press the pair button on the controller until its Xbox button flashes fast.";

const PAIR_NOTHING: &str = "No controller found. Try again, and press the pair button until the \
     Xbox button flashes fast.";

const PAIR_FAILED: &str = "A controller was found, but it could not be authenticated. Turn it off \
     and on again, then try again.";

const PAIR_NOT_READY: &str =
    "The adapter is not ready. Check that it is plugged in, then try again.";

const PAIR_NOT_OPENED: &str = "The driver did not start pairing. Try again.";

/// The window is open this long after the driver accepted, or it failed.
const PAIR_OPENS: Duration = Duration::from_secs(5);

/// How far the open pairing dialog is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PairStep {
    /// The driver is asked to open its window (a password may be asked for).
    Asked,
    /// It accepted at that time, but no open window was seen yet.
    Accepted(Instant),
    Open,
    /// The window closed at that time. A controller that was let in
    /// connects within the next seconds.
    Closed(Instant),
    /// Over without a controller; the text says why.
    Ended(&'static str),
    Paired,
}

pub(super) struct Pairing {
    pub(super) dialog: adw::Dialog,
    text: gtk::Label,
    countdown: gtk::Label,
    bar: gtk::ProgressBar,
    note: gtk::Label,
    /// "Cancel", then "Done" or "Close".
    close: gtk::Button,
    again: gtk::Button,
    receiver: String,
    pub(super) step: Cell<PairStep>,
}

impl Pairing {
    pub(super) fn show(&self, step: PairStep) {
        self.step.set(step);
        let (note, close) = match step {
            PairStep::Asked | PairStep::Accepted(_) | PairStep::Open => {
                ("Waiting for a controller", "Cancel")
            }
            PairStep::Closed(_) => ("Looking for the controller…", "Cancel"),
            PairStep::Ended(_) => ("", "Close"),
            PairStep::Paired => ("", "Done"),
        };
        let waiting = matches!(
            step,
            PairStep::Asked | PairStep::Accepted(_) | PairStep::Open
        );
        if waiting {
            self.text.set_label(PAIR_HOW);
        }
        if let PairStep::Ended(why) = step {
            self.text.set_label(why);
        }
        self.note.set_label(note);
        self.note.set_visible(!note.is_empty());
        self.countdown.set_visible(waiting);
        self.bar.set_visible(waiting);
        self.close.set_label(close);
        self.again.set_visible(matches!(step, PairStep::Ended(_)));
        if matches!(step, PairStep::Ended(_) | PairStep::Paired) {
            self.text.announce(
                &self.text.label(),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    fn paired(&self, c: &Controller) {
        self.text.set_label(&format!(
            "{} is paired and ready to use.",
            wording::controller_name_or_model(c)
        ));
        self.show(PairStep::Paired);
    }

    /// What an event says about this pairing.
    pub(super) fn event(&self, e: &Event, status: Option<&Status>) {
        match e {
            Event::Paired {
                receiver,
                controller,
            } if *receiver == self.receiver => self.paired(controller),
            Event::ControllerAdded { controller } | Event::ControllerState { controller, .. }
                if controller.state() == Some(ControllerState::Failed)
                    && matches!(self.step.get(), PairStep::Open | PairStep::Closed(_)) =>
            {
                let ours = status
                    .and_then(|s| s.receivers.iter().find(|r| r.name() == self.receiver))
                    .is_some_and(|r| r.controllers.iter().any(|c| c.path == controller.path));
                if ours {
                    self.show(PairStep::Ended(PAIR_FAILED));
                }
            }
            _ => {}
        }
    }
}

impl Ui {
    /// Why the running driver cannot pair, if so.
    fn no_pairing(&self) -> Option<&'static str> {
        let m = self.model.borrow();
        wording::not_offered(m.status.as_ref()?, features::PAIRING)
    }

    /// The receiver to pair with: the first ready one.
    fn pair_receiver(&self) -> Option<Rcv> {
        let m = self.model.borrow();
        let s = m.status.as_ref()?;
        if !s.offers(features::PAIRING) {
            return None;
        }
        s.present_receivers()
            .into_iter()
            .find(|r| r.is_ready())
            .cloned()
    }

    pub(super) fn pair(self: &Rc<Self>) {
        let Some(r) = self.pair_receiver() else {
            let why = self.no_pairing().map(wording::sentence);
            self.toast(why.as_deref().unwrap_or("No adapter is ready for pairing"));
            return;
        };
        if self.pairing.borrow().is_some() {
            return;
        }
        // Also while a window is open: the driver starts its time anew, and
        // one that was just cancelled may still be closing.
        self.start_pairing(&r);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.set_margin_top(12);
        body.set_margin_bottom(24);
        body.set_margin_start(24);
        body.set_margin_end(24);
        body.append(&self.picture(&Pose::idle(""), 0.5));
        let text = gtk::Label::builder()
            .label(PAIR_HOW)
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        body.append(&text);
        // With several adapters, the one that the controller then belongs to.
        let several = {
            let m = self.model.borrow();
            let s = m
                .status
                .as_ref()
                .filter(|s| s.present_receivers().len() > 1);
            s.map(|s| wording::adapter_name(s, &r))
        };
        if let Some(name) = several {
            let id = format!("{:04x}:{:04x}", r.vendor_id, r.product_id);
            let with = dim(&format!("Pairs with {name} ({id})"));
            with.set_justify(gtk::Justification::Center);
            with.set_xalign(0.5);
            body.append(&with);
        }
        let countdown = gtk::Label::builder()
            .label("…")
            .css_classes(["pair-countdown"])
            .build();
        body.append(&countdown);
        let bar = gtk::ProgressBar::new();
        body.append(&bar);
        let note = dim("");
        note.set_xalign(0.5);
        body.append(&note);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        let cancel = pill("Cancel", "");
        let again = pill("Try again", "suggested-action");
        buttons.append(&cancel);
        buttons.append(&again);
        body.append(&buttons);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&body));
        let dialog = adw::Dialog::builder()
            .title("Pair a controller")
            .content_width(380)
            .child(&view)
            .build();
        let me = Rc::downgrade(self);
        let name = r.name().to_owned();
        dialog.connect_closed(move |_| {
            let Some(ui) = me.upgrade() else { return };
            let step = ui.pairing.borrow_mut().take().map(|p| p.step.get());
            // Closing stops a window that is still open, or about to. One
            // that is only asked for is stopped when the answer comes.
            let opening = matches!(step, Some(PairStep::Accepted(_)));
            let still = ui
                .model
                .borrow()
                .status
                .as_ref()
                .and_then(|s| s.receivers.iter().find(|r| r.name() == name).cloned())
                .filter(|r| r.pairing || opening);
            if let Some(r) = still {
                ui.call(move |cl| cl.stop_pairing(&r).map(|()| String::new()));
            }
        });
        // Weak: the button is part of the dialog.
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let me = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            let Some(ui) = me.upgrade() else { return };
            // The receiver this dialog is about, if it can still pair.
            let r = ui.pairing.borrow().as_ref().and_then(|p| {
                let m = ui.model.borrow();
                let mut all = m.status.as_ref()?.receivers.iter();
                all.find(|r| r.name() == p.receiver && r.is_ready())
                    .cloned()
            });
            let r = r.filter(|_| ui.no_pairing().is_none());
            if let Some(p) = ui.pairing.borrow().as_ref() {
                p.show(match &r {
                    Some(_) => PairStep::Asked,
                    None => PairStep::Ended(PAIR_NOT_READY),
                });
            }
            if let Some(r) = r {
                ui.start_pairing(&r);
            }
        });
        let pairing = Pairing {
            dialog: dialog.clone(),
            text,
            countdown,
            bar,
            note,
            close: cancel,
            again,
            receiver: r.name().to_owned(),
            step: Cell::new(PairStep::Asked),
        };
        pairing.show(PairStep::Asked);
        *self.pairing.borrow_mut() = Some(pairing);
        dialog.present(Some(&self.window));
    }

    fn start_pairing(&self, r: &Rcv) {
        let r = r.clone();
        let started = self.start_call(move |cl| {
            let result = cl.start_pairing(&r, 0);
            Msg::PairingAsked(Box::new(r), result)
        });
        if !started {
            self.close_pairing();
        }
    }

    pub(super) fn close_pairing(&self) {
        // Taken first: closing runs the dialog's own handler.
        let open = self.pairing.borrow_mut().take();
        if let Some(p) = open {
            p.dialog.force_close();
        }
    }

    pub(super) fn update_pairing(&self) {
        // The window went with its service, or the next driver has none.
        let over = self.model.borrow().status.is_none() || self.no_pairing().is_some();
        // Taken first: closing runs the dialog's own handler.
        let open = over.then(|| self.pairing.borrow_mut().take()).flatten();
        if let Some(p) = open {
            p.dialog.force_close();
            return;
        }
        let p = self.pairing.borrow();
        let Some(p) = p.as_ref() else { return };
        let r = self
            .model
            .borrow()
            .status
            .as_ref()
            .and_then(|s| s.receivers.iter().find(|r| r.name() == p.receiver).cloned());
        let step = p.step.get();
        // How it ended stands until "Try again".
        if matches!(step, PairStep::Ended(_) | PairStep::Paired) {
            return;
        }
        let Some(r) = r.filter(Rcv::is_ready) else {
            p.show(PairStep::Ended(PAIR_NOT_READY));
            return;
        };
        if !r.pairing {
            match step {
                PairStep::Open => p.show(PairStep::Closed(Instant::now())),
                PairStep::Accepted(at) if at.elapsed() > PAIR_OPENS => {
                    p.show(PairStep::Ended(PAIR_NOT_OPENED));
                }
                PairStep::Closed(at) => {
                    let joining = r.controllers.iter().any(|c| {
                        matches!(
                            c.state(),
                            Some(ControllerState::Connecting | ControllerState::Authenticating)
                        )
                    });
                    let wait = if joining {
                        pairing::FINISH
                    } else {
                        pairing::ASSOCIATE
                    };
                    if at.elapsed() > wait {
                        p.show(PairStep::Ended(PAIR_NOTHING));
                    }
                }
                _ => {}
            }
            return;
        }
        if step != PairStep::Open {
            p.show(PairStep::Open);
        }
        let left = wording::seconds_left(r.pairing_ends_at, now_us()).unwrap_or(0);
        let text = format!("{left} s");
        if p.countdown.label() != text {
            p.countdown.set_label(&text);
            p.countdown
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "{left} seconds left to pair"
                ))]);
            #[allow(clippy::cast_precision_loss)]
            let total = f64::from(ruxone_client::pairing_seconds(0).unwrap_or(60)).max(1.0);
            #[allow(clippy::cast_precision_loss)]
            p.bar.set_fraction((left as f64 / total).clamp(0.0, 1.0));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use adw::prelude::*;
    use ruxone_client::{Bus, Client, ReceiverState, Status, pairing};
    use ruxone_fake_service::{Behaviour, CallLog, FakeService, Kernel, TestBus, scenario};

    use super::super::Ui;
    use super::super::tests::{asked, installed, rest, turn};
    use super::{PAIR_NOT_READY, PAIR_NOTHING, PairStep};

    /// The pairing dialog is open when a driver without pairing takes over.
    pub fn pairing_ends_with_its_service(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let address = Some(bus.address.as_str());
        let pads = || scenario("two-pads").unwrap();
        let first = FakeService::start(address, pads(), Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.pair();
        turn("the pairing window", || {
            let m = ui.model.borrow();
            let r = m.status.as_ref().and_then(Status::receiver);
            r.is_some_and(|r| r.pairing)
        });
        let restart = ui.button("Try again");
        let log = CallLog::start(&bus.address).unwrap();
        drop(first);
        let ruxone_c = Kernel::new("ruxone_c", &[]);
        let _next =
            FakeService::start_kernel(address, pads(), Behaviour::default(), ruxone_c).unwrap();
        turn("the next service", || {
            let m = ui.model.borrow();
            m.status.as_ref().is_some_and(|s| s.backend == "ruxone_c")
        });
        turn("the dialog to close", || ui.pairing.borrow().is_none());
        restart.emit_clicked();
        rest(Duration::from_millis(200));
        // The preview may still say goodbye to the service that left.
        let mut calls = log.calls();
        calls.retain(|c| c.method != "PreviewInput");
        assert_eq!(calls, []);
        ui.window.close();
    }

    /// From the first page to a paired controller, and a window in which
    /// nothing came.
    pub fn pairing_says_how_it_ended(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let behaviour = Behaviour {
            pair_after: Some(Duration::from_millis(300)),
            step: Duration::from_millis(100),
            ..Behaviour::default()
        };
        let ready = scenario("ready").unwrap();
        let svc = FakeService::start(Some(&bus.address), ready, behaviour).unwrap();
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let ui = Ui::open(app, client, asked(true), None, installed());
        turn("the first page", || ui.says("No controller connected"));
        assert!(!ui.says("Channel"), "no receiver data at first");
        ui.widgets()
            .into_iter()
            .find(|w| w.widget_name() == "rx-pair-first")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .unwrap()
            .emit_clicked();
        let step = || ui.pairing.borrow().as_ref().map(|p| p.step.get());
        turn("the controller", || step() == Some(PairStep::Paired));
        assert!(ui.says("Xbox Series X|S controller is paired and ready to use."));
        assert!(ui.says("No controller connected"), "behind the dialog");
        ui.button("Done").emit_clicked();
        turn("the dialog to close", || step().is_none());
        turn("the new one", || !ui.says("No controller connected"));

        // Closed without a controller, longer ago than one needs.
        ui.pair();
        turn("the window", || step() == Some(PairStep::Open));
        let long_ago = Instant::now().checked_sub(pairing::FINISH * 2).unwrap();
        turn("the window to close", || {
            let m = ui.model.borrow();
            let r = m.status.as_ref().and_then(Status::receiver);
            r.is_some_and(|r| !r.pairing)
        });
        let p = || ui.pairing.borrow();
        p().as_ref().unwrap().show(PairStep::Closed(long_ago));
        turn("the end", || step() == Some(PairStep::Ended(PAIR_NOTHING)));
        assert!(ui.says("No controller found."));
        assert!(ui.button("Try again").is_visible());

        // It came after all, and that counts.
        turn("the late controller", || step() == Some(PairStep::Paired));
        drop(svc);
        turn("the dialog to go with its service", || step().is_none());

        // The receiver is unplugged meanwhile. "Try again" says so too.
        let ready = scenario("ready").unwrap();
        let svc = FakeService::start(Some(&bus.address), ready, Behaviour::default()).unwrap();
        turn("the next service", || ui.says("No controller connected"));
        ui.pair();
        turn("the next window", || step() == Some(PairStep::Open));
        svc.update(|s| s.receiver.state = ReceiverState::Absent);
        let ended = Some(PairStep::Ended(PAIR_NOT_READY));
        turn("the end", || step() == ended);
        ui.button("Try again").emit_clicked();
        assert_eq!(step(), ended);
        ui.button("Close").emit_clicked();
        turn("the dialog to close", || step().is_none());

        // While it starts there is nothing to press.
        svc.update(|s| s.receiver.state = ReceiverState::Starting);
        turn("the start", || ui.says("Adapter starting"));
        assert!(!ui.says("No controller connected"));
        // A warning about controllers that do not connect belongs here.
        svc.update(|s| {
            s.receiver.state = ReceiverState::Ready;
            s.receiver.detail = "no beacons counted".into();
        });
        turn("the warning", || ui.says("No beacons counted."));
        assert!(ui.says("No controller connected"));

        // To the adapter's data and back.
        ui.press_row("nav-drivers");
        turn("the data", || ui.says("Channel"));
        ui.press_row("nav-nobody");
        turn("the way back", || ui.says("No controller connected"));
        ui.window.close();
    }
}
