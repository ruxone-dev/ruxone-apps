// SPDX-License-Identifier: GPL-2.0-or-later
//! Human wording shared by every app (CLI, TUI, GUI, notifications), so
//! they all say the same thing. English only for now. No addresses,
//! serials or full controller IDs in any text here.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ruxone_ipc::{ControllerState, NAME_MAX_CHARS, ReceiverState, connection, features};

use crate::client::{GuideLight, GuideLightSetting};
use crate::deadzone::{RestStep, Suggestion};
use crate::error::ClientError;
use crate::events::Event;
use crate::known_firmware;
use crate::model::{Controller, Receiver, Status};
use crate::preview::{PreviewState, StickPreview};
use crate::tuning::{Setting, Tuning};

/// Whether the Guide button wakes the PC; `None` when the driver cannot say.
pub fn controller_wake(s: &Status) -> Option<&'static str> {
    match s.controller_wake.as_str() {
        "on" => Some("On (Guide button)"),
        "off" => Some("Off"),
        "unsupported" => Some("Not supported by this driver"),
        _ => None,
    }
}

/// Why the running driver cannot do what `feature` (a word of
/// [`ruxone_ipc::features`]) stands for; `None` when it offers it, or does
/// not say (interface before 1.10). About one controller, ask with
/// [`Status::for_controller`].
pub fn not_offered(s: &Status, feature: &str) -> Option<&'static str> {
    if s.offers(feature) {
        return None;
    }
    if !s.driver_runs() {
        return Some("it needs the Xbox Wireless Adapter and its driver");
    }
    // Without a receiver: another controller here can have it.
    if s.backend == PADS_BACKEND {
        match feature {
            features::TUNING => return Some("this controller cannot be tuned on a cable yet"),
            features::PROFILES => return Some("this controller has no profiles on a cable yet"),
            features::BUTTON_MAP => {
                return Some("the buttons of this controller cannot be remapped on a cable yet");
            }
            features::POWER_OFF => return Some("a controller on a cable cannot be turned off"),
            _ => {}
        }
    }
    Some(match feature {
        features::PAIRING => "this driver cannot pair controllers",
        features::INPUT => "this driver offers no input device",
        features::RUMBLE => "this driver has no rumble test",
        features::RUMBLE_STRENGTH => "this driver cannot change the rumble strength",
        features::TRIGGER_RUMBLE => "this driver cannot play a game's rumble on the triggers",
        features::BATTERY => "this driver does not report the battery",
        features::GUIDE_LED => "this driver cannot set the Guide light",
        features::POWER_OFF => "this driver cannot turn controllers off",
        // Still readable: then it was chosen on the driver's command line.
        features::WAKE if matches!(s.controller_wake.as_str(), "on" | "off") => {
            "it was fixed when the driver was started"
        }
        features::WAKE => "this driver cannot do it",
        features::SERIAL => {
            "this driver reads no serial numbers, so a controller would not be recognised again"
        }
        features::HEADSET => "this driver has no headset sound",
        features::NAMES => "this driver keeps no names",
        features::TUNING => "this driver keeps no tuning",
        features::PROFILES => "this driver keeps no profiles",
        features::BUTTON_MAP => "this driver cannot remap buttons",
        features::PREVIEW => "this driver shows no input before tuning",
        // As for wake; a "never" fixed there cannot be told from a driver
        // that cannot do it.
        features::IDLE_POWER_OFF if s.idle_power_off.is_some_and(|m| m != 0) => {
            "it was fixed when the driver was started"
        }
        features::IDLE_POWER_OFF => {
            "this driver does not switch idle controllers off, or was started that way"
        }
        features::CHATPAD => "this driver cannot let a Chatpad type",
        features::FIRMWARE_INSTALL => "this driver cannot install firmware",
        _ => "this driver does not offer it",
    })
}

/// `Backend` of the service for controllers without a receiver.
const PADS_BACKEND: &str = "ruxone-pads";

/// A reason (`this driver …`) on its own: `This driver …`.
pub fn sentence(why: &str) -> String {
    let mut chars = why.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// Why a setting of this controller cannot be changed, if so.
pub fn no_settings(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    // Without a serial number the ID can stand for the model: see
    // [`shared_settings`].
    let serial = not_offered(s, features::SERIAL).filter(|_| shared_settings(s, c).is_none());
    if serial.is_some() {
        serial
    } else if c.id.is_empty() {
        Some("its ID is not known yet; try again in a second")
    } else if !c.id_stable && c.is_unencrypted() {
        Some("it did not pass authentication, so it would not be recognised again")
    } else if !c.id_stable {
        Some("it reported no serial number, so it would not be recognised again")
    } else {
        None
    }
}

/// For a controller whose stable ID stands for its model, because it gave no
/// serial number that could tell it from others.
pub fn shared_settings(s: &Status, c: &Controller) -> Option<&'static str> {
    let shared = c.is_without_receiver()
        && c.id_stable
        && !c.id.is_empty()
        && !s.for_controller(c).offers(features::SERIAL);
    shared.then_some(
        "It gave no serial number: its name and settings are shared with every controller of \
         its model on a cable.",
    )
}

/// What the first setting of a controller without a receiver does, while it
/// has none.
pub fn first_setting(s: &Status, c: &Controller) -> Option<&'static str> {
    let untouched = c.is_without_receiver()
        && no_tuning(s, c).is_none()
        && c.profiles.len() <= 1
        && c.button_map.is_empty()
        && c.tuning.is_default();
    untouched.then_some(
        "With its first stick, trigger, rumble or button setting it reconnects once. A game that \
         runs may need a restart.",
    )
}

/// How a controller is connected, as lists group them.
pub fn connection(c: &Controller) -> &'static str {
    match c.connection.as_str() {
        "" | connection::RECEIVER => "Receiver",
        connection::CABLE => "Cable",
        connection::BLUETOOTH => "Bluetooth",
        _ => "Other",
    }
}

/// How a controller is connected, as a heading for people.
pub fn connection_heading(c: &Controller) -> &'static str {
    match c.connection.as_str() {
        "" | connection::RECEIVER => "Xbox Wireless Adapter",
        connection::CABLE => "USB cable",
        _ => connection(c),
    }
}

/// How an adapter is named beside others: with the number that `ruxonectl`
/// takes, if there are several.
pub fn adapter_name(s: &Status, r: &Receiver) -> String {
    let name = "Xbox Wireless Adapter";
    if s.receivers.len() > 1 {
        format!("{name} {}", r.name().trim_start_matches("receiver"))
    } else {
        name.into()
    }
}

/// In place of the receiver's state while nobody needs one
/// ([`Status::does_without_receiver`]).
pub const RECEIVER_NOT_NEEDED: &str = "Not needed for the cable";

/// About `ruxone-pads`, while [`crate::Pads::stale`].
pub const PADS_STALE: &str = "It does not answer; this is its last state";

/// Why this controller's sticks and triggers cannot be tuned now; `None`
/// when they can.
pub fn no_tuning(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    if let Some(why) = not_offered(s, features::TUNING) {
        Some(why)
    } else if !c.has_tuning() {
        Some("this driver keeps no tuning (sticks and triggers need ruxone-us)")
    } else {
        no_settings(s, c)
    }
}

/// [`no_tuning`] for one setting: the rumble strength is a feature of its
/// own.
pub fn no_tuning_of(s: &Status, c: &Controller, setting: Setting) -> Option<&'static str> {
    no_tuning(s, c).or_else(|| setting_not_offered(&s.for_controller(c), setting))
}

/// Why the deadzones of this controller cannot be measured, if so.
pub fn no_measuring(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    no_tuning(s, c)
        .or_else(|| not_offered(s, features::PREVIEW))
        .or_else(|| {
            (c.state() != Some(ControllerState::Connected)).then_some("it is not connected yet")
        })
}

/// [`no_measuring`], and what stands in the way of its `preview` now.
pub fn cannot_measure(
    s: &Status,
    c: &Controller,
    preview: Option<&StickPreview>,
) -> Option<String> {
    if let Some(why) = no_measuring(s, c) {
        return Some(why.into());
    }
    match preview.map(StickPreview::state) {
        Some(PreviewState::Live) => None,
        Some(PreviewState::Unsupported(why) | PreviewState::Failed(why)) => Some(why),
        Some(PreviewState::Starting) | None => Some("its live input is not there yet".into()),
    }
}

/// What to do now while the deadzones are measured; `None` for the step:
/// the live input ended.
pub fn rest_text(step: Option<RestStep>) -> String {
    match step {
        None => "The live input of the controller ended. Measure again when it is back.".into(),
        Some(RestStep::Move { left, right }) => {
            let which = match (left, right) {
                (false, true) => "the left stick",
                (true, false) => "the right stick",
                _ => "both sticks",
            };
            format!("Push {which} far out in any direction, then let go.")
        }
        Some(RestStep::LetGo) => {
            "Let go of both sticks. If nobody touches them, one is too worn for a deadzone.".into()
        }
        Some(RestStep::Watching(_)) => "Do not touch the sticks for a few seconds.".into(),
        Some(RestStep::Done(n)) if n.unusual() => {
            "More than usual. If you touched a stick, measure again.".into()
        }
        Some(RestStep::Done(_)) => "Each stick then rests inside its deadzone.".into(),
    }
}

/// "Left stick: 0 % → 8 %", "Right stick: stays at 5 %".
pub fn suggested_deadzones(n: Suggestion, now: &Tuning) -> [String; 2] {
    [
        ("Left stick", Setting::LeftInner, n.left),
        ("Right stick", Setting::RightInner, n.right),
    ]
    .map(|(name, s, new)| match now.get(s).percent() {
        Some(old) if old == new => format!("{name}: stays at {new} %"),
        old => format!("{name}: {} % → {new} %", old.unwrap_or(0)),
    })
}

/// [`not_offered`] for one tuning setting, whatever the controller.
pub fn setting_not_offered(s: &Status, setting: Setting) -> Option<&'static str> {
    not_offered(s, features::TUNING).or_else(|| match setting {
        Setting::Rumble => not_offered(s, features::RUMBLE_STRENGTH),
        _ if s.minor_version() < setting.since() => Some("this driver is too old for it"),
        _ => None,
    })
}

/// Why trigger rumble of this controller cannot be switched, if so.
pub fn no_trigger_rumble(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    if let Some(why) = not_offered(s, features::TRIGGER_RUMBLE) {
        Some(why)
    } else if !c.has_trigger_rumble() {
        Some("this driver cannot do it")
    } else {
        no_settings(s, c)
    }
}

/// What somebody accepts who switches a Chatpad on.
pub const CHATPAD_RISK: &str = "A Chatpad types like a keyboard, for every user of this PC and at the login screen. Somebody nearby who knows this controller's serial number could imitate it and type too. Every PC or console it was connected to can know that number.";

/// Why a Chatpad on this controller cannot be switched on or off, if so.
pub fn no_chatpad(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    if let Some(why) = not_offered(s, features::CHATPAD) {
        Some(why)
    } else if !c.has_chatpad() {
        Some("this driver is too old for it")
    } else {
        no_settings(s, c)
    }
}

/// The toast after a Chatpad was switched.
pub fn chatpad_set(c: &Controller, on: bool) -> String {
    let label = controller_label(c);
    if on {
        format!("Chatpad of {label}: on, it can type")
    } else {
        format!("Chatpad of {label}: off, it cannot type")
    }
}

/// Why this controller's profiles cannot be shown or changed, if so.
pub fn no_profiles(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    not_offered(s, features::PROFILES).or_else(|| no_kept_profiles(s, c))
}

/// Why no button of this controller can change its profile, if so.
pub fn no_profile_button(s: &Status, c: &Controller) -> Option<&'static str> {
    no_profiles(s, c).or_else(|| {
        c.profile_button
            .is_empty()
            .then_some("this driver is too old for it")
    })
}

/// What the profile button does.
pub const PROFILE_BUTTON_HELP: &str = "Hold Guide and press it, also in a game. Games then get Guide a moment later than usual, and not at all when it changes the profile.";

/// Why this controller's buttons cannot be remapped, if so.
pub fn no_button_map(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    not_offered(s, features::BUTTON_MAP).or_else(|| no_kept_profiles(s, c))
}

fn no_kept_profiles(s: &Status, c: &Controller) -> Option<&'static str> {
    no_settings(s, c).or_else(|| {
        c.profiles
            .is_empty()
            .then_some("this driver keeps no profiles")
    })
}

/// Why this controller cannot have a profile `name`, as typed; the driver
/// refuses the same. `old` is the profile's name so far, if it has one.
pub fn no_profile_name(c: &Controller, name: &str, old: Option<&str>) -> Option<&'static str> {
    if name.is_empty() {
        Some("The profile needs a name.")
    } else if Some(name) != old && c.profiles.iter().any(|p| p == name) {
        Some("There is a profile with this name already.")
    } else if name.chars().count() > NAME_MAX_CHARS {
        Some("The name is too long.")
    } else if ruxone_ipc::validate_name(name).is_err() {
        Some("This name cannot be used.")
    } else {
        None
    }
}

/// How a receiver is named to people: `Receiver` for the first
/// (`receiver0`), `Receiver 1` for `receiver1`, …
pub fn receiver_label(name: &str) -> String {
    match name.strip_prefix("receiver") {
        Some(n) if !n.is_empty() && n != "0" => format!("Receiver {n}"),
        _ => "Receiver".into(),
    }
}

/// Short receiver state, as a header or status line shows it.
pub fn receiver_title(receiver: &Receiver) -> &'static str {
    match receiver.state() {
        Some(ReceiverState::Absent) => "No receiver",
        Some(ReceiverState::Starting) => "Receiver starting",
        Some(ReceiverState::Ready) => "Ready",
        Some(ReceiverState::Busy) => "Receiver used by another driver",
        Some(ReceiverState::NoFirmware) => "Firmware needed",
        Some(ReceiverState::NoAccess) => "No access to the receiver",
        Some(ReceiverState::Error) => "Receiver error",
        None => "Unknown receiver state",
    }
}

/// What to do when no driver service is on the bus.
pub const NO_SERVICE_HELP: &str = "The driver runs only while the Xbox Wireless Adapter is \
     plugged in. Plug it in; this page updates by itself.\n\nIf it is plugged in, check that a \
     driver is installed and running: the service is ruxone-us, or ruxoned for the kernel drivers \
     ruxone and ruxone-c. ruxone-us stops while xone has the receiver: unload xone first.";

/// Only `ruxone-pads` runs, and no controller is there.
pub const NO_CONTROLLER_HELP: &str = "Plug a controller in with a USB cable; this page updates by \
     itself.\n\nWithout a cable, a controller needs the Xbox Wireless Adapter and its driver. That \
     driver is not running: it runs only while the adapter is plugged in.";

/// [`NO_SERVICE_HELP`] in one line, for the command line.
pub const NO_SERVICE_HINT: &str = "It runs only while the Xbox Wireless Adapter is plugged in. If \
     it is, check that a driver is installed: systemctl status ruxone-us ruxoned";

/// The command a help text shows between backticks, to copy it.
pub fn command_in(text: &str) -> Option<&str> {
    text.split('`').nth(1).filter(|c| c.starts_with("sudo "))
}

/// Help for a receiver held by something else. The service names a kernel
/// driver as `receiver bound to NAME` (its name on the USB bus); a command
/// is shown only for a driver known here. Replugging can load xone and
/// mt76x2u again, so their text also says how to keep them away.
fn busy_help(detail: &str) -> String {
    let (holder, command, blacklist) = match detail.strip_prefix("receiver bound to ") {
        Some("xone-dongle") => ("xone", "sudo modprobe -r xone_dongle", Some("xone_dongle")),
        Some("mt76x2u") => ("mt76x2u", "sudo modprobe -r mt76x2u", Some("mt76x2u")),
        // Often loaded with insmod, where `modprobe -r` finds no module.
        Some("ruxone") => ("ruxone", "sudo rmmod ruxone", None),
        Some("ruxone_c") => ("ruxone-c", "sudo rmmod ruxone_c", None),
        _ => {
            return "Another driver or program is using the receiver. The driver takes over as \
                    soon as it is free: unload or stop the other one, then replug the receiver."
                .to_owned();
        }
    };
    let after = blacklist.map_or_else(String::new, |module| {
        format!(" If {holder} comes back, blacklist {module} and unload it again.")
    });
    format!(
        "Another driver ({holder}) is using the receiver. The driver takes over as soon as it \
         is free: unload the other driver with `{command}`, then replug the receiver.{after}"
    )
}

/// What the user can do about a blocking state; `None` when nothing is
/// needed. Commands are shown, never run by an app.
pub fn receiver_help(receiver: &Receiver) -> Option<String> {
    let text = match receiver.state()? {
        ReceiverState::Absent => {
            "Plug in the Xbox Wireless Adapter. The driver picks it up by itself.".to_owned()
        }
        ReceiverState::Starting | ReceiverState::Ready => return None,
        ReceiverState::Busy => busy_help(&receiver.state_detail),
        ReceiverState::NoFirmware => "The receiver needs Microsoft's firmware, which ruxone \
             cannot ship. Download it with the driver's firmware fetcher (it shows \
             Microsoft's terms first); the driver retries by itself."
            .to_owned(),
        ReceiverState::NoAccess => "The driver may not open the receiver. Check that the \
             driver's udev rule is installed, then replug the receiver."
            .to_owned(),
        ReceiverState::Error => {
            "The receiver did not start. The driver retries by itself; if it keeps failing, \
             replug the receiver."
                .to_owned()
        }
    };
    // The text about a known driver names it already.
    let said = receiver.state() == Some(ReceiverState::Busy) && command_in(&text).is_some();
    Some(if receiver.state_detail.is_empty() || said {
        text
    } else {
        format!("{text} ({})", receiver.state_detail)
    })
}

/// What the driver adds about a receiver that is ready, as a sentence.
/// Nothing is blocked by it, so [`receiver_help`] leaves it out.
pub fn receiver_note(receiver: &Receiver) -> Option<String> {
    let detail = receiver.state_detail.trim_end_matches('.');
    (receiver.is_ready() && !detail.is_empty()).then(|| format!("{}.", sentence(detail)))
}

/// Where Microsoft's terms are; the same page the driver's fetcher names.
pub const FIRMWARE_TERMS: &str = "https://www.microsoft.com/en-us/legal/terms-of-use";

/// What the person agrees to with the box in the firmware dialog.
pub const FIRMWARE_ACCEPT: &str = "I have read and accept the Microsoft Terms of Use";

/// Before the download: what happens, and what happens without it.
pub const FIRMWARE_QUESTION: &str = "The Xbox Wireless Adapter needs firmware from Microsoft to \
     connect controllers. The driver can download it from Microsoft, check it and install it on \
     this computer. You will be asked for an administrator password.\n\nOpen Microsoft's terms below \
     first, then you can accept them.\n\nYou can also do this later. The driver stays installed.";

/// In place of [`receiver_help`] where the app offers the download.
pub const FIRMWARE_OFFER: &str = "The receiver needs firmware from Microsoft, which ruxone cannot \
     ship. You can download it here.";

/// [`FIRMWARE_OFFER`] with what the driver found, which can also be a wrong
/// or unreadable file.
pub fn firmware_offer(receiver: &Receiver) -> String {
    if receiver.state_detail.is_empty() {
        FIRMWARE_OFFER.to_owned()
    } else {
        format!("{FIRMWARE_OFFER} ({})", receiver.state_detail)
    }
}

pub const FIRMWARE_RUNNING: &str = "Downloading and installing the firmware. You may be asked for \
     an administrator password first.";
pub const FIRMWARE_INSTALLED: &str =
    "The firmware is installed. The receiver starts within a few seconds.";

/// What the diagnostics export is.
pub const DIAGNOSTICS_HELP: &str = "A text file for bug reports, without MAC addresses, serial numbers, controller IDs or the names you gave";

/// Whether this service can install the firmware `receiver` waits for. A
/// service without the feature list cannot.
pub fn can_install_firmware(s: &Status, receiver: &Receiver) -> bool {
    receiver.state() == Some(ReceiverState::NoFirmware)
        && s.features
            .as_ref()
            .is_some_and(|f| f.iter().any(|f| f == features::FIRMWARE_INSTALL))
}

/// Why the firmware was not installed, as sentences.
pub fn firmware_failed(e: &ClientError) -> String {
    match e {
        // polkit's answer to a wrong password or a closed password dialog.
        ClientError::NotAuthorized(m) if m.starts_with("not authorized") => {
            "No administrator password was given. Nothing was downloaded.".into()
        }
        // The general text names ruxonectl, which has no command for this.
        ClientError::NotAuthorized(_) => "Your desktop cannot ask for an administrator password. \
             Run the driver's firmware fetcher in a terminal instead; for ruxone-us: \
             sudo ruxone-us-fetch-firmware. It names Microsoft's terms first."
            .into(),
        e => format!("{}.", sentence(&e.to_string())),
    }
}

/// One line about the receiver: state, IDs and channel when ready.
pub fn receiver_line(receiver: &Receiver) -> String {
    let mut line = receiver_title(receiver).to_owned();
    if receiver.product_id != 0 {
        line.push_str(&format!(
            " · {:04x}:{:04x}",
            receiver.vendor_id, receiver.product_id
        ));
    }
    if receiver.is_ready() && receiver.channel != 0 {
        line.push_str(&format!(" · channel {}", receiver.channel));
    }
    line
}

/// The pairing state with seconds left (`now` in µs since the epoch).
pub fn pairing_text(receiver: &Receiver, now_us: u64) -> String {
    if !receiver.pairing {
        return "off".into();
    }
    match seconds_left(receiver.pairing_ends_at, now_us) {
        Some(s) => format!("on, {s} s left"),
        None => "on".into(),
    }
}

/// Whole seconds until `ends_at` (µs since the epoch), rounded up.
pub fn seconds_left(ends_at_us: u64, now_us: u64) -> Option<u64> {
    (ends_at_us != 0).then(|| ends_at_us.saturating_sub(now_us).div_ceil(1_000_000))
}

/// How a sentence names a controller: its name, or its model when it has
/// none. Just "Controller" while it is being identified, because it may
/// have a name that is not known yet.
pub fn controller_label(c: &Controller) -> String {
    if c.name.is_empty() && c.is_identifying() {
        "Controller".into()
    } else {
        controller_name_or_model(c)
    }
}

/// As [`controller_label`], for titles and lists: a controller that is
/// being identified says so.
pub fn controller_title(c: &Controller) -> String {
    if c.name.is_empty() && c.is_identifying() {
        IDENTIFYING.into()
    } else {
        controller_name_or_model(c)
    }
}

/// In place of the name while the controller's ID is not known yet.
pub const IDENTIFYING: &str = "Identifying…";

/// The name, or the model when no name is known, also while the controller
/// is being identified: for one that was just paired, where the kind of
/// controller is what the user wants to see.
pub fn controller_name_or_model(c: &Controller) -> String {
    if !c.name.is_empty() {
        c.name.clone()
    } else if !c.model.is_empty() {
        c.model.clone()
    } else {
        "New controller".into()
    }
}

/// The model without the word "controller" ("Xbox Series X|S", "Xbox One").
pub fn controller_short_model(c: &Controller) -> &str {
    c.model.trim_end_matches(" controller")
}

/// As [`controller_title`], with the model shortened for lists.
pub fn controller_short_title(c: &Controller) -> String {
    if c.name.is_empty() && !c.model.is_empty() && !c.is_identifying() {
        controller_short_model(c).to_owned()
    } else {
        controller_title(c)
    }
}

pub fn controller_state(c: &Controller) -> &'static str {
    match c.state() {
        Some(ControllerState::Connecting) => "Connecting",
        Some(ControllerState::Authenticating) => "Authenticating",
        Some(ControllerState::Connected) => "Connected",
        Some(ControllerState::Failed) => "Failed",
        None => "Unknown",
    }
}

/// For a controller in use without authentication.
pub const NOT_ENCRYPTED: &str =
    "Works, but the link is not encrypted. Someone nearby could send input in its name.";

/// Longer explanation for states that need one.
pub fn controller_help(c: &Controller) -> Option<&'static str> {
    match c.state()? {
        ControllerState::Failed => Some(
            "The controller could not be authenticated. Turn it off and on again; \
             if it keeps failing, pair it again.",
        ),
        ControllerState::Connecting => Some("Waiting for the controller to introduce itself."),
        ControllerState::Connected if c.is_unencrypted() => Some(NOT_ENCRYPTED),
        _ => None,
    }
}

/// The versions a controller reported on one line: `Firmware 5.23.6.0 ·
/// hardware 5.1.0.0`, only the first with an older service; `None` before
/// they are known.
pub fn versions(c: &Controller) -> Option<String> {
    let firmware = c.firmware();
    match (firmware.is_empty(), c.hardware_version.is_empty()) {
        (true, true) => None,
        (false, true) => Some(format!("Firmware {firmware}")),
        (true, false) => Some(format!("Hardware {}", c.hardware_version)),
        (false, false) => Some(format!(
            "Firmware {firmware} · hardware {}",
            c.hardware_version
        )),
    }
}

/// That a newer firmware is known, and who can install it: never this app.
/// `None` says nothing about being up to date.
pub fn newer_firmware(c: &Controller) -> Option<String> {
    known_firmware::newer(c).map(|known| {
        format!(
            "Newer version known: {}. Update it with Microsoft's Xbox Accessories app or an \
             Xbox console.",
            known.text()
        )
    })
}

/// Battery text for drivers that publish a known battery type.
pub fn battery_status(controller: &Controller) -> Option<String> {
    match battery_value(controller).as_str() {
        "unknown" => None,
        "none" => Some("No battery".into()),
        value => Some(format!("Battery {value}")),
    }
}

/// The battery as a value next to a "Battery" label: `high`, `low
/// (charging)`, `none`, or `unknown` before a report or when the type is unknown.
pub fn battery_value(controller: &Controller) -> String {
    let level = match controller.battery_level.as_str() {
        // No driver reports it yet; the lowest today is low.
        "critical" => "critical",
        "low" => "low",
        "normal" => "normal",
        "high" => "high",
        "full" => "full",
        _ => "unknown",
    };
    if controller.battery_type == "none" {
        return "none".into();
    }
    if controller.battery_type.is_empty() || controller.battery_type == "unknown" {
        return "unknown".into();
    }
    match controller.charging_state.as_str() {
        "charging" => format!("{level} (charging)"),
        "error" => format!("{level} (charge error)"),
        _ => level.into(),
    }
}

/// How urgent the battery of a controller is.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum BatteryAlarm {
    Low,
    Critical,
}

/// The battery needs attention: a known one that is low and not charging.
pub fn battery_alarm(c: &Controller) -> Option<BatteryAlarm> {
    if matches!(c.battery_type.as_str(), "" | "unknown" | "none") || c.charging_state == "charging"
    {
        return None;
    }
    match c.battery_level.as_str() {
        "low" => Some(BatteryAlarm::Low),
        "critical" => Some(BatteryAlarm::Critical),
        _ => None,
    }
}

/// Notification title and text for [`battery_alarm`].
pub fn battery_notice(c: &Controller, alarm: BatteryAlarm) -> (String, &'static str) {
    let rechargeable = c.battery_type == "rechargeable";
    let (level, text) = match (alarm, rechargeable) {
        (BatteryAlarm::Low, true) => ("low", "Charge it soon."),
        (BatteryAlarm::Low, false) => ("low", "Change the batteries soon."),
        (BatteryAlarm::Critical, true) => (
            "almost empty",
            "The controller may switch off soon. Charge it now.",
        ),
        (BatteryAlarm::Critical, false) => (
            "almost empty",
            "The controller may switch off soon. Change the batteries now.",
        ),
    };
    (
        format!("{}: battery {level}", controller_name_or_model(c)),
        text,
    )
}

/// What to do when changing the wake setting was not allowed.
/// Short enough for one line of an 80-column terminal, and true whether
/// polkit could not ask or the user cancelled the prompt.
pub fn wake_not_authorized(on: bool) -> String {
    let set = if on { "on" } else { "off" };
    format!("needs an administrator; run: sudo ruxonectl wake {set}")
}

/// [`controller_wake`] for narrow places (the TUI's receiver box).
pub fn controller_wake_short(s: &Status) -> Option<&'static str> {
    match s.controller_wake.as_str() {
        "unsupported" => Some("Not supported"),
        _ => controller_wake(s),
    }
}

/// Why the wake setting cannot be changed, if so.
pub fn no_wake_setting(s: &Status) -> Option<&'static str> {
    match s.controller_wake.as_str() {
        "on" | "off" => not_offered(s, features::WAKE),
        "unsupported" => Some("this driver cannot do it"),
        _ => Some("this driver is too old for it"),
    }
}

/// "After 15 min" or "Never": when an idle controller is switched off.
pub fn idle_time(minutes: u32) -> String {
    if minutes == 0 {
        "Never".into()
    } else {
        format!("After {}", minutes_text(minutes))
    }
}

fn minutes_text(minutes: u32) -> String {
    duration_text(Duration::from_secs(u64::from(minutes) * 60))
}

/// When the driver switches idle controllers off; `None` when it is too
/// old to say. A "never" that nobody chose here says so.
pub fn idle_power_off(s: &Status) -> Option<String> {
    let minutes = s.idle_power_off?;
    Some(if minutes == 0 && no_idle_setting(s).is_some() {
        "Never (fixed)".into()
    } else {
        idle_time(minutes)
    })
}

/// Why the idle time cannot be changed, if so.
pub fn no_idle_setting(s: &Status) -> Option<&'static str> {
    if s.idle_power_off.is_none() {
        Some("this driver is too old for it")
    } else {
        not_offered(s, features::IDLE_POWER_OFF)
    }
}

/// The idle time as a sentence, also the toast after it was changed.
pub fn idle_set(minutes: u32) -> String {
    if minutes == 0 {
        "Idle controllers: never switched off".into()
    } else {
        format!(
            "Idle controllers: switched off after {}",
            minutes_text(minutes)
        )
    }
}

/// As [`wake_not_authorized`], for the idle time.
pub fn idle_not_authorized(minutes: u32) -> String {
    format!("needs an administrator; run: sudo ruxonectl idle {minutes}")
}

/// Why the Guide light of this controller cannot be set, if so.
pub fn no_guide_light(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    if let Some(why) = not_offered(s, features::GUIDE_LED) {
        Some(why)
    } else if !s.has_guide_light() {
        Some("this driver is too old for it")
    } else if c.state() != Some(ControllerState::Connected) {
        Some("the controller is not connected yet")
    } else {
        None
    }
}

/// Why the running driver cannot show which controller is which, whatever
/// the controller; `None` when it can.
pub fn identify_not_offered(s: &Status) -> Option<&'static str> {
    if !s.offers(features::RUMBLE) && !s.offers(features::GUIDE_LED) {
        Some("this driver can neither rumble a controller nor blink its light")
    } else if s.minor_version() < 11 {
        Some("this driver is too old for it")
    } else {
        None
    }
}

/// Why this controller cannot be asked to show itself, if so.
pub fn no_identify(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    identify_not_offered(s).or_else(|| {
        (c.state() != Some(ControllerState::Connected))
            .then_some("the controller is not connected yet")
    })
}

/// Toast after a controller was asked to show itself.
pub fn identify_started(s: &Status, c: &Controller) -> String {
    let s = &s.for_controller(c);
    let what = match (s.offers(features::RUMBLE), s.offers(features::GUIDE_LED)) {
        (true, false) => "rumbles",
        (false, true) => "blinks",
        _ => "rumbles and blinks",
    };
    format!("{} {what} now", controller_label(c))
}

/// How long a Guide light that is set now lasts (interface 1.8 keeps it for
/// a controller that is recognised again).
pub fn guide_light_lasts(s: &Status, c: &Controller) -> &'static str {
    let s = &s.for_controller(c);
    if s.minor_version() >= 8 && no_settings(s, c).is_none() {
        "Kept for this controller"
    } else {
        "Until the controller reconnects"
    }
}

/// A Guide light in words: `steady, brightness 5 of 9`.
pub fn guide_light(s: GuideLightSetting) -> String {
    match s.light {
        GuideLight::Off => "off".into(),
        GuideLight::Steady => format!("steady, {}", brightness_text(s)),
        GuideLight::Blinking => format!("blinking, {}", brightness_text(s)),
    }
}

/// `brightness 5 of 9`.
pub fn brightness_text(s: GuideLightSetting) -> String {
    format!("brightness {} of {}", s.level, GuideLightSetting::levels())
}

/// Toast after the Guide light was set.
pub fn guide_light_set(c: &Controller, light: GuideLightSetting) -> String {
    format!(
        "Guide light of {}: {}",
        controller_label(c),
        guide_light(light)
    )
}

/// Toast after the wake setting was changed.
pub fn wake_set(on: bool) -> String {
    format!(
        "Wake with the Guide button: {}",
        if on { "on" } else { "off" }
    )
}

/// "12 min", "3 h 5 min", "40 s": how long since `since` (µs since epoch).
pub fn duration_since(since_us: u64, now_us: u64) -> String {
    if since_us == 0 {
        return String::new();
    }
    duration_text(Duration::from_micros(now_us.saturating_sub(since_us)))
}

pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => {
            let (h, m) = (s / 3600, (s % 3600) / 60);
            if m == 0 {
                format!("{h} h")
            } else {
                format!("{h} h {m} min")
            }
        }
    }
}

/// Microseconds since the Unix epoch now.
pub fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// One line per event, for `watch`, toasts and notifications.
pub fn event_text(event: &Event) -> String {
    match event {
        Event::ServiceStarted {
            backend,
            backend_version,
        } => format!("Driver service started ({backend} {backend_version})"),
        Event::ServiceStopped => "Driver service stopped".into(),
        Event::PadsStarted {
            backend,
            backend_version,
        } => format!("Service for controllers on a cable started ({backend} {backend_version})"),
        Event::PadsStopped => {
            "Service for controllers on a cable stopped: they go on without their settings".into()
        }
        Event::ReceiverState {
            receiver,
            state,
            previous,
            detail,
            channel,
        } => {
            let label = receiver_label(receiver);
            let r = Receiver {
                state: state.clone(),
                state_detail: detail.clone(),
                channel: *channel,
                ..Receiver::default()
            };
            match r.state() {
                Some(ReceiverState::Ready) if *channel != 0 => {
                    let ready = format!("{label} ready on channel {channel}");
                    // Ready, and the driver still has a warning.
                    match detail.trim_end_matches('.') {
                        "" => ready,
                        warning => format!("{ready}, but {warning}"),
                    }
                }
                Some(ReceiverState::Absent) if !previous.is_empty() => format!("{label} removed"),
                _ if label == "Receiver" => receiver_title(&r).to_owned(),
                _ => format!("{label}: {}", receiver_title(&r)),
            }
        }
        Event::PairingStarted { .. } => {
            "Pairing on: press the pair button on the controller".into()
        }
        Event::PairingStopped { .. } => "Pairing off".into(),
        Event::ControllerAdded { controller } => {
            let label = controller_label(controller);
            match controller.state() {
                Some(ControllerState::Connected) if controller.is_without_receiver() => {
                    format!(
                        "{label} connected ({})",
                        connection(controller).to_lowercase()
                    )
                }
                Some(ControllerState::Connected) => format!("{label} connected"),
                Some(ControllerState::Failed) => format!("{label}: authentication failed"),
                _ => format!("{label} connecting"),
            }
        }
        Event::ControllerRemoved { controller } => {
            format!("{} disconnected", controller_label(controller))
        }
        Event::ControllerState { controller, .. } => match controller.state() {
            Some(ControllerState::Connected) => {
                format!("{} connected", controller_label(controller))
            }
            Some(ControllerState::Failed) => {
                format!("{}: authentication failed", controller_label(controller))
            }
            _ => format!(
                "{}: {}",
                controller_label(controller),
                controller_state(controller).to_lowercase()
            ),
        },
        Event::ControllerIdentified { controller } => {
            if controller.name.is_empty() {
                format!("{} identified", controller_label(controller))
            } else {
                format!("{} recognised as \"{}\"", controller.model, controller.name)
            }
        }
        Event::ControllerRenamed {
            controller,
            previous,
        } => {
            if controller.name.is_empty() {
                format!("\"{previous}\" is now unnamed")
            } else if previous.is_empty() {
                format!("Controller named \"{}\"", controller.name)
            } else {
                format!("\"{previous}\" renamed to \"{}\"", controller.name)
            }
        }
        Event::Paired { controller, .. } => {
            format!("{} paired", controller_name_or_model(controller))
        }
    }
}

/// The GUI's live picture group: title and description.
pub fn live_group_title(source: &crate::LiveSource) -> &'static str {
    match source {
        crate::LiveSource::Preview | crate::LiveSource::InputDevice => "Sticks, live",
        crate::LiveSource::Starting | crate::LiveSource::Unavailable(_) => "Sticks",
    }
}

pub const LIVE_GROUP_HELP: &str = "Move the sticks to see the settings below at work";
pub const LIVE_PICTURE_NAME: &str = "Live stick preview";
/// The live picture's parts: stick and trigger of each side.
pub const LIVE_SIDES: [(&str, &str); 2] = [
    ("Left stick", "Left trigger"),
    ("Right stick", "Right trigger"),
];

/// A stick position as the design writes it: `+0.12`, `−0.40`.
pub fn signed(v: f64) -> String {
    format!("{}{:.2}", if v < 0.0 { '−' } else { '+' }, v.abs())
}

/// `○ raw x +0.41 y −0.42` (before tuning) or `● out …` (as games get it).
pub fn live_stick_reading(raw: bool, (x, y): (f64, f64)) -> String {
    let (mark, what) = if raw { ('○', "raw") } else { ('●', "out") };
    format!("{mark} {what} x {} y {}", signed(x), signed(y))
}

/// `○ raw  42 %` or `● out  30 %` for a trigger pull (0 … 1).
pub fn live_trigger_reading(raw: bool, pull: f64) -> String {
    let (mark, what) = if raw { ('○', "raw") } else { ('●', "out") };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pct = (pull.clamp(0.0, 1.0) * 100.0).round() as u8;
    format!("{mark} {what} {pct:>3} %")
}

/// The Tune view's live picture: its title and the line under it.
pub fn live_title(source: &crate::LiveSource) -> &'static str {
    match source {
        crate::LiveSource::Preview | crate::LiveSource::InputDevice => "live",
        crate::LiveSource::Starting | crate::LiveSource::Unavailable(_) => "not live",
    }
}

pub fn live_note(source: &crate::LiveSource) -> String {
    match source {
        crate::LiveSource::Preview => "○ as pushed, ● as games get it.".into(),
        crate::LiveSource::InputDevice => {
            "● as games get it; this driver shows no input before tuning.".into()
        }
        crate::LiveSource::Starting => "Waiting for the controller…".into(),
        crate::LiveSource::Unavailable(why) => format!("No live input: {why}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration_text(Duration::from_secs(5)), "5 s");
        assert_eq!(duration_text(Duration::from_secs(125)), "2 min");
        assert_eq!(duration_text(Duration::from_secs(3600)), "1 h");
        assert_eq!(duration_text(Duration::from_secs(3600 + 300)), "1 h 5 min");
        assert_eq!(duration_since(0, 5), "");
        assert_eq!(seconds_left(10_500_000, 1_000_000), Some(10));
        assert_eq!(seconds_left(1, 5), Some(0));
        assert_eq!(seconds_left(0, 5), None);
    }

    #[test]
    fn receiver_wording() {
        let mut r = Receiver {
            state: "ready".into(),
            vendor_id: 0x045e,
            product_id: 0x02fe,
            channel: 165,
            ..Receiver::default()
        };
        assert_eq!(receiver_line(&r), "Ready · 045e:02fe · channel 165");
        assert!(receiver_help(&r).is_none());
        r.state = "melting".into();
        assert_eq!(receiver_title(&r), "Unknown receiver state");
        assert!(receiver_help(&r).is_none());
        r.state = "ready".into();
        r.pairing = true;
        r.pairing_ends_at = 30_000_000;
        assert_eq!(pairing_text(&r, 0), "on, 30 s left");
    }

    #[test]
    fn busy_help_names_the_holder() {
        let help = |detail: &str| {
            receiver_help(&Receiver {
                state: "busy".into(),
                state_detail: detail.into(),
                ..Receiver::default()
            })
            .unwrap_or_default()
        };
        for (driver, name, command, blacklist) in [
            (
                "xone-dongle",
                "(xone)",
                "`sudo modprobe -r xone_dongle`",
                "blacklist xone_dongle",
            ),
            (
                "mt76x2u",
                "(mt76x2u)",
                "`sudo modprobe -r mt76x2u`",
                "blacklist mt76x2u",
            ),
            ("ruxone", "(ruxone)", "`sudo rmmod ruxone`", ""),
            ("ruxone_c", "(ruxone-c)", "`sudo rmmod ruxone_c`", ""),
        ] {
            let text = help(&format!("receiver bound to {driver}"));
            assert!(text.contains(name) && text.contains(command), "{text}");
            assert_eq!(text.matches("sudo").count(), 1, "{text}");
            assert!(text.contains(blacklist), "{text}");
            assert_eq!(text.contains("blacklist"), !blacklist.is_empty(), "{text}");
            assert!(!text.contains("receiver bound to"), "said once: {text}");
            assert_eq!(command_in(&text), Some(command.trim_matches('`')));
        }
        // An unknown or missing name gets no command.
        for detail in [
            "",
            "receiver bound to ",
            "receiver bound to other",
            "another program has the receiver open",
            "another driver (xone, xonedo, mt76x2u) owns the receiver",
        ] {
            let text = help(detail);
            assert!(text.starts_with("Another driver or program"), "{text}");
            for word in ["sudo", "modprobe", "rmmod", "`", "blacklist"] {
                assert!(!text.contains(word), "{detail}: {text}");
            }
            assert!(text.contains(detail), "{text}");
        }
    }

    #[test]
    fn no_service_help_names_both_services() {
        for word in [
            "Plug it in",
            "ruxone-us",
            "ruxoned",
            "xone has the receiver",
        ] {
            assert!(NO_SERVICE_HELP.contains(word), "{word}");
        }
    }

    #[test]
    fn controller_wording() {
        let mut c = Controller {
            state: "connected".into(),
            model: "Xbox One controller".into(),
            id: "ab".repeat(16),
            ..Controller::default()
        };
        assert_eq!(controller_label(&c), "Xbox One controller");
        assert_eq!(controller_title(&c), "Xbox One controller");
        assert_eq!(controller_short_title(&c), "Xbox One");
        c.name = "Couch".into();
        assert_eq!(controller_label(&c), "Couch");
        assert_eq!(controller_title(&c), "Couch");
        assert_eq!(controller_short_title(&c), "Couch");
        let e = Event::ControllerState {
            controller: c.clone(),
            previous: "authenticating".into(),
        };
        assert_eq!(event_text(&e), "Couch connected");
        c.state = "failed".into();
        assert!(controller_help(&c).is_some());
        c.state = "new-thing".into();
        assert_eq!(controller_state(&c), "Unknown");
    }

    #[test]
    fn a_controller_without_an_id_is_not_named_by_its_model() {
        let mut c = Controller {
            model: "Xbox One controller".into(),
            ..Controller::default()
        };
        for state in ["connecting", "authenticating", "connected"] {
            c.state = state.into();
            assert_eq!(controller_label(&c), "Controller", "{state}");
            assert_eq!(controller_title(&c), IDENTIFYING, "{state}");
            assert_eq!(controller_short_title(&c), IDENTIFYING, "{state}");
            let e = Event::ControllerAdded {
                controller: c.clone(),
            };
            assert!(!event_text(&e).contains("Xbox"), "{}", event_text(&e));
        }
        // Just paired: which kind of controller it is.
        let e = Event::Paired {
            receiver: "receiver0".into(),
            controller: c.clone(),
        };
        assert_eq!(event_text(&e), "Xbox One controller paired");
        // An ID for this connection only: no name can follow.
        c.id = "ab".repeat(16);
        assert_eq!(controller_title(&c), "Xbox One controller");
        // Authentication failed: no ID follows, the model stays.
        c.id.clear();
        c.state = "failed".into();
        assert_eq!(controller_label(&c), "Xbox One controller");
        assert_eq!(controller_short_title(&c), "Xbox One");
    }

    #[test]
    fn battery_and_wake_wording() {
        let mut c = Controller::default();
        assert_eq!(battery_value(&c), "unknown");
        assert_eq!(battery_status(&c), None);
        c.battery_type = "none".into();
        assert_eq!(battery_value(&c), "none");
        assert_eq!(battery_status(&c).as_deref(), Some("No battery"));
        c.battery_type = "standard".into();
        c.battery_level = "high".into();
        c.charging_state = "discharging".into();
        assert_eq!(battery_value(&c), "high");
        assert_eq!(battery_status(&c).as_deref(), Some("Battery high"));
        c.battery_level = "odd".into();
        c.charging_state = "charging".into();
        assert_eq!(battery_value(&c), "unknown (charging)");
        assert!(wake_not_authorized(false).ends_with("sudo ruxonectl wake off"));
        assert!(wake_not_authorized(true).len() < 60);
        assert_eq!(
            guide_light(GuideLightSetting::AT_CONNECT),
            "steady, brightness 5 of 9"
        );
        let s = GuideLightSetting::AT_CONNECT;
        assert_eq!(s.brightness(), 20);
        assert_eq!(s.with_light(GuideLight::Off).mode_and_brightness(), (0, 0));
        let off = s.with_light(GuideLight::Off).step(false);
        assert_eq!(off.mode_and_brightness(), (1, 15), "off comes on steady");
        let mut top = s.with_light(GuideLight::Blinking);
        for _ in 0..20 {
            top = top.step(true);
        }
        assert_eq!(top.mode_and_brightness(), (3, 47));
        let mut low = s;
        for _ in 0..20 {
            low = low.step(false);
        }
        assert_eq!(low.brightness(), 1);
        assert_eq!(
            guide_light(low.with_light(GuideLight::Blinking)),
            "blinking, brightness 1 of 9"
        );
        let mut s = Status {
            interface_version: "1.1".into(),
            ..Status::default()
        };
        assert!(!s.has_battery() && !s.has_guide_light());
        s.interface_version = "1.7".into();
        assert!(s.has_battery() && s.has_guide_light());
        s.interface_version = "garbage".into();
        assert_eq!(s.minor_version(), 0);
    }

    #[test]
    fn a_ready_receiver_with_a_warning_says_so() {
        let event = |detail: &str| {
            event_text(&Event::ReceiverState {
                receiver: "receiver0".into(),
                state: "ready".into(),
                previous: "ready".into(),
                detail: detail.into(),
                channel: 165,
            })
        };
        assert_eq!(event(""), "Receiver ready on channel 165");
        assert_eq!(
            event("the radio seems to send no beacons"),
            "Receiver ready on channel 165, but the radio seems to send no beacons"
        );
    }

    #[test]
    fn no_settings_names_the_missing_authentication() {
        let mut c = ready_pad();
        c.id_stable = false;
        let why = |c: &Controller| no_settings(&Status::default(), c).unwrap_or_default();
        assert!(why(&c).contains("no serial number"));
        c.authenticated = Some(false);
        assert!(why(&c).contains("did not pass authentication"));
    }

    #[test]
    fn versions_show_what_there_is() {
        let mut c = Controller::default();
        assert_eq!(versions(&c), None);
        c.firmware_version = "5.23".into();
        assert_eq!(versions(&c).as_deref(), Some("Firmware 5.23"));
        c.firmware_version_full = "5.23.6.0".into();
        c.hardware_version = "5.1.0.0".into();
        assert_eq!(
            versions(&c).as_deref(),
            Some("Firmware 5.23.6.0 · hardware 5.1.0.0")
        );
    }

    #[test]
    fn only_a_connected_controller_is_called_unencrypted() {
        let mut c = ready_pad();
        for (state, authenticated, told) in [
            ("connected", Some(false), true),
            ("connected", Some(true), false),
            // The service is too old to say.
            ("connected", None, false),
            // Not authenticated yet, which is no problem.
            ("connecting", Some(false), false),
            ("authenticating", Some(false), false),
            ("failed", Some(false), false),
        ] {
            c.state = state.into();
            c.authenticated = authenticated;
            assert_eq!(
                controller_help(&c) == Some(NOT_ENCRYPTED),
                told,
                "{state} {authenticated:?}"
            );
        }
    }

    fn ready_pad() -> Controller {
        let mut c = Controller {
            state: "connected".into(),
            id: "ab".repeat(16),
            id_stable: true,
            trigger_rumble: "off".into(),
            chatpad: "off".into(),
            profiles: vec!["Default".into()],
            active_profile: "Default".into(),
            ..Controller::default()
        };
        c.tuning
            .values
            .insert(Setting::Rumble, crate::tuning::TuneValue::Percent(100));
        c
    }

    #[test]
    fn profile_names() {
        let mut c = ready_pad();
        c.profiles.push("Racing".into());
        let ok = |name: &str, old| no_profile_name(&c, name, old).is_none();
        assert!(ok("Couch", None) && ok("racing", None) && ok(&"x".repeat(64), None));
        assert!(ok("Racing", Some("Racing")), "its own name");
        assert!(!ok("Racing", None) && !ok("Default", Some("Racing")));
        assert!(!ok("", None) && !ok(&"x".repeat(65), None) && !ok("a\nb", None));
    }

    /// Every reason an action of `c` is refused for.
    fn refused(s: &Status, c: &Controller) -> Vec<Option<&'static str>> {
        vec![
            not_offered(s, features::PAIRING),
            not_offered(s, features::RUMBLE),
            not_offered(s, features::NAMES),
            not_offered(s, features::POWER_OFF),
            no_settings(s, c),
            no_tuning(s, c),
            no_tuning_of(s, c, Setting::Rumble),
            no_trigger_rumble(s, c),
            no_chatpad(s, c),
            no_profiles(s, c),
            no_button_map(s, c),
            no_guide_light(s, c),
            no_wake_setting(s),
            no_idle_setting(s),
        ]
    }

    #[test]
    fn actions_follow_the_feature_list() {
        let c = ready_pad();
        let mut s = Status {
            interface_version: "1.9".into(),
            controller_wake: "on".into(),
            ..Status::default()
        };
        // Before 1.10 nothing is refused for a missing word; the idle time
        // came later.
        let old = refused(&s, &c);
        let mut left = old.into_iter().flatten();
        assert_eq!(left.next(), no_idle_setting(&s));
        assert_eq!(left.next(), None);
        assert_eq!(no_idle_setting(&s), Some("this driver is too old for it"));
        s.interface_version = "1.13".into();
        s.idle_power_off = Some(0);
        s.features = Some(features::ALL.map(str::to_owned).to_vec());
        assert!(refused(&s, &c).iter().all(Option::is_none));
        // An empty list: everything is, whatever else the service reports.
        s.features = Some(Vec::new());
        assert!(refused(&s, &c).iter().all(Option::is_some));
        // Words of a later version are no trouble.
        s.features = Some(vec!["new-thing".into()]);
        assert!(refused(&s, &c).iter().all(Option::is_some));
    }

    /// On a cable, beside no driver service: `features` are its own.
    fn on_cable(words: &[&str]) -> (Status, Controller) {
        let c = Controller {
            connection: "cable".into(),
            owner: ":2".into(),
            features: Some(words.iter().map(|w| (*w).to_owned()).collect()),
            ..ready_pad()
        };
        let s = Status {
            pads: Some(crate::Pads {
                backend: PADS_BACKEND.into(),
                interface_version: "1.19".into(),
                owner: ":2".into(),
                ..crate::Pads::default()
            }),
            features: Some(Vec::new()),
            without_receiver: vec![c.clone()],
            ..Status::default()
        };
        (s, c)
    }

    #[test]
    fn a_controller_on_a_cable_is_asked_itself() {
        use features::{BUTTON_MAP, INPUT, NAMES, PREVIEW, PROFILES, RUMBLE, SERIAL, TUNING};
        let all = [
            INPUT, RUMBLE, NAMES, SERIAL, TUNING, PROFILES, BUTTON_MAP, PREVIEW,
        ];
        let (s, c) = on_cable(&all);
        assert_eq!(no_tuning(&s, &c), None);
        assert_eq!(no_button_map(&s, &c), None);
        assert_eq!(no_identify(&s, &c), None);
        assert!(identify_started(&s, &c).ends_with("rumbles now"));
        assert_eq!(
            no_guide_light(&s, &c),
            Some("this driver cannot set the Guide light")
        );
        assert_eq!(shared_settings(&s, &c), None);
        // A layout that is not known: only listed.
        let (s, c) = on_cable(&[INPUT, NAMES, SERIAL]);
        assert_eq!(
            no_tuning(&s, &c),
            Some("this controller cannot be tuned on a cable yet")
        );
        assert_eq!(no_settings(&s, &c), None);
        assert_eq!(first_setting(&s, &c), None);
        // Without a serial number the settings are the model's.
        let (s, c) = on_cable(&[INPUT, NAMES, TUNING]);
        assert_eq!(no_tuning(&s, &c), None);
        assert!(shared_settings(&s, &c).is_some());
        assert!(not_offered(&s, features::PAIRING).is_some_and(|w| w.contains("Adapter")));
    }

    #[test]
    fn one_missing_word_refuses_its_own_actions() {
        let c = ready_pad();
        let without = |word: &str| Status {
            interface_version: "1.10".into(),
            controller_wake: "on".into(),
            features: Some(
                features::ALL
                    .iter()
                    .filter(|f| **f != word)
                    .map(|f| (*f).to_owned())
                    .collect(),
            ),
            ..Status::default()
        };
        // The rumble strength alone: the other settings can be tuned.
        let s = without(features::RUMBLE_STRENGTH);
        assert!(no_tuning(&s, &c).is_none());
        assert!(no_tuning_of(&s, &c, Setting::LeftInner).is_none());
        assert!(no_tuning_of(&s, &c, Setting::Rumble).is_some());
        // The strength of a curve came later than the curves.
        let strength = Setting::RightCurveStrength;
        assert!(no_tuning_of(&s, &c, Setting::RightCurve).is_none());
        assert!(no_tuning_of(&s, &c, strength).is_some());
        let newer = Status {
            interface_version: "1.18".into(),
            ..s
        };
        assert!(no_tuning_of(&newer, &c, strength).is_none());
        // Trigger rumble is kept per controller: it needs the serial too.
        let s = without(features::SERIAL);
        assert_eq!(no_trigger_rumble(&s, &c), not_offered(&s, features::SERIAL));
        assert_eq!(no_chatpad(&s, &c), not_offered(&s, features::SERIAL));
        assert!(no_guide_light(&s, &c).is_none());
        // Without a serial number, or before it is known, no Chatpad.
        let s = without("none");
        assert_eq!(no_chatpad(&s, &c), None);
        for (id, id_stable) in [("", false), ("ab", false)] {
            let c = Controller {
                id: id.into(),
                id_stable,
                ..c.clone()
            };
            assert!(no_chatpad(&s, &c).is_some());
        }
        // Fixed on the command line: shown, with why it cannot change.
        let mut s = without(features::WAKE);
        assert_eq!(controller_wake(&s), Some("On (Guide button)"));
        assert!(no_wake_setting(&s).is_some_and(|w| w.contains("started")));
        s.controller_wake = "unsupported".into();
        assert_eq!(no_wake_setting(&s), Some("this driver cannot do it"));
        // The idle time likewise; 0 reads the same as a driver without it.
        let mut s = without(features::IDLE_POWER_OFF);
        s.idle_power_off = Some(90);
        assert_eq!(idle_power_off(&s).as_deref(), Some("After 1 h 30 min"));
        assert!(no_idle_setting(&s).is_some_and(|w| w.contains("started")));
        s.idle_power_off = Some(0);
        assert_eq!(idle_power_off(&s).as_deref(), Some("Never (fixed)"));
        assert!(no_idle_setting(&s).is_some_and(|w| w.contains("does not switch")));
        // Every word has a reason of its own.
        for word in features::ALL {
            let why = not_offered(&without(word), word).unwrap_or_default();
            assert!(!why.is_empty() && why != "this driver does not offer it");
        }
        assert_eq!(sentence("this driver"), "This driver");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn identify_says_what_it_does() {
        let s = |minor: u32, features: &[&str]| Status {
            interface_version: format!("1.{minor}"),
            features: (minor >= 10).then(|| features.iter().map(|&f| f.into()).collect()),
            ..Status::default()
        };
        let mut c = Controller {
            name: "Couch".into(),
            state: "connected".into(),
            ..Controller::default()
        };
        for (features, text) in [
            (&["rumble", "guide-led"][..], "Couch rumbles and blinks now"),
            (&["rumble"], "Couch rumbles now"),
            (&["guide-led"], "Couch blinks now"),
        ] {
            assert_eq!(no_identify(&s(11, features), &c), None);
            assert_eq!(identify_started(&s(11, features), &c), text);
        }
        let why = |s: &Status, c: &Controller| no_identify(s, c).unwrap_or_default();
        assert!(why(&s(11, &["input"]), &c).contains("neither"));
        assert!(why(&s(10, &["rumble"]), &c).contains("too old"));
        assert!(why(&s(9, &[]), &c).contains("too old"));
        c.state = "authenticating".into();
        assert!(why(&s(11, &["rumble"]), &c).contains("not connected"));
    }

    #[test]
    fn critical_and_unknown_battery_levels() {
        let mut c = Controller {
            battery_type: "standard".into(),
            battery_level: "critical".into(),
            charging_state: "discharging".into(),
            ..Controller::default()
        };
        assert_eq!(battery_value(&c), "critical");
        assert_eq!(battery_alarm(&c), Some(BatteryAlarm::Critical));
        c.battery_level = "brand-new-word".into();
        assert_eq!(battery_value(&c), "unknown");
        assert_eq!(battery_alarm(&c), None);
    }
}
