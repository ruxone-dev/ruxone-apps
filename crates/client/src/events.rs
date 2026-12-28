// SPDX-License-Identifier: GPL-2.0-or-later
//! Events: what changed between two reads of the service. Derived from
//! snapshots ([`diff`]) so every app sees the same events however the bus
//! batched the property signals; only `Paired` comes from the signal itself
//! (it cannot be derived, docs/dbus.md).

use serde::Serialize;

use crate::model::{Controller, Receiver, Status};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    /// The driver service appeared on the bus.
    ServiceStarted {
        backend: String,
        backend_version: String,
    },
    /// The driver service left the bus.
    ServiceStopped,
    /// Receiver state changed (including absent ↔ present, and a
    /// receiver object that went: `absent`).
    ReceiverState {
        /// Which receiver: `receiver0`, `receiver1`, …
        receiver: String,
        state: String,
        previous: String,
        detail: String,
        channel: u16,
    },
    PairingStarted {
        receiver: String,
        /// Microseconds since the Unix epoch.
        ends_at: u64,
    },
    PairingStopped {
        receiver: String,
    },
    ControllerAdded {
        controller: Controller,
    },
    ControllerRemoved {
        controller: Controller,
    },
    ControllerState {
        controller: Controller,
        previous: String,
    },
    /// The stable ID became known (about a second after authentication).
    ControllerIdentified {
        controller: Controller,
    },
    ControllerRenamed {
        controller: Controller,
        previous: String,
    },
    /// A new controller paired (the `Paired` signal of `receiver`).
    Paired {
        receiver: String,
        controller: Controller,
    },
}

/// Events that turn `old` into `new` (`None` = no service). Order: service,
/// receiver, pairing, removed controllers, changed, added.
pub fn diff(old: Option<&Status>, new: Option<&Status>) -> Vec<Event> {
    let mut events = Vec::new();
    match (old, new) {
        (None, None) => {}
        (Some(_), None) => events.push(Event::ServiceStopped),
        (None, Some(new)) => {
            events.push(Event::ServiceStarted {
                backend: new.backend.clone(),
                backend_version: new.backend_version.clone(),
            });
            diff_receivers(&[], &new.receivers, &mut events);
        }
        (Some(old), Some(new)) => diff_receivers(&old.receivers, &new.receivers, &mut events),
    }
    events
}

/// Each receiver against the one with its path; one that went is diffed
/// against an absent receiver with no controllers.
fn diff_receivers(old: &[Receiver], new: &[Receiver], events: &mut Vec<Event>) {
    for now in new {
        diff_receiver(old.iter().find(|r| r.path == now.path), now, events);
    }
    for gone in old.iter().filter(|r| !new.iter().any(|n| n.path == r.path)) {
        let mut absent = gone.clone();
        absent.unplug();
        diff_receiver(Some(gone), &absent, events);
    }
}

fn diff_receiver(old: Option<&Receiver>, new: &Receiver, events: &mut Vec<Event>) {
    let empty = Receiver::default();
    let old = old.unwrap_or(&empty);
    let receiver = new.name().to_owned();
    if old.state != new.state
        || (old.state_detail != new.state_detail && !new.state_detail.is_empty())
    {
        events.push(Event::ReceiverState {
            receiver: receiver.clone(),
            state: new.state.clone(),
            previous: old.state.clone(),
            detail: new.state_detail.clone(),
            channel: new.channel,
        });
    }
    if new.pairing && (!old.pairing || old.pairing_ends_at != new.pairing_ends_at) {
        events.push(Event::PairingStarted {
            receiver,
            ends_at: new.pairing_ends_at,
        });
    } else if old.pairing && !new.pairing {
        events.push(Event::PairingStopped { receiver });
    }
    for gone in old.controllers.iter().filter(|c| !has(new, &c.path)) {
        events.push(Event::ControllerRemoved {
            controller: gone.clone(),
        });
    }
    for now in &new.controllers {
        let Some(before) = old.controllers.iter().find(|c| c.path == now.path) else {
            continue;
        };
        if before.state != now.state {
            events.push(Event::ControllerState {
                controller: now.clone(),
                previous: before.state.clone(),
            });
        }
        if before.id.is_empty() && !now.id.is_empty() {
            events.push(Event::ControllerIdentified {
                controller: now.clone(),
            });
        }
        // A saved name that arrives with the ID is part of identifying it,
        // not a rename.
        if before.name != now.name && !(before.id.is_empty() && before.name.is_empty()) {
            events.push(Event::ControllerRenamed {
                controller: now.clone(),
                previous: before.name.clone(),
            });
        }
    }
    for added in new.controllers.iter().filter(|c| !has(old, &c.path)) {
        events.push(Event::ControllerAdded {
            controller: added.clone(),
        });
    }
}

fn has(receiver: &Receiver, path: &str) -> bool {
    receiver.controllers.iter().any(|c| c.path == path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn pad(n: u64, state: &str) -> Controller {
        Controller {
            path: format!("/org/ruxone/Manager1/controller{n}"),
            state: state.into(),
            model: "Xbox Series X|S controller".into(),
            ..Controller::default()
        }
    }

    fn status(state: &str, controllers: Vec<Controller>) -> Status {
        Status {
            backend: "ruxone-us".into(),
            backend_version: "0.1.0".into(),
            receivers: vec![Receiver {
                path: "/org/ruxone/Manager1/receiver0".into(),
                state: state.into(),
                channel: 165,
                controllers,
                ..Receiver::default()
            }],
            ..Status::default()
        }
    }

    #[test]
    fn service_appears_and_leaves() {
        let s = status("ready", vec![pad(1, "connected")]);
        let ev = diff(None, Some(&s));
        assert!(matches!(ev[0], Event::ServiceStarted { .. }));
        assert!(
            matches!(&ev[1], Event::ReceiverState { state, previous, .. } if state == "ready" && previous.is_empty())
        );
        assert!(matches!(&ev[2], Event::ControllerAdded { .. }));
        assert_eq!(diff(Some(&s), None), vec![Event::ServiceStopped]);
        assert!(diff(Some(&s), Some(&s)).is_empty());
        assert!(diff(None, None).is_empty());
    }

    #[test]
    fn controller_lifecycle() {
        let a = status("ready", vec![pad(1, "connecting")]);
        let mut b = status("ready", vec![pad(1, "connected"), pad(2, "connecting")]);
        let ev = diff(Some(&a), Some(&b));
        assert_eq!(ev.len(), 2);
        assert!(
            matches!(&ev[0], Event::ControllerState { controller, previous } if controller.state == "connected" && previous == "connecting")
        );
        assert!(
            matches!(&ev[1], Event::ControllerAdded { controller } if controller.path.ends_with("controller2"))
        );

        let mut c = b.clone();
        c.receivers[0].controllers[0].id = "ab".repeat(16);
        c.receivers[0].controllers[0].name = "Couch".into();
        let ev = diff(Some(&b), Some(&c));
        // The saved name arrives with the ID: identified, not renamed.
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert!(
            matches!(&ev[0], Event::ControllerIdentified { controller } if controller.name == "Couch")
        );
        let mut d = c.clone();
        d.receivers[0].controllers[0].name = "Desk".into();
        let ev = diff(Some(&c), Some(&d));
        assert!(matches!(&ev[0], Event::ControllerRenamed { previous, .. } if previous == "Couch"));

        b.receivers[0].controllers.remove(0);
        let ev = diff(Some(&c), Some(&b));
        assert!(
            matches!(&ev[0], Event::ControllerRemoved { controller } if controller.name == "Couch")
        );
    }

    #[test]
    fn pairing_window() {
        let a = status("ready", vec![]);
        let mut b = a.clone();
        b.receivers[0].pairing = true;
        b.receivers[0].pairing_ends_at = 10;
        assert_eq!(
            diff(Some(&a), Some(&b)),
            vec![Event::PairingStarted {
                receiver: "receiver0".into(),
                ends_at: 10
            }]
        );
        let mut c = b.clone();
        c.receivers[0].pairing_ends_at = 20; // restarted
        assert_eq!(
            diff(Some(&b), Some(&c)),
            vec![Event::PairingStarted {
                receiver: "receiver0".into(),
                ends_at: 20
            }]
        );
        assert_eq!(
            diff(Some(&c), Some(&a)),
            vec![Event::PairingStopped {
                receiver: "receiver0".into()
            }]
        );
    }

    #[test]
    fn receiver_state_and_json() {
        let a = status("ready", vec![pad(1, "connected")]);
        let b = status("absent", vec![]);
        let ev = diff(Some(&a), Some(&b));
        assert!(
            matches!(&ev[0], Event::ReceiverState { state, previous, .. } if state == "absent" && previous == "ready")
        );
        assert!(matches!(ev[1], Event::ControllerRemoved { .. }));
        let json = serde_json::to_string(&ev[0]).unwrap();
        assert!(
            json.starts_with(
                r#"{"event":"receiver-state","receiver":"receiver0","state":"absent""#
            ),
            "{json}"
        );
        let json = serde_json::to_string(&ev[1]).unwrap();
        assert!(!json.contains("path"), "{json}");
        let json = serde_json::to_string(&a.receivers[0]).unwrap();
        assert!(json.starts_with(r#"{"name":"receiver0","#), "{json}");
        assert!(!json.contains("/org/"), "{json}");
    }

    #[test]
    fn each_receiver_is_diffed_on_its_own() {
        let mut one = status("ready", vec![pad(1, "connected")]);
        let mut second = one.receivers[0].clone();
        second.path = "/org/ruxone/Manager1/receiver1".into();
        second.controllers = vec![pad(2, "connected")];
        second.channel = 36;
        let mut both = one.clone();
        both.receivers.push(second);
        // A second receiver arrives: only its own events.
        let ev = diff(Some(&one), Some(&both));
        assert!(
            matches!(&ev[0], Event::ReceiverState { receiver, state, previous, .. } if receiver == "receiver1" && state == "ready" && previous.is_empty()),
            "{ev:?}"
        );
        assert!(
            matches!(&ev[1], Event::ControllerAdded { controller } if controller.path.ends_with("controller2"))
        );
        assert_eq!(ev.len(), 2);
        // The first is unplugged: receiver0 stays, absent; receiver1 runs on.
        let mut after = both.clone();
        after.receivers[0].state = "absent".into();
        after.receivers[0].controllers.clear();
        let ev = diff(Some(&both), Some(&after));
        assert!(
            matches!(&ev[0], Event::ReceiverState { receiver, state, .. } if receiver == "receiver0" && state == "absent")
        );
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!(after.receiver().map(Receiver::name), Some("receiver1"));
        assert_eq!(after.present_receivers().len(), 1);
        // The second's object goes: removed, with its controllers.
        one.receivers[0].state = "absent".into();
        one.receivers[0].controllers.clear();
        let ev = diff(Some(&after), Some(&one));
        assert!(
            matches!(&ev[0], Event::ReceiverState { receiver, state, previous, .. } if receiver == "receiver1" && state == "absent" && previous == "ready"),
            "{ev:?}"
        );
        assert!(matches!(&ev[1], Event::ControllerRemoved { .. }));
        assert_eq!(one.receiver().map(Receiver::name), Some("receiver0"));
        assert_eq!(both.receiver_named("1").map(|r| r.channel), Some(36));
        assert_eq!(
            both.receiver_named("receiver0").map(|r| r.channel),
            Some(165)
        );
        assert!(both.receiver_named("2").is_none());
    }
}
