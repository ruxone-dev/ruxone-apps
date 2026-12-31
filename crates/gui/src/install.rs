// SPDX-License-Identifier: GPL-2.0-or-later
//! The question that the install button of the setup page asks before the
//! password. What it says, and how far the root helper `ruxone-setup` is, comes
//! from `ruxone_client::installation`.

use adw::prelude::*;
use gtk::glib;
pub use ruxone_client::installation::{Agreed, Work};
use ruxone_client::installation::{Consent, WIFI_STOPS, consents, summary};
use ruxone_client::installer::Preview;
use ruxone_client::setup::Driver;

use crate::firmware;

/// The summary as one text.
fn body(driver: Driver, seen: &Preview) -> String {
    let lines: Vec<String> = summary(driver, seen).into_iter().map(|l| l.text).collect();
    lines.join("\n\n")
}

/// The question before the password. `answered` is called only for a yes.
pub fn dialog(
    driver: Driver,
    seen: &Preview,
    answered: impl Fn(Agreed) + 'static,
) -> adw::AlertDialog {
    let extra = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let asks = consents(driver, seen);
    let terms = asks.contains(&Consent::Terms).then(|| {
        let (terms, accept) = firmware::terms();
        extra.append(&terms);
        accept
    });
    let wifi = asks.contains(&Consent::Wifi).then(|| {
        let label = gtk::Label::builder()
            .label(WIFI_STOPS)
            .wrap(true)
            .xalign(0.0)
            .build();
        let check = gtk::CheckButton::builder().child(&label).build();
        check.set_widget_name("rx-install-wifi");
        check.update_property(&[gtk::accessible::Property::Label(&label.label())]);
        extra.append(&check);
        check
    });
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Install {}?", driver.name()))
        .body(body(driver, seen))
        .default_response("later")
        .close_response("later")
        .build();
    if terms.is_some() || wifi.is_some() {
        dialog.set_extra_child(Some(&extra));
    }
    dialog.add_responses(&[("later", "Not now"), ("install", "Install")]);
    dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
    let boxes: Vec<gtk::CheckButton> = [&terms, &wifi].into_iter().flatten().cloned().collect();
    let all = boxes.clone();
    let ready = move || all.iter().all(gtk::CheckButton::is_active);
    dialog.set_response_enabled("install", ready());
    for check in &boxes {
        let ready = ready.clone();
        check.connect_toggled(glib::clone!(
            #[weak]
            dialog,
            move |_| dialog.set_response_enabled("install", ready())
        ));
    }
    dialog.connect_response(None, move |_, response| {
        if response != "install" {
            return;
        }
        let ticked = |c: &Option<gtk::CheckButton>| c.as_ref().is_some_and(|c| c.is_active());
        answered(Agreed {
            terms: ticked(&terms),
            wifi: ticked(&wifi),
        });
    });
    dialog
}
