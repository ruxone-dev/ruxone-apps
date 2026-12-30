// SPDX-License-Identifier: GPL-2.0-or-later
//! Following the service for as long as an app runs, on a thread: what the
//! terminal app and the desktop app show comes from here.

use std::time::Duration;

use crate::client::Client;
use crate::error::ClientError;
use crate::events::Event;
use crate::model::Status;
use crate::wording;

/// The connection to the driver service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Link {
    Starting,
    Up,
    NoService,
    /// Only `ruxone-pads` runs, and no controller is there.
    NoController,
    UnknownMajor(u32),
    /// The bus itself failed, or the service could not be read.
    Lost(String),
}

impl Link {
    /// After a read that worked, whatever was before: `None` is no service.
    pub fn after_read(status: Option<&Status>) -> Self {
        match status {
            None => Self::NoService,
            Some(s) if s.driver_runs() || !s.without_receiver.is_empty() => Self::Up,
            Some(s) => match &s.driver_problem {
                Some(e) => Self::after_error(e.clone()),
                None => Self::NoController,
            },
        }
    }

    /// No driver service runs, and no controller is there without one.
    pub fn is_without_driver(&self) -> bool {
        matches!(self, Self::NoService | Self::NoController)
    }

    fn after_error(e: ClientError) -> Self {
        match e {
            ClientError::UnknownMajor(n) => Self::UnknownMajor(n),
            ClientError::NoService => Self::NoService,
            other => Self::Lost(other.to_string()),
        }
    }

    /// Title and text of a page in place of the driver's state; `None`
    /// while there is a state to show.
    pub fn problem(&self) -> Option<(String, String)> {
        let (title, text) = match self {
            Self::Up => return None,
            Self::Starting => ("Connecting", "Reading the driver's state…".into()),
            Self::NoService => ("Driver not running", wording::NO_SERVICE_HELP.into()),
            Self::NoController => (
                "No controller connected",
                wording::NO_CONTROLLER_HELP.into(),
            ),
            Self::UnknownMajor(n) => (
                "Update ruxone-apps",
                format!("The driver speaks interface version {n}; this app only knows version 1."),
            ),
            Self::Lost(e) => (
                "No connection",
                format!("The driver service cannot be read: {e}"),
            ),
        };
        Some((title.into(), text))
    }

    /// Why a diagnostics export has no driver state, in fixed words: the
    /// text of an error could carry anything.
    pub fn for_export(&self) -> String {
        match self {
            Self::Lost(_) => "Lost".into(),
            other => format!("{other:?}"),
        }
    }
}

/// What [`follow`] hands over.
#[derive(Debug)]
pub enum Update {
    /// A read, and the events since the one before; none after a new start.
    State(Vec<Event>, Option<Box<Status>>),
    /// No read is possible. It tries again.
    Down(Link),
}

/// Pause before trying again after an error.
const AGAIN: Duration = Duration::from_secs(2);

/// Follow the service until `send` returns false, and reconnect after
/// errors.
pub fn follow(client: Client, send: impl Fn(Update) -> bool + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("ruxone-follow".into())
        .spawn(move || {
            while let Err(e) = follow_once(&client, &send) {
                if !send(Update::Down(Link::after_error(e))) {
                    return;
                }
                std::thread::sleep(AGAIN);
            }
        });
}

/// Until `send` returns false (`Ok`) or following fails.
fn follow_once(client: &Client, send: &impl Fn(Update) -> bool) -> Result<(), ClientError> {
    let mut watcher = client.watch()?;
    let mut events = Vec::new();
    while send(Update::State(
        events,
        watcher.current().cloned().map(Box::new),
    )) {
        events = watcher.next(None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_on_a_cable_needs_no_driver_service() {
        let mut s = Status {
            pads: Some(crate::model::Pads::default()),
            ..Status::default()
        };
        assert_eq!(Link::after_read(Some(&s)), Link::NoController);
        s.without_receiver.push(crate::Controller::default());
        assert_eq!(Link::after_read(Some(&s)), Link::Up);
        s.driver_problem = Some(ClientError::UnknownMajor(2));
        assert_eq!(Link::after_read(Some(&s)), Link::Up);
        s.without_receiver.clear();
        assert_eq!(Link::after_read(Some(&s)), Link::UnknownMajor(2));
        s.driver_problem = None;
        s.owner = ":1.1".into();
        assert_eq!(Link::after_read(Some(&s)), Link::Up);
        assert_eq!(Link::after_read(None), Link::NoService);
    }

    #[test]
    fn each_error_has_its_page() {
        let title = |e| Link::after_error(e).problem().map(|(title, _)| title);
        for (e, told) in [
            (ClientError::NoService, "Driver not running"),
            (ClientError::UnknownMajor(2), "Update ruxone-apps"),
            (ClientError::Failed("x".into()), "No connection"),
        ] {
            assert_eq!(title(e).as_deref(), Some(told));
        }
    }
}
