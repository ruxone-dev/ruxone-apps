// SPDX-License-Identifier: GPL-2.0-or-later
//! The page in place of a controller while none is connected: what to do
//! about it, in one panel.

use std::rc::Rc;

use adw::prelude::*;
use ruxone_client::driver_state::Kind;
use ruxone_client::pose::Pose;
use ruxone_client::{Link, Status, features, wording};

use super::Ui;
use super::widgets::{marked, named, page, page_body, pill};
use crate::select::Page;

/// While what it waits for needs nobody.
const BY_ITSELF: &str = "This page goes on by itself.";

impl Ui {
    pub(super) fn no_controller_page(self: &Rc<Self>) -> gtk::Widget {
        let (drivers, status, problem, no_driver) = {
            let m = self.model.borrow();
            let no_driver = m.link == Link::NoController;
            let problem = m.link.problem();
            (m.drivers.clone(), m.status.clone(), problem, no_driver)
        };
        let runs = status.as_ref().is_some_and(Status::driver_runs);
        let mut button = None;
        let mut picture = self.picture(&Pose::idle(""), 0.6);
        let (title, text) = match drivers.kind {
            Kind::Connecting | Kind::Lost => problem.unwrap_or_else(|| {
                let text = "The driver service cannot be read. That is tried again.";
                ("No connection".into(), text.into())
            }),
            Kind::Waiting => ("The driver starts".into(), BY_ITSELF.into()),
            Kind::Starting => ("Adapter starting".into(), BY_ITSELF.into()),
            Kind::Unknown => (drivers.text, BY_ITSELF.into()),
            Kind::Unplugged => {
                picture = Self::adapter_picture();
                let link = named(
                    gtk::Button::with_label("Adapter plugged in already?"),
                    "why",
                );
                link.add_css_class("flat");
                link.add_css_class("accent");
                self.opens(&link, Page::Drivers);
                button = Some(link);
                let why = if runs {
                    "The driver picks it up by itself."
                } else {
                    "The driver runs only while the adapter is plugged in."
                };
                let mut text = format!("{why} {BY_ITSELF}");
                if status.as_ref().is_some_and(|s| s.pads.is_some()) {
                    text.push_str("\n\nOr plug a controller in with a USB cable.");
                }
                ("Plug in the Xbox Wireless Adapter".into(), text)
            }
            Kind::CableOnly if no_driver => (
                "No controller connected".into(),
                "Plug a controller in with a USB cable; this page updates by itself. An Xbox \
                 Wireless Adapter needs a driver first, see Drivers."
                    .to_owned(),
            ),
            Kind::CableOnly => (
                "No controller connected".into(),
                wording::NO_CONTROLLER_HELP.to_owned(),
            ),
            Kind::Ready => {
                let notes = status.iter().flat_map(Status::present_receivers);
                // A warning here is about controllers that do not connect.
                let note = notes.filter_map(wording::receiver_note).next();
                let no_pairing = status
                    .as_ref()
                    .and_then(|s| wording::not_offered(s, features::PAIRING));
                let mut text = if let Some(why) = no_pairing {
                    format!(
                        "Press the Xbox button on a controller that was paired before, or plug \
                         one in with a cable. {}.",
                        wording::sentence(why)
                    )
                } else {
                    button = Some(self.pair_button());
                    "Press the Xbox button on a controller that was paired before, pair a new \
                     one, or plug one in with a cable."
                        .to_owned()
                };
                if let Some(note) = note {
                    text.push_str(&format!("\n\n{note}"));
                }
                ("No controller connected".into(), text)
            }
            // Opened by the person; the Drivers page is what helps.
            Kind::TooNew
            | Kind::NoneInstalled
            | Kind::NotRunning
            | Kind::Firmware
            | Kind::Taken
            | Kind::NoAccess
            | Kind::Error => {
                let open = named(pill("Open Drivers", "suggested-action"), "why");
                self.opens(&open, Page::Drivers);
                button = Some(open);
                (
                    "No controller connected".into(),
                    format!(
                        "The driver for the Xbox Wireless Adapter needs you first: {}.",
                        drivers.text
                    ),
                )
            }
        };
        let panel = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["card", "panel"])
            .build();
        // No larger than asked for, whatever room there is.
        let (width, _) = picture.size_request();
        panel.append(
            &adw::Clamp::builder()
                .maximum_size(width)
                .tightening_threshold(width)
                .child(&picture)
                .build(),
        );
        let line = |text: &str, class: &str| {
            gtk::Label::builder()
                .label(marked(text))
                .use_markup(true)
                .wrap(true)
                .max_width_chars(48)
                .justify(gtk::Justification::Center)
                .css_classes([class])
                .build()
        };
        panel.append(&line(&title, "title-1"));
        panel.append(&line(&text, "body"));
        if let Some(button) = button {
            button.set_halign(gtk::Align::Center);
            panel.append(&button);
        }
        let body = page_body();
        body.append(&panel);
        page(&body)
    }

    fn pair_button(self: &Rc<Self>) -> gtk::Button {
        let pair = named(pill("Pair a controller", "suggested-action"), "pair-first");
        let me = Rc::downgrade(self);
        pair.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.pair();
            }
        });
        pair
    }
}
