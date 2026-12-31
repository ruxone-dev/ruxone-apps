// SPDX-License-Identifier: GPL-2.0-or-later
//! The diagnostics export (see [`ruxone_client::diagnostics`]) of what this
//! app shows.

use std::path::PathBuf;

use ruxone_client::Link;
use ruxone_client::diagnostics::{self, Diagnostics};

use crate::app::App;

fn collect<'a>(app: &'a App, created: &'a str) -> Diagnostics<'a> {
    Diagnostics {
        app: concat!("ruxone-tui ", env!("CARGO_PKG_VERSION")),
        created,
        driver: match (&app.link, &app.status) {
            (Link::Up | Link::NoController, Some(s)) => Ok(s),
            // `ruxone-pads` could be read.
            (_, Some(s)) if s.driver_problem.is_some() => Ok(s),
            (link, _) => Err(link.for_export()),
        },
        events: app
            .log
            .iter()
            .map(|l| (l.time.as_str(), l.redacted.as_str()))
            .collect(),
    }
}

/// Write the export; the file's path.
pub fn write(app: &App, created: &str, stamp: &str) -> std::io::Result<PathBuf> {
    let dir = diagnostics::directory()
        .ok_or_else(|| std::io::Error::other("no HOME or XDG_STATE_HOME"))?;
    diagnostics::write(&dir, stamp, &collect(app, created))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{pad, status};
    use ruxone_client::Event;
    use std::time::Instant;

    #[test]
    fn export_is_redacted() {
        let mut app = App::new();
        let mut c = pad(1, "Lea's pad", "connected");
        c.input_device = "/dev/input/event21".into();
        let id = c.id.clone();
        app.on_events(
            &[
                Event::ControllerAdded {
                    controller: c.clone(),
                },
                Event::ControllerRenamed {
                    controller: c.clone(),
                    previous: "Old name".into(),
                },
            ],
            Some(status(vec![c])),
            "10:00:00",
            Instant::now(),
        );
        let t = diagnostics::text(&collect(&app, "now"));
        assert!(!t.contains("Lea"), "{t}");
        assert!(!t.contains("Old name"), "{t}");
        assert!(!t.contains(&id), "{t}");
        assert!(!t.contains("event21"), "{t}");
        assert!(t.contains("named=yes"), "{t}");
        assert!(t.contains("state=ready"), "{t}");
        assert!(t.contains("features: not listed"), "{t}");
        assert!(t.contains("Xbox Series X|S controller connected"), "{t}");
    }
}
