// SPDX-License-Identifier: GPL-2.0-or-later
//! The sidebar: the controllers and the button to pair one, and at the bottom
//! the drivers and the settings. Two lists, of which one row at most is
//! selected.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::driver_state::DriverState;
use ruxone_client::wording;
use ruxone_client::{Controller, ControllerState, Status, features};

use super::widgets::{battery, find_named, focus_name, named, nav_line, two_lines};
use super::{Model, Ui};
use crate::select::Page;

/// One row of the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum NavItem {
    Controller {
        /// The controller's path.
        path: String,
        /// The heading it stands under.
        connection: &'static str,
        title: String,
        sub: String,
        /// The level, and what to say about it.
        battery: (String, Option<String>),
    },
    /// In place of the controllers while there is none.
    Nobody,
    Pair {
        /// Why no controller can be paired now.
        off: Option<String>,
    },
    Drivers {
        state: String,
        needs_person: bool,
    },
    Settings,
}

/// The heading above the row at `at`: how the controllers below it are
/// connected, if they are not all connected in one way.
fn nav_heading(items: &[NavItem], at: usize) -> Option<&'static str> {
    let on = |item: &NavItem| match item {
        NavItem::Controller { connection, .. } => Some(*connection),
        _ => None,
    };
    let here = on(items.get(at)?)?;
    let before = at.checked_sub(1).and_then(|at| on(&items[at]));
    let several = items.iter().filter_map(on).any(|other| other != here);
    (several && before != Some(here)).then_some(here)
}

impl NavItem {
    /// The page that the row opens.
    fn page(&self) -> Option<Page> {
        match self {
            Self::Controller { path, .. } => Some(Page::Controller(path.clone())),
            Self::Nobody => Some(Page::Controllers),
            Self::Pair { .. } => None,
            Self::Drivers { .. } => Some(Page::Drivers),
            Self::Settings => Some(Page::Settings),
        }
    }

    /// Finds the row again after the sidebar was rebuilt.
    fn name(&self) -> String {
        match self {
            Self::Controller { path, .. } => format!("nav-{path}"),
            Self::Nobody => "nav-nobody".into(),
            Self::Pair { .. } => "nav-pair".into(),
            Self::Drivers { .. } => "nav-drivers".into(),
            Self::Settings => "nav-settings".into(),
        }
    }

    fn row(&self) -> gtk::ListBoxRow {
        // A screen reader says the whole row once, not its parts as well.
        let (child, says) = match self {
            Self::Controller {
                title,
                sub,
                battery: (level, charge),
                ..
            } => {
                let mut says = format!("{title}, {sub}");
                if let Some(charge) = charge {
                    says.push_str(&format!(", {charge}"));
                }
                let charge = battery(level).map(Cast::upcast);
                let icon = "input-gaming-symbolic";
                (two_lines(icon, title, sub, charge), says)
            }
            Self::Nobody => {
                let text = "Controllers appear here once they connect.";
                let label = gtk::Label::builder()
                    .label(text)
                    .xalign(0.0)
                    .wrap(true)
                    .margin_top(6)
                    .margin_bottom(6)
                    .accessible_role(gtk::AccessibleRole::Presentation)
                    .css_classes(["dim-label", "caption"])
                    .build();
                (label.upcast(), text.to_owned())
            }
            Self::Pair { off: Some(why) } => (
                two_lines("list-add-symbolic", "Pair a controller", why, None),
                format!("Pair a controller, {why}"),
            ),
            Self::Pair { off: None } => (
                nav_line("list-add-symbolic", "Pair a controller"),
                "Pair a controller".to_owned(),
            ),
            Self::Drivers {
                state,
                needs_person,
            } => {
                let dot = needs_person.then(|| {
                    gtk::Box::builder()
                        .width_request(9)
                        .height_request(9)
                        .valign(gtk::Align::Center)
                        .accessible_role(gtk::AccessibleRole::Presentation)
                        .css_classes(["needs-you"])
                        .build()
                        .upcast()
                });
                let mut says = format!("Drivers, {state}");
                if *needs_person {
                    says.push_str(", needs you");
                }
                let icon = "media-removable-symbolic";
                (two_lines(icon, "Drivers", state, dot), says)
            }
            Self::Settings => (
                nav_line("emblem-system-symbolic", "Settings"),
                "Settings".to_owned(),
            ),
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

/// Whether no row below the focused one takes the focus.
fn at_the_end(list: &gtk::ListBox) -> bool {
    let row = list.focus_child().and_downcast::<gtk::ListBoxRow>();
    row.is_some_and(|row| {
        let mut below = (row.index() + 1..).map_while(|at| list.row_at_index(at));
        !below.any(|row| row.is_sensitive())
    })
}

/// A list of the sidebar with what its rows stand for, by row index.
pub(super) struct Side {
    pub(super) list: gtk::ListBox,
    items: std::cell::RefCell<Vec<NavItem>>,
}

impl Side {
    pub(super) fn new() -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        Self {
            list,
            items: std::cell::RefCell::default(),
        }
    }

    fn item(&self, row: &gtk::ListBoxRow) -> Option<NavItem> {
        let at = usize::try_from(row.index()).ok()?;
        self.items.borrow().get(at).cloned()
    }

    fn heading(&self, row: &gtk::ListBoxRow) -> Option<&'static str> {
        let at = usize::try_from(row.index()).ok()?;
        nav_heading(&self.items.borrow(), at)
    }

    /// Mark the row that opens `page`, if it is one of this list.
    fn mark(&self, page: &Page) {
        let items = self.items.borrow();
        let row = items
            .iter()
            .position(|i| i.page().as_ref() == Some(page))
            .and_then(|at| i32::try_from(at).ok())
            .and_then(|at| self.list.row_at_index(at));
        drop(items);
        if self.list.selected_row() != row {
            self.list.select_row(row.as_ref());
        }
    }

    /// Show these rows. True if the focus was on one and has to be given
    /// back to the row of that name.
    fn show(&self, items: Vec<NavItem>, focus: Option<&gtk::Widget>) -> Option<Option<String>> {
        let old = self.items.replace(items.clone());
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
        if was == 0 && is.is_empty() {
            return None;
        }
        let at = i32::try_from(start).unwrap_or(0);
        let focus = focus.filter(|w| w.is_ancestor(&self.list));
        let name = focus.map(|w| focus_name(Some(w.clone())));
        for _ in 0..was {
            if let Some(row) = self.list.row_at_index(at) {
                self.list.remove(&row);
            }
        }
        for (item, at) in is.iter().zip(at..) {
            self.list.insert(&item.row(), at);
        }
        // The rows that stayed can be in another place now.
        self.list.invalidate_headers();
        name
    }

    /// Focus the first row that takes it, or the last one.
    fn enter(&self, first: bool) -> bool {
        let rows: Vec<_> = (0..).map_while(|at| self.list.row_at_index(at)).collect();
        if first {
            rows.iter().any(WidgetExt::grab_focus)
        } else {
            rows.iter().rev().any(WidgetExt::grab_focus)
        }
    }

    /// The same row, or the selected or first one when it went away.
    fn focus_again(&self, name: Option<String>) {
        let same = name.and_then(|n| find_named(self.list.upcast_ref(), &n));
        if !same.is_some_and(|row| row.grab_focus())
            && let Some(row) = self
                .list
                .selected_row()
                .or_else(|| self.list.row_at_index(0))
        {
            row.grab_focus();
        }
    }
}

impl Ui {
    fn sides(&self) -> [&Side; 2] {
        [&self.nav, &self.places]
    }

    /// Once: the rows are rebuilt, the handlers look them up by index.
    pub(super) fn connect_sidebar(self: &Rc<Self>) {
        for (at, side) in self.sides().into_iter().enumerate() {
            let me = Rc::downgrade(self);
            side.list.connect_row_activated(move |_, row| {
                let Some(ui) = me.upgrade() else { return };
                let Some(item) = ui.sides()[at].item(row) else {
                    return;
                };
                match item.page() {
                    Some(page) => ui.open_page(page),
                    None => ui.pair(),
                }
            });
            // Not a row: the keys would stop there.
            let me = Rc::downgrade(self);
            side.list.set_header_func(move |row, _| {
                let Some(ui) = me.upgrade() else { return };
                let heading = ui.sides()[at].heading(row).map(|text| {
                    gtk::Label::builder()
                        .label(text)
                        .xalign(0.0)
                        .css_classes(["caption-heading", "dim-label", "nav-heading"])
                        .build()
                });
                row.set_header(heading.as_ref());
            });
            // Only Enter opens a page, so the keys move the focus and leave
            // the selection with the page shown.
            side.list
                .connect_move_cursor(|list, step, count, extend, modify| {
                    if !modify {
                        list.stop_signal_emission_by_name("move-cursor");
                        // A grey row at the end would take the key.
                        if step == gtk::MovementStep::DisplayLines
                            && count == 1
                            && at_the_end(list)
                            && list.keynav_failed(gtk::DirectionType::Down)
                        {
                            return;
                        }
                        list.emit_move_cursor(step, count, extend, true);
                    }
                });
            // The arrow keys go on in the other list.
            let me = Rc::downgrade(self);
            side.list.connect_keynav_failed(move |_, direction| {
                let to = match (at, direction) {
                    (0, gtk::DirectionType::Down) => 1,
                    (1, gtk::DirectionType::Up) => 0,
                    _ => return glib::Propagation::Proceed,
                };
                let moved = me.upgrade().is_some_and(|ui| ui.sides()[to].enter(to == 1));
                if moved {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            let me = Rc::downgrade(self);
            side.list.connect_row_selected(move |_, row| {
                if row.is_none() {
                    return;
                }
                let me = me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = me.upgrade() {
                        ui.select_shown();
                    }
                });
            });
        }
    }

    /// Mark the row of the page shown.
    fn select_shown(&self) {
        let page = self.model.borrow().selection.page().clone();
        for side in self.sides() {
            side.mark(&page);
        }
    }

    /// The controllers, and the row to pair one.
    fn nav_items(m: &Model) -> Vec<NavItem> {
        let item = |c: &Controller| {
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
            NavItem::Controller {
                path: c.path.clone(),
                connection: wording::connection_heading(c),
                title,
                sub,
                battery: (c.battery_level.clone(), wording::battery_status(c)),
            }
        };
        let controllers = m.status.iter().flat_map(Status::controllers);
        let mut items: Vec<NavItem> = controllers.map(item).collect();
        let Some(s) = m.status.as_ref().filter(|_| !items.is_empty()) else {
            // The page has a large button to pair one.
            return vec![NavItem::Nobody];
        };
        let ready = s.present_receivers().iter().any(|r| r.is_ready());
        let off = match wording::not_offered(s, features::PAIRING) {
            Some(why) => Some(wording::sentence(why)),
            None if !ready => Some("Needs an adapter that is ready".to_owned()),
            None => None,
        };
        items.push(NavItem::Pair { off });
        items
    }

    pub(super) fn build_nav(&self, drivers: &DriverState) {
        let items = Self::nav_items(&self.model.borrow());
        let places = vec![
            NavItem::Drivers {
                state: drivers.text.clone(),
                needs_person: drivers.needs_person,
            },
            NavItem::Settings,
        ];
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let lost = [
            self.nav.show(items, focus.as_ref()),
            self.places.show(places, focus.as_ref()),
        ];
        self.select_shown();
        for (side, lost) in self.sides().into_iter().zip(lost) {
            if let Some(name) = lost {
                side.focus_again(name);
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
        let row = |at: i32| ui.nav.list.row_at_index(at).unwrap();
        let place = |at: i32| ui.places.list.row_at_index(at).unwrap();
        let focus = || focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));
        let (drivers, first, second) = (place(0), row(0), row(1));
        assert!(first.header().is_none() && second.header().is_none());
        svc.update(|s| s.controllers[0].battery = None);
        turn("the battery", || row(0) != first || row(1) != second);
        assert!(place(0) == drivers && (row(0) == first || row(1) == second));

        assert!(row(0).grab_focus());
        let shown = ui.nav.list.selected_row();
        ui.nav
            .list
            .emit_move_cursor(gtk::MovementStep::DisplayLines, 1, false, false);
        assert_eq!(focus(), Some(row(1).widget_name().to_string()));
        assert_eq!(ui.nav.list.selected_row(), shown);

        // On through both lists, and back.
        let arrow = |list: &gtk::ListBox, by: i32| {
            list.emit_move_cursor(gtk::MovementStep::DisplayLines, by, false, false);
            focus().unwrap()
        };
        assert_eq!(arrow(&ui.nav.list, 1), "rx-nav-pair");
        assert_eq!(arrow(&ui.nav.list, 1), "rx-nav-drivers");
        assert_eq!(arrow(&ui.places.list, 1), "rx-nav-settings");
        assert_eq!(arrow(&ui.places.list, -1), "rx-nav-drivers");
        assert_eq!(arrow(&ui.places.list, -1), "rx-nav-pair");
        row(2).set_sensitive(false);
        assert!(row(1).grab_focus());
        assert_eq!(arrow(&ui.nav.list, 1), "rx-nav-drivers");
        assert_eq!(arrow(&ui.places.list, -1), row(1).widget_name());
        row(2).set_sensitive(true);

        let (first, second) = (row(0), row(1));
        assert!(row(2).grab_focus());
        row(2).emit_activate();
        turn("the dialog", || ui.window.visible_dialog().is_some());
        svc.update(|s| s.controllers.iter_mut().for_each(|c| c.battery = None));
        turn("new rows", || row(0) != first || row(1) != second);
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
