// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared core of the ruxone apps (`ruxonectl`, TUI, GUI, `ruxone-notify`):
//! a blocking client for the D-Bus interface `org.ruxone.Manager1`
//! (spec: ruxone-us `docs/dbus.md`), the view model it fills, events
//! derived from consecutive reads, controller lookup by name or ID, and the
//! wording every app shows.

pub mod buttons;
mod client;
pub mod deadzone;
pub mod desktop;
pub mod diagnostics;
pub mod driver_state;
pub mod edits;
mod error;
pub mod events;
pub mod follow;
pub mod guide;
pub mod idle;
#[cfg(feature = "input")]
pub mod input;
pub mod installation;
pub mod installer;
pub mod known_firmware;
pub mod model;
pub mod pairing;
#[cfg(feature = "input")]
pub mod pose;
pub mod preview;
pub mod resolve;
pub mod setup;
pub mod tuning;
pub mod wording;

pub use client::{Bus, Client, GuideLight, GuideLightSetting, Watcher};
pub use deadzone::{RestStep, Suggestion};
pub use error::ClientError;
pub use events::Event;
pub use follow::Link;
pub use model::{Controller, Pads, Receiver, Status};
pub use preview::{Live, LiveSource, LiveView, PreviewState, RawInput, Stick, StickPreview};
pub use ruxone_ipc::features;
pub use ruxone_ipc::tuning::{DEFAULT_PROFILE, MAX_PROFILES};
pub use ruxone_ipc::{ControllerState, NAME_MAX_CHARS, ReceiverState, exit, pairing_seconds};
pub use tuning::{Curve, Setting, TuneValue, Tuning};
