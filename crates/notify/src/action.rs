// SPDX-License-Identifier: GPL-2.0-or-later
//! "Download firmware" on a notification: it only opens the desktop app at
//! its question about Microsoft's terms. Nothing is accepted or downloaded
//! here. D-Bus starts the app if it does not run, so it is not a child of
//! this service.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruxone_client::desktop;
use zbus::blocking::{Connection, MessageIterator, fdo::DBusProxy};
use zbus::zvariant::Value;
use zbus::{MatchRule, Message, message};

use crate::{NOTIFICATIONS, NOTIFICATIONS_PATH};

/// The action's key and its button.
pub const DOWNLOAD: [&str; 2] = [
    "io.github.ruxone_dev.download-firmware",
    "Download firmware…",
];

/// The notifications that carry the button.
#[derive(Clone, Default)]
pub struct Offers(Arc<Mutex<Shown>>);

#[derive(Default)]
struct Shown {
    /// The server (unique name) that gave the IDs.
    server: String,
    ids: HashSet<u32>,
}

impl Offers {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notification `id` now has the button, or not any more.
    pub fn set(&self, id: u32, offered: bool) {
        if offered {
            self.shown().ids.insert(id);
        } else {
            self.shown().ids.remove(&id);
        }
    }

    /// Another server: the old IDs mean nothing to it.
    pub fn server(&self, name: &str) {
        *self.shown() = Shown {
            server: name.to_owned(),
            ids: HashSet::new(),
        };
    }

    fn has(&self, id: u32, sender: Option<&str>) -> bool {
        let shown = self.shown();
        sender == Some(shown.server.as_str()) && shown.ids.contains(&id)
    }

    /// Follow the buttons pressed on `conn` until it ends.
    pub fn follow(&self, conn: &Connection) -> zbus::Result<()> {
        let rule = MatchRule::builder()
            .msg_type(message::Type::Signal)
            .sender(NOTIFICATIONS)?
            .path(NOTIFICATIONS_PATH)?
            .interface(NOTIFICATIONS)?
            .build();
        let signals = MessageIterator::for_match_rule(rule, conn, None)?;
        let (offers, conn) = (self.clone(), conn.clone());
        std::thread::Builder::new()
            .name("ruxone-actions".into())
            .spawn(move || {
                // Sent just before the action: lets the app take the focus.
                let mut token = None;
                for signal in signals {
                    let Ok(signal) = signal else { return };
                    offers.on_signal(&conn, &signal, &mut token);
                }
            })?;
        Ok(())
    }

    fn on_signal(&self, conn: &Connection, signal: &Message, token: &mut Option<(u32, String)>) {
        let header = signal.header();
        let member = header.member().map(|m| m.as_str());
        if !matches!(member, Some("ActivationToken" | "ActionInvoked")) {
            return;
        }
        let body = signal.body();
        let Ok((id, text)) = body.deserialize::<(u32, String)>() else {
            return;
        };
        if member == Some("ActivationToken") {
            *token = Some((id, text));
            return;
        }
        let token = token.take().filter(|(of, _)| *of == id).map(|(_, t)| t);
        if text != DOWNLOAD[0] || !self.has(id, header.sender().map(|s| s.as_str())) {
            return;
        }
        match open_app(conn, token.as_deref()) {
            Ok(()) => eprintln!("ruxone-notify: opened the desktop app"),
            // It may still be starting.
            Err(zbus::Error::InputOutput(_)) => {}
            Err(_) => eprintln!("ruxone-notify: cannot open the desktop app"),
        }
    }
}

/// Whether the desktop app runs or D-Bus can start it: it is a package of
/// its own.
pub fn app_available(conn: &Connection) -> bool {
    let Ok(bus) = DBusProxy::new(conn) else {
        return false;
    };
    let named = |names: zbus::fdo::Result<Vec<zbus::names::OwnedBusName>>| {
        names.is_ok_and(|n| n.iter().any(|n| n.as_str() == desktop::APP_ID))
    };
    named(bus.list_activatable_names()) || named(bus.list_names())
}

/// Whether the notification server shows buttons.
pub fn server_has_buttons(conn: &Connection) -> bool {
    conn.call_method(
        Some(NOTIFICATIONS),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS),
        "GetCapabilities",
        &(),
    )
    .ok()
    .and_then(|m| m.body().deserialize::<Vec<String>>().ok())
    .is_some_and(|c| c.iter().any(|c| c == "actions"))
}

fn open_app(conn: &Connection, token: Option<&str>) -> zbus::Result<()> {
    let mut platform: HashMap<&str, Value<'_>> = HashMap::new();
    if let Some(token) = token {
        platform.insert("activation-token", token.into());
        platform.insert("desktop-startup-id", token.into());
    }
    conn.call_method(
        Some(desktop::APP_ID),
        desktop::APP_PATH,
        Some("org.freedesktop.Application"),
        "ActivateAction",
        &(
            desktop::DOWNLOAD_FIRMWARE,
            Vec::<Value<'_>>::new(),
            platform,
        ),
    )?;
    Ok(())
}
