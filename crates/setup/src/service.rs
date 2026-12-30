// SPDX-License-Identifier: GPL-2.0-or-later
//! `org.ruxone.Setup1`: who may ask, one job at a time, and what the apps
//! see of it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ruxone_client::installer::{ERROR, Phase, Progress, Reason, error_word};
use ruxone_client::setup::Driver;
use zbus::Connection;
use zbus::message::Header;
use zbus::zvariant::Value;

use crate::job::Job;
use crate::machine::Machine;
use crate::store::{Order, Store};

/// The actions that polkit asks about.
const INSTALL: &str = "org.ruxone.setup.install";
const REMOVE: &str = "org.ruxone.setup.remove";
/// Longer lists cannot come from the app.
const REMOVES_MAX: usize = 32;

pub struct State {
    progress: Progress,
    running: bool,
    /// Users with an open password question.
    asked: HashSet<u32>,
    /// Users whose preview is being made.
    looking: HashSet<u32>,
    used: Instant,
}

pub struct Setup {
    machine: Arc<dyn Machine>,
    state: Arc<Mutex<State>>,
    /// Tests have no polkit.
    allow: Option<bool>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An error with a name of its own for each reason.
#[derive(Debug)]
pub struct Refusal(Reason);

impl zbus::DBusError for Refusal {
    fn create_reply(&self, call: &Header<'_>) -> zbus::Result<zbus::Message> {
        zbus::Message::error(call, self.name())?.build(&(self.0.text(),))
    }

    fn name(&self) -> zbus::names::ErrorName<'_> {
        let name = format!("{ERROR}.{}", error_word(self.0));
        zbus::names::ErrorName::from_string_unchecked(name)
    }

    fn description(&self) -> Option<&str> {
        Some(self.0.text())
    }
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        Self(reason)
    }
}

/// Gives the user's turn back however the call ends.
struct Turn {
    state: Arc<Mutex<State>>,
    of: fn(&mut State) -> &mut HashSet<u32>,
    user: u32,
}

impl Turn {
    /// One at a time for each user, and none while a job runs.
    fn take(
        state: &Arc<Mutex<State>>,
        of: fn(&mut State) -> &mut HashSet<u32>,
        user: u32,
    ) -> Result<Self, Refusal> {
        let mut now = lock(state);
        now.used = Instant::now();
        if now.running || !of(&mut now).insert(user) {
            return Err(Reason::Busy.into());
        }
        drop(now);
        let state = Arc::clone(state);
        Ok(Self { state, of, user })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        state.used = Instant::now();
        (self.of)(&mut state).remove(&self.user);
    }
}

impl Setup {
    pub fn new(machine: Arc<dyn Machine>, allow: Option<bool>) -> Self {
        let store = Store::new(machine.root());
        let progress = store.last();
        if progress.reason == Some(Reason::Interrupted) {
            // Told until the next start, not for ever.
            store.set(&progress);
        }
        let state = State {
            progress,
            running: false,
            asked: HashSet::new(),
            looking: HashSet::new(),
            used: Instant::now(),
        };
        Self {
            machine,
            state: Arc::new(Mutex::new(state)),
            allow,
        }
    }

    pub fn state(&self) -> Arc<Mutex<State>> {
        Arc::clone(&self.state)
    }

    async fn sender(&self, conn: &Connection, header: &Header<'_>) -> Result<u32, Refusal> {
        let sender = header.sender().ok_or(Reason::Denied)?.to_owned();
        let user = async {
            let dbus = zbus::fdo::DBusProxy::new(conn).await?;
            zbus::Result::Ok(dbus.get_connection_unix_user(sender.into()).await?)
        };
        user.await.map_err(|_| Reason::Denied.into())
    }

    /// The administrator's password, each time.
    async fn authorize(
        &self,
        conn: &Connection,
        header: &Header<'_>,
        action: &str,
        driver: Driver,
    ) -> Result<(), Refusal> {
        let user = self.sender(conn, header).await?;
        let _turn = Turn::take(&self.state, |s| &mut s.asked, user)?;
        if let Some(allow) = self.allow {
            return allow.then_some(()).ok_or(Reason::Denied.into());
        }
        let sender = header.sender().ok_or(Reason::Denied)?.as_str();
        let subject = (
            "system-bus-name",
            HashMap::from([("name", Value::from(sender))]),
        );
        let details = HashMap::from([("driver", driver.name())]);
        // 1: may ask the person.
        let body = (subject, action, details, 1u32, "");
        let answer = conn
            .call_method(
                Some("org.freedesktop.PolicyKit1"),
                "/org/freedesktop/PolicyKit1/Authority",
                Some("org.freedesktop.PolicyKit1.Authority"),
                "CheckAuthorization",
                &body,
            )
            .await;
        let allowed = answer.and_then(|m| {
            let (authorized, _, _): (bool, bool, HashMap<String, String>) =
                m.body().deserialize()?;
            Ok(authorized)
        });
        match allowed {
            Ok(true) => Ok(()),
            Ok(false) => Err(Reason::Denied.into()),
            Err(e) => {
                eprintln!("ruxone-setup: polkit: {e}");
                Err(Reason::Denied.into())
            }
        }
    }

    /// Start the work, unless some runs already.
    fn begin(
        &self,
        driver: Driver,
        first: Phase,
        work: impl FnOnce(&Job<'_>) -> Progress + Send + 'static,
    ) -> Result<(), Refusal> {
        {
            let mut state = lock(&self.state);
            if state.running {
                return Err(Reason::Busy.into());
            }
            state.running = true;
            state.progress = Progress {
                phase: first,
                driver: Some(driver),
                reason: None,
            };
        }
        let (machine, state) = (Arc::clone(&self.machine), Arc::clone(&self.state));
        let run = move || {
            let store = Store::new(machine.root());
            let told = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let tell = |driver, phase| {
                    let progress = Progress {
                        phase,
                        driver: Some(driver),
                        reason: None,
                    };
                    store.set(&progress);
                    lock(&state).progress = progress;
                };
                let job = Job {
                    machine: &*machine,
                    tell: &tell,
                };
                let last = work(&job);
                if last.phase != Phase::RestartToUpdate {
                    job.forget_order();
                }
                last
            }));
            let last = told.unwrap_or(Progress {
                phase: if first == Phase::Removing {
                    Phase::RemoveFailed
                } else {
                    Phase::Failed
                },
                driver: Some(driver),
                reason: Some(Reason::Internal),
            });
            eprintln!(
                "ruxone-setup: {} {}",
                last.phase.word(),
                last.reason.map_or("", Reason::word)
            );
            store.set(&last);
            let mut state = lock(&state);
            state.progress = last;
            state.running = false;
            state.used = Instant::now();
        };
        let thread = std::thread::Builder::new().name("job".into()).spawn(run);
        thread.map(drop).map_err(|_| {
            lock(&self.state).running = false;
            Reason::Internal.into()
        })
    }
}

/// Whether a job runs.
pub fn busy(state: &Mutex<State>) -> bool {
    lock(state).running
}

/// Whether nobody has needed the helper for this long.
pub fn unused(state: &Mutex<State>, time: Duration) -> bool {
    let state = lock(state);
    let waits = !state.asked.is_empty() || !state.looking.is_empty();
    !state.running && !waits && state.used.elapsed() > time
}

#[zbus::interface(name = "org.ruxone.Setup1")]
impl Setup {
    /// Phase, driver and reason, each a word or empty.
    async fn progress(&self) -> (String, String, String) {
        let mut state = lock(&self.state);
        state.used = Instant::now();
        let p = &state.progress;
        (
            p.phase.word().to_owned(),
            p.driver.map_or("", Driver::name).to_owned(),
            p.reason.map_or("", Reason::word).to_owned(),
        )
    }

    /// What `Install` would do: the packages that go, whether Microsoft's
    /// terms are needed, whether a Wi-Fi adapter would stop, and why it
    /// cannot be done, or nothing.
    async fn preview(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
        driver: &str,
    ) -> Result<(Vec<String>, bool, bool, String), Refusal> {
        let driver = Driver::parse(driver).ok_or(Reason::Internal)?;
        let user = self.sender(conn, &header).await?;
        let _turn = Turn::take(&self.state, |s| &mut s.looking, user)?;
        // On a thread of its own: everybody asks for the progress meanwhile.
        let machine = Arc::clone(&self.machine);
        let look = move || {
            let job = Job {
                machine: &*machine,
                tell: &|_, _| {},
            };
            job.preview(driver)
        };
        let seen = blocking::unblock(look).await;
        Ok((
            seen.removes,
            seen.needs_terms,
            seen.wifi_in_use,
            seen.refused.map_or("", Reason::word).to_owned(),
        ))
    }

    async fn install(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
        driver: &str,
        terms_accepted: bool,
        wifi_accepted: bool,
        removes: Vec<String>,
    ) -> Result<(), Refusal> {
        let driver = Driver::parse(driver).ok_or(Reason::Internal)?;
        if removes.len() > REMOVES_MAX {
            return Err(Reason::Changed.into());
        }
        self.authorize(conn, &header, INSTALL, driver).await?;
        let order = Order {
            driver,
            terms: terms_accepted,
            wifi: wifi_accepted,
            removes,
        };
        // The job checks everything again.
        self.begin(driver, Phase::Checking, move |job| {
            job.install(&order, false)
        })
    }

    async fn remove(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
        driver: &str,
    ) -> Result<(), Refusal> {
        let driver = Driver::parse(driver).ok_or(Reason::Internal)?;
        self.authorize(conn, &header, REMOVE, driver).await?;
        self.begin(driver, Phase::Removing, move |job| job.remove(driver))
    }

    /// After the restart that installed the updates: the unit calls it.
    async fn resume(
        &self,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), Refusal> {
        if self.sender(conn, &header).await? != 0 {
            return Err(Reason::Denied.into());
        }
        let store = Store::new(self.machine.root());
        let order = store.order().ok_or(Reason::Internal)?;
        self.begin(order.driver, Phase::Checking, move |job| {
            // Once only, whatever comes of it.
            job.forget_order();
            job.install(&order, true)
        })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
