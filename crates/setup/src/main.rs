// SPDX-License-Identifier: GPL-2.0-or-later
//! ruxone-setup: installs, changes and removes a ruxone driver for the
//! desktop app. The bus starts it as root; polkit asks for the
//! administrator password each time. It takes the name of one of three
//! drivers and what the person agreed to, never a path, an address, a
//! package or an option (docs/development.md, "The install button").

mod job;
mod machine;
mod service;
mod store;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ruxone_client::installer::{NAME, PATH};

/// It ends when nobody has asked for this long.
const UNUSED: Duration = Duration::from_secs(60);

fn main() -> zbus::Result<()> {
    // Asked to stop, as in a shutdown, it ends its job first: dnf would go
    // on alone.
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    let setup = service::Setup::new(Arc::new(machine::System), None);
    let state = setup.state();
    let _connection = zbus::blocking::connection::Builder::system()?
        .serve_at(PATH, setup)?
        .name(NAME)?
        .build()?;
    while !service::unused(&state, UNUSED) {
        if stop.load(Ordering::Relaxed) && !service::busy(&state) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}
