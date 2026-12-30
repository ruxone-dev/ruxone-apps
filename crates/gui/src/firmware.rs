// SPDX-License-Identifier: GPL-2.0-or-later
//! The firmware download: one question at the first start that finds it
//! missing, and a button for later. Microsoft's terms are accepted in the
//! dialog, each time, and never assumed: the box starts empty and the
//! download stays disabled until it is ticked, which needs the terms opened. The driver service does the
//! rest (`InstallFirmware`); this app has no rights to.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::wording;

/// After an installation the driver looks for the file every 5 s. If the
/// receiver still wants firmware after this long, the button comes back.
const STARTS_WITHIN: Duration = Duration::from_secs(15);

/// A download that runs, or one that just ended well.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    /// `receiver0`, …
    pub receiver: String,
    installed: Option<Instant>,
}

impl Work {
    pub fn started(receiver: &str) -> Self {
        Self {
            receiver: receiver.to_owned(),
            installed: None,
        }
    }

    pub fn installed(receiver: &str) -> Self {
        Self {
            receiver: receiver.to_owned(),
            installed: Some(Instant::now()),
        }
    }

    /// The receiver should have started by now.
    pub fn over(&self) -> bool {
        self.installed
            .is_some_and(|at| at.elapsed() > STARTS_WITHIN)
    }

    pub fn text(&self) -> &'static str {
        if self.installed.is_some() {
            wording::FIRMWARE_INSTALLED
        } else {
            wording::FIRMWARE_RUNNING
        }
    }
}

/// Whether the person was asked before: an empty file beside the apps'
/// settings. Only the question at the start depends on it, never consent.
pub struct Asked {
    file: PathBuf,
    now: Cell<bool>,
}

impl Asked {
    pub fn load(dir: PathBuf) -> Self {
        let file = dir.join("firmware-asked");
        let now = Cell::new(file.exists());
        Self { file, now }
    }

    /// `~/.config/ruxone`, where `ruxone-notify` has its settings.
    pub fn directory() -> PathBuf {
        glib::user_config_dir().join("ruxone")
    }

    pub fn get(&self) -> bool {
        self.now.get()
    }

    /// If it cannot be stored, the next start asks again.
    pub fn set(&self) {
        if self.now.replace(true) {
            return;
        }
        let stored = self
            .file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.file, ""));
        if let Err(e) = stored {
            eprintln!("ruxone-controllers: {}: {}", self.file.display(), e.kind());
        }
    }
}

/// The link to Microsoft's terms, and the box to accept them, which can be
/// ticked only once that link was opened.
pub fn terms() -> (gtk::Box, gtk::CheckButton) {
    let accept = gtk::CheckButton::builder()
        .child(
            &gtk::Label::builder()
                .label(wording::FIRMWARE_ACCEPT)
                .wrap(true)
                .xalign(0.0)
                .build(),
        )
        .build();
    accept.set_widget_name("rx-firmware-accept");
    accept.update_property(&[gtk::accessible::Property::Label(wording::FIRMWARE_ACCEPT)]);
    let terms =
        gtk::LinkButton::with_label(wording::FIRMWARE_TERMS, "Read Microsoft's Terms of Use");
    accept.set_sensitive(false);
    terms.connect_clicked(glib::clone!(
        #[weak]
        accept,
        move |_| accept.set_sensitive(true)
    ));
    let extra = gtk::Box::new(gtk::Orientation::Vertical, 12);
    extra.append(&terms);
    extra.append(&accept);
    (extra, accept)
}

/// The question, with a link to the terms. `answered` gets whether the box
/// is ticked for a download, `None` for "Not now" and for closing the dialog.
pub fn dialog(answered: impl Fn(Option<bool>) + 'static) -> adw::AlertDialog {
    let (extra, accept) = terms();
    let dialog = adw::AlertDialog::builder()
        .heading("Download the receiver's firmware?")
        .body(wording::FIRMWARE_QUESTION)
        .extra_child(&extra)
        .default_response("later")
        .close_response("later")
        .build();
    dialog.add_responses(&[("later", "Not now"), ("download", "Download")]);
    dialog.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("download", false);
    let d = dialog.downgrade();
    accept.connect_toggled(move |a| {
        if let Some(d) = d.upgrade() {
            d.set_response_enabled("download", a.is_active());
        }
    });
    dialog.connect_response(None, move |_, response| {
        answered((response == "download").then(|| accept.is_active()));
    });
    dialog
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn asked_is_remembered() {
        let dir = std::env::temp_dir().join(format!("ruxone-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let asked = Asked::load(dir.join("new"));
        assert!(!asked.get());
        asked.set();
        assert!(asked.get());
        assert!(Asked::load(dir.join("new")).get());
        std::fs::remove_dir_all(&dir).unwrap();
        // Not a directory: asked for this run only.
        std::fs::write(&dir, "").unwrap();
        let asked = Asked::load(dir.join("new"));
        asked.set();
        assert!(asked.get());
        assert!(!Asked::load(dir.join("new")).get());
        std::fs::remove_file(&dir).unwrap();
    }
}
