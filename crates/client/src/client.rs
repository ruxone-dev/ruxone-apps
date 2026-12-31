// SPDX-License-Identifier: GPL-2.0-or-later
//! The blocking D-Bus client for `org.ruxone.Manager1`, and for the service
//! `org.ruxone.Pads1` with the same interfaces.
//!
//! Every read is a fresh, whole [`Status`] (`GetAll` on the manager plus
//! `GetManagedObjects`), sent to the unique name that owns the service at
//! that moment. Method calls go to the same unique name, so after a service
//! restart (whose object numbers start again) a stale object is refused
//! instead of hitting another controller. Events are derived from
//! consecutive reads ([`crate::events::diff`]).

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver as Rx, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ruxone_ipc::{
    BUS_NAME, CONTROLLER_INTERFACE, MANAGER_INTERFACE, MANAGER_PATH, PADS_BUS_NAME, PADS_PATH,
    RECEIVER_INTERFACE, ReceiverState, VERSION_MAJOR,
};
use serde::Serialize;
use zbus::MatchRule;
use zbus::blocking::fdo::{DBusProxy, PropertiesProxy};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::fdo::ObjectManagerProxy;
use zbus::message::Type as MessageType;
use zbus::names::{BusName, InterfaceName};
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::error::ClientError;
use crate::events::{Event, diff};
use crate::model::{
    Controller, Pads, Props, Receiver, Status, assemble, assemble_pads, merge, set_owner,
};
use crate::tuning::{Setting, TuneValue, Tuning};

/// Which bus to talk to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Bus {
    /// Where the driver services live.
    System,
    /// `ruxone-usd --bus session` and the fake service (development).
    Session,
    /// A bus address (tests).
    Address(String),
}

fn open(bus: &Bus) -> Result<Connection, ClientError> {
    match bus {
        Bus::System => Connection::system(),
        Bus::Session => Connection::session(),
        Bus::Address(a) => zbus::blocking::connection::Builder::address(a.as_str())
            .and_then(zbus::blocking::connection::Builder::build),
    }
    .map_err(|e| ClientError::Bus(format!("cannot connect to the bus: {e}")))
}

/// The service instance `owner`, or whichever runs when it is not known.
fn destination(owner: &str) -> &str {
    if owner.is_empty() { BUS_NAME } else { owner }
}

/// How long starting or stopping pairing waits at most for the service to
/// report it. Drivers take up to about a second.
const PAIRING_SHOWS: Duration = Duration::from_secs(2);
const PAIRING_POLL: Duration = Duration::from_millis(20);

/// How long each service may take for a read. One that hangs must not keep
/// the other's controllers from the apps.
const DRIVER_ANSWER: Duration = Duration::from_secs(5);
const PADS_ANSWER: Duration = Duration::from_secs(2);
/// Pause before a service that failed a read is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// Services (unique names) whose last read failed: when to ask them again
/// without a signal, and whether they hang, so that nobody waits for them
/// before that.
#[derive(Default)]
struct Unanswered(HashMap<String, (Instant, bool)>);

fn hangs() -> ClientError {
    ClientError::Failed("the driver service does not answer".into())
}

/// The manager's properties and all objects, as a service sent them.
type Objects = (Props, HashMap<String, HashMap<String, Props>>);

/// A connection to the bus; cheap to clone.
#[derive(Clone)]
pub struct Client {
    conn: Connection,
    /// Where `conn` came from, so a watcher can open its own connection.
    bus: Option<Bus>,
    interactive: bool,
}

impl Client {
    pub fn connect(bus: &Bus) -> Result<Self, ClientError> {
        Ok(Self {
            conn: open(bus)?,
            bus: Some(bus.clone()),
            interactive: false,
        })
    }

    pub fn from_connection(conn: Connection) -> Self {
        Self {
            conn,
            bus: None,
            interactive: false,
        }
    }

    /// The bus, for [`crate::installer`].
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Let polkit ask for a password (when an agent is running) instead of
    /// failing: for apps started by a person, not for scripts.
    pub fn set_interactive(&mut self, interactive: bool) {
        self.interactive = interactive;
    }

    /// The unique name owning `name`, if any.
    fn owner_of(&self, name: &str) -> Result<Option<String>, ClientError> {
        let name = BusName::try_from(name).map_err(zbus::Error::from)?;
        match DBusProxy::new(&self.conn)?.get_name_owner(name) {
            Ok(owner) => Ok(Some(owner.as_str().to_owned())),
            Err(zbus::fdo::Error::NameHasNoOwner(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The unique name owning the driver service. Fails with
    /// [`ClientError::NoService`] or, if only a service of another major
    /// version runs, [`ClientError::UnknownMajor`].
    pub fn service_owner(&self) -> Result<String, ClientError> {
        if let Some(owner) = self.owner_of(BUS_NAME)? {
            return Ok(owner);
        }
        let prefix = "org.ruxone.Manager";
        for owned in DBusProxy::new(&self.conn)?.list_names()? {
            if let Some(major) = owned
                .as_str()
                .strip_prefix(prefix)
                .and_then(|n| n.parse::<u32>().ok())
                .filter(|&m| m != VERSION_MAJOR)
            {
                return Err(ClientError::UnknownMajor(major));
            }
        }
        Err(ClientError::NoService)
    }

    /// One whole read: of the driver service, and of `ruxone-pads` if it
    /// runs. With only the latter there is no error either:
    /// [`Status::driver_runs`] and [`Status::driver_problem`] tell.
    pub fn status(&self) -> Result<Status, ClientError> {
        self.status_after(None, &mut Unanswered::default())
    }

    /// [`Client::status`] after the read `last`. A service that has its name
    /// but does not answer is shown as it was then: it did not leave.
    fn status_after(
        &self,
        last: Option<&Status>,
        unanswered: &mut Unanswered,
    ) -> Result<Status, ClientError> {
        let driver = self.driver_status(unanswered);
        let pads = self.pads_status(last, unanswered);
        let problem = match driver {
            Ok(s) => return Ok(merge(Some(s), pads).unwrap_or_default()),
            Err(e) => e,
        };
        // `NotFound`: it is leaving and has no objects any more.
        let gone = matches!(problem, ClientError::NoService | ClientError::NotFound(_));
        let before = last.filter(|s| !gone && !s.owner.is_empty());
        let before = match before {
            Some(s) if self.owner_of(BUS_NAME)?.as_ref() == Some(&s.owner) => Some(Status {
                pads: None,
                without_receiver: Vec::new(),
                ..s.clone()
            }),
            _ => None,
        };
        let Some(mut status) = merge(before, pads) else {
            return Err(problem);
        };
        status.driver_problem = (!gone).then_some(problem);
        Ok(status)
    }

    /// What `ruxone-pads` says; `None` while it does not run. That it fails
    /// is never an error, as it is an extra.
    fn pads_status(
        &self,
        last: Option<&Status>,
        unanswered: &mut Unanswered,
    ) -> Option<(Pads, Vec<Controller>)> {
        let mut failed = None;
        // Again only when it was replaced during the read.
        loop {
            let owner = self.owner_of(PADS_BUS_NAME).ok()??;
            if failed.as_ref() == Some(&owner) {
                let last = last?;
                let pads = last.pads.as_ref().filter(|p| p.owner == owner)?;
                let pads = Pads {
                    stale: true,
                    ..pads.clone()
                };
                return Some((pads, last.without_receiver.clone()));
            }
            match self.ask(&owner, PADS_PATH, PADS_ANSWER, unanswered) {
                Ok((manager, objects)) => {
                    return Some(assemble_pads(&manager, &objects, &owner));
                }
                Err(ClientError::NotFound(_)) => return None,
                Err(_) => failed = Some(owner),
            }
        }
    }

    fn driver_status(&self, unanswered: &mut Unanswered) -> Result<Status, ClientError> {
        let owner = self.service_owner()?;
        self.read(&owner, unanswered).or_else(|e| {
            // A service that leaves during the read fails it in several
            // ways ("no reply", "no such object"). What counts is that it
            // left, or that the next one is there already.
            let now = self.service_owner()?;
            if now == owner {
                Err(e)
            } else {
                self.read(&now, unanswered)
            }
        })
    }

    fn read(&self, owner: &str, unanswered: &mut Unanswered) -> Result<Status, ClientError> {
        let (manager, objects) = self.ask(owner, MANAGER_PATH, DRIVER_ANSWER, unanswered)?;
        let mut status = assemble(&manager, &objects);
        set_owner(&mut status, owner);
        Ok(status)
    }

    /// The objects of `owner`, which has `limit` to answer. One that did
    /// not is not asked again before [`ASK_AGAIN`].
    fn ask(
        &self,
        owner: &str,
        root: &str,
        limit: Duration,
        unanswered: &mut Unanswered,
    ) -> Result<Objects, ClientError> {
        if let Some((again, true)) = unanswered.0.get(owner)
            && Instant::now() < *again
        {
            return Err(hangs());
        }
        let read = zbus::block_on(futures_lite::future::or(self.objects(owner, root), async {
            async_io::Timer::after(limit).await;
            Err(hangs())
        }));
        match &read {
            // `NotFound`: it comes or goes, and a signal tells the rest.
            Ok(_) | Err(ClientError::NotFound(_)) => {
                unanswered.0.remove(owner);
            }
            Err(e) => {
                let again = (Instant::now() + ASK_AGAIN, *e == hangs());
                unanswered.0.insert(owner.to_owned(), again);
            }
        }
        read
    }

    async fn objects(&self, owner: &str, root: &str) -> Result<Objects, ClientError> {
        let conn = self.conn.inner();
        let props = zbus::fdo::PropertiesProxy::builder(conn)
            .destination(owner)?
            .path(root)?
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let iface = InterfaceName::try_from(MANAGER_INTERFACE).map_err(zbus::Error::from)?;
        let manager: Props = props.get_all(iface).await?.into_iter().collect();
        let om = ObjectManagerProxy::builder(conn)
            .destination(owner)?
            .path(root)?
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        let objects = om
            .get_managed_objects()
            .await?
            .into_iter()
            .map(|(path, ifaces)| {
                let ifaces = ifaces
                    .into_iter()
                    .map(|(name, props)| (name.as_str().to_owned(), props))
                    .collect();
                (path.as_str().to_owned(), ifaces)
            })
            .collect();
        Ok((manager, objects))
    }

    /// Call `method` on the service instance that reported the object
    /// (`owner`); a gone instance answers "no service" (exit 5).
    fn call(
        &self,
        owner: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &impl CallArgs,
    ) -> Result<(), ClientError> {
        let proxy: Proxy<'_> = zbus::blocking::proxy::Builder::new(&self.conn)
            .destination(destination(owner))?
            .path(path)?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()?;
        let flags = if self.interactive {
            MethodFlags::AllowInteractiveAuth.into()
        } else {
            Default::default()
        };
        body.call(&proxy, method, flags)
    }

    /// Open (or restart) the pairing window; `seconds` 0 = default 60 s.
    /// Returns once the service reports the new window, so a read after it
    /// shows it (a service that takes longer than 2 s is not waited for).
    pub fn start_pairing(&self, receiver: &Receiver, seconds: u32) -> Result<(), ClientError> {
        let r = receiver;
        // A restarted window is told from the open one by its end. A
        // window someone else opens meanwhile ends the wait early; the read
        // is then as stale as without it, no worse.
        let before = self.pairing_window(r).ok().flatten();
        self.call(
            &r.owner,
            &r.path,
            RECEIVER_INTERFACE,
            "StartPairing",
            &(seconds,),
        )?;
        self.wait_for_pairing(r, |now| now.is_some() && now != before);
        Ok(())
    }

    /// Close the pairing window. Returns once the service reports it
    /// closed, like [`Client::start_pairing`].
    pub fn stop_pairing(&self, receiver: &Receiver) -> Result<(), ClientError> {
        let r = receiver;
        self.call(&r.owner, &r.path, RECEIVER_INTERFACE, "StopPairing", &())?;
        self.wait_for_pairing(r, |now| now.is_none());
        Ok(())
    }

    /// Let the service download and install Microsoft's firmware for
    /// `receiver` (interface 1.12). `accept_terms`: what the person said to
    /// [`crate::wording::FIRMWARE_ACCEPT`], never a value of the app's own.
    /// Returns when it is installed, which can take minutes. polkit may ask
    /// for a password, also for a client that is not interactive otherwise.
    pub fn install_firmware(
        &self,
        receiver: &Receiver,
        accept_terms: bool,
    ) -> Result<(), ClientError> {
        let r = receiver;
        let asking = Self {
            interactive: true,
            ..self.clone()
        };
        let args = (accept_terms,);
        asking.call(
            &r.owner,
            &r.path,
            RECEIVER_INTERFACE,
            "InstallFirmware",
            &args,
        )
    }

    /// When the open pairing window of `receiver` ends (`PairingEndsAt`),
    /// `None` while it is closed: a fresh read.
    fn pairing_window(&self, receiver: &Receiver) -> Result<Option<u64>, ClientError> {
        let props = PropertiesProxy::builder(&self.conn)
            .destination(destination(&receiver.owner))?
            .path(receiver.path.as_str())?
            .cache_properties(CacheProperties::No)
            .build()?;
        let iface = InterfaceName::try_from(RECEIVER_INTERFACE).map_err(zbus::Error::from)?;
        let props: Props = props.get_all(iface)?.into_iter().collect();
        let r = Receiver::from_props(&receiver.path, &props);
        Ok(r.pairing.then_some(r.pairing_ends_at))
    }

    /// The service accepts a pairing request before the driver acts on it,
    /// and reports the old state until then. Wait until `done`, at most
    /// [`PAIRING_SHOWS`]. The request was accepted either way, so a service
    /// that is slower, or gone, is not an error here.
    fn wait_for_pairing(&self, receiver: &Receiver, done: impl Fn(Option<u64>) -> bool) {
        let start = Instant::now();
        while let Ok(now) = self.pairing_window(receiver) {
            if done(now) || start.elapsed() >= PAIRING_SHOWS {
                return;
            }
            std::thread::sleep(PAIRING_POLL);
        }
    }

    /// Set the name (`""` clears it). Checked here first so the user gets
    /// the reason without a bus round trip.
    pub fn rename(&self, controller: &Controller, name: &str) -> Result<(), ClientError> {
        ruxone_ipc::validate_name(name).map_err(|e| ClientError::InvalidArgs(e.into()))?;
        let c = controller;
        self.call(&c.owner, &c.path, CONTROLLER_INTERFACE, "Rename", &(name,))
    }

    pub fn disconnect(&self, controller: &Controller) -> Result<(), ClientError> {
        let c = controller;
        self.call(&c.owner, &c.path, CONTROLLER_INTERFACE, "Disconnect", &())
    }

    /// Whether the Guide button may wake the PC (interface 1.3).
    pub fn set_controller_wake(&self, status: &Status, on: bool) -> Result<(), ClientError> {
        self.call(
            &status.owner,
            MANAGER_PATH,
            MANAGER_INTERFACE,
            "SetControllerWake",
            &(on,),
        )
    }

    /// Switch controllers off after `minutes` without use, 0 for never
    /// (interface 1.13). Another time starts anew for every controller.
    pub fn set_idle_power_off(&self, status: &Status, minutes: u32) -> Result<(), ClientError> {
        self.call(
            &status.owner,
            MANAGER_PATH,
            MANAGER_INTERFACE,
            "SetIdlePowerOff",
            &(minutes,),
        )
    }

    /// Whether a game's rumble also plays on the triggers (interface 1.6).
    pub fn set_trigger_rumble(&self, controller: &Controller, on: bool) -> Result<(), ClientError> {
        let c = controller;
        self.call(
            &c.owner,
            &c.path,
            CONTROLLER_INTERFACE,
            "SetTriggerRumble",
            &(on,),
        )
    }

    /// Whether a Chatpad on it may type (interface 1.16). Show
    /// [`crate::wording::CHATPAD_RISK`] before switching it on.
    pub fn set_chatpad(&self, controller: &Controller, on: bool) -> Result<(), ClientError> {
        self.controller_call(controller, "SetChatpad", &(on,))
    }

    /// Make a profile active (interface 1.9); it applies at once.
    pub fn select_profile(&self, controller: &Controller, name: &str) -> Result<(), ClientError> {
        self.controller_call(controller, "SelectProfile", &(name,))
    }

    /// Add a profile that leaves input unchanged (interface 1.9).
    pub fn add_profile(&self, controller: &Controller, name: &str) -> Result<(), ClientError> {
        if name.is_empty() {
            return Err(ClientError::InvalidArgs("profile name is empty".into()));
        }
        ruxone_ipc::validate_name(name).map_err(|e| ClientError::InvalidArgs(e.into()))?;
        self.controller_call(controller, "AddProfile", &(name,))
    }

    pub fn remove_profile(&self, controller: &Controller, name: &str) -> Result<(), ClientError> {
        self.controller_call(controller, "RemoveProfile", &(name,))
    }

    pub fn rename_profile(
        &self,
        controller: &Controller,
        name: &str,
        new_name: &str,
    ) -> Result<(), ClientError> {
        if new_name.is_empty() {
            return Err(ClientError::InvalidArgs("profile name is empty".into()));
        }
        ruxone_ipc::validate_name(new_name).map_err(|e| ClientError::InvalidArgs(e.into()))?;
        self.controller_call(controller, "RenameProfile", &(name, new_name))
    }

    /// Let `button` select the next profile while Guide is held, or no
    /// button with `off` (interface 1.19).
    pub fn set_profile_button(
        &self,
        controller: &Controller,
        button: &str,
    ) -> Result<(), ClientError> {
        self.controller_call(controller, "SetProfileButton", &(button,))
    }

    /// Change buttons of the active profile (interface 1.9): pairs of
    /// button and the button whose key it sends, or `off`.
    pub fn set_button_map(
        &self,
        controller: &Controller,
        map: &[(String, String)],
    ) -> Result<(), ClientError> {
        for (button, target) in map {
            if ruxone_ipc::remap::button(button).is_none() {
                return Err(ClientError::InvalidArgs(format!("unknown button {button}")));
            }
            if target != ruxone_ipc::remap::OFF && ruxone_ipc::remap::button(target).is_none() {
                return Err(ClientError::InvalidArgs(format!("unknown button {target}")));
            }
        }
        let map: HashMap<&str, &str> = map.iter().map(|(b, t)| (b.as_str(), t.as_str())).collect();
        self.controller_call(controller, "SetButtonMap", &(map,))
    }

    /// Every button of the active profile sends its own key again.
    pub fn reset_button_map(&self, controller: &Controller) -> Result<(), ClientError> {
        self.controller_call(controller, "ResetButtonMap", &())
    }

    /// Change tuning settings (interface 1.8); the others stay. The driver
    /// applies them at once and keeps them for this controller.
    pub fn set_tuning(
        &self,
        controller: &Controller,
        changes: &[(Setting, TuneValue)],
    ) -> Result<(), ClientError> {
        let args: HashMap<&str, zbus::zvariant::Value<'_>> =
            Tuning::arguments(changes).into_iter().collect();
        self.controller_call(controller, "SetTuning", &(args,))
    }

    /// Every tuning setting back to its default, the Guide light too.
    pub fn reset_tuning(&self, controller: &Controller) -> Result<(), ClientError> {
        self.controller_call(controller, "ResetTuning", &())
    }

    fn controller_call(
        &self,
        c: &Controller,
        method: &str,
        body: &impl CallArgs,
    ) -> Result<(), ClientError> {
        self.call(&c.owner, &c.path, CONTROLLER_INTERFACE, method, body)
    }

    /// Set the Guide light (interface 1.2). Since 1.8 the driver keeps it for
    /// the controller and reports what it keeps; the controller itself does
    /// not acknowledge a light.
    pub fn set_guide_light(
        &self,
        controller: &Controller,
        light: GuideLightSetting,
    ) -> Result<(), ClientError> {
        let c = controller;
        let (mode, brightness) = light.mode_and_brightness();
        self.call(
            &c.owner,
            &c.path,
            CONTROLLER_INTERFACE,
            "SetGuideLed",
            &(mode, brightness),
        )
    }

    /// Rumble it and blink its Guide light for a moment, with what the
    /// driver has of the two (interface 1.11). The service gives the light
    /// back by itself.
    pub fn identify(&self, controller: &Controller) -> Result<(), ClientError> {
        self.controller_call(controller, "Identify", &())
    }

    pub fn test_rumble(&self, controller: &Controller) -> Result<(), ClientError> {
        let c = controller;
        self.call(&c.owner, &c.path, CONTROLLER_INTERFACE, "TestRumble", &())
    }

    /// Ask the service for `InputPreview` of `controller` for `seconds`
    /// (interface 1.8; 0 stops it). The signal goes only to this
    /// connection; see [`crate::preview::StickPreview`].
    pub fn preview_input(&self, controller: &Controller, seconds: u32) -> Result<(), ClientError> {
        self.controller_call(controller, "PreviewInput", &(seconds,))
    }

    /// A client on a connection of its own (when the bus is known), so
    /// its signals and its closing touch nobody else. It never lets polkit
    /// ask: a background renewal must not pop up a password prompt. A
    /// client made with [`Client::from_connection`] shares its connection,
    /// whose listeners then last until that connection closes.
    pub(crate) fn own_connection(&self) -> Result<Self, ClientError> {
        Ok(match &self.bus {
            Some(bus) => Self {
                conn: open(bus)?,
                interactive: false,
                ..self.clone()
            },
            None => Self {
                interactive: false,
                ..self.clone()
            },
        })
    }

    /// Close the connection if it is this client's own.
    pub(crate) fn close(self) {
        if self.bus.is_some() {
            let _ = self.conn.close();
        }
    }

    /// Start following the service. Subscribes before the first read, so
    /// nothing between the two is lost. The watcher has a connection of
    /// its own (when the client knows its bus), closed when it is dropped,
    /// which also ends its listener threads.
    pub fn watch(&self) -> Result<Watcher, ClientError> {
        Watcher::new(self)
    }
}

/// What the apps offer for the Guide light (`SetGuideLed`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GuideLight {
    Off,
    Steady,
    /// Slow blink.
    Blinking,
}

/// A Guide light and its brightness level.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct GuideLightSetting {
    pub light: GuideLight,
    /// 1 to [`Self::LEVELS`]`.len()`; kept while the light is off.
    pub level: u8,
}

impl GuideLightSetting {
    /// Brightness per level (the interface takes 0 to 47). Level 5 is
    /// 20, what the driver itself uses when a controller connects.
    pub const LEVELS: [u8; 9] = [1, 5, 10, 15, 20, 26, 33, 40, 47];
    pub const DEFAULT_LEVEL: u8 = 5;

    /// What the driver sets at connect: steady at the default level.
    pub const AT_CONNECT: Self = Self {
        light: GuideLight::Steady,
        level: Self::DEFAULT_LEVEL,
    };

    pub fn levels() -> u8 {
        u8::try_from(Self::LEVELS.len()).unwrap_or(u8::MAX)
    }

    pub fn brightness(self) -> u8 {
        let at = usize::from(self.level.clamp(1, Self::levels())) - 1;
        Self::LEVELS[at]
    }

    /// `SetGuideLed` arguments: mode 0 off, 1 solid, 3 slow blink.
    pub fn mode_and_brightness(self) -> (u8, u8) {
        match self.light {
            GuideLight::Off => (0, 0),
            GuideLight::Steady => (1, self.brightness()),
            GuideLight::Blinking => (3, self.brightness()),
        }
    }

    /// From `guide-mode` and `guide-brightness` as the driver keeps them:
    /// the nearest level; a mode the apps do not offer reads as steady.
    pub fn from_mode(mode: u8, brightness: u8) -> Self {
        let level = Self::LEVELS
            .iter()
            .enumerate()
            .min_by_key(|(_, b)| b.abs_diff(brightness))
            .map_or(Self::DEFAULT_LEVEL, |(i, _)| {
                u8::try_from(i + 1).unwrap_or(Self::DEFAULT_LEVEL)
            });
        match mode {
            0 => Self::AT_CONNECT.with_light(GuideLight::Off),
            3 => Self {
                light: GuideLight::Blinking,
                level,
            },
            _ => Self {
                light: GuideLight::Steady,
                level,
            },
        }
    }

    pub fn with_light(self, light: GuideLight) -> Self {
        Self { light, ..self }
    }

    /// One level brighter (or dimmer with `up` false); an off light comes
    /// on steady.
    pub fn step(self, up: bool) -> Self {
        let level = if up {
            (self.level + 1).min(Self::levels())
        } else {
            self.level.saturating_sub(1).max(1)
        };
        let light = match self.light {
            GuideLight::Off => GuideLight::Steady,
            other => other,
        };
        Self { light, level }
    }
}

/// Method arguments: `()` or a one-element tuple.
trait CallArgs {
    fn call(&self, proxy: &Proxy<'_>, method: &str, flags: Flags) -> Result<(), ClientError>;
}

type Flags = enumflags2::BitFlags<MethodFlags>;

impl<T> CallArgs for T
where
    T: serde::Serialize + zbus::zvariant::DynamicType,
{
    fn call(&self, proxy: &Proxy<'_>, method: &str, flags: Flags) -> Result<(), ClientError> {
        proxy.call_with_flags::<_, _, ()>(method, flags, self)?;
        Ok(())
    }
}

enum Wake {
    Changed,
    /// The receiver's name (`receiver0`) and the controller's path.
    Paired(String, String),
    /// The instance `owner` said that the receiver at `path` was unplugged
    /// (`gone`) or that it is there.
    Receiver {
        owner: String,
        path: String,
        gone: bool,
    },
}

/// What the signals before a read said that the read may not show.
#[derive(Default)]
struct Seen {
    /// As in [`Wake::Paired`].
    paired: Vec<(String, String)>,
    /// Receivers last said to be gone: service instance and path.
    unplugged: HashSet<(String, String)>,
}

impl Seen {
    fn note(&mut self, wake: Wake) {
        match wake {
            Wake::Changed => {}
            Wake::Paired(receiver, controller) => self.paired.push((receiver, controller)),
            Wake::Receiver { owner, path, gone } => {
                if gone {
                    self.unplugged.insert((owner, path));
                } else {
                    self.unplugged.remove(&(owner, path));
                }
            }
        }
    }
}

/// Follows the service: [`Watcher::next`] waits for a change and returns
/// the events since the last read. The service may stop and start again;
/// the watcher keeps going and reports it.
pub struct Watcher {
    client: Client,
    /// Closed on drop when the watcher opened it.
    own_connection: bool,
    wakes: Rx<Wake>,
    last: Option<Status>,
    unanswered: Unanswered,
    /// Unique name of the driver service's instance, for trusting `Paired`.
    owner: Arc<Mutex<String>>,
}

/// Collect signals this long after the first one before re-reading, so a
/// burst of property changes becomes one read.
const SETTLE: Duration = Duration::from_millis(30);
const SETTLE_MAX: Duration = Duration::from_millis(250);

impl Watcher {
    fn new(parent: &Client) -> Result<Self, ClientError> {
        let (client, own_connection) = match &parent.bus {
            Some(bus) => (
                Client {
                    conn: open(bus)?,
                    ..parent.clone()
                },
                true,
            ),
            None => (parent.clone(), false),
        };
        let (tx, rx) = mpsc::channel();
        // Property changes from anyone only cause a re-read; `Paired` is
        // trusted only from the service's own unique name (below).
        let objects = MatchRule::builder()
            .msg_type(MessageType::Signal)
            // Of both services.
            .path_namespace("/org/ruxone")?
            .build();
        let owner_rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg0ns("org.ruxone")?
            .build();
        let owner = Arc::new(Mutex::new(String::new()));
        spawn_listener(&client.conn, objects, tx.clone(), Arc::clone(&owner))?;
        spawn_listener(&client.conn, owner_rule, tx, Arc::clone(&owner))?;
        let mut watcher = Self {
            client,
            own_connection,
            wakes: rx,
            last: None,
            unanswered: Unanswered::default(),
            owner,
        };
        watcher.last = watcher.read()?;
        Ok(watcher)
    }

    /// A read that turns "no service" into `None`, and remembers the
    /// service's unique bus name.
    fn read(&mut self) -> Result<Option<Status>, ClientError> {
        let read = self
            .client
            .status_after(self.last.as_ref(), &mut self.unanswered);
        let status = match read {
            Ok(s) => Some(s),
            // `NotFound`: it is leaving, and still has its name.
            Err(ClientError::NoService | ClientError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        *self.owner.lock().unwrap_or_else(PoisonError::into_inner) =
            status.as_ref().map(|s| s.owner.clone()).unwrap_or_default();
        // One that was due and is not asked again has left.
        let now = Instant::now();
        self.unanswered.0.retain(|_, (again, _)| *again > now);
        Ok(status)
    }

    /// The last read; `None` while neither service runs.
    pub fn current(&self) -> Option<&Status> {
        self.last.as_ref()
    }

    /// Events since the last call, as soon as something changes; an empty
    /// list when `timeout` passes first.
    pub fn next(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, ClientError> {
        // A service that did not answer may do so later without a signal.
        let again = self.unanswered.0.values().map(|(again, _)| *again).min();
        let again = again.map(|at| at.saturating_duration_since(Instant::now()));
        let first = match [timeout, again].into_iter().flatten().min() {
            Some(t) => match self.wakes.recv_timeout(t) {
                Ok(w) => Some(w),
                Err(RecvTimeoutError::Timeout) if again == Some(t) => None,
                Err(RecvTimeoutError::Timeout) => return Ok(Vec::new()),
                Err(RecvTimeoutError::Disconnected) => return Err(lost()),
            },
            None => Some(self.wakes.recv().map_err(|_| lost())?),
        };
        let mut seen = Seen::default();
        if let Some(first) = first {
            seen.note(first);
        }
        self.settle(&mut seen)?;
        let mut now = self.read()?;
        if left(self.last.as_ref(), now.as_ref()) {
            // It stopped before this read: its last signals may have come
            // after the wait above. What the next instance says meanwhile
            // needs another read.
            self.settle(&mut seen)?;
            now = self.read()?;
        }
        let Seen { paired, unplugged } = seen;
        let mut events = Vec::new();
        // ruxone-us stops with its last receiver, often before this read:
        // what it said last is then only in its signals.
        if let Some(old) = &mut self.last
            && now.as_ref().is_none_or(|new| new.owner != old.owner)
        {
            let before = old.clone();
            for r in &mut old.receivers {
                if unplugged.contains(&(before.owner.clone(), r.path.clone())) {
                    r.unplug();
                }
            }
            events = diff(Some(&before), Some(old));
        }
        events.extend(diff(self.last.as_ref(), now.as_ref()));
        for (receiver, path) in paired {
            let controller = now
                .as_ref()
                .and_then(|s| s.controller_by_path(&path))
                .cloned()
                .unwrap_or_else(|| Controller {
                    path,
                    ..Controller::default()
                });
            events.push(Event::Paired {
                receiver,
                controller,
            });
        }
        self.last = now;
        Ok(events)
    }

    /// Note signals until none came for [`SETTLE`].
    fn settle(&self, seen: &mut Seen) -> Result<(), ClientError> {
        let start = Instant::now();
        while start.elapsed() < SETTLE_MAX {
            match self.wakes.recv_timeout(SETTLE) {
                Ok(w) => seen.note(w),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Err(lost()),
            }
        }
        Ok(())
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Closing the socket ends the listener threads' iterators.
        if self.own_connection {
            let _ = self.client.conn.clone().close();
        }
    }
}

/// Whether a service of `old` is not there any more, or another instance.
fn left(old: Option<&Status>, new: Option<&Status>) -> bool {
    let driver = |s: Option<&Status>| s.map(|s| s.owner.clone()).filter(|o| !o.is_empty());
    let pads = |s: Option<&Status>| s.and_then(|s| s.pads.as_ref()).map(|p| p.owner.clone());
    (driver(old).is_some() && driver(old) != driver(new))
        || (pads(old).is_some() && pads(old) != pads(new))
}

fn lost() -> ClientError {
    ClientError::Bus("connection to the bus lost".into())
}

/// What a signal says about a receiver being there: `receiver0` changes its
/// state, the object of any other comes and goes.
fn receiver_wake(msg: &zbus::Message) -> Option<Wake> {
    type Properties = HashMap<String, OwnedValue>;
    let header = msg.header();
    let body = msg.body();
    let (path, gone) = match header.member()?.as_str() {
        "PropertiesChanged" => {
            let (interface, changed, _): (String, Properties, Vec<String>) =
                body.deserialize().ok()?;
            let state = <&str>::try_from(changed.get("State")?).ok()?;
            if interface != RECEIVER_INTERFACE {
                return None;
            }
            let gone = ReceiverState::parse(state) == Some(ReceiverState::Absent);
            (header.path()?.to_string(), gone)
        }
        "InterfacesAdded" => {
            let (path, interfaces): (OwnedObjectPath, HashMap<String, Properties>) =
                body.deserialize().ok()?;
            interfaces.get(RECEIVER_INTERFACE)?;
            (path.to_string(), false)
        }
        "InterfacesRemoved" => {
            let (path, interfaces): (OwnedObjectPath, Vec<String>) = body.deserialize().ok()?;
            interfaces.iter().find(|i| *i == RECEIVER_INTERFACE)?;
            (path.to_string(), true)
        }
        _ => return None,
    };
    let owner = header.sender()?.to_string();
    Some(Wake::Receiver { owner, path, gone })
}

/// A thread that turns matching signals into wakes. It ends when the
/// connection closes (the watcher's drop) or the watcher is gone.
fn spawn_listener(
    conn: &Connection,
    rule: MatchRule<'static>,
    tx: Sender<Wake>,
    owner: Arc<Mutex<String>>,
) -> Result<(), ClientError> {
    let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
    std::thread::Builder::new()
        .name("ruxone-watch".into())
        .spawn(move || {
            for msg in iter {
                let Ok(msg) = msg else { break };
                let header = msg.header();
                let is = |i: &str, m: &str| {
                    header.interface().is_some_and(|x| x.as_str() == i)
                        && header.member().is_some_and(|x| x.as_str() == m)
                };
                // A preview of this connection is not a change of state.
                if is(CONTROLLER_INTERFACE, "InputPreview") {
                    continue;
                }
                let from_service = || {
                    let owner = owner.lock().unwrap_or_else(PoisonError::into_inner);
                    header
                        .sender()
                        .is_some_and(|s| !owner.is_empty() && s.as_str() == owner.as_str())
                };
                let wake = if is(RECEIVER_INTERFACE, "Paired") {
                    match msg.body().deserialize::<OwnedObjectPath>() {
                        Ok(p) if from_service() => Wake::Paired(
                            header
                                .path()
                                .and_then(|r| r.as_str().rsplit('/').next())
                                .unwrap_or_default()
                                .to_owned(),
                            p.as_str().to_owned(),
                        ),
                        _ => Wake::Changed,
                    }
                } else {
                    receiver_wake(&msg).unwrap_or(Wake::Changed)
                };
                if tx.send(wake).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| ClientError::Failed(format!("cannot start a thread: {e}")))?;
    Ok(())
}
