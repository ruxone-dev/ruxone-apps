// SPDX-License-Identifier: GPL-2.0-or-later
//! How long a pairing can still work out after its window closed. The driver
//! closes the window as soon as it answers a pair request; the controller
//! associates afterwards, and `Paired` follows once it is connected.

use std::time::Duration;

/// A controller that was let in associates within this time.
pub const ASSOCIATE: Duration = Duration::from_secs(12);
/// The same for one that is connecting by then.
pub const FINISH: Duration = Duration::from_secs(30);
