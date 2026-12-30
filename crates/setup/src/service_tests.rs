// SPDX-License-Identifier: GPL-2.0-or-later
//! The helper on a private bus. Its machine does nothing but hold a job up.
#![allow(clippy::unwrap_used)]
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use ruxone_client::installer::{self, InstallError};
use ruxone_fake_service::TestBus;
use zbus::blocking::Connection as Client;
use zbus::blocking::connection::Builder;

use super::*;
use crate::machine::Output;

/// Its first look for packages waits until the test lets it go on.
struct Slow {
    root: PathBuf,
    go: Mutex<Receiver<()>>,
}

impl Machine for Slow {
    fn root(&self) -> &Path {
        &self.root
    }

    fn run(&self, _: &str, args: &[&str]) -> Output {
        if args[0] == "-qa" {
            let _ = self.go.lock().unwrap().recv();
        }
        let (ok, text) = (true, String::new());
        Output { ok, text }
    }

    fn firmware(&self, _: &str) -> bool {
        panic!("nobody accepted anything")
    }

    fn wait(&self, _: Duration) {}
}

struct Helper {
    client: Client,
    go: Sender<()>,
    state: Arc<Mutex<State>>,
    root: PathBuf,
    _service: Client,
    _bus: TestBus,
}

impl Helper {
    fn start(name: &str, allow: bool) -> Option<Self> {
        let bus = TestBus::start()?;
        let root =
            std::env::temp_dir().join(format!("ruxone-service-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // An unknown system: whatever is asked, a job changes nothing.
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let (go, wait) = channel();
        let setup = Setup::new(
            Arc::new(Slow {
                root: root.clone(),
                go: Mutex::new(wait),
            }),
            Some(allow),
        );
        let state = setup.state();
        let service = Builder::address(bus.address.as_str()).unwrap();
        let service = service.serve_at(installer::PATH, setup).unwrap();
        let service = service.name(installer::NAME).unwrap().build().unwrap();
        let client = Builder::address(bus.address.as_str()).unwrap();
        Some(Self {
            client: client.build().unwrap(),
            go,
            state,
            root,
            _service: service,
            _bus: bus,
        })
    }

    fn install(&self) -> Result<(), InstallError> {
        installer::install(&self.client, Driver::RuxoneUs, false, false, &[])
    }

    fn ends(&self) -> Progress {
        for _ in 0..500 {
            if !busy(&self.state) {
                return installer::progress(&self.client).unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the job does not end");
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn refused(answer: Result<(), InstallError>, reason: Reason) {
    assert_eq!(answer, Err(InstallError::Reason(reason)));
}

#[test]
fn one_job_at_a_time_and_its_end_is_told() {
    let Some(h) = Helper::start("one", true) else {
        return;
    };
    h.install().unwrap();
    assert!(installer::progress(&h.client).unwrap().phase.running());
    assert!(!unused(&h.state, Duration::ZERO));
    refused(h.install(), Reason::Busy);
    refused(installer::remove(&h.client, Driver::RuxoneUs), Reason::Busy);
    let preview = installer::preview(&h.client, Driver::RuxoneUs);
    refused(preview.map(drop), Reason::Busy);
    h.go.send(()).unwrap();
    let end = h.ends();
    assert_eq!(
        (end.phase, end.reason),
        (Phase::Failed, Some(Reason::System))
    );
    installer::remove(&h.client, Driver::RuxoneUs).unwrap();
    assert_eq!(h.ends().phase, Phase::RemoveFailed);
}

#[test]
fn a_slow_preview_holds_nobody_up() {
    let Some(h) = Helper::start("preview", true) else {
        return;
    };
    let client = h.client.clone();
    let first = std::thread::spawn(move || installer::preview(&client, Driver::RuxoneUs));
    while lock(&h.state).looking.is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    // The first one still waits.
    assert_eq!(installer::progress(&h.client).unwrap().phase, Phase::Idle);
    let second = installer::preview(&h.client, Driver::RuxoneUs);
    refused(second.map(drop), Reason::Busy);
    h.go.send(()).unwrap();
    assert_eq!(first.join().unwrap().unwrap().refused, Some(Reason::System));
    assert!(lock(&h.state).looking.is_empty());
}

#[test]
fn nothing_begins_without_the_right() {
    let Some(h) = Helper::start("denied", false) else {
        return;
    };
    refused(h.install(), Reason::Denied);
    refused(installer::remove(&h.client, Driver::Ruxone), Reason::Denied);
    assert!(!busy(&h.state) && lock(&h.state).asked.is_empty());
    let many = vec![String::from("x"); REMOVES_MAX + 1];
    let answer = installer::install(&h.client, Driver::Ruxone, false, false, &many);
    refused(answer, Reason::Changed);
    // No order waits, whoever asks.
    let resume = h.client.call_method(
        Some(installer::NAME),
        installer::PATH,
        Some(installer::INTERFACE),
        "Resume",
        &(),
    );
    assert!(resume.is_err() && !busy(&h.state));
}
