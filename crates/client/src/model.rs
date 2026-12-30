// SPDX-License-Identifier: GPL-2.0-or-later
//! The view model: what one read of `org.ruxone.Manager1` shows. Plain data,
//! no bus handles, so apps can keep, compare and print it.
//!
//! State strings are kept as the service sent them: a value this version
//! does not know is still carried (and printed by `--json`), and
//! [`Receiver::state`] / [`Controller::state`] return `None` for it, which
//! apps show as "unknown" (docs/dbus.md, Versioning).

use std::collections::{BTreeMap, HashMap};

use ruxone_ipc::{ControllerState, ReceiverState, features};
use serde::Serialize;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

/// The whole service as one read saw it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Status {
    /// `ruxone-us` or `ruxone`.
    pub backend: String,
    pub backend_version: String,
    /// `1.<minor>`.
    pub interface_version: String,
    /// USB product IDs (vendor 045e) the driver drives.
    pub supported_products: Vec<u16>,
    /// `on`, `off` or `unsupported`; empty before interface 1.3.
    pub controller_wake: String,
    /// After how many minutes without use a controller is switched off, 0
    /// for never or when the driver cannot do it; `None` before interface
    /// 1.13.
    pub idle_power_off: Option<u32>,
    /// What the service offers with the driver it serves (interface 1.10,
    /// the words of [`ruxone_ipc::features`] and any newer ones). `None`
    /// when it does not say, which is not the same as offering nothing:
    /// see [`Status::offers`].
    pub features: Option<Vec<String>>,
    pub receivers: Vec<Receiver>,
    /// Unique bus name of the service that answered (internal). Method
    /// calls go to it, so a restarted service, whose object numbers start
    /// again, is never asked to act on the wrong controller.
    #[serde(skip)]
    pub owner: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Receiver {
    /// D-Bus object path (internal); `--json` shows only its name
    /// (`receiver0`, [`Receiver::name`]).
    #[serde(rename = "name", serialize_with = "object_name")]
    pub path: String,
    pub state: String,
    pub state_detail: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub channel: u16,
    pub pairing: bool,
    /// Microseconds since the Unix epoch, 0 when closed.
    pub pairing_ends_at: u64,
    pub firmware_name: String,
    pub firmware_sha256: String,
    pub controllers: Vec<Controller>,
    #[serde(skip)]
    pub owner: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Controller {
    #[serde(skip)]
    pub path: String,
    pub state: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub model: String,
    /// `major.minor`; [`Controller::firmware`] is the one to show.
    pub firmware_version: String,
    /// All numbers the controller reported (`5.23.6.0`), empty until known
    /// or before interface 1.15.
    pub firmware_version_full: String,
    /// Empty like `firmware_version_full`.
    pub hardware_version: String,
    /// Whether it passed authentication, so that its link is encrypted;
    /// `None` when the service does not say (before interface 1.14).
    pub authenticated: Option<bool>,
    pub battery_type: String,
    pub battery_level: String,
    pub charging_state: String,
    /// Stable ID (32 hex digits), empty until known.
    pub id: String,
    pub id_stable: bool,
    /// The user's name, empty if none.
    pub name: String,
    /// Microseconds since the Unix epoch.
    pub connected_since: u64,
    /// Receiver slot: Advanced views only, never used to identify.
    pub slot: u8,
    /// Event node of its input device (`/dev/input/eventN`), empty while
    /// there is none or the service is older than interface 1.1.
    pub input_device: String,
    /// Whether a game's rumble also plays on the triggers: `on`, `off` or
    /// `unsupported`; empty before interface 1.6.
    pub trigger_rumble: String,
    /// Whether a Chatpad on it may type: `on`, `off` or `unsupported`;
    /// empty before interface 1.16.
    pub chatpad: String,
    /// Profile names, `Default` first; empty before interface 1.9 or when
    /// the driver keeps no settings.
    pub profiles: Vec<String>,
    /// The profile in use; empty like `profiles`.
    pub active_profile: String,
    /// The button that selects the next profile while Guide is held, or
    /// `off`; empty before interface 1.19 and like `profiles`.
    pub profile_button: String,
    /// Buttons of the active profile that send another key (button name
    /// to button name or `off`).
    pub button_map: BTreeMap<String, String>,
    /// Sticks, triggers and rumble strength (interface 1.8); empty when
    /// the driver keeps no tuning.
    pub tuning: crate::tuning::Tuning,
    #[serde(skip)]
    pub owner: String,
}

impl Status {
    /// All controllers on all receivers.
    pub fn controllers(&self) -> impl Iterator<Item = &Controller> {
        self.receivers.iter().flat_map(|r| r.controllers.iter())
    }

    /// The receiver apps show first: the first one plugged in, else the
    /// first (`receiver0` stays, `absent`, while another one runs).
    pub fn receiver(&self) -> Option<&Receiver> {
        self.receivers
            .iter()
            .find(|r| r.is_present())
            .or_else(|| self.receivers.first())
    }

    /// The receivers plugged in, or the first one if none is.
    pub fn present_receivers(&self) -> Vec<&Receiver> {
        let present: Vec<&Receiver> = self.receivers.iter().filter(|r| r.is_present()).collect();
        if present.is_empty() {
            self.receivers.first().into_iter().collect()
        } else {
            present
        }
    }

    /// A receiver by name: `receiver1` or `1`.
    pub fn receiver_named(&self, name: &str) -> Option<&Receiver> {
        let name = name.strip_prefix("receiver").unwrap_or(name);
        self.receivers
            .iter()
            .find(|r| r.name().strip_prefix("receiver") == Some(name))
    }

    pub fn controller_by_path(&self, path: &str) -> Option<&Controller> {
        self.controllers().find(|c| c.path == path)
    }

    /// The service's minor interface version; 0 when it cannot be read.
    pub fn minor_version(&self) -> u32 {
        self.interface_version
            .split_once('.')
            .and_then(|(_, minor)| minor.parse().ok())
            .unwrap_or(0)
    }

    /// Whether the service offers `feature` (a word of
    /// [`ruxone_ipc::features`]). One that has no list, being older than
    /// interface 1.10, counts as offering everything; what it lacks shows
    /// in the older ways (`unsupported`, empty values, refused calls).
    pub fn offers(&self, feature: &str) -> bool {
        self.features
            .as_ref()
            .is_none_or(|list| list.iter().any(|f| f == feature))
    }

    /// The driver publishes battery state (interface 1.2).
    pub fn has_battery(&self) -> bool {
        self.minor_version() >= 2 && self.offers(features::BATTERY)
    }

    /// The driver can set the Guide light (interface 1.2).
    pub fn has_guide_light(&self) -> bool {
        self.minor_version() >= 2 && self.offers(features::GUIDE_LED)
    }
}

impl Receiver {
    pub fn state(&self) -> Option<ReceiverState> {
        ReceiverState::parse(&self.state)
    }

    /// As if unplugged: `absent`, with no controllers.
    pub(crate) fn unplug(&mut self) {
        *self = Self {
            path: std::mem::take(&mut self.path),
            state: ReceiverState::Absent.as_str().into(),
            owner: std::mem::take(&mut self.owner),
            ..Self::default()
        };
    }

    /// Its name, the last part of its object path: `receiver0`, …
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }

    /// Plugged in: any state but `absent` (an unknown one counts).
    pub fn is_present(&self) -> bool {
        self.state() != Some(ReceiverState::Absent)
    }

    pub fn is_ready(&self) -> bool {
        self.state() == Some(ReceiverState::Ready)
    }
}

impl Controller {
    pub fn state(&self) -> Option<ControllerState> {
        ControllerState::parse(&self.state)
    }

    /// The firmware version in as many numbers as the service knows it; empty
    /// until known.
    pub fn firmware(&self) -> &str {
        if self.firmware_version_full.is_empty() {
            &self.firmware_version
        } else {
            &self.firmware_version_full
        }
    }

    /// In use without authentication, over a link that is not encrypted.
    /// A service that does not say connects only authenticated ones.
    pub fn is_unencrypted(&self) -> bool {
        self.state() == Some(ControllerState::Connected) && self.authenticated == Some(false)
    }

    /// First 8 digits of the ID, as lists show it; empty while unknown.
    pub fn short_id(&self) -> &str {
        self.id.get(..8).unwrap_or(&self.id)
    }

    /// Whether the driver keeps profiles for this controller (interface
    /// 1.9, a stable ID).
    pub fn has_profiles(&self) -> bool {
        !self.profiles.is_empty() && self.id_stable && !self.id.is_empty()
    }

    /// The profile after the active one, wrapping round: what a "next
    /// profile" key switches to.
    pub fn next_profile(&self) -> Option<&str> {
        let at = self
            .profiles
            .iter()
            .position(|p| *p == self.active_profile)?;
        self.profiles
            .get((at + 1) % self.profiles.len())
            .map(String::as_str)
    }

    /// The driver can play a game's rumble on the triggers.
    pub fn has_trigger_rumble(&self) -> bool {
        matches!(self.trigger_rumble.as_str(), "on" | "off")
    }

    /// The driver can let a Chatpad on it type.
    pub fn has_chatpad(&self) -> bool {
        matches!(self.chatpad.as_str(), "on" | "off")
    }

    /// The driver keeps tuning for this controller (interface 1.8).
    pub fn has_tuning(&self) -> bool {
        !self.tuning.is_empty()
    }

    /// On the bus but its ID is not known yet, and so neither is the name
    /// the user gave it: the driver reads the ID about a second after the
    /// controller connected. One that failed to connect never gets an ID.
    pub fn is_identifying(&self) -> bool {
        self.id.is_empty()
            && matches!(
                self.state(),
                Some(
                    ControllerState::Connecting
                        | ControllerState::Authenticating
                        | ControllerState::Connected
                )
            )
    }

    /// The controller may be renamed (stable ID known).
    pub fn can_rename(&self) -> bool {
        self.id_stable && !self.id.is_empty()
    }
}

/// Properties of one interface as `GetAll` / `GetManagedObjects` return them.
pub type Props = HashMap<String, OwnedValue>;

/// One property, or the type's default when it is missing or has another
/// type (a newer or older service): never an error.
pub(crate) fn prop<T>(props: &Props, name: &str) -> T
where
    T: TryFrom<OwnedValue> + Default,
{
    props
        .get(name)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| T::try_from(v).ok())
        .unwrap_or_default()
}

pub(crate) fn paths(props: &Props, name: &str) -> Vec<String> {
    prop::<Vec<OwnedObjectPath>>(props, name)
        .into_iter()
        .map(|p| p.as_str().to_owned())
        .collect()
}

/// An `o` property as text, empty when missing.
pub(crate) fn path_prop(props: &Props, name: &str) -> String {
    props
        .get(name)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| OwnedObjectPath::try_from(v).ok())
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default()
}

impl Receiver {
    pub(crate) fn from_props(path: &str, p: &Props) -> Self {
        Self {
            path: path.to_owned(),
            state: prop(p, "State"),
            state_detail: prop(p, "StateDetail"),
            vendor_id: prop(p, "VendorId"),
            product_id: prop(p, "ProductId"),
            channel: prop(p, "Channel"),
            pairing: prop(p, "Pairing"),
            pairing_ends_at: prop(p, "PairingEndsAt"),
            firmware_name: prop(p, "FirmwareName"),
            firmware_sha256: prop(p, "FirmwareSha256"),
            controllers: Vec::new(),
            owner: String::new(),
        }
    }
}

impl Controller {
    pub(crate) fn from_props(path: &str, p: &Props) -> Self {
        Self {
            path: path.to_owned(),
            state: prop(p, "State"),
            vendor_id: prop(p, "VendorId"),
            product_id: prop(p, "ProductId"),
            model: prop(p, "Model"),
            firmware_version: prop(p, "FirmwareVersion"),
            firmware_version_full: prop(p, "FirmwareVersionFull"),
            hardware_version: prop(p, "HardwareVersion"),
            authenticated: p.get("Authenticated").and_then(|v| bool::try_from(v).ok()),
            battery_type: prop(p, "BatteryType"),
            battery_level: prop(p, "BatteryLevel"),
            charging_state: prop(p, "ChargingState"),
            id: prop(p, "Id"),
            id_stable: prop(p, "IdStable"),
            name: prop(p, "Name"),
            connected_since: prop(p, "ConnectedSince"),
            slot: prop(p, "Slot"),
            input_device: prop(p, "InputDevice"),
            trigger_rumble: prop(p, "TriggerRumble"),
            chatpad: prop(p, "Chatpad"),
            profiles: prop(p, "Profiles"),
            active_profile: prop(p, "ActiveProfile"),
            profile_button: prop(p, "ProfileButton"),
            button_map: prop::<HashMap<String, String>>(p, "ButtonMap")
                .into_iter()
                .collect(),
            tuning: crate::tuning::Tuning::from_props(p),
            owner: String::new(),
        }
    }
}

/// The interface minor version that has `Features`.
const FEATURES_SINCE: u32 = 10;

/// The `Features` property; `None` when the service is older than it or
/// does not send it as a list of words.
fn features_of(minor: u32, manager: &Props) -> Option<Vec<String>> {
    if minor < FEATURES_SINCE {
        return None;
    }
    let list = manager.get("Features")?.try_clone().ok()?;
    Vec::<String>::try_from(list).ok()
}

/// The interface minor version that has `IdlePowerOff`.
const IDLE_SINCE: u32 = 13;

/// Build the model from the manager's properties and `GetManagedObjects`.
/// Controllers follow their receiver's `Controllers` order; a controller
/// object the receiver does not list (a race between the two reads) is
/// added after them if its `Receiver` names that receiver.
pub(crate) fn assemble(
    manager: &Props,
    objects: &HashMap<String, HashMap<String, Props>>,
) -> Status {
    let minor: u32 = prop(manager, "Version");
    let mut status = Status {
        backend: prop(manager, "Backend"),
        backend_version: prop(manager, "BackendVersion"),
        interface_version: format!("{}.{minor}", ruxone_ipc::VERSION_MAJOR),
        supported_products: prop(manager, "SupportedProducts"),
        controller_wake: prop(manager, "ControllerWake"),
        idle_power_off: (minor >= IDLE_SINCE).then(|| prop(manager, "IdlePowerOff")),
        features: features_of(minor, manager),
        receivers: Vec::new(),
        owner: String::new(),
    };
    let receiver_iface = ruxone_ipc::RECEIVER_INTERFACE;
    let controller_iface = ruxone_ipc::CONTROLLER_INTERFACE;
    let mut receiver_paths = paths(manager, "Receivers");
    // Receivers exported but not (yet) listed: keep them, in number order.
    let mut extra: Vec<&String> = objects
        .iter()
        .filter(|(path, ifaces)| {
            ifaces.contains_key(receiver_iface) && !receiver_paths.contains(path)
        })
        .map(|(path, _)| path)
        .collect();
    // `receiver2` before `receiver10`: shorter paths first.
    extra.sort_by_key(|p| (p.len(), p.as_str()));
    receiver_paths.extend(extra.into_iter().cloned());

    for rpath in receiver_paths {
        let Some(rprops) = objects.get(&rpath).and_then(|i| i.get(receiver_iface)) else {
            continue;
        };
        let mut receiver = Receiver::from_props(&rpath, rprops);
        let mut order = paths(rprops, "Controllers");
        let mut extra: Vec<&String> = objects
            .iter()
            .filter(|(path, ifaces)| {
                !order.contains(path)
                    && ifaces
                        .get(controller_iface)
                        .is_some_and(|c| path_prop(c, "Receiver") == rpath)
            })
            .map(|(path, _)| path)
            .collect();
        extra.sort_by_key(|p| controller_number(p));
        order.extend(extra.into_iter().cloned());
        for cpath in order {
            if let Some(cprops) = objects.get(&cpath).and_then(|i| i.get(controller_iface)) {
                receiver
                    .controllers
                    .push(Controller::from_props(&cpath, cprops));
            }
        }
        status.receivers.push(receiver);
    }
    status
}

/// Record the answering service's unique name everywhere.
pub(crate) fn set_owner(status: &mut Status, owner: &str) {
    status.owner = owner.to_owned();
    for r in &mut status.receivers {
        r.owner = owner.to_owned();
        for c in &mut r.controllers {
            c.owner = owner.to_owned();
        }
    }
}

/// The last part of an object path.
fn object_name<S: serde::Serializer>(path: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(path.rsplit('/').next().unwrap_or_default())
}

/// `controller<N>` → N, for a stable order of unlisted objects.
fn controller_number(path: &str) -> u64 {
    path.rsplit("controller")
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use zbus::zvariant::Value;

    use super::*;

    fn manager(minor: u32, list: Option<Value<'_>>) -> Status {
        let mut props: HashMap<String, Value<'_>> =
            HashMap::from([("Version".to_owned(), Value::from(minor))]);
        if let Some(list) = list {
            props.insert("Features".into(), list);
        }
        let props: Props = props
            .into_iter()
            .filter_map(|(k, v)| Some((k, OwnedValue::try_from(v).ok()?)))
            .collect();
        assemble(&props, &HashMap::new())
    }

    #[test]
    fn a_service_without_a_list_offers_everything() {
        let old = manager(9, None);
        assert_eq!(old.features, None);
        assert!(features::ALL.iter().all(|f| old.offers(f)));
        assert!(old.has_battery() && old.has_guide_light());
        // The list belongs to 1.10: before it the word means nothing.
        assert_eq!(manager(9, Some(vec!["input"].into())).features, None);
        // Promised but missing, or not a list of words: not "nothing".
        assert_eq!(manager(10, None).features, None);
        assert_eq!(manager(10, Some("input".into())).features, None);
    }

    /// `ruxoned` 1.15 with an older kernel module: there, but empty.
    #[test]
    fn an_empty_full_version_falls_back_to_the_short_one() {
        let props = |full: &str| -> Props {
            [("FirmwareVersion", "5.23"), ("FirmwareVersionFull", full)]
                .into_iter()
                .filter_map(|(k, v)| Some((k.into(), OwnedValue::try_from(Value::from(v)).ok()?)))
                .collect()
        };
        assert_eq!(Controller::from_props("", &props("")).firmware(), "5.23");
        let full = Controller::from_props("", &props("5.23.6.0"));
        assert_eq!(full.firmware(), "5.23.6.0");
    }

    #[test]
    fn a_list_offers_what_it_names() {
        let s = manager(10, Some(vec!["input", "new-thing"].into()));
        assert!(s.offers(features::INPUT));
        assert!(!s.offers(features::RUMBLE));
        assert!(!s.has_battery() && !s.has_guide_light());
        let none = manager(10, Some(Vec::<String>::new().into()));
        assert_eq!(none.features, Some(Vec::new()));
        assert!(!features::ALL.iter().any(|f| none.offers(f)));
    }
}
