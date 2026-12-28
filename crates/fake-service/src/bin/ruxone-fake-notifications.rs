// SPDX-License-Identifier: GPL-2.0-or-later
//! Development only: a stand-in desktop notification server that prints
//! every notification to stdout (`time  summary — body`), for checking
//! `ruxone-notify` in a guest without a desktop:
//!
//! ```sh
//! dbus-run-session -- sh -c 'ruxone-fake-notifications & ruxone-notify'
//! ```

use std::collections::HashMap;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use zbus::interface;
use zbus::zvariant::OwnedValue;

struct Server {
    next: u32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app: String,
        replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        self.next += 1;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let urgency = hints
            .get("urgency")
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(1);
        let _ = writeln!(
            std::io::stdout().lock(),
            "{secs} [{app} id={} replaces={replaces} urgency={urgency}] {summary} — {body}",
            self.next
        );
        self.next
    }

    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into()]
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "ruxone-fake-notifications".into(),
            "ruxone".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

fn main() -> std::process::ExitCode {
    let conn = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.name("org.freedesktop.Notifications"))
        .and_then(|b| b.serve_at("/org/freedesktop/Notifications", Server { next: 0 }))
        .and_then(zbus::blocking::connection::Builder::build);
    match conn {
        Ok(_conn) => loop {
            std::thread::park();
        },
        Err(e) => {
            eprintln!("ruxone-fake-notifications: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
