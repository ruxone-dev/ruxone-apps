// SPDX-License-Identifier: GPL-2.0-or-later
//! The calls to the root helper against the fake one on a private
//! `dbus-daemon` (skipped when it is not installed).

#![allow(clippy::unwrap_used)]

use ruxone_client::installation::{Page, Work};
use ruxone_client::installer::{self, InstallError, Phase, Reason};
use ruxone_client::setup::Driver;
use ruxone_client::{Bus, Client};
use ruxone_fake_service::{FakeInstaller, TestBus};

#[test]
fn a_refusal_begins_nothing_and_has_its_reason() {
    let Some(bus) = TestBus::start() else { return };
    let helper = FakeInstaller::start(&bus.address).unwrap();
    let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
    let conn = client.connection();
    let install = || installer::install(conn, Driver::Ruxone, false, false, &[]);
    let remove = || installer::remove(conn, Driver::Ruxone);
    let phase = || installer::progress(conn).unwrap().phase;

    for reason in Reason::ALL {
        helper.script().refuses = Some(reason.word().into());
        assert_eq!(install(), Err(InstallError::Reason(*reason)));
        assert_eq!(remove(), Err(InstallError::Reason(*reason)));
        assert_eq!(phase(), Phase::Idle);
    }

    helper.script().refuses = None;
    assert_eq!(remove(), Ok(()));
    let mut work = Work::default();
    assert_eq!(work.saw(installer::progress(conn).unwrap()), None);
    let Some(Page::Steps(page)) = work.page() else {
        panic!("{work:?}")
    };
    assert_eq!(page.title, "Removing ruxone");
    helper.at("removed", "ruxone", "");
    let told = work.saw(installer::progress(conn).unwrap()).unwrap();
    assert_eq!(told, format!("ruxone: {}", Phase::Removed.text()));
    assert_eq!(work.page(), None);

    assert_eq!(install(), Ok(()));
    assert_eq!(phase(), Phase::Checking);
}
