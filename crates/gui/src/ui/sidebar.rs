// SPDX-License-Identifier: GPL-2.0-or-later
//! The sidebar: the receiver, the controllers and the button to pair one.

use adw::prelude::*;
use ruxone_client::wording;
use ruxone_client::{Controller, ControllerState, Link, Receiver as Rcv, Status, features};

use super::widgets::{battery_bar, find_named, focus_name, named, two_lines};
use super::{Model, Ui};
use crate::select::Page;

/// One row of the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum NavItem {
    Receiver {
        sub: String,
    },
    Controller {
        /// The controller's path.
        path: String,
        connection: &'static str,
        title: String,
        sub: String,
        /// The level, and what to say about it.
        battery: (String, Option<String>),
    },
    Pair {
        /// Why no controller can be paired now.
        off: Option<String>,
    },
}

/// The heading above the row at `at`: those on a receiver come first, as
/// "Controllers", which is also there while nobody is connected.
pub(super) fn nav_heading(items: &[NavItem], at: usize) -> Option<&'static str> {
    let on = |item: &NavItem| match item {
        NavItem::Controller { connection, .. } => Some(*connection),
        _ => None,
    };
    let before = items.get(at.checked_sub(1)?)?;
    let first = matches!(before, NavItem::Receiver { .. });
    match on(items.get(at)?) {
        here if here == on(before) && !first => None,
        Some(here) if here != wording::connection(&Controller::default()) => Some(here),
        Some(_) => Some("Controllers"),
        None => first.then_some("Controllers"),
    }
}

impl NavItem {
    /// The page that the row opens.
    pub(super) fn page(&self) -> Option<Page> {
        match self {
            Self::Receiver { .. } => Some(Page::Advanced),
            Self::Controller { path, .. } => Some(Page::Controller(path.clone())),
            Self::Pair { .. } => None,
        }
    }

    /// Finds the row again after the sidebar was rebuilt.
    fn name(&self) -> String {
        match self {
            Self::Receiver { .. } => "nav-receiver".into(),
            Self::Controller { path, .. } => format!("nav-{path}"),
            Self::Pair { .. } => "nav-pair".into(),
        }
    }

    fn row(&self) -> gtk::ListBoxRow {
        // A screen reader says the whole row once, not its parts as well.
        let (child, says) = match self {
            Self::Receiver { sub } => {
                (two_lines("Receiver", sub, None), format!("Receiver, {sub}"))
            }
            Self::Controller {
                title,
                sub,
                battery: (level, battery),
                ..
            } => {
                let bar = battery_bar(level);
                let mut says = format!("{title}, {sub}");
                if let Some(battery) = battery {
                    says.push_str(&format!(", {battery}"));
                }
                let bar = bar.as_ref().map(Cast::upcast_ref);
                (two_lines(title, sub, bar), says)
            }
            Self::Pair { off: Some(why) } => (
                two_lines("Pair a controller", why, None),
                format!("Pair a controller, {why}"),
            ),
            Self::Pair { off: None } => {
                let pair = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                pair.set_margin_top(6);
                pair.set_margin_bottom(6);
                pair.append(&gtk::Image::from_icon_name("list-add-symbolic"));
                let label = gtk::Label::builder()
                    .label("Pair a controller")
                    .accessible_role(gtk::AccessibleRole::Presentation)
                    .build();
                pair.append(&label);
                (pair.upcast(), "Pair a controller".to_owned())
            }
        };
        let row = gtk::ListBoxRow::builder()
            .selectable(self.page().is_some())
            .sensitive(!matches!(self, Self::Pair { off: Some(_) }))
            .build();
        row.update_property(&[gtk::accessible::Property::Label(&says)]);
        row.set_child(Some(&child));
        named(row, &self.name())
    }
}

fn receiver_sub(s: Option<&Status>, r: &Rcv) -> String {
    let mut text = wording::receiver_title(r).to_owned();
    if r.is_ready() {
        text.push_str(&match r.controllers.len() {
            0 => String::new(),
            1 => " · 1 controller".into(),
            n => format!(" · {n} controllers"),
        });
    }
    if r.pairing {
        text = "Pairing…".into();
    }
    if s.is_some_and(|s| s.present_receivers().len() > 1) {
        text.push_str(" · several");
    }
    text
}

impl Ui {
    /// Mark the row of the page shown.
    pub(super) fn select_shown(&self) {
        let at = {
            let m = self.model.borrow();
            let page = match m.selection.page() {
                Page::Setup => &Page::Advanced,
                page => page,
            };
            m.nav.iter().position(|i| i.page().as_ref() == Some(page))
        };
        let row = at
            .and_then(|at| i32::try_from(at).ok())
            .and_then(|at| self.nav.row_at_index(at));
        if self.nav.selected_row() != row {
            self.nav.select_row(row.as_ref());
        }
    }

    /// What the sidebar has to show now.
    fn nav_items(m: &Model) -> Vec<NavItem> {
        let receiver = m.status.as_ref().and_then(Status::receiver);
        let unneeded = m.status.as_ref().is_some_and(Status::does_without_receiver);
        let sub = match (&m.link, receiver) {
            (Link::Up, _) if unneeded => wording::RECEIVER_NOT_NEEDED.to_owned(),
            (Link::Up, Some(r)) => receiver_sub(m.status.as_ref(), r),
            (Link::Up, None) => "No receiver reported".to_owned(),
            (Link::Starting, _) => "Connecting…".to_owned(),
            (Link::NoService, _) if m.facts.nothing_installed() => "No driver installed".to_owned(),
            _ => "Driver not running".to_owned(),
        };
        let mut items = vec![NavItem::Receiver { sub }];
        for c in m.status.iter().flat_map(Status::controllers) {
            let title = wording::controller_title(c);
            // The model where the title is not the model already.
            let model = wording::controller_short_model(c);
            let connected = c.state() == Some(ControllerState::Connected);
            let mut sub = if connected && !model.is_empty() && title != c.model {
                model.to_owned()
            } else {
                wording::controller_state(c).to_owned()
            };
            if connected && wording::battery_alarm(c).is_some() {
                sub.push_str(" · low battery");
            }
            items.push(NavItem::Controller {
                path: c.path.clone(),
                connection: wording::connection(c),
                title,
                sub,
                battery: (c.battery_level.clone(), wording::battery_status(c)),
            });
        }
        let no_pairing = m
            .status
            .as_ref()
            .and_then(|s| wording::not_offered(s, features::PAIRING));
        let ready = m
            .status
            .as_ref()
            .is_some_and(|s| s.present_receivers().iter().any(|r| r.is_ready()));
        let off = match no_pairing {
            Some(why) => Some(wording::sentence(why)),
            None if !ready => Some("Needs a receiver that is ready".to_owned()),
            None => None,
        };
        items.push(NavItem::Pair { off });
        items
    }

    pub(super) fn build_nav(&self) {
        let items = Self::nav_items(&self.model.borrow());
        let old = std::mem::replace(&mut self.model.borrow_mut().nav, items.clone());
        // A screen reader reads a new row, so what stays the same at the
        // start and at the end is kept.
        let same = |(a, b): &(&NavItem, &NavItem)| a == b;
        let start = old.iter().zip(&items).take_while(same).count();
        let (was, is) = (&old[start..], &items[start..]);
        let end = was
            .iter()
            .rev()
            .zip(is.iter().rev())
            .take_while(same)
            .count();
        let (was, is) = (was.len() - end, &is[..is.len() - end]);
        let at = i32::try_from(start).unwrap_or(0);
        let focus =
            gtk::prelude::GtkWindowExt::focus(&self.window).filter(|w| w.is_ancestor(&self.nav));
        let had_focus = focus.is_some();
        let name = focus_name(focus);
        for _ in 0..was {
            if let Some(row) = self.nav.row_at_index(at) {
                self.nav.remove(&row);
            }
        }
        for (item, at) in is.iter().zip(at..) {
            self.nav.insert(&item.row(), at);
        }
        if was > 0 || !is.is_empty() {
            // The rows that stayed can be in another place now.
            self.nav.invalidate_headers();
        }
        self.select_shown();
        if had_focus && (was > 0 || !is.is_empty()) {
            // The same row, or the selected or first one when it went away.
            let same = name.and_then(|n| find_named(self.nav.upcast_ref(), &n));
            if !same.is_some_and(|row| row.grab_focus())
                && let Some(row) = self.nav.selected_row().or_else(|| self.nav.row_at_index(0))
            {
                row.grab_focus();
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Duration;

    use adw::prelude::*;
    use ruxone_fake_service::{Behaviour, FakeService, TestBus, scenario};

    use super::super::Ui;
    use super::super::tests::{rest, turn};
    use super::super::widgets::focus_name;

    /// A row stays while what it says does, the keys only move the focus, and
    /// the focus comes back from the pairing dialog, which changes rows.
    pub fn the_sidebar_keeps_its_rows(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let pads = scenario("two-pads").unwrap();
        let svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let row = |at: i32| ui.nav.row_at_index(at).unwrap();
        let focus = || focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));
        let (receiver, first, second) = (row(0), row(1), row(2));
        assert!(first.header().is_some() && second.header().is_none());
        svc.update(|s| s.controllers[0].battery = None);
        turn("the battery", || row(1) != first || row(2) != second);
        assert!(row(0) == receiver && (row(1) == first || row(2) == second));

        assert!(row(0).grab_focus());
        let shown = ui.nav.selected_row();
        ui.nav
            .emit_move_cursor(gtk::MovementStep::DisplayLines, 1, false, false);
        assert_eq!(focus(), Some(row(1).widget_name().to_string()));
        assert_eq!(ui.nav.selected_row(), shown);

        let first = row(1);
        assert!(row(3).grab_focus());
        row(3).emit_activate();
        turn("the dialog", || ui.window.visible_dialog().is_some());
        turn("the open window", || {
            ui.nav.row_at_index(0) != Some(receiver.clone())
        });
        assert_eq!(row(1), first);
        // The dialog closes once it is open.
        rest(Duration::from_millis(300));
        ui.window.visible_dialog().unwrap().close();
        turn("the focus", || focus().as_deref() == Some("rx-nav-pair"));
        rest(Duration::from_millis(100));

        // A row with nothing to change keeps the focus as well.
        assert!(ui.row("Firmware").grab_focus());
        let place = focus();
        let page = || ui.row("Firmware");
        let before = page().downgrade();
        svc.update(|s| {
            s.controllers
                .iter_mut()
                .for_each(|c| c.connected_since += 1)
        });
        turn("the new page", || {
            before.upgrade().is_none_or(|b| b != page())
        });
        assert!(place.is_some());
        assert_eq!(focus(), place);

        // A narrow window hides the sidebar: no focus goes there.
        assert!(row(1).grab_focus());
        ui.split.set_collapsed(true);
        ui.split.set_show_content(true);
        rest(Duration::from_millis(300));
        ui.button("Rename…").emit_clicked();
        turn("the dialog", || ui.window.visible_dialog().is_some());
        rest(Duration::from_millis(300));
        ui.window.visible_dialog().unwrap().close();
        turn("the end", || ui.window.visible_dialog().is_none());
        rest(Duration::from_millis(100));
        let focus = gtk::prelude::GtkWindowExt::focus(&ui.window);
        assert!(focus.is_none_or(|w| w.is_mapped()));
        ui.window.close();
    }
}
