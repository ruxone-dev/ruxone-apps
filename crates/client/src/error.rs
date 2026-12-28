// SPDX-License-Identifier: GPL-2.0-or-later
//! Client errors and their shared exit codes (docs/dbus.md, Exit codes).

use ruxone_ipc::{ERROR_PREFIX, exit};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClientError {
    /// No driver service owns `org.ruxone.Manager1`.
    NoService,
    /// A service speaks another major version (`org.ruxone.Manager<N>`).
    UnknownMajor(u32),
    /// polkit said no (or would have asked and interaction was not allowed).
    NotAuthorized(String),
    /// No such controller or receiver, or it left meanwhile.
    NotFound(String),
    /// The receiver or controller is not in a state that allows it.
    NotReady(String),
    NotSupported(String),
    InvalidArgs(String),
    /// The bus itself failed (no bus, connection lost, …).
    Bus(String),
    /// The service could not do it.
    Failed(String),
}

impl ClientError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NoService => exit::NO_SERVICE,
            Self::UnknownMajor(_) => exit::UNKNOWN_MAJOR,
            Self::NotAuthorized(_) => exit::NOT_AUTHORIZED,
            Self::NotFound(_) => exit::NOT_FOUND,
            Self::InvalidArgs(_) => exit::USAGE,
            Self::NotReady(_) | Self::NotSupported(_) | Self::Bus(_) | Self::Failed(_) => {
                exit::ERROR
            }
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoService => f.write_str("the ruxone driver service is not running"),
            Self::UnknownMajor(n) => write!(
                f,
                "the driver service speaks interface version {n}, this app only version {}; update the app",
                ruxone_ipc::VERSION_MAJOR
            ),
            Self::NotAuthorized(m) => write!(f, "not allowed: {m}"),
            Self::NotFound(m)
            | Self::NotReady(m)
            | Self::NotSupported(m)
            | Self::InvalidArgs(m)
            | Self::Failed(m) => f.write_str(m),
            Self::Bus(m) => write!(f, "D-Bus: {m}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<zbus::Error> for ClientError {
    fn from(e: zbus::Error) -> Self {
        match e {
            zbus::Error::MethodError(name, detail, _) => {
                from_name(name.as_str(), detail.unwrap_or_default())
            }
            zbus::Error::FDO(e) => (*e).into(),
            other => Self::Bus(other.to_string()),
        }
    }
}

impl From<zbus::fdo::Error> for ClientError {
    fn from(e: zbus::fdo::Error) -> Self {
        use zbus::fdo::Error as F;
        match e {
            F::ServiceUnknown(_) | F::NameHasNoOwner(_) => Self::NoService,
            F::AccessDenied(m) => Self::NotAuthorized(m),
            F::InteractiveAuthorizationRequired(_) => Self::NotAuthorized(
                "an administrator password is needed and could not be asked for \
                 (no polkit agent in this session, not on a terminal, or --no-ask); \
                 with ruxonectl, sudo works too"
                    .into(),
            ),
            F::InvalidArgs(m) => Self::InvalidArgs(m),
            F::UnknownObject(m) => Self::NotFound(gone_text(&m)),
            F::UnknownMethod(m) | F::UnknownInterface(m) | F::UnknownProperty(m) => {
                Self::NotSupported(unsupported_text(&m))
            }
            F::ZBus(e) => e.into(),
            other => from_name(other_name(&other).as_str(), other.to_string()),
        }
    }
}

fn other_name(e: &zbus::fdo::Error) -> String {
    use zbus::DBusError;
    e.name().as_str().to_owned()
}

fn gone_text(detail: &str) -> String {
    if detail.is_empty() {
        "it is gone (no such object any more)".into()
    } else {
        format!("it is gone ({detail})")
    }
}

fn unsupported_text(detail: &str) -> String {
    format!("the driver service does not offer this (older version?): {detail}")
}

/// Map an error name from the service (or the bus) to a client error.
pub(crate) fn from_name(name: &str, detail: String) -> ClientError {
    if let Some(short) = name
        .strip_prefix(ERROR_PREFIX)
        .and_then(|s| s.strip_prefix('.'))
    {
        return match short {
            "NotReady" => ClientError::NotReady(detail),
            "NotSupported" => ClientError::NotSupported(detail),
            "Gone" => ClientError::NotFound(gone_text("")),
            _ => ClientError::Failed(detail),
        };
    }
    match name {
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner" => ClientError::NoService,
        "org.freedesktop.DBus.Error.AccessDenied" => ClientError::NotAuthorized(detail),
        "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => {
            zbus::fdo::Error::InteractiveAuthorizationRequired(detail).into()
        }
        "org.freedesktop.DBus.Error.InvalidArgs" => ClientError::InvalidArgs(detail),
        "org.freedesktop.DBus.Error.UnknownObject" => ClientError::NotFound(gone_text(&detail)),
        "org.freedesktop.DBus.Error.UnknownMethod"
        | "org.freedesktop.DBus.Error.UnknownInterface"
        | "org.freedesktop.DBus.Error.UnknownProperty" => {
            ClientError::NotSupported(unsupported_text(&detail))
        }
        _ => ClientError::Failed(if detail.is_empty() {
            name.to_owned()
        } else {
            detail
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_to_exit_codes() {
        let code = |n: &str| from_name(n, "x".into()).exit_code();
        assert_eq!(code("org.ruxone.Manager1.Error.NotReady"), exit::ERROR);
        assert_eq!(code("org.ruxone.Manager1.Error.Gone"), exit::NOT_FOUND);
        assert_eq!(
            code("org.freedesktop.DBus.Error.AccessDenied"),
            exit::NOT_AUTHORIZED
        );
        assert_eq!(
            code("org.freedesktop.DBus.Error.InteractiveAuthorizationRequired"),
            exit::NOT_AUTHORIZED
        );
        assert_eq!(
            code("org.freedesktop.DBus.Error.ServiceUnknown"),
            exit::NO_SERVICE
        );
        assert_eq!(code("org.freedesktop.DBus.Error.InvalidArgs"), exit::USAGE);
        assert_eq!(
            code("org.freedesktop.DBus.Error.UnknownObject"),
            exit::NOT_FOUND
        );
        assert_eq!(
            code("org.freedesktop.DBus.Error.UnknownMethod"),
            exit::ERROR
        );
        assert_eq!(
            ClientError::UnknownMajor(2).exit_code(),
            exit::UNKNOWN_MAJOR
        );
        assert!(
            ClientError::UnknownMajor(2)
                .to_string()
                .contains("version 2")
        );
    }
}
