// SPDX-License-Identifier: GPL-2.0-or-later
//! The root helper `ruxone-setup` as the apps see it: it says what the test
//! told it, records the calls, and installs nothing.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::interface;

#[derive(Default)]
pub struct Script {
    /// Phase, driver, reason.
    pub progress: (String, String, String),
    /// Packages that go, terms, Wi-Fi, refusal.
    pub preview: (Vec<String>, bool, bool, String),
    pub calls: Vec<String>,
}

struct Helper(Arc<Mutex<Script>>);

pub struct FakeInstaller {
    _conn: Connection,
    script: Arc<Mutex<Script>>,
}

fn lock(script: &Mutex<Script>) -> MutexGuard<'_, Script> {
    script.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeInstaller {
    pub fn start(address: &str) -> zbus::Result<Self> {
        let script = Arc::new(Mutex::new(Script::default()));
        lock(&script).progress.0 = "idle".into();
        let conn = Builder::address(address)?
            .serve_at("/org/ruxone/Setup1", Helper(Arc::clone(&script)))?
            .name("org.ruxone.Setup1")?
            .build()?;
        Ok(Self {
            _conn: conn,
            script,
        })
    }

    pub fn script(&self) -> MutexGuard<'_, Script> {
        lock(&self.script)
    }

    pub fn at(&self, phase: &str, driver: &str, reason: &str) {
        self.script().progress = (phase.into(), driver.into(), reason.into());
    }
}

#[interface(name = "org.ruxone.Setup1")]
impl Helper {
    fn progress(&self) -> (String, String, String) {
        lock(&self.0).progress.clone()
    }

    fn preview(&self, _driver: &str) -> (Vec<String>, bool, bool, String) {
        lock(&self.0).preview.clone()
    }

    fn install(&self, driver: &str, terms: bool, wifi: bool, removes: Vec<String>) {
        let mut script = lock(&self.0);
        let call = format!("install {driver} {terms} {wifi} {}", removes.join(" "));
        script.calls.push(call);
        script.progress = ("checking".into(), driver.into(), String::new());
    }

    fn remove(&self, driver: &str) {
        lock(&self.0).calls.push(format!("remove {driver}"));
    }
}
