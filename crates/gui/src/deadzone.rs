// SPDX-License-Identifier: GPL-2.0-or-later
//! The dialog that measures where the sticks rest and suggests deadzones.
//! The measurement itself runs in the stick preview; the window shows here
//! how far it is and sets what the person confirms.

use std::cell::RefCell;

use adw::prelude::*;
use ruxone_client::{RestStep, Tuning, wording};

/// What the dialog shows.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Step {
        /// `None`: the live input ended.
        step: Option<RestStep>,
        now: Box<Tuning>,
        /// A new measurement could begin.
        again: bool,
        /// The settings can be changed.
        set: bool,
    },
    /// The controller went away.
    Gone,
}

pub struct Measuring {
    /// The controller's path.
    pub controller: String,
    pub dialog: adw::AlertDialog,
    bar: gtk::ProgressBar,
    result: gtk::Label,
    shown: RefCell<Option<View>>,
}

impl Measuring {
    /// `answered` gets `set`, `again` or `cancel`.
    pub fn new(controller: &str, label: &str, answered: impl Fn(&str) + 'static) -> Self {
        let bar = gtk::ProgressBar::new();
        bar.update_property(&[gtk::accessible::Property::Label("Time measured")]);
        let result = gtk::Label::builder()
            .css_classes(["heading"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .visible(false)
            .build();
        let child = gtk::Box::new(gtk::Orientation::Vertical, 6);
        child.append(&bar);
        child.append(&result);
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Measure the deadzones of {label}"))
            .extra_child(&child)
            .default_response("set")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("again", "Measure again"),
            ("set", "Set deadzones"),
        ]);
        dialog.set_response_appearance("set", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("set", false);
        dialog.connect_response(None, move |_, answer| answered(answer));
        Self {
            controller: controller.to_owned(),
            dialog,
            bar,
            result,
            shown: RefCell::new(None),
        }
    }

    pub fn show(&self, view: View) {
        if self.shown.borrow().as_ref() == Some(&view) {
            return;
        }
        let (text, done) = match &view {
            View::Gone => ("The controller went away.".to_owned(), None),
            View::Step { step, now, .. } => {
                let done = match step {
                    Some(RestStep::Done(n)) => {
                        Some(wording::suggested_deadzones(*n, now).join("\n"))
                    }
                    _ => None,
                };
                (wording::rest_text(*step), done)
            }
        };
        self.bar.set_fraction(match view {
            View::Step {
                step: Some(RestStep::Watching(far)),
                ..
            } => far,
            _ => 0.0,
        });
        self.bar.set_visible(done.is_none());
        self.result.set_visible(done.is_some());
        let (again, set) = match view {
            View::Step { again, set, .. } => (again, set && done.is_some()),
            View::Gone => (false, false),
        };
        self.dialog.set_response_enabled("again", again);
        self.dialog.set_response_enabled("set", set);
        if self.dialog.body() != text {
            self.dialog.set_body(&text);
            let spoken = done
                .as_ref()
                .map_or_else(|| text.clone(), |d| format!("{d}\n{text}"));
            // Not from the box around the texts: Orca does not say that one.
            self.dialog
                .upcast_ref::<gtk::Widget>()
                .announce(&spoken, gtk::AccessibleAnnouncementPriority::Medium);
        }
        self.result.set_label(&done.unwrap_or_default());
        *self.shown.borrow_mut() = Some(view);
    }
}
