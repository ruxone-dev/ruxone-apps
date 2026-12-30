// SPDX-License-Identifier: GPL-2.0-or-later
//! The words between the apps and `ruxone-setup`, the root helper that
//! installs a driver, and the calls to it. The helper takes the name of a
//! driver and what the person agreed to, nothing else; the apps get only the
//! words listed here, never text of a package manager.

use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::proxy::MethodFlags;

use crate::setup::Driver;

pub const NAME: &str = "org.ruxone.Setup1";
pub const PATH: &str = "/org/ruxone/Setup1";
pub const INTERFACE: &str = "org.ruxone.Setup1";
/// Prefix of the error names.
pub const ERROR: &str = "org.ruxone.Setup1.Error";

macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident $word:literal => $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name { $($(#[$vdoc])* $variant,)* }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            pub fn word(self) -> &'static str {
                match self { $(Self::$variant => $word,)* }
            }

            pub fn parse(word: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|w| w.word() == word)
            }

            /// For the person.
            pub fn text(self) -> &'static str {
                match self { $(Self::$variant => $text,)* }
            }
        }
    };
}

words! {
    /// Where the helper is.
    Phase {
        Idle "idle" => "",
        Checking "checking" => "Checking this computer",
        Downloading "downloading" => "Downloading the packages",
        Repairing "repairing" => "Repairing what the interrupted installation left. That takes a few minutes",
        Installing "installing" => "Installing. A kernel module is built for this computer, which takes a few minutes",
        Fallback "fallback" => "The kernel module could not be built. Installing ruxone-us in its place",
        Firmware "firmware" => "Downloading the receiver's firmware from Microsoft",
        Starting "starting" => "Starting the driver",
        Removing "removing" => "Removing the driver",
        DownloadingUpdate "downloading-update" => "Downloading the updates of your system",
        // The ends.
        Ready "ready" => "The driver is ready. Switch on a controller, or pair one.",
        PlugIn "plug-in" => "The driver is installed. Plug in the Xbox Wireless Adapter.",
        Replug "replug" => "The driver is installed. Unplug the adapter for a few seconds and plug it in again. If that does not help, restart the computer.",
        Restart "restart" => "Restart the computer to finish.",
        RestartToUpdate "restart-to-update" => "Your system has to be updated first. Restart the computer: it installs the updates, starts again and then installs the driver by itself.",
        /// After that restart, until the helper goes on.
        Continuing "continuing" => "The computer has restarted. The installation goes on in a moment.",
        TermsNeeded "terms-needed" => "The driver is installed, but the receiver's firmware is missing. Install again and accept Microsoft's terms.",
        Removed "removed" => "The driver is removed. Settings and firmware stay.",
        Failed "failed" => "The installation did not finish.",
        RemoveFailed "remove-failed" => "The driver was not removed.",
    }
}

words! {
    /// Why the helper refused or failed.
    Reason {
        System "system" => "This system is not supported yet. Use the commands on this page.",
        SecureBoot "secure-boot" => "Secure Boot keeps a kernel module from loading. Choose ruxone-us.",
        Kernel "kernel" => "This driver does not support your kernel.",
        FromSource "from-source" => "A driver was installed here from source. Remove it first, as its instructions say.",
        SwitchedOff "switched-off" => "A line in /etc/modprobe.d keeps this driver from loading. Remove that line first.",
        RepositoryChanged "repository-changed" => "The package source \"vectorwpl/ruxone\" on this computer is switched off or was changed. Remove it or switch it on again first.",
        Wifi "wifi" => "A Wi-Fi adapter on this computer uses the driver mt76x2u, which ruxone-us needs switched off.",
        Conflict "conflict" => "Another package stands in the way. Nothing was changed.",
        Changed "changed" => "What is installed has changed meanwhile. Look at the summary again.",
        PackageManager "package-manager" => "The packages could not be downloaded or are not signed as expected. Nothing was changed. Check the internet connection and try again.",
        Transaction "transaction" => "The packages could not be changed. Try again; the system's journal has the details.",
        Space "space" => "There is not enough free space. The driver needs about 2 GB.",
        Build "build" => "The kernel module could not be built. ruxone-us needs none: install that instead.",
        Load "load" => "The kernel module was built but does not load, and a restart will not help. On a small system the package kernel-modules may be missing: install it and try again. Or install ruxone-us, which needs no kernel module.",
        Firmware "firmware" => "The driver is installed, but its firmware could not be downloaded. Check the internet connection and try again.",
        Interrupted "interrupted" => "The work was interrupted. Try again: what it left is repaired first.",
        UpdatesWait "updates-wait" => "Other updates of your system are prepared and wait to be installed. Restart the computer, or enter \"sudo dnf offline reboot\" in a terminal, then try again.",
        Busy "busy" => "Another installation is running.",
        Denied "denied" => "The password was not given. Nothing was changed.",
        Internal "internal" => "Something unexpected went wrong. The system's journal has the details.",
    }
}

impl Phase {
    /// The helper is at work.
    pub fn running(self) -> bool {
        matches!(
            self,
            Self::Checking
                | Self::Downloading
                | Self::Repairing
                | Self::Installing
                | Self::Fallback
                | Self::Firmware
                | Self::Starting
                | Self::Removing
                | Self::DownloadingUpdate
        )
    }

    pub fn wants_restart(self) -> bool {
        matches!(self, Self::Restart | Self::RestartToUpdate)
    }
}

impl Driver {
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Ruxone, Self::RuxoneC, Self::RuxoneUs]
            .into_iter()
            .find(|d| d.name() == word)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    pub driver: Option<Driver>,
    pub reason: Option<Reason>,
}

impl Progress {
    /// The words, as the helper sends and stores them.
    pub fn from_words(phase: &str, driver: &str, reason: &str) -> Self {
        Self {
            // A newer helper: neither idle nor an end that this app knows.
            phase: Phase::parse(phase).unwrap_or(Phase::Failed),
            driver: Driver::parse(driver),
            reason: Reason::parse(reason),
        }
    }

    pub fn text(&self) -> &'static str {
        self.reason
            .map_or_else(|| self.phase.text(), |reason| reason.text())
    }
}

/// What an installation would do, before the password.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Preview {
    /// Installed packages that have to go.
    pub removes: Vec<String>,
    /// A firmware file is missing, so Microsoft's terms are asked.
    pub needs_terms: bool,
    /// Another device uses the Wi-Fi driver that ruxone-us switches off.
    pub wifi_in_use: bool,
    pub refused: Option<Reason>,
}

/// Why a call to the helper failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InstallError {
    /// The helper is not installed.
    Missing,
    Reason(Reason),
    Other(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("The program ruxone-setup is not installed."),
            Self::Reason(reason) => f.write_str(reason.text()),
            Self::Other(text) => write!(f, "ruxone-setup did not answer: {text}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<zbus::Error> for InstallError {
    fn from(e: zbus::Error) -> Self {
        if let zbus::Error::MethodError(name, _, _) = &e {
            if let Some(word) = name
                .as_str()
                .strip_prefix(ERROR)
                .and_then(|w| w.strip_prefix('.'))
                && let Some(reason) = Reason::ALL.iter().find(|r| error_word(**r) == word)
            {
                return Self::Reason(*reason);
            }
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" {
                return Self::Missing;
            }
        }
        Self::Other(e.to_string())
    }
}

impl From<zbus::fdo::Error> for InstallError {
    fn from(e: zbus::fdo::Error) -> Self {
        zbus::Error::from(e).into()
    }
}

/// A reason as the last part of an error name, which has no hyphens.
pub fn error_word(reason: Reason) -> String {
    reason.word().replace('-', "_")
}

/// Whether the bus can start the helper.
pub fn available(conn: &Connection) -> bool {
    let names = DBusProxy::new(conn).and_then(|dbus| {
        let mut names = dbus.list_activatable_names()?;
        names.extend(dbus.list_names()?);
        Ok(names)
    });
    names.is_ok_and(|names| names.iter().any(|n| n.as_str() == NAME))
}

fn call<B, R>(conn: &Connection, method: &str, body: &B) -> Result<R, InstallError>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let proxy: zbus::blocking::Proxy<'_> = zbus::blocking::proxy::Builder::new(conn)
        .destination(NAME)?
        .path(PATH)?
        .interface(INTERFACE)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    let flags = MethodFlags::AllowInteractiveAuth.into();
    let answer = proxy.call_with_flags(method, flags, body)?;
    answer.ok_or_else(|| InstallError::Other("no answer".into()))
}

pub fn progress(conn: &Connection) -> Result<Progress, InstallError> {
    let (phase, driver, reason): (String, String, String) = call(conn, "Progress", &())?;
    Ok(Progress::from_words(&phase, &driver, &reason))
}

pub fn preview(conn: &Connection, driver: Driver) -> Result<Preview, InstallError> {
    let (removes, needs_terms, wifi_in_use, refused): (Vec<String>, bool, bool, String) =
        call(conn, "Preview", &(driver.name(),))?;
    Ok(Preview {
        removes,
        needs_terms,
        wifi_in_use,
        refused: Reason::parse(&refused),
    })
}

/// Asks for the administrator password and returns once the work has begun.
pub fn install(
    conn: &Connection,
    driver: Driver,
    terms_accepted: bool,
    wifi_accepted: bool,
    removes: &[String],
) -> Result<(), InstallError> {
    let body = (driver.name(), terms_accepted, wifi_accepted, removes);
    call(conn, "Install", &body)
}

pub fn remove(conn: &Connection, driver: Driver) -> Result<(), InstallError> {
    call(conn, "Remove", &(driver.name(),))
}

/// Restart the computer, as the desktop does it. Updates that the helper
/// prepared are installed by any restart.
pub fn restart(conn: &Connection) -> Result<(), InstallError> {
    let proxy: zbus::blocking::Proxy<'_> = zbus::blocking::proxy::Builder::new(conn)
        .destination("org.freedesktop.login1")?
        .path("/org/freedesktop/login1")?
        .interface("org.freedesktop.login1.Manager")?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    // True: may ask, as when somebody else is logged in.
    Ok(proxy.call("Reboot", &(true,))?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn words_are_their_own() {
        for phase in Phase::ALL {
            assert_eq!(Phase::parse(phase.word()), Some(*phase));
        }
        for reason in Reason::ALL {
            assert_eq!(Reason::parse(reason.word()), Some(*reason));
            assert!(
                zbus::names::ErrorName::try_from(format!("{ERROR}.{}", error_word(*reason)))
                    .is_ok()
            );
        }
        assert_eq!(Driver::parse("ruxone-us"), Some(Driver::RuxoneUs));
        assert_eq!(Driver::parse("xone"), None);
    }
}
