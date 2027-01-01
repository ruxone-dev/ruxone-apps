// SPDX-License-Identifier: GPL-2.0-or-later
//! What each button sends.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::Controller;
use ruxone_client::buttons::{PADDLES, REMAP};
use ruxone_client::pose::Pose;

use super::Ui;
use super::widgets::named;

impl Ui {
    /// Buttons of the active profile: each row sends a button's key.
    pub(super) fn remap_group(self: &Rc<Self>, c: &Controller) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Buttons")
            // Markup, which a profile's name is not.
            .description(glib::markup_escape_text(&format!(
                "What each button sends in profile {}. Changes are saved in the profile.",
                c.active_profile
            )))
            .build();
        let reset = gtk::Button::builder()
            .label("Reset")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .sensitive(!c.button_map.is_empty())
            .build();
        let me = Rc::downgrade(self);
        let cc = c.clone();
        reset.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                let c = cc.clone();
                ui.call(move |cl| {
                    cl.reset_button_map(&c)
                        .map(|()| "Every button sends its own key again".to_owned())
                });
            }
        });
        group.set_header_suffix(Some(&named(reset, "remap-reset")));
        // Closed at first: a long list that few need.
        let list = named(
            adw::ExpanderRow::builder()
                .title("Button remapping")
                .subtitle(match c.button_map.len() {
                    0 => "Every button sends its own key".into(),
                    1 => "1 button remapped".into(),
                    n => format!("{n} buttons remapped"),
                })
                .expanded(self.remap_open.get())
                .build(),
            "remap",
        );
        let me = Rc::downgrade(self);
        list.connect_expanded_notify(move |r| {
            if let Some(ui) = me.upgrade() {
                ui.remap_open.set(r.is_expanded());
            }
        });
        let mut labels: Vec<&str> = REMAP.iter().map(|(_, l)| *l).collect();
        labels.push("Nothing (off)");
        let elite = Pose::idle(&c.model).elite
            || c.button_map.keys().any(|b| PADDLES.contains(&b.as_str()));
        for (button, label) in REMAP {
            if PADDLES.contains(button) && !elite {
                continue;
            }
            let target = c.button_map.get(*button).map_or(*button, String::as_str);
            let at = if target == "off" {
                REMAP.len()
            } else {
                REMAP.iter().position(|(b, _)| *b == target).unwrap_or(0)
            };
            let row = adw::ComboRow::builder()
                .title(*label)
                .model(&gtk::StringList::new(&labels))
                .selected(u32::try_from(at).unwrap_or(0))
                .build();
            if target != *button {
                row.set_subtitle("Remapped");
            }
            let row = named(row, &format!("remap-{button}"));
            let me = Rc::downgrade(self);
            let cc = c.clone();
            row.connect_selected_notify(move |r| {
                let Some(ui) = me.upgrade() else { return };
                let at = usize::try_from(r.selected()).unwrap_or(0);
                let to = REMAP.get(at).map_or("off", |(b, _)| *b).to_owned();
                let map = vec![((*button).to_owned(), to)];
                let c = cc.clone();
                ui.call(move |cl| cl.set_button_map(&c, &map).map(|()| String::new()));
            });
            list.add_row(&row);
        }
        group.add(&list);
        group
    }
}
