// SPDX-License-Identifier: GPL-2.0-or-later
//! The root helper `ruxone-setup` as the apps see it: it says what the test
//! told it, records the calls, and installs nothing.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::interface;
use zbus::message::Header;
use zbus::names::ErrorName;

#[derive(Default)]
pub struct Script {
    /// Phase, driver, reason.
    pub progress: (String, String, String),
    /// Packages that go, terms, Wi-Fi, refusal.
    pub preview: (Vec<String>, bool, bool, String),
    /// Refuse to install and to remove, with this reason: `denied` when the
    /// password was not given, `busy` while another installation runs.
    pub refuses: Option<String>,
    /// Those that were refused as well.
    pub calls: Vec<String>,
}

impl Script {
    fn begin(&mut self, call: String, phase: &str, driver: &str) -> Result<(), Refused> {
        self.calls.push(call);
        if let Some(reason) = &self.refuses {
            return Err(Refused(reason.clone()));
        }
        self.progress = (phase.into(), driver.into(), String::new());
        Ok(())
    }
}

/// Named as the helper names it.
#[derive(Debug)]
struct Refused(String);

impl zbus::DBusError for Refused {
    fn create_reply(&self, call: &Header<'_>) -> zbus::Result<zbus::Message> {
        zbus::Message::error(call, self.name())?.build(&("refused",))
    }

    fn name(&self) -> ErrorName<'_> {
        let word = self.0.replace('-', "_");
        ErrorName::from_string_unchecked(format!("org.ruxone.Setup1.Error.{word}"))
    }

    fn description(&self) -> Option<&str> {
        Some("refused")
    }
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

    fn install(
        &self,
        driver: &str,
        terms: bool,
        wifi: bool,
        removes: Vec<String>,
    ) -> Result<(), Refused> {
        let call = format!("install {driver} {terms} {wifi} {}", removes.join(" "));
        lock(&self.0).begin(call, "checking", driver)
    }

    fn remove(&self, driver: &str) -> Result<(), Refused> {
        lock(&self.0).begin(format!("remove {driver}"), "removing", driver)
    }
}
