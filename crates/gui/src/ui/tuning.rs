// SPDX-License-Identifier: GPL-2.0-or-later
//! Tuning of sticks, triggers and rumble: the rows, the live preview,
//! measuring the deadzones, and sending the changes.

use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;
use ruxone_client::wording;
use ruxone_client::{
    Client, Controller, ControllerState, LiveSource, LiveView, RestStep, Setting, Status, Stick,
    StickPreview, TuneValue, features,
};

use super::widgets::{named, system_accent};
use super::{INPUT_RETRY, Model, Msg, RESTS, Ui};
use crate::deadzone::{self, Measuring};
use crate::drawing;
use crate::select::Page;

/// The live stick preview on the page, and what it last drew.
pub(super) struct PreviewWidgets {
    picture: gtk::Picture,
    note: gtk::Label,
    group: adw::PreferencesGroup,
    drawn: Option<(LiveView, [drawing::StickPicture; 2])>,
}

impl Ui {
    /// The live stick preview: where each stick is pushed
    /// and where games get it with the settings below. Painted each tick.
    pub(super) fn preview_group(
        self: &Rc<Self>,
        s: &Status,
        c: &Controller,
    ) -> adw::PreferencesGroup {
        let group = named(
            adw::PreferencesGroup::builder()
                .title(wording::live_group_title(&LiveSource::Starting))
                .description(wording::LIVE_GROUP_HELP)
                .build(),
            "tune-preview",
        );
        let picture = gtk::Picture::builder()
            .can_shrink(true)
            .content_fit(gtk::ContentFit::Contain)
            .alternative_text(wording::LIVE_PICTURE_NAME)
            .build();
        picture.update_property(&[gtk::accessible::Property::Label(wording::LIVE_PICTURE_NAME)]);
        // Fits a window of 360 with the margins around it.
        picture.set_size_request(290, 220);
        let note = gtk::Label::builder()
            .css_classes(["dim-label"])
            .wrap(true)
            .xalign(0.0)
            .build();
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("card");
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
        inner.set_margin_top(12);
        inner.set_margin_bottom(12);
        inner.set_margin_start(12);
        inner.set_margin_end(12);
        inner.append(&picture);
        inner.append(&note);
        card.append(&inner);
        group.add(&card);
        // What the driver lacks, the settings below say.
        if s.offers(features::TUNING) && s.offers(features::PREVIEW) && c.has_tuning() {
            let why = wording::no_measuring(s, c);
            let measure = gtk::Button::builder()
                .label("Measure deadzones…")
                .tooltip_text(why.map_or_else(
                    || "See where the sticks rest and set the deadzones to match".into(),
                    wording::sentence,
                ))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(why.is_none())
                .build();
            let me = Rc::downgrade(self);
            let path = c.path.clone();
            measure.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    ui.measure(&path);
                }
            });
            group.set_header_suffix(Some(&named(measure, "measure-deadzones")));
        }
        *self.preview.borrow_mut() = Some(PreviewWidgets {
            picture,
            note,
            group: group.clone(),
            drawn: None,
        });
        group
    }

    /// Follow the selected, connected controller with a preview while its
    /// page is shown; a failed one is tried again after a while.
    pub(super) fn sync_preview(&self) {
        let want = self
            .selected()
            .filter(|c| c.state() == Some(ControllerState::Connected));
        let m = &mut *self.model.borrow_mut();
        let want = m.status.as_ref().zip(want);
        let keep = match (&m.preview, &want) {
            (Some(p), Some((s, c))) => !p.outdated(s, c, INPUT_RETRY),
            (None, None) => true,
            _ => false,
        };
        if !keep {
            m.preview = want.map(|(s, c)| StickPreview::start(&self.client, s, &c));
        }
    }

    /// The preview's live input (see [`ruxone_client::preview::live_view`]).
    fn live_view(m: &Model, c: &Controller) -> LiveView {
        ruxone_client::preview::live_view(c, m.preview.as_ref(), m.input.as_ref(), |s| {
            c.tuning.get(s)
        })
    }

    pub(super) fn paint_preview(&self) {
        let mut widgets = self.preview.borrow_mut();
        let Some(w) = widgets.as_mut() else { return };
        // Nothing to draw while the page is not on screen.
        if !w.group.is_mapped() {
            return;
        }
        let mut m = self.model.borrow_mut();
        if let Some(p) = m.preview.as_mut() {
            p.poll();
        }
        let Some(c) = (match m.selection.page() {
            Page::Controller(path) => m.status.as_ref().and_then(|s| s.controller_by_path(path)),
            Page::Controllers | Page::Drivers | Page::Settings => None,
        })
        .cloned() else {
            return;
        };
        let c = self.tune.borrow().shown(&c);
        let live = Self::live_view(&m, &c);
        let pct = |s: Setting| {
            c.tuning
                .get(s)
                .percent()
                .map_or(0.0, |n| f64::from(n) / 100.0)
        };
        let side = |st: Stick, [inner, outer, start, end]: [Setting; 4]| drawing::StickPicture {
            inner: pct(inner),
            outer: pct(outer),
            raw: live.raw.map(|l| l.stick(st)),
            out: live.out.map(|l| l.stick(st)),
            trigger_start: pct(start),
            trigger_end: pct(end),
            trigger_raw: live.raw.map(|l| l.trigger(st)),
            trigger_out: live.out.map(|l| l.trigger(st)),
        };
        let sides = [
            side(
                Stick::Left,
                [
                    Setting::LeftInner,
                    Setting::LeftOuter,
                    Setting::LeftTriggerStart,
                    Setting::LeftTriggerEnd,
                ],
            ),
            side(
                Stick::Right,
                [
                    Setting::RightInner,
                    Setting::RightOuter,
                    Setting::RightTriggerStart,
                    Setting::RightTriggerEnd,
                ],
            ),
        ];
        // Without tuning (kernel driver) the settings are their defaults.
        let sides = if c.has_tuning() {
            sides
        } else {
            sides.map(|s| drawing::StickPicture {
                inner: 0.0,
                outer: 1.0,
                trigger_start: 0.0,
                trigger_end: 1.0,
                ..s
            })
        };
        if w.drawn.as_ref() == Some(&(live.clone(), sides)) {
            return;
        }
        drop(m);
        let mut palette = if adw::StyleManager::default().is_dark() {
            drawing::dark()
        } else {
            drawing::light()
        };
        if let Some(accent) = system_accent() {
            palette = palette.with_accent(&accent, adw::StyleManager::default().is_dark());
        }
        let svg = drawing::stick_preview_svg(
            [
                (wording::LIVE_SIDES[0].0, wording::LIVE_SIDES[0].1, sides[0]),
                (wording::LIVE_SIDES[1].0, wording::LIVE_SIDES[1].1, sides[1]),
            ],
            &palette,
            2.0,
        );
        if let Ok(t) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
            w.picture.set_paintable(Some(&t));
        }
        w.group.set_title(wording::live_group_title(&live.source));
        w.note.set_label(&wording::live_note(&live.source));
        w.drawn = Some((live, sides));
    }

    /// Measure where the sticks of the controller at `path` rest.
    fn measure(self: &Rc<Self>, path: &str) {
        if self.measuring.borrow().is_some() {
            return;
        }
        let label = {
            let m = self.model.borrow();
            let Some(s) = m.status.as_ref() else { return };
            let Some(c) = s.controller_by_path(path) else {
                return;
            };
            let preview = m.preview.as_ref().filter(|p| p.controller == path);
            if let Some(why) = wording::cannot_measure(s, c, preview) {
                drop(m);
                self.toast_result(&format!("Cannot measure: {why}"), false);
                return;
            }
            if let Some(p) = preview {
                p.measure_rest();
            }
            wording::controller_label(c)
        };
        let me = Rc::downgrade(self);
        let measuring = Measuring::new(path, &label, move |answer| {
            let Some(ui) = me.upgrade() else { return };
            let Some(m) = ui.measuring.borrow_mut().take() else {
                return;
            };
            match answer {
                "set" => ui.set_deadzones(&m.controller),
                "again" => ui.measure(&m.controller),
                _ => {}
            }
        });
        measuring.dialog.present(Some(&self.window));
        *self.measuring.borrow_mut() = Some(measuring);
        self.update_measuring();
    }

    /// How far the measurement for `path` is; `None`: its live input ended.
    fn rest_step(&self, path: &str) -> Option<RestStep> {
        let m = self.model.borrow();
        m.preview.as_ref().filter(|p| p.controller == path)?.rest()
    }

    pub(super) fn update_measuring(&self) {
        let measuring = self.measuring.borrow();
        let Some(open) = measuring.as_ref() else {
            return;
        };
        let path = &open.controller;
        let step = self.rest_step(path);
        let m = self.model.borrow();
        let edits = self.tune.borrow();
        let c = (m.status.as_ref()).and_then(|s| Some((s, s.controller_by_path(path)?)));
        open.show(c.map_or(deadzone::View::Gone, |(s, c)| {
            let preview = m.preview.as_ref().filter(|p| p.controller == *path);
            deadzone::View::Step {
                step,
                now: Box::new(edits.tuning(c)),
                again: wording::cannot_measure(s, c, preview).is_none(),
                set: !edits.leaving(path, Instant::now()),
            }
        }));
    }

    /// Set the deadzones the finished measurement for `path` suggests.
    fn set_deadzones(self: &Rc<Self>, path: &str) {
        let Some(RestStep::Done(n)) = self.rest_step(path) else {
            self.toast_result("The live input ended. No deadzone was set.", false);
            return;
        };
        if self.tune.borrow().leaving(path, Instant::now()) {
            self.toast_result("The profile is still being changed", false);
            return;
        }
        {
            let mut m = self.model.borrow_mut();
            let Some(c) = m.status.as_ref().and_then(|s| s.controller_by_path(path)) else {
                return;
            };
            let mut edits = self.tune.borrow_mut();
            for (s, v) in n.changes(&edits.tuning(c)) {
                edits.want(path, s, v);
            }
            // The rows show them.
            m.shown = None;
        }
        self.refresh();
        self.tune_holding.borrow_mut().remove(path);
        self.send_waiting_tuning();
    }

    /// Sticks, triggers and rumble strength (interface 1.8), one group
    /// each. Without tuning the rows stay visible but insensitive and the
    /// group says why (design rule).
    pub(super) fn tuning_groups(
        self: &Rc<Self>,
        s: &Status,
        c: &Controller,
    ) -> Vec<adw::PreferencesGroup> {
        use ruxone_client::tuning::Group;
        let why = wording::no_tuning(s, c);
        let mut out: Vec<adw::PreferencesGroup> = Vec::new();
        for group in [
            Group::LeftStick,
            Group::RightStick,
            Group::BothSticks,
            Group::Triggers,
        ] {
            let g = adw::PreferencesGroup::builder()
                .title(group.title())
                .build();
            for setting in Setting::ALL.into_iter().filter(|x| x.group() == group) {
                let row = self.tuning_row(c, setting);
                if matches!(group, Group::LeftStick | Group::RightStick) {
                    Self::say_group(
                        &row,
                        &format!("{}: {}", group.title(), setting.label()),
                        setting.help(),
                    );
                }
                row.set_sensitive(why.is_none());
                // This one alone is missing: its row says why.
                if why.is_none()
                    && let Some(why) = wording::setting_not_offered(s, setting)
                {
                    row.set_sensitive(false);
                    if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
                        row.set_subtitle(&wording::sentence(why));
                    }
                }
                g.add(&row);
            }
            out.push(g);
        }
        if let Some(why) = why {
            out[0].set_description(Some(&format!("Cannot tune: {why}.")));
        } else {
            let reset = gtk::Button::builder()
                .label("Reset")
                .tooltip_text("Every stick, trigger and rumble setting back to its default")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(!c.tuning.is_default() || c.tuning.guide.is_some())
                .build();
            let me = Rc::downgrade(self);
            let cc = c.clone();
            reset.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    // Changes still waiting would undo the reset.
                    ui.tune.borrow_mut().forget(&cc.path);
                    ui.tune_holding.borrow_mut().remove(&cc.path);
                    ui.model.borrow_mut().guide_lights.forget(&cc.path);
                    ui.guide_holding.borrow_mut().remove(&cc.path);
                    let c = cc.clone();
                    ui.call_after_settings(&cc.path, move |cl| {
                        Msg::Done(cl.reset_tuning(&c).map(|()| {
                            format!("{}: tuning back to defaults", wording::controller_label(&c))
                        }))
                    });
                }
            });
            out[0].set_header_suffix(Some(&named(reset, "tune-reset")));
        }
        out
    }

    /// The names of both sticks' settings are the same, so a screen reader
    /// gets the stick as well.
    fn say_group(row: &adw::PreferencesRow, name: &str, help: &str) {
        let mut inside = vec![row.clone().upcast::<gtk::Widget>()];
        while let Some(w) = inside.pop() {
            if w.is::<adw::PreferencesRow>() || w.is::<gtk::SpinButton>() || w.is::<gtk::Switch>() {
                w.reset_relation(gtk::AccessibleRelation::LabelledBy);
                w.update_property(&[
                    gtk::accessible::Property::Label(name),
                    gtk::accessible::Property::Description(help),
                ]);
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                inside.push(c);
            }
        }
    }

    /// One tuning row: a spin row for a percentage (kept apart from its
    /// partner), a drop-down for a curve, a switch. Changes go through
    /// [`Ui::tune_changed`].
    fn tuning_row(self: &Rc<Self>, c: &Controller, s: Setting) -> adw::PreferencesRow {
        let name = format!("tune-{}", s.key());
        let send = {
            let me = Rc::downgrade(self);
            let path = c.path.clone();
            move |v: TuneValue| {
                if let Some(ui) = me.upgrade() {
                    ui.tune_changed(&path, s, v);
                }
            }
        };
        match c.tuning.get(s) {
            TuneValue::Percent(n) => {
                // Kept apart from the other end of its range.
                let (lo, hi) = c.tuning.bounds(s).unwrap_or((0, 100));
                let adj =
                    gtk::Adjustment::new(f64::from(n), f64::from(lo), f64::from(hi), 1.0, 5.0, 0.0);
                let row = named(
                    adw::SpinRow::builder()
                        .title(s.label())
                        .subtitle(format!("{} (%)", s.help()))
                        .adjustment(&adj)
                        .digits(0)
                        .build(),
                    &name,
                );
                row.connect_value_notify(move |r| {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let v = r.value().round().clamp(0.0, 100.0) as u8;
                    send(TuneValue::Percent(v));
                });
                self.tune_rows.borrow_mut().insert(s, row.clone());
                row.upcast()
            }
            TuneValue::Curve(curve) => {
                let labels: Vec<&str> = ruxone_client::Curve::ALL
                    .iter()
                    .map(|c| c.label())
                    .collect();
                let row = named(
                    adw::ComboRow::builder()
                        .title(s.label())
                        .subtitle(s.help())
                        .model(&gtk::StringList::new(&labels))
                        .build(),
                    &name,
                );
                let at = ruxone_client::Curve::ALL
                    .iter()
                    .position(|x| *x == curve)
                    .unwrap_or(0);
                row.set_selected(u32::try_from(at).unwrap_or(0));
                row.connect_selected_notify(move |r| {
                    if let Some(curve) = usize::try_from(r.selected())
                        .ok()
                        .and_then(|i| ruxone_client::Curve::ALL.get(i))
                    {
                        send(TuneValue::Curve(*curve));
                    }
                });
                row.upcast()
            }
            TuneValue::Switch(on) => {
                let row = named(
                    adw::SwitchRow::builder()
                        .title(s.label())
                        .subtitle(s.help())
                        .active(on)
                        .build(),
                    &name,
                );
                row.connect_active_notify(move |r| send(TuneValue::Switch(r.is_active())));
                row.upcast()
            }
        }
    }

    /// A tuning row changed. The other end of its range follows at once;
    /// a percentage is sent once it rests for a moment (holding an arrow
    /// is one call, not dozens), a curve or a switch right away. Either way
    /// every change not sent yet goes in the same call.
    fn tune_changed(self: &Rc<Self>, path: &str, s: Setting, v: TuneValue) {
        // The row still has the value of the profile it leaves.
        if self.tune.borrow().leaving(path, Instant::now()) {
            self.toast_result("The profile is still being changed", false);
            self.model.borrow_mut().shown = None;
            // Later: the row that calls this is on the page.
            let me = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(ui) = me.upgrade() {
                    ui.refresh();
                }
            });
            return;
        }
        let tuning = {
            let mut edits = self.tune.borrow_mut();
            edits.want(path, s, v);
            let m = self.model.borrow();
            let Some(c) = m.status.as_ref().and_then(|st| st.controller_by_path(path)) else {
                return;
            };
            edits.tuning(c)
        };
        for (other, row) in self.tune_rows.borrow().iter() {
            if *other == s {
                continue;
            }
            if let Some((lo, hi)) = tuning.bounds(*other) {
                let adj = row.adjustment();
                adj.set_lower(f64::from(lo));
                adj.set_upper(f64::from(hi));
            }
        }
        if v.percent().is_none() {
            self.send_tuning(path);
            return;
        }
        let at = self.next_pause();
        self.tune_holding.borrow_mut().insert(path.to_owned(), at);
        let me = Rc::downgrade(self);
        let path = path.to_owned();
        glib::timeout_add_local_once(RESTS, move || {
            let Some(ui) = me.upgrade() else { return };
            let latest = ui.tune_holding.borrow().get(&path) == Some(&at);
            if latest {
                ui.tune_holding.borrow_mut().remove(&path);
                ui.send_waiting_tuning();
            }
        });
    }

    /// [`Ui::send_tuning`] for every controller with changes waiting and
    /// none still moving.
    pub(super) fn send_waiting_tuning(&self) {
        let paths = self.tune.borrow().paths();
        for path in paths {
            if !self.tune_holding.borrow().contains_key(&path) {
                self.send_tuning(&path);
            }
        }
    }

    /// A number for a new pause.
    pub(super) fn next_pause(&self) -> u32 {
        let at = self.pauses.get().wrapping_add(1);
        self.pauses.set(at);
        at
    }

    /// [`Ui::start_call`] once no setting of this controller is on its way.
    pub(super) fn call_after_settings(
        &self,
        path: &str,
        f: impl FnOnce(&Client) -> Msg + Send + 'static,
    ) {
        self.after_settings
            .borrow_mut()
            .push((path.to_owned(), Box::new(f)));
        self.run_after_settings();
    }

    pub(super) fn run_after_settings(&self) {
        let ready: Vec<_> = {
            let edits = self.tune.borrow();
            let lights = &self.model.borrow().guide_lights;
            let mut waiting = self.after_settings.borrow_mut();
            let all = std::mem::take(&mut *waiting);
            let (wait, ready) = all
                .into_iter()
                .partition(|(p, _)| edits.running(p) || lights.running(p));
            *waiting = wait;
            ready
        };
        for (path, f) in ready {
            let runs = self.after_settings_runs.clone();
            let f = move |client: &Client| {
                let _runs = runs;
                f(client)
            };
            if !self.start_call(f) {
                self.tune.borrow_mut().left(&path, false, Instant::now());
                self.model.borrow_mut().shown = None;
            }
        }
    }

    /// One `SetTuning` call with every change not sent yet, unless one
    /// runs for this controller (its result sends the rest).
    pub(super) fn send_tuning(&self, path: &str) {
        let Some(c) = self
            .model
            .borrow()
            .status
            .as_ref()
            .and_then(|s| s.controller_by_path(path))
            .cloned()
        else {
            return;
        };
        let Some(changes) = self.tune.borrow_mut().next(path) else {
            return;
        };
        let started = self.start_call({
            let (path, changes) = (path.to_owned(), changes.clone());
            move |cl| {
                let result = cl.set_tuning(&c, &changes);
                Msg::Tuned(path, changes, result)
            }
        });
        if !started {
            self.tune
                .borrow_mut()
                .done(path, &changes, false, Instant::now());
            self.model.borrow_mut().shown = None;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Instant;

    use adw::prelude::*;
    use ruxone_client::{Setting, TuneValue};
    use ruxone_fake_service::{Behaviour, FakeService, Sticks, TestBus, scenario};

    use super::super::tests::{rest, turn};
    use super::super::{Msg, RESTS, Ui};

    pub fn deadzones_are_measured(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let sticks = |left_x, right_y| Behaviour {
            sticks: Sticks::At(ruxone_fake_service::RawSticks {
                left_x,
                right_y,
                ..Default::default()
            }),
            ..Behaviour::default()
        };
        let svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            sticks(0, 0),
        )
        .unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let can_set = || {
            let m = ui.measuring.borrow();
            m.as_ref().unwrap().dialog.is_response_enabled("set")
        };
        let kept = || {
            let c = ui.selected().unwrap();
            [Setting::LeftInner, Setting::RightInner].map(|s| c.tuning.get(s))
        };
        turn("the button", || {
            ui.widgets()
                .iter()
                .any(|w| w.widget_name() == "rx-measure-deadzones" && w.is_sensitive())
        });
        ui.button("Measure deadzones…").emit_clicked();
        turn("the first step", || ui.says("Push both sticks far out"));
        assert!(!can_set());
        svc.set_behaviour(sticks(30000, 30000));
        turn("both moved", || ui.says("Let go of both sticks"));
        // 6.1 % and 1.5 % from the centre.
        svc.set_behaviour(sticks(-2000, 500));
        turn("the time", || ui.says("Do not touch the sticks"));
        assert!(!can_set());
        turn("the result", || ui.says("Left stick: 0 % → 10 %"));
        assert!(ui.says("Right stick: 0 % → 5 %"));
        assert!(can_set());
        assert_eq!(kept(), [TuneValue::Percent(0); 2], "only once confirmed");
        // Not while the profile changes: the values would go into the next.
        let path = ui.selected().unwrap().path;
        ui.tune.borrow_mut().leave(&path);
        turn("the button to wait", || !can_set());
        ui.tune.borrow_mut().left(&path, false, Instant::now());
        turn("the button", can_set);
        ui.button("Measure again").emit_clicked();
        turn("the first step again", || {
            ui.says("Push both sticks far out")
        });
        assert!(!can_set());
        // The live input ends: nothing to set, and no new start before it
        // is back.
        let can_repeat = || {
            let m = ui.measuring.borrow();
            m.as_ref().unwrap().dialog.is_response_enabled("again")
        };
        assert!(can_repeat());
        ui.model.borrow_mut().preview = None;
        ui.update_measuring();
        assert!(ui.says("The live input of the controller ended") && !can_repeat());
        turn("the live input", can_repeat);
        ui.button("Measure again").emit_clicked();
        turn("the first step anew", || {
            ui.says("Push both sticks far out")
        });
        svc.set_behaviour(sticks(30000, 30000));
        turn("both moved", || ui.says("Let go of both sticks"));
        svc.set_behaviour(sticks(-2000, 500));
        turn("the result anew", can_set);
        ui.button("Set deadzones").emit_clicked();
        let set = [TuneValue::Percent(10), TuneValue::Percent(5)];
        turn("the deadzones", || kept() == set);
        assert!(ui.measuring.borrow().is_none());
        assert!((ui.tune_rows.borrow()[&Setting::LeftInner].value() - 10.0).abs() < 0.1);

        // The controller goes away: nothing can be set.
        ui.button("Measure deadzones…").emit_clicked();
        turn("the first step", || ui.says("Push both sticks far out"));
        svc.update(|s| s.controllers.clear());
        turn("its end", || ui.says("The controller went away."));
        assert!(!can_set());
        ui.button("Cancel").emit_clicked();
        turn("the dialog to close", || ui.measuring.borrow().is_none());
        ui.window.close();
    }

    /// A percentage and a brightness are sent once they rest. A window closed
    /// before that saves them first, and is gone then.
    pub fn the_last_change_is_saved(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let change = |deadzone: f64, level: f64| {
            let row = ui.tune_rows.borrow()[&Setting::LeftInner].clone();
            row.set_value(deadzone);
            let row = ui
                .widgets()
                .into_iter()
                .find(|w| w.widget_name() == "rx-guide-level")
                .and_downcast::<adw::SpinRow>()
                .unwrap();
            row.set_value(level);
        };
        let saved = || {
            let c = ui.selected().unwrap();
            (c.tuning.get(Setting::LeftInner), c.tuning.guide)
        };
        let open = || {
            app.windows()
                .iter()
                .any(|w| *w == *ui.window.upcast_ref::<gtk::Window>())
        };
        turn("the page", || !ui.tune_rows.borrow().is_empty());
        change(7.0, 9.0);
        ui.window.close();
        // Started again before it is gone: it stays.
        assert!(open() && !ui.window.is_visible());
        ui.window.present();
        turn("the changes", || {
            saved() == (TuneValue::Percent(7), Some((1, 47)))
        });
        rest(RESTS);
        assert!(open() && ui.window.is_visible() && ui.closing.get().is_none());
        change(12.0, 3.0);
        ui.window.close();
        turn("the window to go", || !open());
        turn("the last changes", || {
            saved() == (TuneValue::Percent(12), Some((1, 10)))
        });
        // A profile change or a reset that waited for them counts, too.
        assert!(!ui.saving());
        let (go, wait) = std::sync::mpsc::channel::<()>();
        ui.call_after_settings("/none", move |_| {
            let _ = wait.recv();
            Msg::Done(Ok(String::new()))
        });
        assert!(ui.saving());
        go.send(()).unwrap();
        turn("the call", || !ui.saving());
    }
}
