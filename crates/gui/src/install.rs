// SPDX-License-Identifier: GPL-2.0-or-later
//! The install button of the setup page: what it offers, the summary before
//! the password, and how far the root helper `ruxone-setup` is. Nothing here
//! has rights; the helper checks everything again.

use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::installer::{Phase, Preview, Progress};
use ruxone_client::setup::Driver;

use crate::firmware;

/// How often a running installation is asked for.
const AGAIN: Duration = Duration::from_secs(1);

/// What the app knows about the helper.
#[derive(Debug, Default)]
pub struct Work {
    /// The bus can start the helper; `None` until that was asked.
    pub available: Option<bool>,
    progress: Option<Progress>,
    /// A call is on its way: a button would only ask twice.
    pub calling: bool,
    asked: Option<Instant>,
}

impl Work {
    /// Ask the helper now? While it works, and once at the start: an
    /// installation goes on when the app is closed.
    pub fn due(&self) -> bool {
        match self.available {
            None => true,
            Some(false) => false,
            Some(true) => self.follows() && self.asked.is_none_or(|at| at.elapsed() >= AGAIN),
        }
    }

    pub fn asked(&mut self) {
        self.asked = Some(Instant::now());
    }

    /// It works, or goes on soon after a restart.
    pub fn follows(&self) -> bool {
        let goes_on = |p: &Progress| p.phase.running() || p.phase == Phase::Continuing;
        self.progress.as_ref().is_some_and(goes_on)
    }

    pub fn running(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.phase.running())
    }

    /// A new answer. Returns the text of an end that needs no more of the
    /// person, to be told once.
    pub fn told(&mut self, new: Progress) -> Option<String> {
        let followed = self.follows();
        let done = matches!(new.phase, Phase::Ready | Phase::PlugIn | Phase::Removed);
        // It may be another driver than the one asked for.
        let driver = new.driver.map_or("The driver", Driver::name);
        let text = format!("{driver}: {}", new.text());
        self.progress = (new.phase != Phase::Idle && !done).then_some(new);
        (done && followed).then_some(text)
    }

    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    pub fn dismiss(&mut self) {
        if !self.running() {
            self.progress = None;
        }
    }

    /// Buttons that begin something.
    pub fn free(&self) -> bool {
        self.available == Some(true) && !self.calling && !self.running()
    }
}

/// What the person agrees to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Agreed {
    pub terms: bool,
    pub wifi: bool,
}

/// The lines of the summary.
pub fn summary(driver: Driver, seen: &Preview) -> String {
    let mut lines = Vec::new();
    if driver == Driver::RuxoneUs {
        lines.push("ruxone-us gets installed and started.".to_owned());
    } else {
        lines.push(format!(
            "{0} and its service ruxoned get installed, and {0} is built for this computer. That \
             takes a few minutes.",
            driver.name()
        ));
    }
    if !seen.removes.is_empty() {
        lines.push(format!(
            "Removed, as only one driver can use the adapter: {}.",
            seen.removes.join(", ")
        ));
    }
    if driver != Driver::RuxoneUs {
        if !seen.wifi_in_use {
            lines.push(format!(
                "If {} cannot be built, ruxone-us is installed in its place.",
                driver.name()
            ));
        }
        lines.push(
            "If your system is not up to date, it is updated as well, which needs a restart."
                .to_owned(),
        );
    }
    if driver == Driver::RuxoneUs && !seen.wifi_in_use {
        lines.push(
            "Wi-Fi adapters that need the driver mt76x2u stop working. None is in use now."
                .to_owned(),
        );
    }
    lines.join("\n\n")
}

/// The question before the password. `answered` is called only for a yes.
pub fn dialog(
    driver: Driver,
    seen: &Preview,
    answered: impl Fn(Agreed) + 'static,
) -> adw::AlertDialog {
    let extra = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let terms = seen.needs_terms.then(|| {
        let (terms, accept) = firmware::terms();
        extra.append(&terms);
        accept
    });
    let wifi = (seen.wifi_in_use && driver == Driver::RuxoneUs).then(|| {
        let label = gtk::Label::builder()
            .label(
                "A Wi-Fi adapter on this computer uses mt76x2u now. It will stop working, and with \
                 it perhaps the internet connection. Go on.",
            )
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
        .body(summary(driver, seen))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(phase: Phase) -> Progress {
        Progress {
            phase,
            driver: Some(Driver::Ruxone),
            reason: None,
        }
    }

    #[test]
    fn an_end_is_told_once_and_what_is_left_to_do_stays() {
        let mut work = Work {
            available: Some(true),
            ..Work::default()
        };
        assert!(!work.due() && work.free());
        assert_eq!(work.told(at(Phase::Installing)), None);
        assert!(work.due() && !work.free());
        assert_eq!(
            work.told(at(Phase::PlugIn)),
            Some(format!("ruxone: {}", Phase::PlugIn.text()))
        );
        assert_eq!(work.told(at(Phase::PlugIn)), None);
        // After the restart for updates: it follows, and offers a new start.
        assert_eq!(work.told(at(Phase::Continuing)), None);
        assert!(work.follows() && work.free());
        assert!(work.told(at(Phase::Ready)).is_some());
        assert_eq!(work.progress(), None);
        assert_eq!(work.told(at(Phase::Restart)), None);
        assert!(work.progress().is_some() && !work.due());
        work.dismiss();
        assert!(work.progress().is_none());
    }

    #[test]
    fn the_summary_names_what_goes() {
        let seen = Preview {
            removes: vec!["ruxone-us".into(), "xone".into()],
            ..Preview::default()
        };
        let text = summary(Driver::Ruxone, &seen);
        for part in ["ruxone-us, xone.", "cannot be built", "updated as well"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(summary(Driver::RuxoneUs, &seen).contains("mt76x2u"));
    }
}
