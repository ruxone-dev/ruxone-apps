// SPDX-License-Identifier: GPL-2.0-or-later
//! Which page the window shows, without widgets: the page follows the
//! chosen controller by its stable ID, because a controller that
//! reconnects (after resume all of them do) is a new object.

use ruxone_client::{Controller, Status};

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// A controller, by object path.
    Controller(String),
    Advanced,
    /// What is installed, and how to install a driver.
    Setup,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    page: Page,
    /// The person opened Advanced or Setup, so it stays; else Advanced only
    /// stands in while there is no controller.
    advanced: bool,
    /// It was opened while there was no controller, so the first one that
    /// connects takes its place.
    waiting: bool,
    /// Stable ID of the chosen controller: the one opened last, or the
    /// first one seen. `None` until it is known.
    id: Option<String>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            page: Page::Advanced,
            advanced: false,
            waiting: false,
            id: None,
        }
    }
}

impl Selection {
    pub fn page(&self) -> &Page {
        &self.page
    }

    /// Whether the person opened Advanced (or Setup).
    pub fn advanced_opened(&self) -> bool {
        self.advanced
    }

    /// Whether Advanced was opened while there was no controller to show.
    pub fn stands_in(&self) -> bool {
        self.advanced && self.waiting && self.page == Page::Advanced
    }

    /// The person left Advanced again.
    pub fn close(&mut self) {
        self.advanced = false;
    }

    /// The person opened `page`.
    pub fn open(&mut self, page: Page, status: Option<&Status>) {
        self.advanced = matches!(page, Page::Advanced | Page::Setup);
        self.waiting = status.is_none_or(|s| s.controllers().next().is_none());
        self.page = page;
        self.id = None;
        self.follow(status);
    }

    /// The service's state changed. The chosen controller is shown again
    /// as soon as its ID is back; until then the page stays on the
    /// controller it shows, or falls back to the first one.
    pub fn follow(&mut self, status: Option<&Status>) {
        if self.advanced {
            if !self.waiting || status.is_none_or(|s| s.controllers().next().is_none()) {
                return;
            }
            self.advanced = false;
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
        let Some(shown) = same.or(chosen).or(current).or(controllers.first()) else {
            self.page = Page::Advanced;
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

    #[test]
    fn a_controller_takes_over_from_advanced_opened_without_one() {
        let mut s = Selection::default();
        s.open(Page::Advanced, None);
        assert!(s.stands_in());
        s.follow(Some(&status(vec![])));
        assert!(s.advanced_opened());
        s.follow(Some(&status(vec![pad(1, "a")])));
        assert_eq!(*s.page(), at(1));
        assert!(!s.advanced_opened());
        s.open(Page::Advanced, Some(&status(vec![pad(1, "a")])));
        assert!(!s.stands_in());
    }

    #[test]
    fn advanced_stays_only_when_opened() {
        let both = status(vec![pad(1, "a"), pad(2, "b")]);
        let mut s = Selection::default();
        s.follow(None);
        assert_eq!(*s.page(), Page::Advanced);
        assert!(!s.advanced_opened());
        s.follow(Some(&both));
        assert_eq!(*s.page(), at(1), "the first one seen");
        s.open(Page::Advanced, Some(&both));
        s.follow(Some(&status(vec![])));
        s.follow(Some(&both));
        assert_eq!(*s.page(), Page::Advanced);
        assert!(s.advanced_opened());
        s.open(at(2), Some(&both));
        assert_eq!(*s.page(), at(2));
        // The service stops and starts: not left on Advanced.
        s.follow(None);
        assert_eq!(*s.page(), Page::Advanced);
        // Opening it now is a change, though the page is the same: it
        // replaces the page that says why nothing works.
        let mut opened = s.clone();
        opened.open(Page::Advanced, None);
        assert_ne!(opened, s);
        s.follow(Some(&status(vec![pad(1, "b"), pad(2, "a")])));
        assert_eq!(*s.page(), at(1));
    }

    #[test]
    fn another_controller_stands_in_until_the_chosen_one_is_back() {
        let mut s = Selection::default();
        s.open(at(2), Some(&status(vec![pad(1, "a"), pad(2, "b")])));
        s.follow(Some(&status(vec![pad(1, "a")])));
        assert_eq!(*s.page(), at(1));
        s.follow(Some(&status(vec![pad(1, "a"), pad(3, "")])));
        assert_eq!(*s.page(), at(1));
        s.follow(Some(&status(vec![pad(1, "a"), pad(3, "b")])));
        assert_eq!(*s.page(), at(3));
    }

    #[test]
    fn a_controller_opened_before_its_id_is_known_is_kept() {
        let mut s = Selection::default();
        s.open(at(2), Some(&status(vec![pad(1, "a"), pad(2, "")])));
        s.follow(Some(&status(vec![pad(1, "a"), pad(2, "b")])));
        assert_eq!(*s.page(), at(2));
        s.follow(Some(&status(vec![pad(3, "a"), pad(4, "b")])));
        assert_eq!(*s.page(), at(4));
        // An ID for one connection only is not remembered.
        let mut once = pad(5, "x");
        once.id_stable = false;
        s.open(at(5), Some(&status(vec![once])));
        s.follow(Some(&status(vec![pad(6, "a"), pad(7, "b")])));
        assert_eq!(*s.page(), at(6));
        s.follow(Some(&status(vec![pad(8, "b"), pad(9, "a")])));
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
            selection.follow(watch.current());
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
            selection.open(Page::Controller(before.path.clone()), watch.current());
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
            panic!("left on Advanced");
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
