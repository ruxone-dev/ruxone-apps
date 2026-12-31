// SPDX-License-Identifier: GPL-2.0-or-later
//! Small widgets and helpers that several pages use.

use std::collections::HashMap;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::wording;

/// Text as markup, with what stands in backticks as code.
pub(super) fn marked(text: &str) -> String {
    let mut marked = String::new();
    for (at, part) in glib::markup_escape_text(text).split('`').enumerate() {
        if at % 2 == 1 {
            marked.push_str(&format!("<tt>{part}</tt>"));
        } else {
            marked.push_str(part);
        }
    }
    marked
}

/// A row with a longer value below its title.
pub(super) fn text_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(value)
        .subtitle_selectable(true)
        .build()
}

/// The system accent as `#rrggbb`, where libadwaita (1.6 and later) and the
/// desktop offer one; `None` keeps the designs' orange. Read by property
/// name, so this build still runs on libadwaita 1.5.
pub fn system_accent() -> Option<String> {
    let sm = adw::StyleManager::default();
    sm.find_property("system-supports-accent-colors")?;
    sm.find_property("accent-color-rgba")?;
    if !sm.property::<bool>("system-supports-accent-colors") {
        return None;
    }
    let c: gtk::gdk::RGBA = sm.property("accent-color-rgba");
    // 0 … 1 scaled to a byte.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        b(c.red()),
        b(c.green()),
        b(c.blue())
    ))
}

/// The first named widget (`rx-…`) from `w` up: what keeps focus across a
/// rebuild.
pub(super) fn focus_name(w: Option<gtk::Widget>) -> Option<String> {
    let mut w = w;
    while let Some(x) = w {
        let name = x.widget_name();
        if name.starts_with("rx-") {
            return Some(name.to_string());
        }
        w = x.parent();
    }
    None
}

pub(super) fn find_named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if root.widget_name() == name {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(found) = find_named(&c, name) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// Give the focus to the widget of that name, or to the one that stands in
/// for it: a removed profile takes its buttons along, and the last possible
/// one greys "New…" out.
pub(super) fn focus_on(root: &gtk::Widget, name: &str) {
    let mut name = Some(name);
    while let Some(n) = name {
        if find_named(root, n).is_some_and(|w| w.is_sensitive() && w.grab_focus()) {
            return;
        }
        name = match n {
            "rx-profile-remove" => Some("rx-profile-new"),
            "rx-profile-new" => Some("rx-profile"),
            _ => None,
        };
    }
}

/// Names for the rows and the rest of a page that can have the focus and
/// were not [`named`], so that it comes back to them as well.
pub(super) fn name_rest(root: &gtk::Widget) {
    fn walk(w: &gtk::Widget, seen: &mut HashMap<String, u32>) {
        if w.widget_name().starts_with("rx-") {
            return;
        }
        let row = w.downcast_ref::<adw::PreferencesRow>();
        if row.is_some() || w.is_focusable() {
            // The same title can come again, for a second receiver.
            let title = row.map_or_else(|| w.type_().name().into(), |r| r.title());
            let n = seen.entry(title.to_string()).or_default();
            *n += 1;
            w.set_widget_name(&format!("rx-rest-{title}-{n}"));
        }
        if row.is_some() {
            return;
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            walk(&c, seen);
            child = c.next_sibling();
        }
    }
    walk(root, &mut HashMap::new());
}

pub(super) fn named<W: IsA<gtk::Widget>>(w: W, name: &str) -> W {
    w.set_widget_name(&format!("rx-{name}"));
    w
}

/// Battery as four segments; `None` when unknown. For the eye only, see
/// [`two_lines`].
pub(super) fn battery_bar(level: &str) -> Option<gtk::LevelBar> {
    let n = match level {
        "critical" => 0.0,
        "low" => 1.0,
        "normal" => 2.0,
        "high" => 3.0,
        "full" => 4.0,
        _ => return None,
    };
    let bar = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(4.0)
        .value(n)
        .mode(gtk::LevelBarMode::Discrete)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .valign(gtk::Align::Center)
        .width_request(32)
        .build();
    // GTK's own marks are for a scale from 0 to 1: they show one of four
    // segments in the colour of a full battery.
    for (mark, upto) in [
        (gtk::LEVEL_BAR_OFFSET_LOW, 1.0),
        (gtk::LEVEL_BAR_OFFSET_HIGH, 3.0),
        (gtk::LEVEL_BAR_OFFSET_FULL, 4.0),
    ] {
        bar.add_offset_value(mark, upto);
    }
    Some(bar)
}

/// The contents of a sidebar row. A screen reader gets what the row says as
/// a whole, so these parts are for the eye only.
pub(super) fn two_lines(title: &str, sub: &str, suffix: Option<&gtk::Widget>) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    let line = |s: &str| {
        gtk::Label::builder()
            .label(s)
            .xalign(0.0)
            .accessible_role(gtk::AccessibleRole::Presentation)
    };
    text.append(&line(title).build());
    text.append(
        &line(sub)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    b.append(&text);
    if let Some(w) = suffix {
        b.append(w);
    }
    b.upcast()
}

/// A place in a flow box. Tab goes to what is inside; with nothing there
/// that takes the focus it would stop for good, so `alone` names the place
/// and it takes the focus itself.
pub(super) fn place(child: &gtk::Box, alone: Option<&str>) -> gtk::FlowBoxChild {
    let place = gtk::FlowBoxChild::builder()
        .focusable(alone.is_some())
        .child(child)
        .build();
    if let Some(name) = alone {
        place.update_property(&[gtk::accessible::Property::Label(name)]);
    }
    place
}

pub(super) fn dim(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build()
}

pub(super) fn pill(label: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().label(label).build();
    b.add_css_class("pill");
    if !class.is_empty() {
        b.add_css_class(class);
    }
    b
}

pub(super) fn value_row(title: &str, value: &str) -> adw::ActionRow {
    value_row_with(title, value, false)
}

/// A value to select and copy, for a report. Tab stops at it once more.
pub(super) fn copy_row(title: &str, value: &str) -> adw::ActionRow {
    value_row_with(title, value, true)
}

fn value_row_with(title: &str, value: &str, selectable: bool) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(
        &gtk::Label::builder()
            .label(value)
            .css_classes(["dim-label"])
            .selectable(selectable)
            .build(),
    );
    row
}

/// A row for what the driver does not offer: greyed, with the reason.
pub(super) fn off_row(title: &str, why: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(wording::sentence(why))
        .sensitive(false)
        .build()
}

/// A page's contents; [`Ui::build_page`] puts them in a scrolled window.
pub(super) fn page(body: &gtk::Box) -> gtk::Widget {
    adw::Clamp::builder()
        .maximum_size(860)
        .child(body)
        .build()
        .upcast()
}

/// The local time now in a `GDateTime` format.
pub(super) fn local_time(format: &str) -> String {
    glib::DateTime::now_local()
        .and_then(|t| t.format(format))
        .map(String::from)
        .unwrap_or_default()
}
