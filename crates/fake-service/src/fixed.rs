// SPDX-License-Identifier: GPL-2.0-or-later
//! A service with fixed answers, for what the real server cannot be: one
//! from before `Features` (interface 1.9), one with any list, or one whose
//! controller has all the versions of interface 1.15. One
//! receiver, one controller; it accepts what it is asked for and changes
//! nothing.

use std::collections::HashMap;

use ruxone_ipc::features;
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::fdo::ObjectManager;
use zbus::interface;
use zbus::object_server::Interface;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const RECEIVER: &str = "/org/ruxone/Manager1/receiver0";
const CONTROLLER: &str = "/org/ruxone/Manager1/controller1";

fn path(p: &'static str) -> OwnedObjectPath {
    ObjectPath::from_static_str_unchecked(p).into()
}

/// The manager, with `Features` only where it is given one: a 1.9 service
/// does not have the property at all.
macro_rules! manager {
    ($name:ident, $version:literal $(, $features:item)?) => {
        #[interface(name = "org.ruxone.Manager1")]
        impl $name {
            fn set_controller_wake(&self, _enabled: bool) {}
            #[zbus(property)]
            fn version(&self) -> u32 {
                $version
            }
            #[zbus(property)]
            fn backend(&self) -> &str {
                "ruxone-us"
            }
            #[zbus(property)]
            fn backend_version(&self) -> &str {
                "0.1.0-fake"
            }
            #[zbus(property)]
            fn supported_products(&self) -> Vec<u16> {
                vec![0x02fe]
            }
            #[zbus(property)]
            fn receivers(&self) -> Vec<OwnedObjectPath> {
                vec![path(RECEIVER)]
            }
            #[zbus(property)]
            fn controller_wake(&self) -> &str {
                "on"
            }
            $($features)?
        }
    };
}

struct Older;
manager!(Older, 9);

struct Listing(Vec<String>);
manager!(
    Listing,
    10,
    #[zbus(property)]
    fn features(&self) -> Vec<String> {
        self.0.clone()
    }
);

struct Versioned(Vec<String>);
manager!(
    Versioned,
    15,
    #[zbus(property)]
    fn features(&self) -> Vec<String> {
        self.0.clone()
    }
);

struct Receiver;

#[interface(name = "org.ruxone.Manager1.Receiver")]
impl Receiver {
    fn start_pairing(&self, _timeout: u32) {}
    fn stop_pairing(&self) {}
    #[zbus(property)]
    fn state(&self) -> &str {
        "ready"
    }
    #[zbus(property)]
    fn vendor_id(&self) -> u16 {
        0x045e
    }
    #[zbus(property)]
    fn product_id(&self) -> u16 {
        0x02fe
    }
    #[zbus(property)]
    fn channel(&self) -> u16 {
        165
    }
    #[zbus(property)]
    fn controllers(&self) -> Vec<OwnedObjectPath> {
        vec![path(CONTROLLER)]
    }
}

/// The controller, with the properties of later versions only where it is
/// given them.
macro_rules! controller {
    ($name:ident $(, $later:item)*) => {
        #[interface(name = "org.ruxone.Manager1.Controller")]
        impl $name {
            fn disconnect(&self) {}
            fn rename(&self, _name: &str) {}
            fn set_guide_led(&self, _mode: u8, _brightness: u8) {}
            fn set_tuning(&self, _settings: HashMap<String, OwnedValue>) {}
            fn reset_tuning(&self) {}
            fn set_button_map(&self, _map: HashMap<String, String>) {}
            fn reset_button_map(&self) {}
            fn add_profile(&self, _name: &str) {}
            fn select_profile(&self, _name: &str) {}
            fn preview_input(&self, _seconds: u32) {}
            fn set_trigger_rumble(&self, _enabled: bool) {}
            fn test_rumble(&self) {}
            #[zbus(property)]
            fn receiver(&self) -> OwnedObjectPath {
                path(RECEIVER)
            }
            #[zbus(property)]
            fn state(&self) -> &str {
                "connected"
            }
            #[zbus(property)]
            fn vendor_id(&self) -> u16 {
                0x045e
            }
            #[zbus(property)]
            fn product_id(&self) -> u16 {
                0x0b12
            }
            #[zbus(property)]
            fn model(&self) -> &str {
                "Xbox Series X|S controller"
            }
            #[zbus(property)]
            fn battery_type(&self) -> &str {
                "standard"
            }
            #[zbus(property)]
            fn battery_level(&self) -> &str {
                "high"
            }
            #[zbus(property)]
            fn charging_state(&self) -> &str {
                "discharging"
            }
            #[zbus(property)]
            fn id(&self) -> String {
                "0123456789abcdef".repeat(2)
            }
            #[zbus(property)]
            fn id_stable(&self) -> bool {
                true
            }
            #[zbus(property)]
            fn name(&self) -> &str {
                "Couch"
            }
            #[zbus(property)]
            fn slot(&self) -> u8 {
                1
            }
            #[zbus(property)]
            fn trigger_rumble(&self) -> &str {
                "off"
            }
            #[zbus(property)]
            fn profiles(&self) -> Vec<String> {
                vec!["Default".into(), "Racing".into()]
            }
            #[zbus(property)]
            fn active_profile(&self) -> &str {
                "Default"
            }
            #[zbus(property)]
            fn button_map(&self) -> HashMap<String, String> {
                HashMap::new()
            }
            #[zbus(property)]
            fn tuning(&self) -> HashMap<String, Value<'static>> {
                HashMap::from([
                    ("rumble".to_owned(), Value::from(100_u8)),
                    ("left-inner".to_owned(), Value::from(10_u8)),
                ])
            }
            $($later)*
        }
    };
}

struct Controller;
controller!(Controller);

/// What a [`FixedService::versions`] controller reports about itself.
#[derive(Clone, Copy, Debug)]
pub struct Versions {
    /// All four numbers; `FirmwareVersion` gets the first two.
    pub firmware: &'static str,
    pub hardware: &'static str,
    pub authenticated: bool,
}

controller!(
    Versions,
    #[zbus(property)]
    fn firmware_version(&self) -> String {
        let numbers: Vec<&str> = self.firmware.split('.').take(2).collect();
        numbers.join(".")
    },
    #[zbus(property)]
    fn firmware_version_full(&self) -> &str {
        self.firmware
    },
    #[zbus(property)]
    fn hardware_version(&self) -> &str {
        self.hardware
    },
    #[zbus(property)]
    fn authenticated(&self) -> bool {
        self.authenticated
    }
);

/// The fixed service; it leaves the bus when dropped.
pub struct FixedService {
    connection: Connection,
}

impl FixedService {
    /// Interface 1.9, without a feature list.
    pub fn older(address: &str) -> zbus::Result<Self> {
        Self::serve(address, Older, Controller)
    }

    /// Interface 1.10 with this list, whatever the methods accept.
    pub fn listing(address: &str, features: &[&str]) -> zbus::Result<Self> {
        let list = features.iter().map(|&f| f.to_owned()).collect();
        Self::serve(address, Listing(list), Controller)
    }

    /// Interface 1.15, whose controller has these versions.
    pub fn versions(address: Option<&str>, versions: Versions) -> zbus::Result<Self> {
        let list = features::ALL.iter().map(|&f| f.to_owned()).collect();
        let builder = match address {
            Some(a) => Builder::address(a)?,
            None => Builder::session()?,
        };
        Self::serve_on(builder, Versioned(list), versions)
    }

    fn serve(
        address: &str,
        manager: impl Interface,
        controller: impl Interface,
    ) -> zbus::Result<Self> {
        Self::serve_on(Builder::address(address)?, manager, controller)
    }

    fn serve_on(
        builder: Builder<'_>,
        manager: impl Interface,
        controller: impl Interface,
    ) -> zbus::Result<Self> {
        let connection = builder
            .serve_at("/org/ruxone/Manager1", ObjectManager)?
            .serve_at("/org/ruxone/Manager1", manager)?
            .serve_at(RECEIVER, Receiver)?
            .serve_at(CONTROLLER, controller)?
            .name("org.ruxone.Manager1")?
            .build()?;
        Ok(Self { connection })
    }
}

impl Drop for FixedService {
    fn drop(&mut self) {
        let _ = self.connection.clone().close();
    }
}
