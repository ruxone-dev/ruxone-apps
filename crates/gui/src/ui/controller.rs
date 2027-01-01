// SPDX-License-Identifier: GPL-2.0-or-later
//! A controller's page: its drawing lit from live input, its name, Guide
//! light, Chatpad and turning it off.

use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::input::InputTest;
use ruxone_client::pose::Pose;
use ruxone_client::wording::{self, now_us};
use ruxone_client::{Controller, ControllerState, GuideLight, GuideLightSetting, Status, features};

use super::widgets::{copy_row, dim, named, off_row, page, pill, place, system_accent, value_row};
use super::{INPUT_RETRY, Msg, RESTS, Ui};
use crate::drawing;

/// The text line under the drawing changes at most this often (four times
/// a second), so a screen reader can follow it.
const CAPTION_EVERY: Duration = Duration::from_millis(250);

pub(super) struct Live {
    picture: gtk::Picture,
    caption: gtk::Label,
}

fn palette() -> drawing::Palette {
    let mut palette = if adw::StyleManager::default().is_dark() {
        drawing::dark()
    } else {
        drawing::light()
    };
    if let Some(accent) = system_accent() {
        palette = palette.with_accent(&accent, adw::StyleManager::default().is_dark());
    }
    palette
}

fn set_drawing(p: &gtk::Picture, pose: &Pose, scale: f64) {
    set_svg(p, drawing::svg(pose, &palette(), scale));
}

fn set_svg(p: &gtk::Picture, svg: String) {
    if let Ok(t) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
        p.set_paintable(Some(&t));
    }
}

impl Ui {
    pub(super) fn picture(&self, pose: &Pose, scale: f64) -> gtk::Picture {
        let p = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .alternative_text("Controller drawing")
            .build();
        // Rendered at twice the size it is shown, for HiDPI screens.
        #[allow(clippy::cast_possible_truncation)]
        p.set_size_request((400.0 * scale) as i32, (290.0 * scale) as i32);
        set_drawing(&p, pose, scale * 2.0);
        p
    }

    pub(super) fn adapter_picture() -> gtk::Picture {
        let p = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .alternative_text("Adapter drawing")
            .width_request(60)
            .height_request(82)
            .build();
        set_svg(&p, drawing::adapter_svg(&palette(), 2.0));
        p
    }

    pub(super) fn controller_page(self: &Rc<Self>, s: &Status, c: &Controller) -> gtk::Widget {
        // Its own service, with what this controller offers.
        let s = &s.for_controller(c);
        // With the tuning changes not reported yet.
        let c = &self.tune.borrow().shown(c);
        self.tune_rows.borrow_mut().clear();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
        body.set_margin_top(24);
        body.set_margin_bottom(24);
        body.set_margin_start(12);
        body.set_margin_end(12);

        // Drawing and facts side by side, stacked when narrow.
        let top = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .min_children_per_line(1)
            .max_children_per_line(2)
            .homogeneous(false)
            .column_spacing(24)
            .row_spacing(12)
            .build();
        let pose = Pose::idle(&c.model);
        let picture = self.picture(&pose, 0.8);
        picture.update_property(&[gtk::accessible::Property::Label(&format!(
            "Drawing of {}; buttons light up when pressed",
            wording::controller_label(c)
        ))]);
        let (describe, error) = {
            let m = self.model.borrow();
            let error = m
                .input
                .as_ref()
                .filter(|t| t.controller == c.path)
                .and_then(|t| t.view.error.clone());
            (m.describe, error)
        };
        let no_input = c.input_device.is_empty();
        let caption = gtk::Label::builder()
            .label(match &error {
                _ if no_input => "No live input: the driver reports no input device",
                Some(e) => e.as_str(),
                None => "Nothing pressed",
            })
            .css_classes(["dim-label", "drawing-caption"])
            .wrap(true)
            .visible(no_input || describe || error.is_some())
            .build();
        let art = gtk::Box::new(gtk::Orientation::Vertical, 6);
        art.append(&picture);
        art.append(&caption);
        if !no_input {
            let toggle = named(
                gtk::CheckButton::builder()
                    .label("Describe the input in text")
                    .active(describe)
                    .halign(gtk::Align::Center)
                    .tooltip_text("Reads presses and trigger pulls, also to screen readers")
                    .build(),
                "describe",
            );
            let me = Rc::downgrade(self);
            let cap = caption.clone();
            toggle.connect_toggled(move |t| {
                let on = t.is_active();
                if let Some(ui) = me.upgrade() {
                    let mut m = ui.model.borrow_mut();
                    // An input error stays shown either way.
                    let error = m.input.as_ref().is_some_and(|t| t.view.error.is_some());
                    cap.set_visible(on || error);
                    m.describe = on;
                    m.caption.clear();
                }
            });
            art.append(&toggle);
        }
        top.append(&place(&art, no_input.then(|| caption.label()).as_deref()));
        let facts = gtk::Box::new(gtk::Orientation::Vertical, 6);
        facts.set_valign(gtk::Align::Center);
        facts.append(
            &gtk::Label::builder()
                .label(wording::controller_title(c))
                .xalign(0.0)
                .css_classes(["title-1"])
                .wrap(true)
                .build(),
        );
        let mut state = wording::controller_state(c).to_owned();
        if c.state() == Some(ControllerState::Connected) && c.connected_since != 0 {
            let time = wording::duration_since(c.connected_since, now_us());
            state.push_str(&format!(" for {time}"));
        }
        if c.is_without_receiver() {
            state.push_str(&format!(" · {}", wording::connection(c).to_lowercase()));
        }
        // The model where the title is not the model already.
        facts.append(&dim(
            &if c.model.is_empty() || wording::controller_title(c) == c.model {
                state
            } else {
                format!("{} · {state}", c.model)
            },
        ));
        if let Some(help) = wording::controller_help(c) {
            facts.append(&dim(help));
        }
        if let Some(shared) = wording::shared_settings(s, c) {
            facts.append(&dim(shared));
        }
        if let Some(first) = wording::first_setting(s, c) {
            facts.append(&dim(first));
        }
        // The profile that every controller starts with needs no words.
        let n = c.button_map.len();
        if !c.active_profile.is_empty() && (c.profiles.len() > 1 || n > 0) {
            let mut text = format!("Profile {}", c.active_profile);
            if n > 0 {
                text.push_str(&format!(
                    " · {n} button{} remapped",
                    if n == 1 { "" } else { "s" }
                ));
            }
            facts.append(&dim(&text));
        }
        // A second line of buttons in a narrow window.
        let buttons = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(6)
            .max_children_per_line(4)
            .margin_top(12)
            .build();
        let identify = named(pill("Identify", ""), "identify");
        identify.set_tooltip_text(Some(
            "Which controller is this? It rumbles and its Guide light blinks",
        ));
        let rumble = named(pill("Test rumble", ""), "rumble");
        let rename = named(pill("Rename…", ""), "rename");
        let off = named(pill("Turn off", ""), "off");
        let connected = c.state() == Some(ControllerState::Connected);
        identify.set_sensitive(wording::no_identify(s, c).is_none());
        rumble.set_sensitive(connected && s.offers(features::RUMBLE));
        off.set_sensitive(connected && s.offers(features::POWER_OFF));
        rename.set_sensitive(c.can_rename() && s.offers(features::NAMES));
        for button in [&identify, &rumble, &rename, &off] {
            // Tab stops for good at a place whose button takes no focus, so
            // the place is insensitive with it.
            let place = gtk::FlowBoxChild::builder()
                .focusable(false)
                .sensitive(button.is_sensitive())
                .child(button)
                .build();
            buttons.append(&place);
        }
        facts.append(&buttons);
        // Why the driver has no use for a button, if so.
        let mut missing: Vec<String> = [features::RUMBLE, features::NAMES, features::POWER_OFF]
            .into_iter()
            .filter_map(|f| wording::not_offered(s, f))
            .map(|why| format!("{}.", wording::sentence(why)))
            .collect();
        // Without rumble and light the reasons are there already.
        if (s.offers(features::RUMBLE) || s.offers(features::GUIDE_LED))
            && let Some(why) = wording::identify_not_offered(s)
        {
            missing.push(format!("Identify: {why}."));
        }
        if !missing.is_empty() {
            facts.append(&dim(&missing.join(" ")));
        }
        let buttons = [&identify, &rumble, &rename, &off];
        let none = !buttons.iter().any(|b| b.is_sensitive());
        let title = wording::controller_title(c);
        top.append(&place(&facts, none.then_some(title.as_str())));
        body.append(&top);
        *self.live.borrow_mut() = Some(Live { picture, caption });

        let me = Rc::downgrade(self);
        let cc = c.clone();
        let done = wording::identify_started(s, c);
        identify.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                let (c, done) = (cc.clone(), done.clone());
                ui.call(move |cl| cl.identify(&c).map(|()| done));
            }
        });
        let me = Rc::downgrade(self);
        let cc = c.clone();
        rumble.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                let c = cc.clone();
                ui.call(move |cl| {
                    cl.test_rumble(&c)
                        .map(|()| format!("Rumbling {}", wording::controller_label(&c)))
                });
            }
        });
        let me = Rc::downgrade(self);
        let cc = c.clone();
        rename.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.rename(&cc);
            }
        });
        let me = Rc::downgrade(self);
        let cc = c.clone();
        off.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.disconnect(&cc);
            }
        });

        // Settings of this controller.
        let group = adw::PreferencesGroup::builder().title("Controller").build();
        if s.has_battery() {
            group.add(&value_row("Battery", &wording::battery_value(c)));
        } else if let Some(why) = wording::not_offered(s, features::BATTERY) {
            group.add(&off_row("Battery", why));
        }
        if let Some(why) = wording::not_offered(s, features::GUIDE_LED) {
            group.add(&off_row("Guide light", why));
        } else if s.has_guide_light() && connected {
            self.guide_light_rows(&group, s, c);
        }
        if let Some(why) = wording::not_offered(s, features::TRIGGER_RUMBLE) {
            group.add(&off_row("Trigger rumble in games", why));
        } else if c.has_trigger_rumble() {
            let row = named(
                adw::SwitchRow::builder()
                    .title("Trigger rumble in games")
                    .subtitle("A game's rumble also plays on the triggers")
                    .active(c.trigger_rumble == "on")
                    .build(),
                "trigger",
            );
            let me = Rc::downgrade(self);
            let cc = c.clone();
            row.connect_active_notify(move |r| {
                let on = r.is_active();
                if let Some(ui) = me.upgrade() {
                    let c = cc.clone();
                    ui.call(move |cl| {
                        cl.set_trigger_rumble(&c, on).map(|()| {
                            let state = if on { "on" } else { "off" };
                            format!(
                                "Trigger rumble of {}: {state}",
                                wording::controller_label(&c)
                            )
                        })
                    });
                }
            });
            // The switch is kept per controller, so it needs the ID.
            if let Some(why) = wording::no_settings(s, c) {
                row.set_subtitle(&wording::sentence(why));
                row.set_sensitive(false);
            }
            group.add(&row);
        }
        if let Some(why) = wording::not_offered(s, features::CHATPAD) {
            group.add(&off_row("Chatpad may type", why));
        } else if c.has_chatpad() {
            group.add(&self.chatpad_row(s, c));
        }
        if let Some(why) = wording::not_offered(s, features::PROFILES) {
            group.add(&off_row("Profile", why));
        }
        if let Some(why) = wording::not_offered(s, features::BUTTON_MAP) {
            group.add(&off_row("Button remapping", why));
        }
        if !c.firmware().is_empty() {
            let row = copy_row("Firmware", c.firmware());
            if let Some(newer) = wording::newer_firmware(c) {
                row.set_subtitle(&newer);
            }
            group.add(&row);
        }
        if !c.hardware_version.is_empty() {
            group.add(&copy_row("Hardware version", &c.hardware_version));
        }
        if let Some(why) = wording::no_settings(s, c) {
            group.set_description(Some(&format!("{}.", wording::sentence(why))));
        }
        body.append(&group);
        // Above everything that a profile keeps.
        if c.has_profiles() && s.offers(features::PROFILES) {
            body.append(&self.profile_group(s, c));
        }
        let preview = s.features.is_some() && s.offers(features::PREVIEW);
        if preview || c.has_tuning() || !c.input_device.is_empty() {
            body.append(&self.preview_group(s, c));
        }
        for g in self.tuning_groups(s, c) {
            body.append(&g);
        }
        if c.has_profiles() && s.offers(features::BUTTON_MAP) {
            body.append(&self.remap_group(c));
        }
        page(&body)
    }

    fn guide_light_rows(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        s: &Status,
        c: &Controller,
    ) {
        let now = self.model.borrow().guide_lights.shown(c);
        let mode = adw::ComboRow::builder()
            .title("Guide light")
            .subtitle(wording::guide_light_lasts(s, c))
            .model(&gtk::StringList::new(&["Off", "Steady", "Blinking"]))
            .selected(match now.light {
                GuideLight::Off => 0,
                GuideLight::Steady => 1,
                GuideLight::Blinking => 2,
            })
            .build();
        let level = adw::SpinRow::with_range(1.0, f64::from(GuideLightSetting::levels()), 1.0);
        level.set_title("Brightness");
        let level = named(level, "guide-level");
        let mode = named(mode, "guide");
        level.set_value(f64::from(now.level));
        level.set_sensitive(now.light != GuideLight::Off);
        let apply = {
            let me = Rc::downgrade(self);
            let cc = c.clone();
            // Weak: the rows hold this themselves, and would never be freed.
            let (mode, level) = (mode.downgrade(), level.downgrade());
            move |pause: Duration| {
                let Some(ui) = me.upgrade() else { return };
                let Some((mode, level)) = mode.upgrade().zip(level.upgrade()) else {
                    return;
                };
                let light = match mode.selected() {
                    0 => GuideLight::Off,
                    2 => GuideLight::Blinking,
                    _ => GuideLight::Steady,
                };
                level.set_sensitive(light != GuideLight::Off);
                // 1 … 9 from the spin row's range.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let setting = GuideLightSetting {
                    light,
                    level: level.value().round() as u8,
                };
                ui.model.borrow_mut().guide_lights.want(&cc.path, setting);
                let at = ui.next_pause();
                let path = cc.path.clone();
                ui.guide_holding.borrow_mut().insert(path.clone(), at);
                let me = Rc::downgrade(&ui);
                glib::timeout_add_local_once(pause, move || {
                    let Some(ui) = me.upgrade() else { return };
                    let latest = ui.guide_holding.borrow().get(&path) == Some(&at);
                    if latest {
                        ui.guide_holding.borrow_mut().remove(&path);
                        ui.send_guide_light(&path);
                    }
                });
            }
        };
        // The brightness is sent once it rests, as in `tune_changed`.
        let a = apply.clone();
        mode.connect_selected_notify(move |_| a(Duration::ZERO));
        level.connect_value_notify(move |_| apply(RESTS));
        group.add(&mode);
        group.add(&level);
    }

    /// Send the light chosen last; it waits while a call runs.
    pub(super) fn send_guide_light(&self, path: &str) {
        let (c, light) = {
            let m = &mut *self.model.borrow_mut();
            let status = m.status.as_ref();
            let Some(c) = status.and_then(|s| s.controller_by_path(path)) else {
                return;
            };
            let Some(light) = m.guide_lights.next(path) else {
                return;
            };
            (c.clone(), light)
        };
        let started = self.start_call(move |cl| {
            let result = cl.set_guide_light(&c, light);
            let text = result.map(|()| wording::guide_light_set(&c, light));
            Msg::Lit(c.path, light, text)
        });
        if !started {
            let m = &mut *self.model.borrow_mut();
            m.guide_lights.done(path, light, false, Instant::now());
            m.shown = None;
        }
    }

    /// Follow the selected controller's evdev node while its page is shown.
    pub(super) fn sync_input(&self) {
        self.sync_preview();
        let want = self
            .selected()
            .filter(|c| !c.input_device.is_empty())
            .map(|c| (c.path, c.input_device));
        let mut m = self.model.borrow_mut();
        let keep = match (&m.input, &want) {
            (Some(t), Some((path, node))) => {
                t.controller == *path
                    && t.node.as_os_str() == node.as_str()
                    && !t.failed_for(INPUT_RETRY)
            }
            (None, None) => true,
            _ => false,
        };
        if !keep {
            m.input = want.map(|(path, node)| InputTest::start(path, node.into()));
        }
    }

    pub(super) fn paint_live(&self) {
        let mut m = self.model.borrow_mut();
        let Some(t) = m.input.as_mut() else { return };
        if !t.poll() {
            return;
        }
        let (view, path) = (t.view.clone(), t.controller.clone());
        let live = self.live.borrow();
        let Some(live) = live.as_ref() else { return };
        if let Some(e) = &view.error {
            // Errors show whether or not the input is described.
            live.caption.set_label(e);
            live.caption.set_visible(true);
            m.caption.clear();
            return;
        }
        live.caption.set_visible(m.describe);
        let model = m
            .status
            .as_ref()
            .and_then(|s| s.controller_by_path(&path))
            .map(|c| c.model.clone())
            .unwrap_or_default();
        let pose = Pose::from_input(&view, &model);
        set_drawing(&live.picture, &pose, 1.6);
        if m.describe && m.caption_at.elapsed() >= CAPTION_EVERY {
            let text = drawing::caption(&pose);
            if text != m.caption {
                m.caption_at = Instant::now();
                live.caption.set_label(&text);
                live.caption
                    .announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
                m.caption = text;
            }
        }
    }

    fn rename(self: &Rc<Self>, c: &Controller) {
        let entry = gtk::Entry::builder()
            .text(&c.name)
            .activates_default(true)
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Name")]);
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Rename {}", wording::controller_label(c)))
            .body(if c.name.is_empty() {
                "The controller keeps its name when it reconnects."
            } else {
                "An empty name removes it."
            })
            .extra_child(&entry)
            .default_response("save")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Rename")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        // Else the focus is on "Rename", and what is typed goes nowhere.
        adw::prelude::AdwDialogExt::set_focus(&dialog, Some(&entry));
        let me = Rc::downgrade(self);
        let cc = c.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let Some(ui) = me.upgrade() else { return };
            let name = entry.text().trim().to_owned();
            let c = cc.clone();
            ui.call(move |cl| cl.rename(&c, &name).map(|()| String::new()));
        });
        dialog.present(Some(&self.window));
    }

    /// Off at once; on only after the person read what that means.
    fn chatpad_row(self: &Rc<Self>, s: &Status, c: &Controller) -> adw::SwitchRow {
        let row = named(
            adw::SwitchRow::builder()
                .title("Chatpad may type")
                .subtitle("The keyboard on this controller. Off for every other one")
                .active(c.chatpad == "on")
                .build(),
            "chatpad",
        );
        let me = Rc::downgrade(self);
        let cc = c.clone();
        row.connect_active_notify(move |r| {
            let Some(ui) = me.upgrade() else { return };
            if r.is_active() {
                ui.ask_chatpad(&cc);
            } else {
                ui.set_chatpad(&cc, false);
            }
        });
        if let Some(why) = wording::no_chatpad(s, c) {
            row.set_subtitle(&wording::sentence(why));
            row.set_sensitive(false);
        }
        row
    }

    fn set_chatpad(&self, c: &Controller, on: bool) {
        let c = c.clone();
        self.call(move |cl| {
            cl.set_chatpad(&c, on)
                .map(|()| wording::chatpad_set(&c, on))
        });
    }

    fn ask_chatpad(self: &Rc<Self>, c: &Controller) {
        let dialog = adw::AlertDialog::builder()
            .heading(format!(
                "Let a Chatpad on {} type?",
                wording::controller_label(c)
            ))
            .body(wording::CHATPAD_RISK)
            .default_response("keep")
            .close_response("keep")
            .build();
        dialog.add_responses(&[("keep", "Keep off"), ("on", "Let it type")]);
        dialog.set_response_appearance("on", adw::ResponseAppearance::Destructive);
        let me = Rc::downgrade(self);
        let cc = c.clone();
        dialog.connect_response(None, move |_, answer| {
            let Some(ui) = me.upgrade() else { return };
            if answer == "on" {
                ui.set_chatpad(&cc, true);
            } else {
                // The switch shows again what is set.
                ui.model.borrow_mut().shown = None;
                ui.refresh();
            }
        });
        dialog.present(Some(&self.window));
    }

    fn disconnect(self: &Rc<Self>, c: &Controller) {
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Turn off {}?", wording::controller_label(c)))
            .body("Press its Xbox button to connect it again.")
            .default_response("keep")
            .close_response("keep")
            .build();
        dialog.add_responses(&[("keep", "Keep"), ("off", "Turn off")]);
        dialog.set_response_appearance("off", adw::ResponseAppearance::Destructive);
        let me = Rc::downgrade(self);
        let cc = c.clone();
        dialog.connect_response(Some("off"), move |_, _| {
            let Some(ui) = me.upgrade() else { return };
            let c = cc.clone();
            ui.call(move |cl| {
                cl.disconnect(&c)
                    .map(|()| format!("Turning off {}", wording::controller_label(&c)))
            });
        });
        dialog.present(Some(&self.window));
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Duration;

    use adw::prelude::*;
    use ruxone_client::wording;
    use ruxone_client::{ClientError, GuideLight, GuideLightSetting};
    use ruxone_fake_service::{
        Behaviour, CallLog, FakeService, FixedService, TestBus, Versions, scenario,
    };

    use super::super::tests::{rest, turn};
    use super::super::{Msg, RESTS, Ui};

    /// What is typed after "Rename…" is the name, and Enter saves it.
    pub fn rename_starts_in_the_field(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let pads = scenario("two-pads").unwrap();
        let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.button("Rename…").emit_clicked();
        let field = || {
            let w = gtk::prelude::GtkWindowExt::focus(&ui.window)?;
            w.ancestor(gtk::Entry::static_type())
                .and_downcast::<gtk::Entry>()
        };
        turn("the focus in the field", || {
            field().is_some_and(|f| f.is_mapped())
        });
        // The dialog answers once it is open.
        rest(Duration::from_millis(300));
        field().unwrap().set_text("R&B <3");
        field().unwrap().activate_default();
        turn("the name", || ui.says("R&B <3"));
        // Markup in a name is shown as it is, also in a toast.
        ui.button("Test rumble").emit_clicked();
        turn("the toast", || ui.says("Rumbling R&B <3"));

        // The keys move the focus; the page shown stays marked.
        let nav = &ui.nav.list;
        let selected = || nav.selected_row().map(|r| r.index());
        let shown = selected();
        nav.select_row(nav.row_at_index(1).as_ref());
        assert_ne!(selected(), shown);
        turn("the page's row", || selected() == shown);
        ui.window.close();
    }

    /// On only after a question, off at once.
    pub fn chatpad_asks_before_it_types(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let initial = scenario("two-pads").unwrap();
        let _svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let switch = || {
            let row = ui.row("Chatpad may type");
            row.downcast::<adw::SwitchRow>().unwrap()
        };
        let question = || {
            ui.window
                .visible_dialog()
                .and_downcast::<adw::AlertDialog>()
        };
        assert!(!switch().is_active());
        switch().set_active(true);
        turn("the question", || question().is_some());
        let dialog = question().unwrap();
        assert_eq!(dialog.body(), wording::CHATPAD_RISK);
        assert_eq!(dialog.default_response().unwrap(), "keep");
        // The dialog answers once it is open.
        rest(Duration::from_millis(300));
        ui.button("Keep off").emit_clicked();
        turn("no question", || question().is_none());
        assert!(!switch().is_active(), "back to what is set");
        assert!(!log.called("SetChatpad"));

        switch().set_active(true);
        turn("the question again", || question().is_some());
        rest(Duration::from_millis(300));
        ui.button("Let it type").emit_clicked();
        turn("it is on", || {
            let m = ui.model.borrow();
            let s = m.status.as_ref().unwrap();
            s.controllers().next().unwrap().chatpad == "on"
        });
        turn("the switch", || switch().is_active());
        let set = || {
            log.calls()
                .iter()
                .filter(|c| c.method == "SetChatpad")
                .count()
        };
        assert_eq!(set(), 1);
        turn("no question any more", || question().is_none());
        switch().set_active(false);
        turn("it is off", || {
            let m = ui.model.borrow();
            let s = m.status.as_ref().unwrap();
            s.controllers().next().unwrap().chatpad == "off"
        });
        assert!(question().is_none());
        assert_eq!(set(), 2);
        assert_eq!(log.refused(), []);
        ui.window.close();
    }

    /// The light the service keeps shows, one set here replaces it, and
    /// nothing of it is left for the next service's controllers.
    pub fn guide_light_is_the_kept_one(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let address = Some(bus.address.as_str());
        let pads = || scenario("two-pads").unwrap();
        let first = FakeService::start(address, pads(), Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let level = || {
            let row = ui
                .widgets()
                .into_iter()
                .find(|w| w.widget_name() == "rx-guide-level");
            row.and_downcast::<adw::SpinRow>()
        };
        let is = |v: f64| level().is_some_and(|r| (r.value() - v).abs() < 0.1);
        let bright = GuideLightSetting {
            level: 9,
            ..GuideLightSetting::AT_CONNECT
        };
        // From another app.
        ui.client
            .set_guide_light(&ui.selected().unwrap(), bright)
            .unwrap();
        turn("the kept light", || is(9.0));
        assert!(ui.says("Kept for this controller"));
        level().unwrap().set_value(3.0);
        let kept = || ui.selected().and_then(|c| c.tuning.guide);
        turn("the light set here", || kept() == Some((1, 10)));
        rest(Duration::from_millis(100));
        assert!(is(3.0));
        // Refused: the kept one again.
        let (path, off) = (
            ui.selected().unwrap().path,
            GuideLightSetting::AT_CONNECT.with_light(GuideLight::Off),
        );
        ui.model.borrow_mut().guide_lights.want(&path, off);
        let refused = Err(ClientError::Failed("refused".into()));
        ui.tx.send(Msg::Lit(path, off, refused)).unwrap();
        turn("the refusal", || {
            ui.toasted.borrow().iter().any(|t| t.contains("refused"))
        });
        rest(Duration::from_millis(100));
        assert!(is(3.0) && level().unwrap().is_sensitive());
        // A light chosen just before a reset does not outlive it.
        level().unwrap().set_value(8.0);
        ui.button("Reset").emit_clicked();
        turn("the reset", || kept().is_none());
        rest(RESTS * 2);
        assert!(kept().is_none() && is(5.0));
        ui.client
            .set_guide_light(&ui.selected().unwrap(), bright)
            .unwrap();
        turn("the kept light", || is(9.0));
        // A reset from another app.
        ui.client.reset_tuning(&ui.selected().unwrap()).unwrap();
        turn("the light at connect", || is(5.0));
        level().unwrap().set_value(3.0);
        turn("the light set again", || kept() == Some((1, 10)));
        rest(Duration::from_millis(100));
        drop(first);
        let _next = FakeService::start(address, pads(), Behaviour::default()).unwrap();
        turn("the next service's light", || kept().is_none() && is(5.0));
        ui.window.close();
    }

    pub fn versions_are_shown(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let versions = Versions {
            firmware: "5.23.6.0",
            hardware: "5.1.0.0",
            authenticated: false,
        };
        let _svc = FixedService::versions(Some(&bus.address), versions).unwrap();
        let ui = Ui::open_for_test(app, &bus, 1);
        rest(Duration::from_millis(100));
        assert_eq!(ui.row("Firmware").subtitle().unwrap_or_default(), "");
        ui.row("Hardware version");
        assert!(ui.says("5.23.6.0") && ui.says("5.1.0.0"));
        assert!(ui.says("the link is not encrypted"));
        // An older service has two numbers and says nothing of the rest.
        {
            let m = &mut *ui.model.borrow_mut();
            let c = &mut m.status.as_mut().unwrap().receivers[0].controllers[0];
            c.firmware_version_full.clear();
            c.hardware_version.clear();
            c.authenticated = None;
        }
        ui.refresh();
        assert!(ui.says("5.23") && !ui.says("5.23.6.0"));
        assert!(!ui.says("Hardware version") && !ui.says("not encrypted"));
        {
            let m = &mut *ui.model.borrow_mut();
            let c = &mut m.status.as_mut().unwrap().receivers[0].controllers[0];
            c.firmware_version = "5.17".into();
        }
        ui.refresh();
        let note = ui.row("Firmware").subtitle().unwrap_or_default();
        assert!(note.starts_with("Newer version known: "), "{note}");
        ui.window.close();
    }
}
