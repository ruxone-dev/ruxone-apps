// SPDX-License-Identifier: GPL-2.0-or-later
//! Which page the window shows, without widgets: the page follows the
//! chosen controller by its stable ID, because a controller that
//! reconnects (after resume all of them do) is a new object.

use ruxone_client::driver_state::Opens;
use ruxone_client::{Controller, ControllerState, Status};

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// A controller, by object path.
    Controller(String),
    /// In place of a controller while there is none.
    Controllers,
    /// What is installed, the adapter, and how to install a driver.
    Drivers,
    Settings,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    page: Page,
    /// The person opened the page and the app would show another one now, so
    /// it stays.
    opened: bool,
    /// Stable ID of the chosen controller: the one opened last, or the
    /// first one seen. `None` until it is known.
    id: Option<String>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            page: Page::Controllers,
            opened: false,
            id: None,
        }
    }
}

impl Selection {
    pub fn page(&self) -> &Page {
        &self.page
    }

    /// The person opened `page`; `opens` is what the app would open now.
    pub fn open(&mut self, page: Page, status: Option<&Status>, opens: Opens) {
        self.opened = match page {
            Page::Controller(_) | Page::Controllers => opens == Opens::Drivers,
            // Open by itself already: then it also goes by itself.
            Page::Drivers => opens != Opens::Drivers || self.page != Page::Drivers || self.opened,
            Page::Settings => true,
        };
        self.page = page;
        self.id = None;
        self.follow(status, opens, false);
    }

    /// The state changed. The chosen controller is shown again as soon as its
    /// ID is back; until then the page stays on the controller it shows, or
    /// falls back to the first one. Without controllers, `opens` says what is
    /// shown. `held`: the person is in a dialog, so no other page opens.
    pub fn follow(&mut self, status: Option<&Status>, opens: Opens, held: bool) {
        let on_controller = matches!(self.page, Page::Controller(_));
        if (on_controller || self.page == Page::Controllers) && opens == Opens::Controllers {
            self.opened = false;
        }
        if self.opened && !on_controller {
            return;
        }
        let controllers: Vec<&Controller> =
            status.map_or_else(Vec::new, |s| s.controllers().collect());
        let is_shown = |c: &&&Controller| matches!(&self.page, Page::Controller(p) if *p == c.path);
        // Several of one model can share an ID: the one shown stays then.
        let same = controllers
            .iter()
            .find(is_shown)
            .filter(|c| self.id.is_some() && stable_id(c) == self.id.as_deref());
        let chosen = controllers
            .iter()
            .find(|c| self.id.is_some() && stable_id(c) == self.id.as_deref());
        let current = controllers.iter().find(is_shown);
        // One that failed may be there all the same.
        let gone = self.opened && !controllers.iter().any(|c| is_shown(&c));
        self.opened &= !gone;
        let held = held || self.opened;
        if opens == Opens::Drivers && !held {
            self.page = Page::Drivers;
            return;
        }
        // One that failed does not take the place of what was wrong before.
        let works = |c: &&Controller| c.state() != Some(ControllerState::Failed);
        if opens == Opens::Stay && self.page == Page::Drivers && !controllers.iter().any(works) {
            return;
        }
        let shown = same
            .or(chosen)
            .or(current)
            .filter(|_| !held || on_controller);
        let Some(shown) = shown.or(controllers.first().filter(|_| !held)) else {
            if !held {
                self.page = match opens {
                    Opens::Drivers => Page::Drivers,
                    Opens::Stay | Opens::Controllers => Page::Controllers,
                };
            }
            return;
        };
        self.page = Page::Controller(shown.path.clone());
        if self.id.is_none() {
            self.id = stable_id(shown).map(str::to_owned);
        }
    }
}

/// The ID, if it will be the same on the next connection.
fn stable_id(c: &Controller) -> Option<&str> {
    (c.id_stable && !c.id.is_empty()).then_some(c.id.as_str())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::{Duration, Instant};

    use ruxone_client::{Bus, Client, Receiver, Watcher};
    use ruxone_fake_service::{Behaviour, FakeService, TestBus, scenario};

    use super::*;

    fn pad(n: u64, id: &str) -> Controller {
        Controller {
            path: format!("/c{n}"),
            state: "connected".into(),
            id: id.into(),
            id_stable: !id.is_empty(),
            ..Controller::default()
        }
    }

    fn status(controllers: Vec<Controller>) -> Status {
        Status {
            receivers: vec![Receiver {
                controllers,
                ..Receiver::default()
            }],
            ..Status::default()
        }
    }

    fn at(n: u64) -> Page {
        Page::Controller(format!("/c{n}"))
    }

    const PADS: Opens = Opens::Controllers;

    #[test]
    fn what_the_person_opened_stays() {
        let both = status(vec![pad(1, "a"), pad(2, "b")]);
        let none = status(vec![]);
        for page in [Page::Settings, Page::Drivers] {
            let mut s = Selection::default();
            s.follow(Some(&both), PADS, false);
            assert_eq!(*s.page(), at(1), "the first one seen");
            s.open(page.clone(), Some(&both), PADS);
            s.follow(Some(&none), PADS, false);
            s.follow(None, Opens::Drivers, false);
            s.follow(Some(&both), PADS, false);
            assert_eq!(*s.page(), page);
            s.open(at(2), Some(&both), PADS);
            assert_eq!(*s.page(), at(2));
            s.follow(None, Opens::Stay, false);
            assert_eq!(*s.page(), Page::Controllers);
            s.follow(Some(&status(vec![pad(1, "b"), pad(2, "a")])), PADS, false);
            assert_eq!(*s.page(), at(1));
        }
    }

    #[test]
    fn drivers_come_and_go_with_their_reason() {
        let one = status(vec![pad(1, "a")]);
        let mut s = Selection::default();
        s.follow(None, Opens::Stay, false);
        assert_eq!(*s.page(), Page::Controllers);
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Drivers);
        // Its row pressed once more changes nothing.
        s.open(Page::Drivers, None, Opens::Drivers);
        s.follow(None, Opens::Stay, false);
        assert_eq!(*s.page(), Page::Drivers, "the adapter starts");
        s.follow(None, Opens::Controllers, false);
        assert_eq!(*s.page(), Page::Controllers);
        s.follow(None, Opens::Drivers, false);
        s.follow(Some(&one), PADS, false);
        assert_eq!(*s.page(), at(1));
        // Looked at all the same, until the reason is gone.
        s.follow(None, Opens::Drivers, false);
        s.open(Page::Controllers, None, Opens::Drivers);
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Controllers);
        s.follow(None, Opens::Stay, false);
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Controllers, "not gone yet");
        s.follow(None, Opens::Controllers, false);
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Drivers);
        // From another page it was the person's choice.
        s.open(Page::Settings, None, Opens::Drivers);
        s.open(Page::Drivers, None, Opens::Drivers);
        s.open(Page::Drivers, None, Opens::Drivers);
        s.follow(Some(&one), PADS, false);
        assert_eq!(*s.page(), Page::Drivers);
    }

    #[test]
    fn a_controller_that_failed_can_be_looked_at() {
        let one = status(vec![pad(1, "a")]);
        let mut s = Selection::default();
        s.follow(Some(&one), PADS, false);
        s.follow(Some(&one), Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Drivers);
        let mut failed = one.clone();
        failed.receivers[0].controllers[0].state = "failed".into();
        s.follow(Some(&failed), Opens::Stay, false);
        assert_eq!(*s.page(), Page::Drivers, "the adapter starts again");
        s.open(at(1), Some(&one), Opens::Drivers);
        s.follow(Some(&one), Opens::Drivers, false);
        assert_eq!(*s.page(), at(1));
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Drivers);
        s.follow(Some(&one), PADS, false);
        assert_eq!(*s.page(), at(1));
    }

    #[test]
    fn a_dialog_holds_the_page() {
        let one = status(vec![pad(1, "a")]);
        let mut s = Selection::default();
        s.follow(Some(&one), PADS, false);
        s.follow(None, Opens::Drivers, true);
        assert_eq!(*s.page(), at(1));
        s.follow(Some(&status(vec![pad(2, "b")])), PADS, true);
        assert_eq!(*s.page(), at(1));
        // The same controller, as a new object.
        s.follow(Some(&status(vec![pad(2, "b"), pad(3, "a")])), PADS, true);
        assert_eq!(*s.page(), at(3));
        s.follow(None, Opens::Drivers, false);
        assert_eq!(*s.page(), Page::Drivers);
        s.follow(Some(&one), PADS, true);
        assert_eq!(*s.page(), Page::Drivers);
        s.follow(Some(&one), PADS, false);
        assert_eq!(*s.page(), at(1));
    }

    #[test]
    fn another_controller_stands_in_until_the_chosen_one_is_back() {
        let mut s = Selection::default();
        s.open(at(2), Some(&status(vec![pad(1, "a"), pad(2, "b")])), PADS);
        s.follow(Some(&status(vec![pad(1, "a")])), PADS, false);
        assert_eq!(*s.page(), at(1));
        s.follow(Some(&status(vec![pad(1, "a"), pad(3, "")])), PADS, false);
        assert_eq!(*s.page(), at(1));
        s.follow(Some(&status(vec![pad(1, "a"), pad(3, "b")])), PADS, false);
        assert_eq!(*s.page(), at(3));
    }

    #[test]
    fn a_controller_opened_before_its_id_is_known_is_kept() {
        let mut s = Selection::default();
        s.open(at(2), Some(&status(vec![pad(1, "a"), pad(2, "")])), PADS);
        s.follow(Some(&status(vec![pad(1, "a"), pad(2, "b")])), PADS, false);
        assert_eq!(*s.page(), at(2));
        s.follow(Some(&status(vec![pad(3, "a"), pad(4, "b")])), PADS, false);
        assert_eq!(*s.page(), at(4));
        // An ID for one connection only is not remembered.
        let mut once = pad(5, "x");
        once.id_stable = false;
        s.open(at(5), Some(&status(vec![once])), PADS);
        s.follow(Some(&status(vec![pad(6, "a"), pad(7, "b")])), PADS, false);
        assert_eq!(*s.page(), at(6));
        s.follow(Some(&status(vec![pad(8, "b"), pad(9, "a")])), PADS, false);
        assert_eq!(*s.page(), at(9), "then the one shown is the choice");
    }

    /// Follow the service until `done`.
    fn until(
        watch: &mut Watcher,
        selection: &mut Selection,
        what: &str,
        done: impl Fn(&[&Controller]) -> bool,
    ) {
        let start = Instant::now();
        loop {
            selection.follow(watch.current(), PADS, false);
            let status = watch.current().unwrap();
            if done(&status.controllers().collect::<Vec<_>>()) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no {what}");
            watch.next(Some(Duration::from_millis(50))).unwrap();
        }
    }

    /// The receiver session restarts, as after resume: both controllers
    /// come back as new objects, connected before they are identified.
    /// `opened`: the row the person opened, if any.
    fn restart(opened: Option<usize>, reversed: bool) {
        let Some(bus) = TestBus::start() else { return };
        let svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let mut watch = client.watch().unwrap();
        let mut selection = Selection::default();
        let identified =
            |c: &[&Controller]| c.len() == 2 && c.iter().all(|c| stable_id(c).is_some());
        until(&mut watch, &mut selection, "controllers", identified);
        let row = opened.unwrap_or(0);
        let before = watch
            .current()
            .unwrap()
            .controllers()
            .nth(row)
            .unwrap()
            .clone();
        if opened.is_some() {
            selection.open(Page::Controller(before.path.clone()), watch.current(), PADS);
        }
        assert_eq!(*selection.page(), Page::Controller(before.path.clone()));

        let mut pads = svc.restart_session();
        until(&mut watch, &mut selection, "restart", |c| c.is_empty());
        if reversed {
            pads.reverse();
        }
        let back: Vec<_> = pads
            .iter()
            .map(|p| (svc.reassociate(p, ""), p.id.clone()))
            .collect();
        until(&mut watch, &mut selection, "return", |c| c.len() == 2);
        for (key, id) in back {
            svc.identify(key, id);
        }
        until(&mut watch, &mut selection, "IDs", identified);
        let Page::Controller(path) = selection.page() else {
            panic!("no controller");
        };
        let after = watch.current().unwrap().controller_by_path(path).unwrap();
        assert_eq!(after.id, before.id, "row {opened:?}, reversed {reversed}");
        assert_ne!(after.path, before.path);
    }

    #[test]
    fn a_session_restart_keeps_the_controller() {
        for opened in [None, Some(0), Some(1)] {
            for reversed in [false, true] {
                restart(opened, reversed);
            }
        }
    }
}
