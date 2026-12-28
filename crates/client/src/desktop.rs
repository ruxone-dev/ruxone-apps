// SPDX-License-Identifier: GPL-2.0-or-later
//! How other programs reach the desktop app on the session bus
//! (`org.freedesktop.Application`).

/// Its application ID and bus name.
pub const APP_ID: &str = "io.github.ruxone_dev.Controllers";
/// The object GTK serves for that ID.
pub const APP_PATH: &str = "/io/github/ruxone_dev/Controllers";
/// Its action that opens the question about the receiver's firmware. It
/// accepts nothing.
pub const DOWNLOAD_FIRMWARE: &str = "download-firmware";
