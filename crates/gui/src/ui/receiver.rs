// SPDX-License-Identifier: GPL-2.0-or-later
//! What the Drivers page says about the services and the adapter.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::wording::{self, now_us};
use ruxone_client::{Receiver as Rcv, ReceiverState, Status, features};

use super::Ui;
use super::widgets::{copy_row, value_row};
use crate::firmware::Work;

/// What to do about the receiver's state; here the app can do more about
/// missing firmware than the shared text says.
fn receiver_help(s: &Status, r: &Rcv, work: Option<&Work>) -> Option<String> {
    if !wording::can_install_firmware(s, r) {
        return wording::receiver_help(r);
    }
    let work = work.filter(|w| w.receiver == r.name());
    Some(work.map_or_else(|| wording::firmware_offer(r), |w| w.text().to_owned()))
}

/// Something is wrong with an adapter that is plugged in.
pub(super) fn is_wrong(r: &Rcv) -> bool {
    use ReceiverState::{Busy, Error, NoAccess, NoFirmware};
    matches!(r.state(), Some(Busy | Error | NoAccess | NoFirmware))
}

impl Ui {
    /// One adapter: its data, and first what to do if something is wrong.
    pub(super) fn add_receiver(self: &Rc<Self>, body: &gtk::Box, s: &Status, r: &Rcv) {
        let m = self.model.borrow();
        let wrong = is_wrong(r);
        let name = wording::adapter_name(s, r);
        let needed = r.is_present() || !s.does_without_receiver();
        let state = if needed {
            wording::receiver_title(r)
        } else {
            wording::RECEIVER_NOT_NEEDED
        };
        let g = adw::PreferencesGroup::builder()
            .title(match wrong {
                true if s.receivers.len() > 1 => format!("{name}: {state}"),
                true => state.to_owned(),
                false => name,
            })
            .build();
        body.append(&g);
        if r.product_id != 0 {
            g.add(&copy_row(
                "Adapter",
                &format!("{:04x}:{:04x}", r.vendor_id, r.product_id),
            ));
        }
        g.add(&value_row("State", state));
        if !needed {
            return;
        }
        if let Some(help) =
            receiver_help(s, r, m.firmware.as_ref()).or_else(|| wording::receiver_note(r))
        {
            g.set_description(Some(&super::widgets::marked(&help)));
        }
        if let Some(button) = self.firmware_button(s, r) {
            button.add_css_class("suggested-action");
            button.set_halign(gtk::Align::Center);
            body.append(&button);
        }
        if r.channel != 0 {
            g.add(&value_row("Channel", &r.channel.to_string()));
        }
        if !r.firmware_name.is_empty() {
            g.add(&copy_row("Firmware", &r.firmware_name));
        }
        if r.is_ready() && s.offers(features::PAIRING) {
            g.add(&value_row("Pairing", &wording::pairing_text(r, now_us())));
        }
        for c in &r.controllers {
            g.add(&value_row(
                &format!("Slot {}", c.slot),
                &wording::controller_title(c),
            ));
        }
        if let Some(help) = wording::receiver_help(r)
            && let Some(command) = wording::command_in(&help)
        {
            body.append(&self.command_box(command));
        }
        if matches!(
            r.state(),
            Some(ReceiverState::NoAccess | ReceiverState::Error)
        ) {
            let g = adw::PreferencesGroup::new();
            self.diagnostics_rows(&g, m.exported.as_ref());
            body.append(&g);
        }
    }

    /// The services that run, and the controllers without an adapter.
    pub(super) fn add_services(&self, body: &gtk::Box, s: &Status) {
        if let Some(p) = &s.pads {
            let g = adw::PreferencesGroup::builder()
                .title("Without an adapter")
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
            let g = adw::PreferencesGroup::builder()
                .title("Driver in use")
                .build();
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
    }

    /// The connection to the driver service, where that is what is wrong.
    pub(super) fn add_link_problem(&self, body: &gtk::Box) {
        let m = self.model.borrow();
        let problem = match &m.status {
            Some(s) => s
                .driver_problem
                .as_ref()
                .map(|e| ("Driver problem".to_owned(), e.to_string())),
            // What is missing then stands on the page already.
            None if m.link.is_without_driver() => None,
            None => m.link.problem(),
        };
        if let Some((title, text)) = problem {
            body.append(
                &adw::PreferencesGroup::builder()
                    .title(glib::markup_escape_text(&title))
                    .description(glib::markup_escape_text(&text))
                    .build(),
            );
        }
    }
}
