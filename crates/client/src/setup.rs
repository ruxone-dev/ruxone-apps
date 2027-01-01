// SPDX-License-Identifier: GPL-2.0-or-later
//! What is installed on this computer, which driver fits it, and the
//! commands that install it. Everything is read from files that every user
//! may read, and nothing is changed: the person runs the commands.
//!
//! The commands are those of <https://www.ruxone.org> and, for ruxone-us,
//! of its README. Change them here when they change there; a test compares
//! them with a checkout of the website beside this repository.

use std::fs;
use std::path::Path;

use crate::installer::Reason;

/// Receivers the drivers know, all of Microsoft (`045e`).
pub const RECEIVERS: [&str; 4] = ["02e6", "02fe", "02f9", "091e"];
/// Those that Linux's Wi-Fi driver `mt76x2u` takes.
pub const WIFI_TAKES: [&str; 2] = ["02e6", "02fe"];

const TERMS: Link = Link {
    label: "Microsoft Terms of Use",
    url: crate::wording::FIRMWARE_TERMS,
};
const WEBSITE: Link = Link {
    label: "Install steps on ruxone.org",
    url: "https://www.ruxone.org/#install",
};
const XONE: Link = Link {
    label: "xone",
    url: "https://github.com/dlundqvist/xone#readme",
};
const XPADNEO: Link = Link {
    label: "xpadneo",
    url: "https://github.com/atar-axis/xpadneo#readme",
};
const COPR: &str = "From COPR, where Fedora users publish packages. Updates then come with those \
                    of your system. If you installed a driver from source or the package \
                    ruxone-firmware from a release before, remove that first; ruxone.org says how.";
const RUXONED_DOC: &str = "https://github.com/ruxone-dev/ruxone-us/blob/main/docs/dbus.md#ruxoned";

/// Our three drivers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Driver {
    Ruxone,
    RuxoneC,
    RuxoneUs,
}

impl Driver {
    /// Its name, also of its repository.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ruxone => "ruxone",
            Self::RuxoneC => "ruxone-c",
            Self::RuxoneUs => "ruxone-us",
        }
    }

    fn readme(self) -> Link {
        match self {
            Self::Ruxone => Link {
                label: "ruxone on GitHub",
                url: "https://github.com/ruxone-dev/ruxone#installing",
            },
            Self::RuxoneC => Link {
                label: "ruxone-c on GitHub",
                url: "https://github.com/ruxone-dev/ruxone-c#installing",
            },
            Self::RuxoneUs => Link {
                label: "ruxone-us on GitHub",
                url: "https://github.com/ruxone-dev/ruxone-us#install",
            },
        }
    }

    fn releases(self) -> Link {
        match self {
            Self::Ruxone => Link {
                label: "Downloads of ruxone",
                url: "https://github.com/ruxone-dev/ruxone/releases/latest",
            },
            Self::RuxoneC => Link {
                label: "Downloads of ruxone-c",
                url: "https://github.com/ruxone-dev/ruxone-c/releases/latest",
            },
            Self::RuxoneUs => Link {
                label: "Downloads of ruxone-us",
                url: "https://github.com/ruxone-dev/ruxone-us/releases/latest",
            },
        }
    }

    /// How to change to it from another driver.
    fn changing(self) -> Link {
        let url = match self {
            Self::Ruxone => {
                "https://github.com/ruxone-dev/ruxone/blob/main/docs/comparison.md#with-another-driver-installed"
            }
            Self::RuxoneC => {
                "https://github.com/ruxone-dev/ruxone-c/blob/main/docs/comparison.md#with-another-driver-installed"
            }
            Self::RuxoneUs => {
                "https://github.com/ruxone-dev/ruxone-us/blob/main/docs/install.md#other-drivers"
            }
        };
        let label = match self {
            Self::Ruxone => "Changing to ruxone",
            Self::RuxoneC => "Changing to ruxone-c",
            Self::RuxoneUs => "Changing to ruxone-us",
        };
        Link { label, url }
    }
}

/// A kernel module on this computer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Module {
    #[default]
    Missing,
    /// Its source is there, but not the module for the running kernel.
    NotBuilt,
    Installed,
    Loaded,
}

impl Module {
    fn text(self) -> &'static str {
        match self {
            Self::Missing => "Not installed",
            Self::NotBuilt => "Installed, but not built for this kernel",
            Self::Installed => "Installed, not loaded",
            Self::Loaded => "Installed and loaded",
        }
    }
}

/// A service on this computer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Service {
    #[default]
    Missing,
    Installed,
    Running,
}

impl Service {
    fn text(self) -> &'static str {
        match self {
            Self::Missing => "Not installed",
            Self::Installed => "Installed, not running",
            Self::Running => "Installed and running",
        }
    }
}

/// A receiver that is plugged in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plugged {
    /// USB product, as `02fe`.
    pub product: String,
    /// The driver that has it, by its name in the kernel.
    pub driver: Option<String>,
}

/// The systems with install steps of their own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum System {
    Arch,
    Fedora,
    /// Ubuntu 26.10.
    UbuntuRust,
    /// Ubuntu 26.04.
    Ubuntu,
    Debian,
    Tumbleweed,
    Other,
    /// Programs cannot be added to `/usr` in the usual way.
    ReadOnly,
}

/// What the page knows about this computer.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Facts {
    /// `ID`, `VERSION_ID` and `PRETTY_NAME` of os-release.
    id: String,
    version: String,
    name: String,
    image_based: bool,
    /// The running kernel's release.
    kernel: String,
    /// Arch: the package of the running kernel.
    kernel_package: Option<String>,
    /// `x86_64`, …
    arch: &'static str,
    /// `None` when the firmware's answer cannot be read.
    pub secure_boot: Option<bool>,
    pub receivers: Vec<Plugged>,
    pub ruxone: Module,
    pub ruxone_c: Module,
    /// The service `ruxone-usd`.
    pub ruxone_us: Service,
    pub ruxoned: Service,
    /// xone, or xonedo with the same module.
    pub xone: Module,
    pub xpadneo: Module,
    /// The file in `/etc/modprobe.d` that keeps the module from loading.
    ruxone_off: Option<String>,
    ruxone_c_off: Option<String>,
    /// The running kernel's configuration lacks what ruxone needs.
    no_rust: bool,
    /// The certificate of kernel modules is where Ubuntu keeps it.
    shim_certificate: bool,
    /// There is no firmware file for a receiver that is plugged in, or none
    /// at all.
    no_firmware: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    pub label: &'static str,
    pub url: &'static str,
}

/// One thing to do.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Step {
    pub title: String,
    /// May be empty.
    pub text: String,
    pub links: Vec<Link>,
    /// Lines for a terminal.
    pub command: Option<String>,
}

/// What the page recommends.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Advice {
    pub title: String,
    pub text: String,
    pub steps: Vec<Step>,
    pub links: Vec<Link>,
}

/// The way to a driver that was begun. Its steps stay on the page while the
/// driver gets installed, as those after that still count, and end when the
/// driver's service answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Begun {
    /// The computer as it was then.
    from: Option<Facts>,
    /// A service answered since the facts were read, so they may be from
    /// before its installation.
    old: bool,
}

impl Begun {
    /// The facts for [`Self::follow`] were just read.
    pub fn facts_read(&mut self) {
        self.old = false;
    }

    /// `status` is what `link` came with. `ruxone-pads` alone is no driver.
    pub fn follow(&mut self, link: &crate::Link, status: Option<&crate::Status>, facts: &Facts) {
        use crate::Link::{NoController, NoService, Up};
        if !matches!(link, Up | NoController | NoService) {
            return;
        }
        if status.is_some_and(crate::Status::driver_runs) {
            self.from = None;
            self.old = true;
        } else if self.old {
        } else if facts.nothing_installed() {
            self.from = Some(facts.clone());
        } else {
            // Something got installed. Without steps, nothing is left to do
            // of the old advice.
            self.from.take_if(|from| from.advice().steps.is_empty());
        }
    }

    /// The setup page opens by itself: nobody answers, and there was neither
    /// a driver nor a service of ours. An installed one that does not run is
    /// usual while no receiver is plugged in.
    pub fn stands_in(&self, link: &crate::Link) -> bool {
        *link == crate::Link::NoService && self.from.is_some()
    }

    /// The steps begun, else what fits the computer as it is.
    pub fn advice(&self, facts: &Facts) -> Advice {
        let Some(from) = &self.from else {
            return facts.advice();
        };
        // An adapter is often plugged in only later.
        let now = Facts {
            receivers: facts.receivers.clone(),
            ..from.clone()
        };
        now.advice()
    }
}

/// Drivers for the other ways to connect a controller, with a link to
/// their own instructions where they need any.
pub const OTHERS: [(&str, &str, Option<Link>); 3] = [
    ("Cable", "xpad, which is already part of Linux", None),
    (
        "Bluetooth",
        "xpadneo, a driver of its own that can stay installed beside ours",
        Some(XPADNEO),
    ),
    (
        "Xbox Wireless Adapter, without these apps",
        "xone, which is proven on far more hardware",
        Some(XONE),
    ),
];

impl Facts {
    /// Read them from the system whose root folder is `root`: `/`, or a
    /// recorded one.
    pub fn read(root: &Path) -> Self {
        let text = |path: &str| fs::read_to_string(root.join(path)).unwrap_or_default();
        let os = [text("etc/os-release"), text("usr/lib/os-release")]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        let kernel = text("proc/sys/kernel/osrelease").trim().to_owned();
        let modules = root.join("lib/modules").join(&kernel);
        let built = if kernel.is_empty() {
            Vec::new()
        } else {
            module_names(&fs::read_to_string(modules.join("modules.dep")).unwrap_or_default())
        };
        let sources = names(&root.join("usr/src"));
        let module = |name: &str, source: &str| {
            if root.join("sys/module").join(name).exists() {
                Module::Loaded
            } else if built.iter().any(|b| b == name) {
                Module::Installed
            } else if sources.iter().any(|s| is_source_of(s, source)) {
                Module::NotBuilt
            } else {
                Module::Missing
            }
        };
        let service = |program: &str, unit: &str| {
            // The folder is there exactly while systemd runs the unit.
            let running = root.join("sys/fs/cgroup/system.slice").join(unit);
            if running.exists() {
                Service::Running
            } else if root.join("usr/bin").join(program).exists() {
                Service::Installed
            } else {
                Service::Missing
            }
        };
        let value = |key| os_value(&os, key);
        Self {
            id: value("ID"),
            version: value("VERSION_ID"),
            name: value("PRETTY_NAME"),
            image_based: root.join("run/ostree-booted").exists()
                || root.join("usr/sbin/transactional-update").exists()
                || read_only(&text("proc/self/mounts")),
            kernel_package: fs::read_to_string(modules.join("pkgbase"))
                .ok()
                .map(|p| p.trim().to_owned())
                .filter(|p| is_package_name(p)),
            kernel,
            arch: std::env::consts::ARCH,
            secure_boot: secure_boot(root),
            no_firmware: no_firmware(root, &receivers(root)),
            receivers: receivers(root),
            ruxone: module("ruxone", "ruxone"),
            ruxone_c: module("ruxone_c", "ruxone-c"),
            ruxone_us: service("ruxone-usd", "ruxone-us.service"),
            ruxoned: service("ruxoned", "ruxoned.service"),
            xone: match module("xone_dongle", "xone") {
                Module::Missing => module("xone_dongle", "xonedo"),
                found => found,
            },
            xpadneo: module("hid_xpadneo", "hid-xpadneo"),
            ruxone_off: switched_off(root, "ruxone"),
            ruxone_c_off: switched_off(root, "ruxone_c"),
            no_rust: lacks_rust(&[
                fs::read_to_string(modules.join("build/include/config/auto.conf")).ok(),
                fs::read_to_string(modules.join("config")).ok(),
            ]),
            shim_certificate: root.join("var/lib/shim-signed/mok/MOK.der").exists(),
        }
    }

    /// Neither a driver nor a service of ours is here: a new user.
    pub fn nothing_installed(&self) -> bool {
        self.ruxone == Module::Missing
            && self.ruxone_c == Module::Missing
            && self.ruxone_us == Service::Missing
            && self.ruxoned == Service::Missing
    }

    /// Title and value of each fact about the computer.
    pub fn computer(&self) -> Vec<(&'static str, String)> {
        let or = |text: &str| {
            if text.is_empty() {
                "Unknown".to_owned()
            } else {
                text.to_owned()
            }
        };
        let mut rows = vec![
            ("System", or(&self.name)),
            ("Kernel", or(&self.kernel)),
            (
                "Secure Boot",
                match self.secure_boot {
                    Some(true) => "On",
                    Some(false) => "Off",
                    None => "Unknown",
                }
                .to_owned(),
            ),
        ];
        if self.receivers.is_empty() {
            rows.push(("Xbox Wireless Adapter", "Not plugged in".to_owned()));
        }
        for r in &self.receivers {
            let holder = match r.driver.as_deref() {
                None => "no driver has it".to_owned(),
                Some("usbfs") if self.ruxone_us == Service::Running => "used by ruxone-us".into(),
                Some("usbfs") => "used by a program".to_owned(),
                Some("ruxone_c") => "used by ruxone-c".to_owned(),
                Some("xone-dongle") => "used by xone".to_owned(),
                Some("mt76x2u") => "taken by mt76x2u, a Wi-Fi driver".to_owned(),
                Some(name) => format!("used by {name}"),
            };
            rows.push((
                "Xbox Wireless Adapter",
                format!("045e:{}, {holder}", r.product),
            ));
        }
        rows
    }

    /// Title, what it is, and whether it is here, for each driver and
    /// service.
    pub fn drivers(&self) -> [(&'static str, &'static str, &'static str); 6] {
        [
            ("ruxone", "Kernel module in Rust", self.ruxone.text()),
            ("ruxone-c", "Kernel module in C", self.ruxone_c.text()),
            (
                "ruxoned",
                "Service that connects the apps with ruxone or ruxone-c",
                self.ruxoned.text(),
            ),
            (
                "ruxone-us",
                "Driver without a kernel module",
                self.ruxone_us.text(),
            ),
            ("xone", "Another driver for the adapter", self.xone.text()),
            ("xpadneo", "Driver for Bluetooth", self.xpadneo.text()),
        ]
    }

    fn system(&self) -> System {
        if self.image_based || matches!(self.id.as_str(), "steamos" | "nixos") {
            return System::ReadOnly;
        }
        if self.arch != "x86_64" {
            return System::Other;
        }
        match (self.id.as_str(), self.version.as_str()) {
            ("arch", _) => System::Arch,
            ("fedora", "44" | "45") => System::Fedora,
            ("ubuntu", "26.10") => System::UbuntuRust,
            ("ubuntu", "26.04") => System::Ubuntu,
            // Only stable releases have a number.
            ("debian", "") => System::Debian,
            ("opensuse-tumbleweed", _) => System::Tumbleweed,
            _ => System::Other,
        }
    }

    /// As `BUILD_EXCLUSIVE_KERNEL` in the drivers' `dkms.conf` has it.
    fn supports_kernel(&self, driver: Driver) -> bool {
        let mut parts = self
            .kernel
            .split(|c: char| !c.is_ascii_digit())
            .map(|n| n.parse().unwrap_or(0));
        let kernel: (u32, u32) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        match driver {
            Driver::Ruxone => kernel >= (7, 2) && !self.no_rust,
            // 6.18 is a long-term kernel; 6.19 never got what is needed.
            Driver::RuxoneC => kernel >= (7, 0) || kernel == (6, 18),
            Driver::RuxoneUs => true,
        }
    }

    /// The kernel module that this system can build, if any.
    fn module_for(&self) -> Option<Driver> {
        match self.system() {
            System::Arch if self.supports_kernel(Driver::Ruxone) => Some(Driver::Ruxone),
            System::Arch if self.supports_kernel(Driver::RuxoneC) => Some(Driver::RuxoneC),
            // An older kernel there is one that was not updated yet, which
            // the steps begin with.
            System::Fedora | System::UbuntuRust => Some(Driver::Ruxone),
            System::Ubuntu | System::Debian | System::Tumbleweed => Some(Driver::RuxoneC),
            System::Arch | System::Other | System::ReadOnly => None,
        }
    }

    /// The driver to install on a computer without one, and why.
    fn choice(&self) -> (Driver, String) {
        let system = if self.name.is_empty() {
            "this system"
        } else {
            &self.name
        };
        match (self.module_for(), self.secure_boot) {
            (Some(_), None) => (
                Driver::RuxoneUs,
                "It cannot be seen here whether Secure Boot is on, which would keep a kernel \
                 module from loading. ruxone-us is no kernel module, so it works either way."
                    .into(),
            ),
            (Some(_), Some(true)) => (
                Driver::RuxoneUs,
                "Secure Boot is on. It keeps a kernel module that was built on this computer from \
                 loading until you enroll a certificate. ruxone-us is no kernel module, so it \
                 works without that."
                    .into(),
            ),
            (Some(Driver::Ruxone), _) => (
                Driver::Ruxone,
                format!(
                    "{system} can build it. Your desktop then shows the controllers' batteries, \
                     and a headset on a controller is a normal sound card."
                ),
            ),
            (Some(driver), _) => (
                driver,
                format!(
                    "ruxone cannot be built on {system} with this kernel. ruxone-c is the same \
                     driver, written in C."
                ),
            ),
            (None, _) => (
                Driver::RuxoneUs,
                format!(
                    "There are no steps for a kernel module on {system} with this kernel. ruxone-us \
                     needs none."
                ),
            ),
        }
    }

    /// Whether `driver` has a receiver now.
    pub fn has_adapter(&self, driver: Driver) -> bool {
        let name = match driver {
            Driver::Ruxone => "ruxone",
            Driver::RuxoneC => "ruxone_c",
            Driver::RuxoneUs => "usbfs",
        };
        self.receivers
            .iter()
            .any(|r| r.driver.as_deref() == Some(name))
    }

    /// The module of ours that counts: the one at work, else the one that
    /// is closest to it.
    fn our_module(&self) -> Option<(Driver, Module)> {
        [
            (Driver::RuxoneC, self.ruxone_c),
            (Driver::Ruxone, self.ruxone),
        ]
        .into_iter()
        .filter(|(_, module)| *module != Module::Missing)
        .max_by_key(|(driver, module)| {
            let on = self.off_file(*driver).is_none();
            (self.has_adapter(*driver), on, *module as u8)
        })
    }

    /// Our driver that counts here; `None` without one.
    pub fn in_use(&self) -> Option<Driver> {
        let module = self.our_module();
        if self.ruxone_us != Service::Missing {
            // A module that is loaded or can be wins over it.
            let module_works = module.is_some_and(|(driver, module)| match module {
                Module::Loaded => true,
                Module::Installed => {
                    self.secure_boot != Some(true) && self.off_file(driver).is_none()
                }
                Module::NotBuilt | Module::Missing => false,
            });
            let at_work = self.ruxone_us == Service::Running || self.has_adapter(Driver::RuxoneUs);
            if at_work || !module_works {
                return Some(Driver::RuxoneUs);
            }
        }
        module.map(|(driver, _)| driver)
    }

    /// What to do on this computer.
    pub fn advice(&self) -> Advice {
        let module = self.our_module();
        if self.in_use() == Some(Driver::RuxoneUs) {
            return self.userspace_advice(module);
        }
        // One of ours that is not built or is switched off does not compete.
        let idle = module.is_some_and(|(driver, module)| match module {
            Module::NotBuilt => true,
            Module::Installed => self.off_file(driver).is_some(),
            Module::Loaded | Module::Missing => false,
        });
        let xone_at_work = self
            .receivers
            .iter()
            .any(|r| r.driver.as_deref() == Some("xone-dongle"));
        if matches!(self.xone, Module::Installed | Module::Loaded)
            && (idle || module.is_none() && (self.ruxoned == Service::Missing || xone_at_work))
        {
            let (driver, _) = self.choice();
            let mut advice = Advice {
                title: "Keep xone if it works".into(),
                text: format!(
                    "xone is installed, and only one driver can use the adapter. If your \
                     controllers work well, there is nothing to do. These apps do not work with \
                     xone. To use them, change to {}; read first how.",
                    driver.name()
                ),
                steps: Vec::new(),
                links: vec![XONE, driver.changing(), driver.readme()],
            };
            if let Some((driver, _)) = module {
                advice.text.push_str(&format!(
                    " {} is installed too, but not in use.",
                    driver.name()
                ));
            }
            return advice;
        }
        if let Some((driver, module)) = module {
            return self.module_advice(driver, module);
        }
        self.new_driver()
    }

    /// Whether `ruxone-setup` can install drivers on this system.
    pub fn has_installer(&self) -> bool {
        self.system() == System::Fedora
    }

    /// The driver that fits a computer without one.
    pub fn recommended(&self) -> Driver {
        self.choice().0
    }

    /// Why `driver` cannot work here. ruxone-setup asks this as root, too.
    pub fn refuses(&self, driver: Driver) -> Option<Reason> {
        if !self.has_installer() {
            Some(Reason::System)
        } else if !self.supports_kernel(driver) {
            Some(Reason::Kernel)
        } else if driver != Driver::RuxoneUs && self.secure_boot != Some(false) {
            Some(Reason::SecureBoot)
        } else if self.off_file(driver).is_some() {
            Some(Reason::SwitchedOff)
        } else {
            None
        }
    }

    /// Whether something of `driver` is installed.
    pub fn has(&self, driver: Driver) -> bool {
        match driver {
            Driver::Ruxone => self.ruxone != Module::Missing,
            Driver::RuxoneC => self.ruxone_c != Module::Missing,
            Driver::RuxoneUs => self.ruxone_us != Service::Missing,
        }
    }

    /// What one button would do here: install the driver that fits, or
    /// finish what is half there. `None` when nothing is missing.
    pub fn offer(&self) -> Option<(Driver, &'static str)> {
        let driver = [Driver::Ruxone, Driver::RuxoneC, Driver::RuxoneUs]
            .into_iter()
            .find(|d| self.has(*d));
        let Some(driver) = driver else {
            // Advised is to keep it; the rows of the drivers have a button.
            if matches!(self.xone, Module::Installed | Module::Loaded) {
                return None;
            }
            return Some((self.recommended(), "Install"))
                .filter(|(driver, _)| self.refuses(*driver).is_none());
        };
        let missing = match driver {
            Driver::Ruxone => self.ruxone == Module::NotBuilt || self.ruxoned == Service::Missing,
            Driver::RuxoneC => {
                self.ruxone_c == Module::NotBuilt || self.ruxoned == Service::Missing
            }
            Driver::RuxoneUs => self
                .receivers
                .iter()
                .any(|r| r.driver.as_deref() == Some("mt76x2u")),
        };
        ((missing || self.no_firmware) && self.refuses(driver).is_none())
            .then_some((driver, "Finish the installation"))
    }

    /// The kernel that runs now.
    pub fn kernel(&self) -> &str {
        &self.kernel
    }

    fn off_file(&self, driver: Driver) -> Option<&str> {
        match driver {
            Driver::Ruxone => self.ruxone_off.as_deref(),
            Driver::RuxoneC => self.ruxone_c_off.as_deref(),
            Driver::RuxoneUs => None,
        }
    }

    /// One of our modules is here: what is missing beside it?
    fn module_advice(&self, driver: Driver, module: Module) -> Advice {
        let name = driver.name();
        let mut advice = Advice {
            title: format!("{name} is installed"),
            links: vec![driver.readme()],
            ..Advice::default()
        };
        let plugged = !self.receivers.is_empty();
        let off = self.off_file(driver);
        let mut rival = false;
        match module {
            Module::NotBuilt if !self.supports_kernel(driver) => {
                self.kernel_unsupported(driver, &mut advice);
                return advice;
            }
            Module::NotBuilt => {
                self.not_built(driver, &mut advice);
                if let Some(file) = off {
                    advice.text.push_str(&format!(
                        " A line in {file} also keeps it from loading. Remove that line first."
                    ));
                }
            }
            Module::Installed => {
                advice.text = "It is not loaded.".into();
                if let Some(file) = off {
                    advice.text.push_str(&format!(
                        " A line in {file} keeps it from loading. To use {name}, remove that \
                         line and restart the computer."
                    ));
                } else if !plugged {
                    advice
                        .text
                        .push_str(" That is normal while the adapter is not plugged in.");
                    if self.secure_boot == Some(true) {
                        advice.text.push_str(
                            " With Secure Boot it loads only after you enrolled its certificate \
                             once.",
                        );
                    }
                } else if self.secure_boot == Some(false) {
                    advice.text.push_str(" Restart the computer.");
                } else {
                    advice.steps = vec![self.enroll()];
                }
                rival = true;
            }
            Module::Loaded | Module::Missing => {
                if self.has_adapter(driver) {
                    advice.text = "It is loaded and has the adapter.".into();
                    if self.ruxoned == Service::Running {
                        advice.text.push_str(" There is nothing to do.");
                    }
                } else if plugged {
                    advice.text = "It is loaded, but it does not have the adapter. Restart the \
                                   computer."
                        .into();
                    rival = true;
                } else {
                    advice.text = "It is loaded. No adapter is plugged in.".into();
                }
            }
        }
        if self.ruxone != Module::Missing && self.ruxone_c != Module::Missing {
            advice.text.push_str(
                " Something of both ruxone and ruxone-c is installed. Keep only one of them.",
            );
            advice.links.push(driver.changing());
        } else if rival && self.xone != Module::Missing {
            advice.text.push_str(
                " xone is installed too and can take the adapter first. Keep only one of them.",
            );
            advice.links.push(driver.changing());
        }
        if off.is_some() {
            // Not in use, so it needs no service.
        } else if self.ruxoned == Service::Missing {
            advice
                .text
                .push_str(" The apps also need the small service ruxoned, which is not installed.");
            if self.ruxone_us != Service::Missing {
                advice.text.push_str(
                    " It takes the place of ruxone-us. A package of ruxone-us goes when you \
                     install that of ruxoned; one you built from source, uninstall first.",
                );
                advice.links.push(Driver::RuxoneUs.readme());
            }
            // Its package excludes those of xone.
            if self.xone == Module::Missing {
                advice.steps.extend(self.add_ruxoned());
            }
        } else if self.ruxoned == Service::Installed && module == Module::Loaded {
            advice.text.push_str(
                " The service ruxoned, which the apps need, is not running. Restart the computer. \
                 If that does not help, `systemctl status ruxoned` says why.",
            );
        }
        advice
    }

    /// Its source is here, but DKMS skips the running kernel.
    fn kernel_unsupported(&self, driver: Driver, advice: &mut Advice) {
        advice.text = format!(
            "It does not support the kernel that runs now, {}. Restart with a newer kernel if \
             you have one, or change to another driver.",
            self.kernel
        );
        let other = if driver == Driver::Ruxone && self.supports_kernel(Driver::RuxoneC) {
            Driver::RuxoneC
        } else {
            Driver::RuxoneUs
        };
        advice.links.push(other.changing());
    }

    /// Its source is here, but no module for the running kernel.
    fn not_built(&self, driver: Driver, advice: &mut Advice) {
        advice.text = "It is not built for the kernel that runs now.".into();
        let kernel = self.kernel_word();
        let mut command = format!("sudo dkms autoinstall -k {kernel}");
        if driver == Driver::Ruxone && self.system() == System::UbuntuRust {
            command = format!(
                "sudo apt install linux-lib-rust-{kernel}\nsudo dpkg --configure -a\n{command}"
            );
        }
        let enroll = self.secure_boot == Some(true);
        let after = if enroll { "" } else { "Then restart again. " };
        advice.steps = vec![
            Step {
                title: "Restart the computer".into(),
                text: "After an update, the new kernel may only wait for a restart.".into(),
                ..Step::default()
            },
            Step {
                title: "If that does not help, build it".into(),
                text: format!(
                    "{after}If the build fails, the instructions of the driver say what to do."
                ),
                command: Some(command),
                ..Step::default()
            },
        ];
        if enroll {
            advice.steps.push(self.enroll());
        }
    }

    fn userspace_advice(&self, module: Option<(Driver, Module)>) -> Advice {
        let taken = self
            .receivers
            .iter()
            .any(|r| r.driver.as_deref() == Some("mt76x2u"));
        let mut advice = Advice {
            title: "ruxone-us is installed".into(),
            links: vec![Driver::RuxoneUs.readme(), Driver::RuxoneUs.changing()],
            ..Advice::default()
        };
        advice.text = if taken {
            advice.steps = vec![switch_off_wifi(), replug()];
            "The Wi-Fi driver mt76x2u has the adapter, so ruxone-us cannot use it."
        } else if self.ruxone_us == Service::Running {
            "It is running. There is nothing to install."
        } else if self.xone == Module::Loaded {
            advice.steps = vec![Step {
                title: "Unload xone".into(),
                text: "Then unplug the adapter for a few seconds. If xone comes back, blacklist \
                       xone_dongle and unload it again."
                    .into(),
                command: Some("sudo modprobe -r xone_dongle".into()),
                ..Step::default()
            }];
            "It stays off while xone is there: only one driver can use the adapter."
        } else if !self.receivers.is_empty() {
            "It is not running, although the adapter is plugged in. Unplug the adapter for a few \
             seconds. If that does not help, restart the computer; `systemctl status ruxone-us` \
             says why it does not start."
        } else {
            "It is not running. That is normal while the adapter is not plugged in: it starts by \
             itself. If it does not, unplug the adapter for a few seconds."
        }
        .into();
        if let Some((driver, _)) = module {
            advice.text.push_str(&format!(
                " {} is installed too, but not in use.",
                driver.name()
            ));
        }
        advice
    }

    /// The whole way to a driver, on a computer without one.
    fn new_driver(&self) -> Advice {
        let (driver, mut why) = self.choice();
        // The service of the modules is here, so a module is what is missing,
        // unless Secure Boot would keep it from loading.
        let replaces = self.ruxoned != Service::Missing && driver == Driver::RuxoneUs;
        if replaces {
            why.push_str(" It takes the place of ruxoned, which is installed.");
        } else if self.ruxoned != Service::Missing {
            why.push_str(" The service ruxoned is there already.");
        }
        if self.receivers.is_empty() {
            why.push_str(
                " No Xbox Wireless Adapter is plugged in. Controllers on a cable or on Bluetooth \
                 do not need this driver.",
            );
        }
        let mut advice = Advice {
            title: format!("Install {}", driver.name()),
            text: why,
            steps: Vec::new(),
            links: vec![driver.readme(), WEBSITE],
        };
        if self.system() == System::ReadOnly {
            advice.text.push_str(
                " Programs cannot be installed the usual way here, so there are no commands for \
                 this system.",
            );
            return advice;
        }
        if self.xone != Module::Missing {
            advice.steps.push(Step {
                title: "Make room for the driver".into(),
                text: "xone is installed, and only one driver can use the adapter.".into(),
                links: vec![driver.changing()],
                command: None,
            });
        }
        advice.steps.push(Step {
            title: "Update your system and restart".into(),
            text: "Otherwise the driver may be built for a kernel that is not used, or a new \
                   kernel may not start."
                .into(),
            ..Step::default()
        });
        if driver == Driver::RuxoneUs {
            advice.steps.extend(self.userspace_steps(replaces));
        } else {
            advice.steps.extend(self.module_steps(driver));
            advice.steps.push(match self.secure_boot {
                Some(false) => Step {
                    title: "Restart the computer".into(),
                    text: "If an installer said not to restart yet, do what it says first.".into(),
                    ..Step::default()
                },
                _ => self.enroll(),
            });
        }
        advice
    }

    /// Secure Boot is on, or may be.
    fn enroll(&self) -> Step {
        let certificate = if self.id == "ubuntu" || self.shim_certificate {
            "/var/lib/shim-signed/mok/MOK.der"
        } else {
            "/var/lib/dkms/mok.pub"
        };
        Step {
            title: "Restart the computer".into(),
            text: "Only with Secure Boot, and only if you have not done it before: before you \
                   restart, run this, choose a password, and enter it again in the blue screen at \
                   the next start. Without it the kernel does not load the driver."
                .into(),
            links: Vec::new(),
            command: Some(format!("sudo mokutil --import {certificate}")),
        }
    }

    /// From nothing to a module, `ruxoned` and the apps.
    fn module_steps(&self, driver: Driver) -> Vec<Step> {
        let system = self.system();
        let name = driver.name();
        let mut steps = Vec::new();
        match system {
            System::Fedora => {
                steps.push(Step {
                    title: "Install the driver".into(),
                    text: COPR.into(),
                    links: vec![WEBSITE],
                    command: Some(format!(
                        "sudo dnf copr enable vectorwpl/ruxone\nsudo dnf install {name}-dkms \
                         ruxoned ruxone-apps ruxone-controllers"
                    )),
                });
                steps.push(accept_firmware(&format!("{name}-fetch-firmware")));
            }
            System::Arch => {
                steps.push(self.arch_firmware());
                steps.push(self.download(Some(driver)));
                steps.push(Step {
                    title: "Install the files".into(),
                    text: "In that folder:".into(),
                    links: Vec::new(),
                    command: Some("sudo pacman -U ./*.pkg.tar.zst".into()),
                });
            }
            System::UbuntuRust | System::Ubuntu | System::Debian => {
                steps.push(self.download(Some(driver)));
                let headers = match system {
                    System::UbuntuRust => "linux-headers-generic \"linux-lib-rust-$(uname -r)\"",
                    System::Ubuntu => "linux-headers-generic",
                    _ => "linux-headers-amd64",
                };
                let mut text = "In that folder. It asks about Microsoft's terms for the firmware. \
                                Without a yes, the receiver does not work."
                    .to_owned();
                if system == System::UbuntuRust {
                    text.push_str(
                        " After each later kernel update, a few more commands are needed: see the \
                         install steps on ruxone.org.",
                    );
                }
                steps.push(Step {
                    title: "Install the files".into(),
                    text,
                    links: vec![TERMS],
                    command: Some(format!(
                        "sudo apt install {headers}\nsudo apt install ./*.deb"
                    )),
                });
            }
            System::Tumbleweed => {
                steps.push(Step {
                    title: "Keep xone away".into(),
                    text: "openSUSE can install it by itself.".into(),
                    links: Vec::new(),
                    command: Some("sudo zypper addlock xone-kmp-default".into()),
                });
                steps.push(Step {
                    title: "Install the driver".into(),
                    text:
                        "It is built from source. The installer asks about Microsoft's terms for \
                           the firmware. Without a yes, the receiver does not work."
                            .into(),
                    links: vec![TERMS],
                    command: Some(
                        "sudo zypper install git dkms make gcc curl bsdtar \
                         kernel-default-devel\ngit clone \
                         https://github.com/ruxone-dev/ruxone-c\ncd ruxone-c\nscripts/install.sh"
                            .into(),
                    ),
                });
                if self.ruxoned == Service::Missing {
                    steps.extend(self.add_ruxoned());
                }
            }
            System::Other | System::ReadOnly => {}
        }
        steps
    }

    fn arch_firmware(&self) -> Step {
        Step {
            title: "Install the receiver's firmware".into(),
            text: "From the AUR. Building this package downloads it from Microsoft without a \
                   question, under the Microsoft Terms of Use."
                .into(),
            links: vec![TERMS],
            command: Some(format!(
                "sudo pacman -S --needed base-devel git {}-headers\ngit clone \
                 https://aur.archlinux.org/xone-dongle-firmware.git\ncd \
                 xone-dongle-firmware\nmakepkg -si",
                self.kernel_package.as_deref().unwrap_or("linux")
            )),
        }
    }

    /// The package of ruxone-us in place of that of `ruxoned`. A build from
    /// source would leave the apps without a service they depend on.
    fn replace_ruxoned(&self) -> Vec<Step> {
        let (file, command) = match self.system() {
            System::Arch => ("x86_64.pkg.tar.zst", "sudo pacman -U ./*.pkg.tar.zst"),
            System::Debian => ("debian-testing.deb", "sudo apt install ./*.deb"),
            System::Tumbleweed => (
                "opensuse.x86_64.rpm",
                "sudo zypper install --allow-unsigned-rpm ./*.rpm",
            ),
            _ => ("ubuntu-26.04.deb", "sudo apt install ./*.deb"),
        };
        let mut steps = Vec::new();
        if self.system() == System::Arch {
            steps.push(self.arch_firmware());
        }
        steps.push(Step {
            title: "Download one file".into(),
            text: format!(
                "Into an empty folder: ruxone-us ending in {file}. If you built ruxoned from \
                 source, remove it first."
            ),
            links: vec![
                Driver::RuxoneUs.releases(),
                Link {
                    label: "About ruxoned",
                    url: RUXONED_DOC,
                },
            ],
            command: None,
        });
        steps.push(Step {
            title: "Install the file".into(),
            text: "In that folder. If it asks, let it remove ruxoned.".into(),
            links: Vec::new(),
            command: Some(command.into()),
        });
        // The packages for Debian and Ubuntu ask, the one for Arch depends
        // on the firmware.
        if self.system() == System::Tumbleweed {
            steps.push(accept_firmware("ruxone-us-fetch-firmware"));
        }
        steps
    }

    /// Only `ruxoned`, for a module that is here.
    fn add_ruxoned(&self) -> Vec<Step> {
        let install = |command: &str| Step {
            title: "Install the file".into(),
            text: "In that folder:".into(),
            links: Vec::new(),
            command: Some(command.into()),
        };
        match self.system() {
            System::Fedora => vec![Step {
                title: "Install ruxoned".into(),
                command: Some(
                    "sudo dnf copr enable vectorwpl/ruxone\nsudo dnf install ruxoned".into(),
                ),
                ..Step::default()
            }],
            System::Arch => vec![
                self.download(None),
                install("sudo pacman -U ./*.pkg.tar.zst"),
            ],
            System::UbuntuRust | System::Ubuntu | System::Debian => {
                vec![self.download(None), install("sudo apt install ./*.deb")]
            }
            System::Tumbleweed => vec![
                self.download(None),
                install("sudo zypper install --allow-unsigned-rpm ./*.rpm"),
            ],
            System::Other | System::ReadOnly => vec![Step {
                title: "Install ruxoned".into(),
                text: "There is no package for this system. The instructions build it from source."
                    .into(),
                links: vec![Link {
                    label: "About ruxoned",
                    url: RUXONED_DOC,
                }],
                command: None,
            }],
        }
    }

    /// Get the package files of `ruxoned`, and of `driver` if given. The
    /// apps are here already.
    fn download(&self, driver: Option<Driver>) -> Step {
        let (module, service) = match self.system() {
            System::UbuntuRust => ("ubuntu.deb", "ubuntu-26.04.deb"),
            System::Ubuntu => ("debian.deb", "ubuntu-26.04.deb"),
            System::Debian => ("debian.deb", "debian-testing.deb"),
            System::Tumbleweed => ("", "opensuse.x86_64.rpm"),
            _ => ("x86_64.pkg.tar.zst", "x86_64.pkg.tar.zst"),
        };
        let mut files = Vec::new();
        let mut links = Vec::new();
        if let Some(driver) = driver {
            files.push(format!("{}-dkms ending in {module}", driver.name()));
            links.push(driver.releases());
        }
        if driver.is_none() || self.ruxoned == Service::Missing {
            files.push(format!("ruxoned ending in {service}"));
            links.push(Driver::RuxoneUs.releases());
        }
        let many = files.len() > 1;
        Step {
            title: if many {
                "Download two files"
            } else {
                "Download one file"
            }
            .into(),
            text: format!("Into an empty folder: {}.", files.join(", and ")),
            links,
            command: None,
        }
    }

    /// From nothing to ruxone-us.
    /// `replaces`: a package of `ruxoned` has to go for it.
    fn userspace_steps(&self, replaces: bool) -> Vec<Step> {
        let system = self.system();
        let mut steps = Vec::new();
        if system == System::Fedora {
            steps.push(Step {
                title: "Install the driver".into(),
                text: COPR.into(),
                links: vec![WEBSITE],
                command: Some(format!(
                    "sudo dnf copr enable vectorwpl/ruxone\nsudo dnf install {}ruxone-us \
                     ruxone-apps ruxone-controllers",
                    // Or dnf refuses, as the two packages exclude each other.
                    if replaces { "--allowerasing " } else { "" }
                )),
            });
            steps.push(accept_firmware("ruxone-us-fetch-firmware"));
        } else if replaces && system != System::Other {
            steps.extend(self.replace_ruxoned());
        } else {
            if replaces {
                steps.push(Step {
                    title: "Uninstall ruxoned".into(),
                    text: "The way it was installed. ruxone-us takes its place.".into(),
                    links: vec![Link {
                        label: "About ruxoned",
                        url: RUXONED_DOC,
                    }],
                    command: None,
                });
            }
            let tools = match system {
                System::Arch => Some(
                    "sudo pacman -S --needed git rust gcc make libusb curl libarchive clang \
                     pkgconf libpipewire",
                ),
                System::Ubuntu | System::UbuntuRust => Some(
                    "sudo apt install git cargo gcc make libusb-1.0-0-dev curl libarchive-tools \
                     clang libclang-dev pkgconf libpipewire-0.3-dev",
                ),
                System::Debian => Some(
                    "sudo apt install git gcc make libusb-1.0-0-dev curl libarchive-tools clang \
                     libclang-dev pkgconf libpipewire-0.3-dev",
                ),
                _ => None,
            };
            let mut text = "It is built from source.".to_owned();
            if system == System::Debian || tools.is_none() {
                text.push_str(" It also needs Rust 1.89 or newer; `cargo --version` shows yours.");
            }
            steps.push(Step {
                title: "Install the build tools".into(),
                text,
                links: vec![Link {
                    label: "Build tools",
                    url: "https://github.com/ruxone-dev/ruxone-us/blob/main/docs/testing.md#build-tools",
                }],
                command: tools.map(str::to_owned),
            });
            steps.push(Step {
                title: "Install the driver".into(),
                text:
                    "The installer asks about Microsoft's terms for the firmware. Without a yes, \
                       the receiver does not work."
                        .into(),
                links: vec![TERMS],
                command: Some(
                    "git clone https://github.com/ruxone-dev/ruxone-us\ncd \
                     ruxone-us\n./scripts/install.sh"
                        .into(),
                ),
            });
        }
        let taken = |r: &Plugged| WIFI_TAKES.contains(&r.product.as_str());
        if self.receivers.is_empty() || self.receivers.iter().any(taken) {
            steps.push(switch_off_wifi());
        }
        steps.push(replug());
        steps
    }

    /// The kernel's release for a command; it comes from the kernel, but a
    /// command must not take just anything.
    fn kernel_word(&self) -> &str {
        let plain = |c: char| c.is_ascii_alphanumeric() || "._+-~".contains(c);
        if !self.kernel.is_empty() && self.kernel.chars().all(plain) {
            &self.kernel
        } else {
            "\"$(uname -r)\""
        }
    }
}

fn accept_firmware(program: &str) -> Step {
    Step {
        title: "Download the receiver's firmware".into(),
        text: "This command accepts the Microsoft Terms of Use and downloads the firmware from \
               Microsoft. Read them first."
            .into(),
        links: vec![TERMS],
        command: Some(format!("sudo {program} --accept-terms")),
    }
}

fn switch_off_wifi() -> Step {
    Step {
        title: "Switch off the Wi-Fi driver mt76x2u".into(),
        text:
            "It takes the adapter before ruxone-us can. Wi-Fi adapters that need it stop working."
                .into(),
        links: Vec::new(),
        command: Some(
            "echo 'blacklist mt76x2u' | sudo tee -a /etc/modprobe.d/ruxone-us.conf".into(),
        ),
    }
}

fn replug() -> Step {
    Step {
        title: "Restart, then plug the adapter in again".into(),
        text: "Unplug it for a few seconds. With a built-in adapter, shut the computer down fully \
               instead."
            .into(),
        ..Step::default()
    }
}

/// The value of `key` in the text of an os-release file.
fn os_value(text: &str, key: &str) -> String {
    text.lines()
        .filter_map(|l| l.trim().split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_owned())
        .unwrap_or_default()
}

fn names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let name = |e: fs::DirEntry| e.file_name().into_string().ok();
    entries.flatten().filter_map(name).collect()
}

/// The modules in the text of a `modules.dep`, named as the kernel does.
fn module_names(dep: &str) -> Vec<String> {
    dep.lines()
        .filter_map(|l| l.split(':').next()?.rsplit('/').next()?.split_once(".ko"))
        .map(|(name, _)| name.replace('-', "_"))
        .collect()
}

/// The file in `/etc/modprobe.d` with an `install` line for `module`, as
/// the drivers' documentation switches them off.
fn switched_off(root: &Path, module: &str) -> Option<String> {
    let dir = root.join("etc/modprobe.d");
    let mut files = names(&dir);
    files.sort();
    files
        .into_iter()
        .filter(|f| f.ends_with(".conf"))
        .find(|f| {
            let text = fs::read_to_string(dir.join(f)).unwrap_or_default();
            text.lines().any(|l| {
                let mut words = l.split_whitespace();
                words.next() == Some("install") && words.next() == Some(module)
            })
        })
        .map(|f| format!("/etc/modprobe.d/{f}"))
}

/// Whether the first configuration that can be read lacks Rust, or has USB
/// as a module, which hides it from Rust. Unknown counts as fine.
fn lacks_rust(configs: &[Option<String>]) -> bool {
    configs.iter().flatten().next().is_some_and(|config| {
        let has = |line: &str| config.lines().any(|l| l.trim() == line);
        !has("CONFIG_RUST=y") || !has("CONFIG_USB=y")
    })
}

/// Whether `/usr`, or `/` without a mount of its own for it, is read-only.
fn read_only(mounts: &str) -> bool {
    let at = |place: &str| {
        mounts.lines().rev().find_map(|l| {
            let mut fields = l.split(' ').skip(1);
            (fields.next() == Some(place)).then(|| {
                let options = fields.nth(1).unwrap_or_default();
                options.split(',').any(|o| o == "ro")
            })
        })
    };
    at("/usr").or_else(|| at("/")).unwrap_or(false)
}

/// `ruxone-0.2.0` is a source of `ruxone`; `ruxone-c-0.2.0` is not.
fn is_source_of(folder: &str, name: &str) -> bool {
    folder
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|version| {
            let version = version.trim_start_matches(['v', 'r']);
            version.starts_with(|c: char| c.is_ascii_digit())
        })
}

fn is_package_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "@._+-".contains(c);
    name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(plain)
}

fn no_firmware(root: &Path, plugged: &[Plugged]) -> bool {
    let missing = |product: &str| {
        let file = format!("usr/lib/firmware/xone_dongle_{product}.bin");
        !fs::metadata(root.join(file)).is_ok_and(|m| m.len() > 0)
    };
    if plugged.is_empty() {
        RECEIVERS.iter().all(|p| missing(p))
    } else {
        plugged.iter().any(|p| missing(&p.product))
    }
}

fn receivers(root: &Path) -> Vec<Plugged> {
    let usb = root.join("sys/bus/usb/devices");
    let mut devices = names(&usb);
    devices.sort();
    let read = |device: &str, file: &str| {
        fs::read_to_string(usb.join(device).join(file))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    devices
        .iter()
        .filter(|d| read(d, "idVendor") == "045e")
        .filter_map(|d| {
            let product = read(d, "idProduct");
            RECEIVERS.contains(&product.as_str()).then(|| Plugged {
                product,
                driver: fs::read_link(usb.join(format!("{d}:1.0/driver")))
                    .ok()
                    .and_then(|to| Some(to.file_name()?.to_str()?.to_owned())),
            })
        })
        .collect()
}

/// As the kernel decides it: the firmware's `SecureBoot`, unless the person
/// switched the check off in shim (`MokSBStateRT`).
fn secure_boot(root: &Path) -> Option<bool> {
    let efi = root.join("sys/firmware/efi");
    if !efi.exists() {
        // Started the old way, which has no Secure Boot. Without a `/sys`
        // nothing is known.
        return root.join("sys/firmware").exists().then_some(false);
    }
    // Four bytes of attributes, then the value.
    let variable = |name: &str| match fs::read(efi.join("efivars").join(name)).ok()?.as_slice() {
        [attributes, _, _, _, value] => Some((*attributes, *value)),
        _ => None,
    };
    let (_, on) = variable("SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c")?;
    // One that is stored could have been written by anyone.
    let off_in_shim = variable("MokSBStateRT-605dab50-e046-4300-abb6-3dd810dd8b23")
        .is_some_and(|(attributes, value)| attributes & 1 == 0 && value == 1);
    Some(on == 1 && !off_in_shim)
}

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
