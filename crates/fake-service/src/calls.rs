// SPDX-License-Identifier: GPL-2.0-or-later
//! What apps call on a [`TestBus`](crate::TestBus), as the bus sees it, so
//! also the calls a service refuses.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::MonitoringProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;

/// One method call to an `org.ruxone` interface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Call {
    pub method: String,
    /// The error it was answered with, by D-Bus name.
    pub error: Option<String>,
}

#[derive(Default)]
struct Seen {
    calls: Vec<Call>,
    /// Calls not answered yet: caller and serial, index in `calls`.
    open: HashMap<(String, u32), usize>,
    markers: Vec<String>,
}

const MARKER: &str = "org.ruxone.TestMarker";

/// Listens to a private bus from [`CallLog::start`] on.
pub struct CallLog {
    monitor: Connection,
    caller: Connection,
    seen: Arc<Mutex<Seen>>,
    next: Mutex<u32>,
}

impl CallLog {
    pub fn start(address: &str) -> zbus::Result<Self> {
        let monitor = Builder::address(address)?.build()?;
        let messages = MessageIterator::from(monitor.clone());
        MonitoringProxy::new(&monitor)?.become_monitor(&[], 0)?;
        let seen = Arc::new(Mutex::new(Seen::default()));
        let log = Arc::clone(&seen);
        std::thread::Builder::new()
            .name("call-log".into())
            .spawn(move || {
                for message in messages {
                    let Ok(message) = message else { break };
                    note(&log, &message);
                }
            })
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;
        Ok(Self {
            monitor,
            caller: Builder::address(address)?.build()?,
            seen,
            next: Mutex::new(0),
        })
    }

    /// Every call so far, oldest first. The bus passes messages on in
    /// order, so once it reports a marker sent now, it has reported all
    /// calls from before.
    pub fn calls(&self) -> Vec<Call> {
        let marker = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            *next += 1;
            format!("Marker{next}")
        };
        // The bus has no such method; the call is what counts.
        let _ = self.caller.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some(MARKER),
            marker.as_str(),
            &(),
        );
        let start = Instant::now();
        loop {
            {
                let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
                if seen.markers.contains(&marker) {
                    return seen.calls.clone();
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "the bus monitor does not follow"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The calls that were answered with an error.
    pub fn refused(&self) -> Vec<Call> {
        let mut calls = self.calls();
        calls.retain(|c| c.error.is_some());
        calls
    }

    /// Whether `method` was called.
    pub fn called(&self, method: &str) -> bool {
        self.calls().iter().any(|c| c.method == method)
    }
}

impl Drop for CallLog {
    fn drop(&mut self) {
        // Ends the listener thread.
        let _ = self.monitor.clone().close();
    }
}

fn note(seen: &Mutex<Seen>, message: &zbus::Message) {
    let header = message.header();
    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    let text = |name: Option<&str>| name.unwrap_or_default().to_owned();
    match header.message_type() {
        Type::MethodCall => {
            let interface = text(header.interface().map(|i| i.as_str()));
            let method = text(header.member().map(|m| m.as_str()));
            if interface == MARKER {
                seen.markers.push(method);
            } else if interface.starts_with("org.ruxone.") {
                let caller = text(header.sender().map(|s| s.as_str()));
                let at = seen.calls.len();
                seen.open
                    .insert((caller, header.primary().serial_num().get()), at);
                seen.calls.push(Call {
                    method,
                    error: None,
                });
            }
        }
        kind @ (Type::MethodReturn | Type::Error) => {
            let caller = text(header.destination().map(|d| d.as_str()));
            let Some(serial) = header.reply_serial() else {
                return;
            };
            if let Some(at) = seen.open.remove(&(caller, serial.get()))
                && kind == Type::Error
            {
                seen.calls[at].error = Some(text(header.error_name().map(|e| e.as_str())));
            }
        }
        Type::Signal => {}
    }
}
