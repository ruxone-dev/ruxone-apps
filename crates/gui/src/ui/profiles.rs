// SPDX-License-Identifier: GPL-2.0-or-later
//! A controller's profiles, and the button that changes them.

use std::rc::Rc;

use adw::prelude::*;
use ruxone_client::buttons::{PADDLES, REMAP};
use ruxone_client::pose::Pose;
use ruxone_client::wording;
use ruxone_client::{Client, ClientError, Controller, DEFAULT_PROFILE, MAX_PROFILES, Status};

use super::widgets::named;
use super::{Msg, Ui};

impl Ui {
    /// The profile in use, and adding, renaming and removing profiles.
    pub(super) fn profile_group(
        self: &Rc<Self>,
        s: &Status,
        c: &Controller,
    ) -> adw::PreferencesGroup {
        let full = c.profiles.len() >= MAX_PROFILES;
        let mut about =
            "Each profile has its own stick, trigger, rumble strength and button settings."
                .to_owned();
        if full {
            about.push_str(&format!(
                " {MAX_PROFILES} is the most: to add another, choose one that is not \
                 {DEFAULT_PROFILE} and remove it."
            ));
        }
        let group = adw::PreferencesGroup::builder()
            .title("Profiles")
            .description(about)
            .build();
        let new = named(
            gtk::Button::builder()
                .label("New…")
                .tooltip_text("New profile")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(!full)
                .build(),
            "profile-new",
        );
        new.update_property(&[gtk::accessible::Property::Label("New profile…")]);
        let me = Rc::downgrade(self);
        let cc = c.clone();
        new.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.name_profile(&cc, None);
            }
        });
        group.set_header_suffix(Some(&new));

        let names: Vec<&str> = c.profiles.iter().map(String::as_str).collect();
        let row = named(
            adw::ComboRow::builder()
                .title("Profile")
                .model(&gtk::StringList::new(&names))
                .build(),
            "profile",
        );
        if let Some(at) = c.profiles.iter().position(|p| *p == c.active_profile) {
            row.set_selected(u32::try_from(at).unwrap_or(0));
        }
        let me = Rc::downgrade(self);
        let cc = c.clone();
        row.connect_selected_notify(move |r| {
            let Some(name) = usize::try_from(r.selected())
                .ok()
                .and_then(|i| cc.profiles.get(i).cloned())
            else {
                return;
            };
            if let Some(ui) = me.upgrade() {
                let c = cc.clone();
                ui.change_profile(&cc.path, move |cl| {
                    cl.select_profile(&c, &name).map(|()| {
                        format!("{} uses profile \"{name}\"", wording::controller_label(&c))
                    })
                });
            }
        });
        // The first profile keeps its name and stays.
        if c.active_profile != DEFAULT_PROFILE {
            let button = |icon: &str, what: &str, name: &str| {
                let b = gtk::Button::builder()
                    .icon_name(icon)
                    .tooltip_text(what)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                b.update_property(&[gtk::accessible::Property::Label(what)]);
                row.add_suffix(&b);
                named(b, name)
            };
            let rename = button(
                "document-edit-symbolic",
                "Rename this profile…",
                "profile-rename",
            );
            let me = Rc::downgrade(self);
            let cc = c.clone();
            rename.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    ui.name_profile(&cc, Some(&cc.active_profile));
                }
            });
            let remove = button(
                "user-trash-symbolic",
                "Remove this profile…",
                "profile-remove",
            );
            let me = Rc::downgrade(self);
            let cc = c.clone();
            remove.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    ui.remove_profile(&cc, &cc.active_profile);
                }
            });
        }
        group.add(&row);
        group.add(&self.profile_button_row(s, c));
        group
    }

    /// Which button changes the profile while Guide is held.
    fn profile_button_row(self: &Rc<Self>, s: &Status, c: &Controller) -> adw::ComboRow {
        let elite = Pose::idle(&c.model).elite || PADDLES.contains(&c.profile_button.as_str());
        let mut choices = vec![("off", "Off")];
        choices.extend(
            REMAP
                .iter()
                .filter(|(b, _)| *b != "guide" && (elite || !PADDLES.contains(b))),
        );
        let labels: Vec<&str> = choices.iter().map(|(_, l)| *l).collect();
        let at = choices
            .iter()
            .position(|(b, _)| *b == c.profile_button)
            .unwrap_or(0);
        let row = named(
            adw::ComboRow::builder()
                .title("Next profile with Guide and")
                .subtitle(wording::PROFILE_BUTTON_HELP)
                .model(&gtk::StringList::new(&labels))
                .selected(u32::try_from(at).unwrap_or(0))
                .build(),
            "profile-button",
        );
        if let Some(why) = wording::no_profile_button(s, c) {
            row.set_sensitive(false);
            row.set_subtitle(&wording::sentence(why));
        } else if c.profiles.len() < 2 {
            row.set_subtitle("Works once there is a second profile");
        }
        let me = Rc::downgrade(self);
        let cc = c.clone();
        row.connect_selected_notify(move |r| {
            let Some(ui) = me.upgrade() else { return };
            let at = usize::try_from(r.selected()).unwrap_or(0);
            let Some(&(button, label)) = choices.get(at) else {
                return;
            };
            let c = cc.clone();
            ui.call(move |cl| {
                cl.set_profile_button(&c, button).map(|()| match button {
                    "off" => "No button changes the profile".to_owned(),
                    _ => format!("Guide and {label} change to the next profile"),
                })
            });
        });
        row
    }

    /// Ask for the name of a new profile, or a new name for the profile
    /// `old`.
    fn name_profile(self: &Rc<Self>, c: &Controller, old: Option<&str>) {
        let entry = gtk::Entry::builder()
            .text(old.unwrap_or_default())
            .activates_default(true)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Name of the profile")]);
        let problem = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["error"])
            .build();
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 6);
        fields.append(&entry);
        fields.append(&problem);
        let dialog = adw::AlertDialog::builder()
            .heading(old.map_or_else(
                || "New profile".to_owned(),
                |old| format!("Rename profile \"{old}\""),
            ))
            .extra_child(&fields)
            .default_response("save")
            .close_response("cancel")
            .build();
        if old.is_none() {
            dialog.set_body("It starts with the default settings and is used at once.");
        }
        let save = if old.is_none() { "Create" } else { "Rename" };
        dialog.add_responses(&[("cancel", "Cancel"), ("save", save)]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("save", old.is_some());
        adw::prelude::AdwDialogExt::set_focus(&dialog, Some(&entry));

        let weak = dialog.downgrade();
        let (cc, was) = (c.clone(), old.map(str::to_owned));
        entry.connect_changed(move |e| {
            let name = e.text().trim().to_owned();
            let why = wording::no_profile_name(&cc, &name, was.as_deref());
            if let Some(dialog) = weak.upgrade() {
                dialog.set_response_enabled("save", why.is_none());
            }
            // An empty field needs no complaint.
            problem.set_label(why.unwrap_or_default());
            problem.set_visible(why.is_some() && !name.is_empty());
        });
        let me = Rc::downgrade(self);
        let (cc, old) = (c.clone(), old.map(str::to_owned));
        dialog.connect_response(Some("save"), move |_, _| {
            let Some(ui) = me.upgrade() else { return };
            let name = entry.text().trim().to_owned();
            let (c, old) = (cc.clone(), old.clone());
            ui.change_profile(&cc.path, move |cl| match old {
                Some(old) if old == name => Ok(String::new()),
                Some(old) => cl
                    .rename_profile(&c, &old, &name)
                    .map(|()| format!("Profile \"{old}\" is now \"{name}\"")),
                None => {
                    cl.add_profile(&c, &name)?;
                    let label = wording::controller_label(&c);
                    Ok(match cl.select_profile(&c, &name) {
                        Ok(()) => format!("{label} uses the new profile \"{name}\""),
                        Err(e) => format!("Added profile \"{name}\", but it is not in use: {e}"),
                    })
                }
            });
        });
        dialog.present(Some(&self.window));
    }

    fn remove_profile(self: &Rc<Self>, c: &Controller, name: &str) {
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Remove profile \"{name}\"?"))
            .body(format!(
                "Its settings are lost. {} then uses profile \"{DEFAULT_PROFILE}\".",
                wording::controller_label(c)
            ))
            .default_response("keep")
            .close_response("keep")
            .build();
        dialog.add_responses(&[("keep", "Keep"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let me = Rc::downgrade(self);
        let (cc, name) = (c.clone(), name.to_owned());
        dialog.connect_response(Some("remove"), move |_, _| {
            let Some(ui) = me.upgrade() else { return };
            let (c, name) = (cc.clone(), name.clone());
            ui.change_profile(&cc.path, move |cl| {
                cl.remove_profile(&c, &name)
                    .map(|()| format!("Removed profile \"{name}\""))
            });
        });
        dialog.present(Some(&self.window));
    }

    /// [`Ui::call`] for a change of the profile. Tuning belongs to the
    /// profile it was set in, so what is not sent yet goes first.
    fn change_profile(
        &self,
        path: &str,
        f: impl FnOnce(&Client) -> Result<String, ClientError> + Send + 'static,
    ) {
        self.tune_holding.borrow_mut().remove(path);
        self.send_tuning(path);
        self.tune.borrow_mut().leave(path);
        let of = path.to_owned();
        self.call_after_settings(path, move |cl| Msg::Switched(of, f(cl)));
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Duration;

    use adw::prelude::*;
    use ruxone_client::{MAX_PROFILES, Setting, TuneValue};
    use ruxone_fake_service::{Behaviour, FakeService, TestBus, scenario};

    use super::super::tests::{all, rest, turn};
    use super::super::widgets::{find_named, focus_name};
    use super::super::{RESTS, Ui};

    /// Profiles are added, renamed and removed.
    pub fn profiles_are_managed(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let pads = scenario("two-pads").unwrap();
        let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let find = |name: &str| find_named(ui.window.upcast_ref(), name);
        let press = |name: &str| {
            let button = find(name).and_downcast::<gtk::Button>().unwrap();
            assert!(button.is_sensitive(), "{name}");
            button.emit_clicked();
        };
        let dialog = || {
            let open = ui.window.visible_dialog();
            open.and_downcast::<adw::AlertDialog>()
        };
        let answer = |label: &str| {
            // The dialog answers once it is open.
            rest(Duration::from_millis(300));
            let button = ui.button(label);
            assert!(button.is_sensitive(), "{label}");
            button.emit_clicked();
            turn("the dialog to close", || dialog().is_none());
        };
        let write = |name: &str| {
            turn("the dialog", || dialog().is_some());
            let mut inside = Vec::new();
            all(dialog().unwrap().upcast_ref(), &mut inside);
            let field = inside
                .into_iter()
                .find_map(|w| w.downcast::<gtk::Entry>().ok());
            field.unwrap().set_text(name);
        };
        let has = |names: &[&str], active: &str| {
            turn("the profiles", || {
                ui.selected()
                    .is_some_and(|c| c.profiles == names && c.active_profile == active)
            });
        };
        // The first profile can be neither renamed nor removed.
        assert!(find("rx-profile-rename").is_none() && find("rx-profile-remove").is_none());
        press("rx-profile-new");
        turn("the dialog", || dialog().is_some());
        assert!(
            !dialog().unwrap().is_response_enabled("save"),
            "no name yet"
        );
        write("Default");
        assert!(!dialog().unwrap().is_response_enabled("save"));
        assert!(ui.says("There is a profile with this name already."));
        write(" R&B <3 ");
        assert!(!ui.says("There is a profile with this name already."));
        answer("Create");
        has(&["Default", "R&B <3"], "R&B <3");
        turn("the page", || ui.says("in profile R&amp;B &lt;3"));

        press("rx-profile-rename");
        write("Racing");
        answer("Rename");
        has(&["Default", "Racing"], "Racing");
        turn("the page", || ui.says("in profile Racing"));

        // View is the seventh button, after "Off".
        let button = || {
            let row = find("rx-profile-button").and_downcast::<adw::ComboRow>();
            row.unwrap()
        };
        assert!(button().is_sensitive());
        assert_eq!(button().selected(), 0);
        button().set_selected(7);
        turn("the profile button", || {
            ui.selected().is_some_and(|c| c.profile_button == "view")
        });
        turn("the page", || button().selected() == 7);

        // A percentage set just before a switch stays in its profile.
        let deadzone = || ui.row("Deadzone").downcast::<adw::SpinRow>().unwrap();
        let switch = |at: u32| {
            let row = find("rx-profile").and_downcast::<adw::ComboRow>();
            row.unwrap().set_selected(at);
        };
        deadzone().set_value(9.0);
        deadzone().set_value(12.0);
        switch(0);
        has(&["Default", "Racing"], "Default");
        rest(Duration::from_millis(600));
        let kept = || ui.selected().unwrap().tuning.get(Setting::LeftInner);
        assert_eq!(kept(), TuneValue::Percent(0));
        assert!(deadzone().value() < 0.1);
        switch(1);
        has(&["Default", "Racing"], "Racing");
        turn("the deadzone", || kept() == TuneValue::Percent(12));
        // One set while the profile changes would reach the next one.
        switch(0);
        deadzone().set_value(40.0);
        assert!(ui.toasted.borrow().last().unwrap().contains("still being"));
        has(&["Default", "Racing"], "Default");
        rest(RESTS * 2);
        assert_eq!(kept(), TuneValue::Percent(0));
        switch(1);
        has(&["Default", "Racing"], "Racing");
        turn("the deadzone", || kept() == TuneValue::Percent(12));

        // Kept first, then removed; the focus stays in the group.
        press("rx-profile-remove");
        turn("the question", || dialog().is_some());
        answer("Keep");
        has(&["Default", "Racing"], "Racing");
        assert!(find("rx-profile-remove").unwrap().grab_focus());
        press("rx-profile-remove");
        turn("the question", || dialog().is_some());
        answer("Remove");
        has(&["Default"], "Default");
        turn("the page", || find("rx-profile-remove").is_none());
        let focus = focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));
        assert_eq!(focus.as_deref(), Some("rx-profile-new"));

        // No more than the driver keeps.
        let pad = ui.selected().unwrap();
        for n in 2..MAX_PROFILES {
            ui.client.add_profile(&pad, &format!("P{n}")).unwrap();
        }
        turn("the profiles", || {
            ui.selected()
                .is_some_and(|c| c.profiles.len() == MAX_PROFILES - 1)
        });
        assert!(find("rx-profile-new").unwrap().grab_focus());
        press("rx-profile-new");
        write("Last");
        answer("Create");
        turn("the last profile", || {
            find("rx-profile-new").is_some_and(|b| !b.is_sensitive())
        });
        let focus = focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));
        assert_eq!(focus.as_deref(), Some("rx-profile"));
        assert!(ui.says("to add another, choose one"));
        ui.window.close();
    }
}
