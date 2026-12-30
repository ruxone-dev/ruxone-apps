// SPDX-License-Identifier: GPL-2.0-or-later
//! The TUI's state and key handling, without a terminal: keys become
//! [`Action`]s that `main` runs on a worker thread, results and bus events
//! come back through [`App::on_events`] and [`App::on_result`].

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ruxone_client::setup::{Advice, Begun, Facts};
use ruxone_client::wording;
use ruxone_client::{
    ClientError, Controller, ControllerState, Event, GuideLight, GuideLightSetting, Link, Receiver,
    Setting, Status, TuneValue, diagnostics, features, idle,
};

use ruxone_client::edits::Edits;
use ruxone_client::guide::GuideLights;
use ruxone_client::input::InputTest;
use ruxone_client::{Client, PreviewState, RestStep, StickPreview};

/// How long a toast stays.
pub const TOAST_FOR: Duration = Duration::from_secs(4);
/// Event log length kept in memory.
pub const LOG_LINES: usize = 500;
/// A controller still connecting after this long is shown as slow
/// (identify stalled, retrying).
pub const SLOW_CONNECT: Duration = Duration::from_secs(10);
/// A failed input test is tried again after this long.
pub const INPUT_RETRY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    Overview,
    Tune,
    Test,
    Advanced,
}

impl View {
    pub const ALL: [View; 4] = [View::Overview, View::Tune, View::Test, View::Advanced];

    pub fn title(self) -> &'static str {
        match self {
            View::Overview => "Overview",
            View::Tune => "Tune",
            View::Test => "Test",
            View::Advanced => "Advanced",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Dialog {
    /// All keys; `scroll` lines down where the terminal is too low.
    Help {
        scroll: usize,
    },
    Rename {
        path: String,
        label: String,
        input: String,
    },
    Disconnect {
        path: String,
        label: String,
    },
    /// Switching a Chatpad on, with what that means.
    Chatpad {
        path: String,
        label: String,
    },
    /// Where the sticks rest is measured (by the preview); Enter sets the
    /// deadzones it suggests.
    Deadzones {
        path: String,
        label: String,
    },
    /// Stays open while the user tries settings; each key sends one.
    GuideLight {
        path: String,
        label: String,
    },
    /// When idle controllers are switched off, in minutes (0: never).
    /// Enter sends it: every change starts the controllers' time anew.
    Idle {
        /// The time in use when it opened.
        was: u32,
        minutes: u32,
    },
}

/// A row of the Tune view: a tuning setting or the Guide light.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TuneRow {
    Setting(Setting),
    GuideLight,
}

impl TuneRow {
    /// Every row, in the order the Tune view shows them.
    pub fn all() -> Vec<TuneRow> {
        Setting::ALL
            .into_iter()
            .map(TuneRow::Setting)
            .chain([TuneRow::GuideLight])
            .collect()
    }
}

/// Percentage points one ←→ press moves; H/L move one.
pub const TUNE_STEP: u8 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    Info,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub level: Level,
    pub at: Instant,
}

/// One event log line. `redacted` leaves out names the user gave (for the
/// diagnostics export).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogLine {
    pub time: String,
    pub text: String,
    pub redacted: String,
    /// The controller it is about (path), for the per-controller list.
    pub controller: Option<String>,
    pub level: Level,
}

/// Something `main` does on the bus (off the UI thread).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    StartPairing(Receiver),
    StopPairing(Receiver),
    Rumble(Controller),
    /// Show which controller it is; with the toast that says so.
    Identify(Controller, String),
    Disconnect(Controller),
    Rename(Controller, String),
    TriggerRumble(Controller, bool),
    /// Whether a Chatpad on it may type.
    Chatpad(Controller, bool),
    /// Switch to this profile.
    Profile(Controller, String),
    GuideLight(Controller, GuideLightSetting),
    /// Change tuning settings (one `SetTuning` call).
    Tune(Controller, Vec<(Setting, TuneValue)>),
    /// Whether the Guide button wakes the PC (driver-wide).
    Wake(Status, bool),
    /// After how many minutes idle controllers are switched off
    /// (driver-wide).
    IdlePowerOff(Status, u32),
    ExportDiagnostics,
}

impl Action {
    /// For messages: "pairing", "rename", …
    pub fn what(&self) -> &'static str {
        match self {
            Action::StartPairing(_) => "Pairing",
            Action::StopPairing(_) => "Stop pairing",
            Action::Rumble(_) => "Rumble test",
            Action::Identify(..) => "Identify",
            Action::Disconnect(_) => "Disconnect",
            Action::Rename(..) => "Rename",
            Action::TriggerRumble(..) => "Trigger rumble",
            Action::Chatpad(..) => "Chatpad",
            Action::Profile(..) => "Profile",
            Action::GuideLight(..) => "Guide light",
            Action::Tune(..) => "Tuning",
            Action::Wake(..) => "Wake setting",
            Action::IdlePowerOff(..) => "Idle time",
            Action::ExportDiagnostics => "Export",
        }
    }

    /// The same request. A driver-wide one is, whatever the status it
    /// carries: a second `w` while polkit asks would otherwise ask again.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Action::Wake(..), Action::Wake(..)) => true,
            (Action::IdlePowerOff(..), Action::IdlePowerOff(..)) => true,
            _ => self == other,
        }
    }
}

pub struct App {
    pub link: Link,
    pub status: Option<Status>,
    pub view: View,
    /// Selected controller (object path).
    pub selected: Option<String>,
    pub dialog: Option<Dialog>,
    /// What is installed on this computer; `None` before it is read.
    pub facts: Option<Facts>,
    /// The steps that the setup page began with.
    pub begun: Begun,
    /// The setup page was opened with `d`.
    pub setup_opened: bool,
    /// Lines scrolled down on the setup page.
    pub setup_scroll: usize,
    /// How far it can be scrolled, as last drawn.
    pub setup_overflow: Cell<usize>,
    /// Lines of the help the terminal had no room for when last drawn.
    pub help_overflow: Cell<usize>,
    pub toast: Option<Toast>,
    pub log: VecDeque<LogLine>,
    /// Lines scrolled up from the end in Advanced; 0 = follow.
    pub log_scroll: usize,
    pub input: Option<InputTest>,
    /// The live stick preview of the Tune view (sticks before tuning).
    pub preview: Option<StickPreview>,
    /// Where previews are asked for; `None` in tests without a bus.
    pub client: Option<Client>,
    pub quit: bool,
    /// The ID of the controller the user chose: the selection returns to
    /// it when it reconnects, even after the selection moved meanwhile.
    pub selected_id: Option<String>,
    /// Bus actions running now; the same one is not started twice.
    pub pending: Vec<Action>,
    /// The receiver chosen with Tab (its name), when several are plugged in.
    pub receiver_choice: Option<String>,
    pub guide_lights: GuideLights,
    /// The selected row of the Tune view.
    pub tune_row: usize,
    /// Tuning changes not yet reported by the service.
    pub tune: Edits,
    /// The value before the last change, for `u`.
    pub tune_undo: Option<(String, Vec<(Setting, TuneValue)>)>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        Self {
            link: Link::Starting,
            status: None,
            view: View::Overview,
            selected: None,
            dialog: None,
            facts: None,
            begun: Begun::default(),
            setup_opened: false,
            setup_scroll: 0,
            setup_overflow: Cell::new(0),
            help_overflow: Cell::new(0),
            toast: None,
            log: VecDeque::new(),
            log_scroll: 0,
            input: None,
            preview: None,
            client: None,
            quit: false,
            selected_id: None,
            pending: Vec::new(),
            receiver_choice: None,
            guide_lights: GuideLights::default(),
            tune_row: 0,
            tune: Edits::default(),
            tune_undo: None,
        }
    }

    /// The receiver the header shows and pairing uses: the one chosen with
    /// Tab while it is plugged in, else the first plugged in.
    pub fn receiver(&self) -> Option<&Receiver> {
        let status = self.status.as_ref()?;
        self.receiver_choice
            .as_deref()
            .and_then(|name| status.receiver_named(name))
            .filter(|r| r.is_present())
            .or_else(|| status.receiver())
    }

    /// What is installed was read. Returns whether the page changes.
    pub fn set_facts(&mut self, facts: Facts) -> bool {
        let begun = self.begun.clone();
        self.begun.facts_read();
        self.begun.follow(&self.link, self.status.as_ref(), &facts);
        let facts = Some(facts);
        let changed = self.facts != facts || self.begun != begun;
        self.facts = facts;
        changed
    }

    fn follow_setup(&mut self) {
        if let Some(facts) = &self.facts {
            self.begun.follow(&self.link, self.status.as_ref(), facts);
        }
    }

    pub fn setup_advice(&self, facts: &Facts) -> Advice {
        self.begun.advice(facts)
    }

    /// What the setup page shows, while it is shown: opened with `d`, or by
    /// itself when nobody answers and neither a driver nor a service of ours
    /// is installed.
    pub fn setup(&self) -> Option<&Facts> {
        let facts = self.facts.as_ref()?;
        let by_itself = self.view != View::Advanced && self.begun.stands_in(&self.link);
        (self.setup_opened || by_itself).then_some(facts)
    }

    /// Whether the installed drivers have to be looked up again.
    pub fn needs_facts(&self) -> bool {
        self.setup_opened || self.link.is_without_driver()
    }

    /// Whether a key belongs to the setup page: scrolls it, or closes it.
    fn setup_key(&mut self, key: KeyEvent) -> bool {
        if self.setup().is_none() {
            return false;
        }
        let max = self.setup_overflow.get();
        let at = self.setup_scroll.min(max);
        self.setup_scroll = match key.code {
            KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => (at + 1).min(max),
            KeyCode::PageUp => at.saturating_sub(10),
            KeyCode::PageDown => (at + 10).min(max),
            KeyCode::Esc | KeyCode::Char('d') if self.setup_opened => {
                self.setup_opened = false;
                0
            }
            // Only leaving, help and the views work beside it.
            KeyCode::Char('q' | '?') => return false,
            KeyCode::Char('1'..='4') => {
                self.setup_opened = false;
                self.setup_scroll = 0;
                return false;
            }
            _ => at,
        };
        true
    }

    /// Which of how many plugged-in receivers [`Self::receiver`] is
    /// (1-based); `None` with one or none.
    pub fn receiver_position(&self) -> Option<(usize, usize)> {
        let present = self.status.as_ref()?.present_receivers();
        let current = self.receiver()?;
        let at = present.iter().position(|r| r.path == current.path)?;
        (present.len() > 1).then_some((at + 1, present.len()))
    }

    /// Tab: the next plugged-in receiver.
    fn next_receiver(&mut self) {
        let Some((at, _)) = self.receiver_position() else {
            return;
        };
        let Some(status) = self.status.as_ref() else {
            return;
        };
        let present = status.present_receivers();
        let next = present[at % present.len()].name().to_owned();
        self.receiver_choice = Some(next);
    }

    pub fn controllers(&self) -> Vec<&Controller> {
        self.status
            .as_ref()
            .map(|s| s.controllers().collect())
            .unwrap_or_default()
    }

    pub fn selected_controller(&self) -> Option<&Controller> {
        let path = self.selected.as_ref()?;
        self.status.as_ref()?.controller_by_path(path)
    }

    /// The service's state changed (first read, events, or it left).
    pub fn on_events(
        &mut self,
        events: &[Event],
        status: Option<Status>,
        time: &str,
        now: Instant,
    ) {
        self.link = Link::after_read(status.as_ref());
        self.forget_replaced(status.as_ref());
        self.guide_lights
            .reported(self.status.as_ref(), status.as_ref());
        self.tune.reported(status.as_ref());
        // What `u` would bring back belongs to the profile it was set in.
        if let Some((path, ..)) = &self.tune_undo {
            let profile = |s: &Option<Status>| {
                let c = s.as_ref()?.controller_by_path(path)?;
                Some(c.active_profile.clone())
            };
            if profile(&self.status) != profile(&status) {
                self.tune_undo = None;
            }
        }
        self.status = status;
        self.follow_setup();
        for event in events {
            self.record(event, time, now);
        }
        self.fix_selection();
        self.sync_input();
    }

    /// Another instance of a service: its objects may have the same paths,
    /// but nothing begun with the old one is meant for them. What belongs to
    /// a controller of the other service stays.
    fn forget_replaced(&mut self, new: Option<&Status>) {
        let old = self.status.as_ref();
        let services = |s: Option<&Status>| {
            let pads = s.and_then(|s| s.pads.as_ref()).map(|p| p.owner.clone());
            (s.map(|s| s.owner.clone()), pads)
        };
        if services(old) == services(new) {
            return;
        }
        let owner = |s: Option<&Status>, path: &str| {
            let c = s?.controller_by_path(path)?;
            Some(c.owner.clone()).filter(|o| !o.is_empty())
        };
        let stays = |path: &str| owner(old, path).is_some() && owner(old, path) == owner(new, path);
        let driver_stays = services(old).0 == services(new).0;
        let dialog = match &self.dialog {
            None | Some(Dialog::Help { .. }) => true,
            Some(Dialog::Idle { .. }) => driver_stays,
            Some(
                Dialog::Rename { path, .. }
                | Dialog::Disconnect { path, .. }
                | Dialog::GuideLight { path, .. }
                | Dialog::Chatpad { path, .. }
                | Dialog::Deadzones { path, .. },
            ) => stays(path),
        };
        let undo = self.tune_undo.as_ref().is_some_and(|(p, _)| stays(p));
        if !dialog {
            self.dialog = None;
        }
        if !undo {
            self.tune_undo = None;
        }
    }

    /// Drop what belongs to the service instance that was: dialogs about its
    /// controllers, and changes not sent yet.
    fn forget_service(&mut self) {
        if !matches!(self.dialog, Some(Dialog::Help { .. })) {
            self.dialog = None;
        }
        self.guide_lights.reported(None, None);
        self.tune.reported(None);
        self.tune_undo = None;
    }

    pub fn set_link(&mut self, link: Link) {
        if link != Link::Up {
            self.forget_service();
            self.status = None;
            self.input = None;
            self.preview = None;
        }
        self.link = link;
        self.follow_setup();
    }

    fn record(&mut self, event: &Event, time: &str, now: Instant) {
        let text = wording::event_text(event);
        let redacted = wording::event_text(&diagnostics::redact(event));
        let (level, controller, toast) = match event {
            Event::Paired { controller, .. } => (Level::Good, Some(controller.path.clone()), true),
            Event::ControllerState { controller, .. } => match controller.state() {
                Some(ControllerState::Connected) => {
                    (Level::Good, Some(controller.path.clone()), true)
                }
                Some(ControllerState::Failed) => (Level::Bad, Some(controller.path.clone()), true),
                _ => (Level::Info, Some(controller.path.clone()), false),
            },
            // Connected from the start, so no change of its state follows.
            Event::ControllerAdded { controller }
                if controller.is_without_receiver()
                    && controller.state() == Some(ControllerState::Connected) =>
            {
                (Level::Good, Some(controller.path.clone()), true)
            }
            Event::ControllerAdded { controller } | Event::ControllerIdentified { controller } => {
                (Level::Info, Some(controller.path.clone()), false)
            }
            Event::ControllerRenamed { controller, .. } => {
                (Level::Info, Some(controller.path.clone()), true)
            }
            Event::ControllerRemoved { controller } => {
                (Level::Info, Some(controller.path.clone()), true)
            }
            Event::ReceiverState { state, detail, .. } => {
                let ok = (state == "ready" && detail.is_empty()) || state == "starting";
                (if ok { Level::Good } else { Level::Warn }, None, true)
            }
            Event::ServiceStopped => (Level::Warn, None, true),
            Event::PadsStopped => (Level::Warn, None, true),
            Event::ServiceStarted { .. } | Event::PadsStarted { .. } => (Level::Info, None, false),
            Event::PairingStarted { .. } | Event::PairingStopped { .. } => {
                (Level::Info, None, false)
            }
        };
        if toast {
            self.toast(text.clone(), level, now);
        }
        self.push_log(LogLine {
            time: time.to_owned(),
            text,
            redacted,
            controller,
            level,
        });
    }

    fn push_log(&mut self, line: LogLine) {
        self.log.push_back(line);
        while self.log.len() > LOG_LINES {
            self.log.pop_front();
        }
        if self.log_scroll > 0 {
            self.log_scroll = (self.log_scroll + 1).min(self.log.len().saturating_sub(1));
        }
    }

    pub fn toast(&mut self, text: String, level: Level, now: Instant) {
        self.toast = Some(Toast {
            text,
            level,
            at: now,
        });
    }

    /// The toast to show at `now`, if it has not expired.
    pub fn current_toast(&self, now: Instant) -> Option<&Toast> {
        self.toast
            .as_ref()
            .filter(|t| now.duration_since(t.at) < TOAST_FOR)
    }

    /// Keep the selection on the same controller. The controller the user
    /// chose is found again by its ID when it comes back as a new object.
    fn fix_selection(&mut self) {
        let controllers = self.controllers();
        // Several of one model can share an ID: the one shown stays then.
        let same = self.selected_controller().filter(|c| {
            self.selected_id
                .as_ref()
                .is_none_or(|id| id.is_empty() || *id == c.id)
        });
        let same = same.map(|c| c.path.clone());
        let chosen = self
            .selected_id
            .as_ref()
            .filter(|id| !id.is_empty())
            .and_then(|id| {
                controllers
                    .iter()
                    .find(|c| &c.id == id)
                    .map(|c| c.path.clone())
            });
        let current = self
            .selected
            .as_ref()
            .filter(|p| controllers.iter().any(|c| &c.path == *p))
            .cloned();
        let first = controllers.first().map(|c| c.path.clone());
        self.selected = same.or(chosen).or(current).or(first);
        // The first controller seen is the user's choice until they move.
        if self.selected_id.is_none() {
            self.selected_id = self
                .selected_controller()
                .map(|c| c.id.clone())
                .filter(|id| !id.is_empty());
        }
    }

    /// Still connecting [`SLOW_CONNECT`] after it associated (the design's
    /// "identify stalled"; the driver retries).
    pub fn connecting_slowly(c: &Controller, now_us: u64) -> bool {
        c.state() == Some(ControllerState::Connecting)
            && c.connected_since != 0
            && now_us.saturating_sub(c.connected_since)
                >= u64::try_from(SLOW_CONNECT.as_micros()).unwrap_or(u64::MAX)
    }

    /// Called every loop pass: restarts a failed input test after a while
    /// (access may be granted later, the node may come back), and shows a
    /// setting that another app replaced.
    pub fn tick(&mut self, now: Instant) {
        self.sync_input();
        self.tune.expire(now);
        self.guide_lights.expire(self.status.as_ref(), now);
    }

    /// The Tune view's preview of the selected controller, when the
    /// driver offers one (else `None`, and the input device stands in).
    pub fn preview_for(&self, c: &Controller) -> Option<&StickPreview> {
        self.preview.as_ref().filter(|p| p.controller == c.path)
    }

    /// The preview follows the selected, connected controller while the
    /// Tune view is open; a failed one is tried again after
    /// [`INPUT_RETRY`], one refused up front once the service reports what
    /// it lacked (see [`StickPreview::outdated`]), one the driver refused
    /// not while the view stays open.
    fn sync_preview(&mut self) {
        let want = (self.view == View::Tune)
            .then(|| self.selected_controller())
            .flatten()
            .filter(|c| c.state() == Some(ControllerState::Connected))
            .cloned();
        let want = self.status.as_ref().zip(want);
        match (&self.preview, want, &self.client) {
            (Some(p), Some((s, c)), _) if !p.outdated(s, &c, INPUT_RETRY) => {}
            (_, Some((s, c)), Some(client)) => {
                self.preview = Some(StickPreview::start(client, s, &c));
            }
            _ => self.preview = None,
        }
    }

    /// While the driver's preview is not live (none offered, refused,
    /// failed, starting), the Tune view shows the input device instead:
    /// the input after tuning, from any driver.
    fn tune_needs_input(&self) -> bool {
        self.view == View::Tune
            && self
                .preview
                .as_ref()
                .is_none_or(|p| p.state() != PreviewState::Live)
    }

    /// The input test follows the selected controller while its drawing is
    /// shown (Overview and Test; or the Tune view, standing in for the
    /// preview); it restarts when the controller or its node changes, and
    /// [`INPUT_RETRY`] after it failed.
    pub fn sync_input(&mut self) {
        self.sync_preview();
        let drawn = matches!(self.view, View::Overview | View::Test);
        let want = (drawn || self.tune_needs_input())
            .then(|| self.selected_controller())
            .flatten()
            .filter(|c| !c.input_device.is_empty())
            .map(|c| (c.path.clone(), c.input_device.clone()));
        match (&self.input, want) {
            (Some(t), Some((path, node)))
                if t.controller == path
                    && t.node.as_os_str() == node.as_str()
                    && !t.failed_for(INPUT_RETRY) => {}
            (_, Some((path, node))) => self.input = Some(InputTest::start(path, node.into())),
            (_, None) => self.input = None,
        }
    }

    pub fn on_result(
        &mut self,
        action: &Action,
        result: Result<String, ClientError>,
        now: Instant,
    ) {
        if let Some(i) = self.pending.iter().position(|a| a.same(action)) {
            self.pending.remove(i);
        }
        match action {
            Action::GuideLight(c, light) => {
                self.guide_lights.done(&c.path, *light, result.is_ok(), now);
            }
            Action::Tune(c, sent) => self.tune.done(&c.path, sent, result.is_ok(), now),
            Action::Profile(c, _) => self.tune.left(&c.path, result.is_ok(), now),
            _ => {}
        }
        match result {
            Ok(text) if text.is_empty() => {}
            Ok(text) => self.toast(text, Level::Good, now),
            Err(e) => {
                let text = match (action, &e) {
                    (Action::Wake(_, on), ClientError::NotAuthorized(_)) => {
                        wording::wake_not_authorized(*on)
                    }
                    (Action::IdlePowerOff(_, minutes), ClientError::NotAuthorized(_)) => {
                        wording::idle_not_authorized(*minutes)
                    }
                    _ => e.to_string(),
                };
                self.toast(format!("{}: {text}", action.what()), Level::Bad, now);
            }
        }
    }

    /// A key press; an action for `main` to run, if any.
    pub fn on_key(&mut self, key: KeyEvent, now: Instant) -> Option<Action> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return None;
        }
        if let Some(dialog) = self.dialog.take() {
            return self.on_dialog_key(dialog, key);
        }
        if self.setup_key(key) {
            return None;
        }
        if self.view == View::Tune
            && let Some(action) = self.tune_key(key, now)
        {
            return action;
        }
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.dialog = Some(Dialog::Help { scroll: 0 }),
            KeyCode::Char(c @ '1'..='4') => {
                self.view = View::ALL[usize::from(c as u8 - b'1')];
                self.sync_input();
            }
            KeyCode::Char('d') => {
                self.setup_opened = true;
                self.setup_scroll = 0;
            }
            KeyCode::Tab => self.next_receiver(),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Char('p') => {
                if self.lacks(features::PAIRING, false, now) {
                    return None;
                }
                let r = self.receiver()?.clone();
                if !r.is_ready() {
                    self.toast(
                        format!("Cannot pair: {}", wording::receiver_title(&r)),
                        Level::Warn,
                        now,
                    );
                    return None;
                }
                return Some(Action::StartPairing(r));
            }
            KeyCode::Esc => {
                // The shown receiver first, then any other that pairs.
                let pairing = self.receiver().filter(|r| r.pairing).or_else(|| {
                    let status = self.status.as_ref()?;
                    status.receivers.iter().find(|r| r.pairing)
                });
                if let Some(r) = pairing {
                    return Some(Action::StopPairing(r.clone()));
                }
                if self.view != View::Overview {
                    self.view = View::Overview;
                    self.sync_input();
                }
            }
            KeyCode::Char('r') => {
                let c = self.selected_controller()?.clone();
                if self.lacks(features::RUMBLE, true, now) {
                    return None;
                }
                if c.state() != Some(ControllerState::Connected) {
                    self.toast(
                        format!("{} is not connected yet", wording::controller_label(&c)),
                        Level::Warn,
                        now,
                    );
                    return None;
                }
                return Some(Action::Rumble(c));
            }
            KeyCode::Char('i') => {
                let c = self.selected_controller()?.clone();
                let s = self.status.as_ref()?;
                if let Some(why) = wording::no_identify(s, &c) {
                    self.toast(format!("Cannot identify: {why}"), Level::Warn, now);
                    return None;
                }
                let text = wording::identify_started(s, &c);
                return Some(Action::Identify(c, text));
            }
            KeyCode::Char('n') => {
                let c = self.selected_controller()?.clone();
                if self.lacks(features::NAMES, true, now) {
                    return None;
                }
                if let Some(why) = wording::no_settings(self.status.as_ref()?, &c) {
                    self.toast(
                        format!("{} cannot be named: {why}", wording::controller_label(&c)),
                        Level::Warn,
                        now,
                    );
                    return None;
                }
                self.dialog = Some(Dialog::Rename {
                    path: c.path.clone(),
                    label: wording::controller_label(&c),
                    input: c.name.clone(),
                });
            }
            KeyCode::Char('t') => {
                let c = self.selected_controller()?.clone();
                if let Some(why) = wording::no_trigger_rumble(self.status.as_ref()?, &c) {
                    self.toast(format!("No trigger rumble: {why}"), Level::Warn, now);
                    return None;
                }
                let on = c.trigger_rumble != "on";
                return Some(Action::TriggerRumble(c, on));
            }
            KeyCode::Char('c') => {
                let c = self.selected_controller()?.clone();
                if let Some(why) = wording::no_chatpad(self.status.as_ref()?, &c) {
                    self.toast(format!("No Chatpad: {why}"), Level::Warn, now);
                    return None;
                }
                if c.chatpad == "on" {
                    return Some(Action::Chatpad(c, false));
                }
                self.dialog = Some(Dialog::Chatpad {
                    path: c.path.clone(),
                    label: wording::controller_label(&c),
                });
            }
            KeyCode::Char('o') => {
                let c = self.selected_controller()?.clone();
                let s = self.status.as_ref()?;
                // Without a feature list, no profiles is the sign that the
                // driver keeps none, also before the ID is known.
                let why = if s.for_controller(&c).features.is_none() && c.profiles.is_empty() {
                    Some("this driver keeps no profiles")
                } else {
                    wording::no_profiles(s, &c)
                };
                if let Some(why) = why {
                    self.toast(format!("No profiles: {why}"), Level::Warn, now);
                    return None;
                }
                let next = c.next_profile()?.to_owned();
                // Tuning belongs to the profile it was set in.
                if self.tune.running(&c.path) {
                    self.toast("A setting is still being saved".into(), Level::Warn, now);
                    return None;
                }
                return Some(Action::Profile(c, next));
            }
            KeyCode::Char('g') => {
                let c = self.selected_controller()?.clone();
                if let Some(why) = wording::no_guide_light(self.status.as_ref()?, &c) {
                    self.toast(format!("No Guide light: {why}"), Level::Warn, now);
                    return None;
                }
                self.dialog = Some(Dialog::GuideLight {
                    path: c.path.clone(),
                    label: wording::controller_label(&c),
                });
            }
            KeyCode::Char('w') => {
                let s = self.status.as_ref()?.clone();
                if let Some(why) = wording::no_wake_setting(&s) {
                    self.toast(format!("No wake setting: {why}"), Level::Warn, now);
                    return None;
                }
                let on = s.controller_wake != "on";
                return Some(Action::Wake(s, on));
            }
            KeyCode::Char('s') => {
                let s = self.status.as_ref()?;
                if let Some(why) = wording::no_idle_setting(s) {
                    self.toast(format!("No idle time: {why}"), Level::Warn, now);
                    return None;
                }
                let was = s.idle_power_off?;
                // polkit may still ask about the last choice; two at once
                // could end in either order.
                let changing = |a: &Action| matches!(a, Action::IdlePowerOff(..));
                if self.pending.iter().any(changing) {
                    self.toast(
                        "The idle time is still being changed".into(),
                        Level::Warn,
                        now,
                    );
                    return None;
                }
                self.dialog = Some(Dialog::Idle { was, minutes: was });
            }
            KeyCode::Char('x') => {
                let c = self.selected_controller()?.clone();
                if self.lacks(features::POWER_OFF, true, now) {
                    return None;
                }
                self.dialog = Some(Dialog::Disconnect {
                    path: c.path.clone(),
                    label: wording::controller_label(&c),
                });
            }
            KeyCode::Char('e') if self.view == View::Advanced => {
                return Some(Action::ExportDiagnostics);
            }
            KeyCode::PageUp if self.view == View::Advanced => {
                self.log_scroll = (self.log_scroll + 10).min(self.log.len().saturating_sub(1));
            }
            KeyCode::PageDown if self.view == View::Advanced => {
                self.log_scroll = self.log_scroll.saturating_sub(10);
            }
            KeyCode::Char('f') if self.view == View::Advanced => self.log_scroll = 0,
            _ => {}
        }
        None
    }

    fn on_dialog_key(&mut self, dialog: Dialog, key: KeyEvent) -> Option<Action> {
        match dialog {
            Dialog::Help { scroll } => {
                let max = self.help_overflow.get();
                let to = match key.code {
                    KeyCode::Up | KeyCode::Char('k') => Some(scroll.min(max).saturating_sub(1)),
                    KeyCode::Down | KeyCode::Char('j') => Some((scroll + 1).min(max)),
                    KeyCode::PageUp => Some(scroll.min(max).saturating_sub(10)),
                    KeyCode::PageDown => Some((scroll + 10).min(max)),
                    _ => None,
                };
                if let Some(scroll) = to.filter(|_| max > 0) {
                    self.dialog = Some(Dialog::Help { scroll });
                    return None;
                }
                // Any other key closes help; q also quits as everywhere.
                if key.code == KeyCode::Char('q') {
                    self.quit = true;
                }
                None
            }
            Dialog::Disconnect { path, label } => match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    let Some(c) = self.controller_at(&path) else {
                        self.gone(&label);
                        return None;
                    };
                    Some(Action::Disconnect(c))
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => None,
                _ => {
                    self.dialog = Some(Dialog::Disconnect { path, label });
                    None
                }
            },
            // Enter is no yes here.
            Dialog::Chatpad { path, label } => match key.code {
                KeyCode::Char('y' | 'Y') => {
                    let Some(c) = self.controller_at(&path) else {
                        self.gone(&label);
                        return None;
                    };
                    Some(Action::Chatpad(c, true))
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => None,
                _ => {
                    self.dialog = Some(Dialog::Chatpad { path, label });
                    None
                }
            },
            Dialog::Deadzones { path, label } => {
                let now = Instant::now();
                let Some(c) = self.controller_at(&path) else {
                    if !matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                        self.gone(&label);
                    }
                    return None;
                };
                match (key.code, self.rest(&path)) {
                    (KeyCode::Esc | KeyCode::Char('q'), _) => return None,
                    (KeyCode::Char('m'), _) => {
                        // Never another controller than the one it names.
                        if self.selected.as_ref() != Some(&path) {
                            self.toast(
                                format!("{label} is not the selected controller any more"),
                                Level::Warn,
                                now,
                            );
                            return None;
                        }
                        self.measure(now);
                        // Its live input is not back yet: this stays to try
                        // again.
                        if self.dialog.is_some() {
                            return None;
                        }
                    }
                    (KeyCode::Enter, Some(RestStep::Done(n))) => {
                        let leaving = self.leaving_profile(&path, now);
                        let changes = n.changes(&self.tune.tuning(&c));
                        if !leaving {
                            // Both may be set already.
                            return (!changes.is_empty())
                                .then(|| self.tune_all(&c, &changes))
                                .flatten();
                        }
                    }
                    _ => {}
                }
                self.dialog = Some(Dialog::Deadzones { path, label });
                None
            }
            Dialog::GuideLight { path, label } => {
                let c = self.controller_at(&path);
                let setting = c.as_ref().map_or(GuideLightSetting::AT_CONNECT, |c| {
                    self.guide_lights.shown(c)
                });
                let next = match key.code {
                    KeyCode::Char('o' | 'O') => setting.with_light(GuideLight::Off),
                    KeyCode::Char('s' | 'S') => setting.with_light(GuideLight::Steady),
                    KeyCode::Char('b' | 'B') => setting.with_light(GuideLight::Blinking),
                    KeyCode::Right | KeyCode::Char('+' | '=' | 'l') => setting.step(true),
                    KeyCode::Left | KeyCode::Char('-' | 'h') => setting.step(false),
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => return None,
                    _ => {
                        self.dialog = Some(Dialog::GuideLight { path, label });
                        return None;
                    }
                };
                if c.is_none() {
                    self.gone(&label);
                    return None;
                }
                self.guide_lights.want(&path, next);
                let action = self.guide_action(&path);
                self.dialog = Some(Dialog::GuideLight { path, label });
                action
            }
            Dialog::Idle { was, minutes } => {
                let up = match key.code {
                    KeyCode::Right | KeyCode::Up | KeyCode::Char('+' | '=' | 'l' | 'k') => {
                        Some(true)
                    }
                    KeyCode::Left | KeyCode::Down | KeyCode::Char('-' | 'h' | 'j') => Some(false),
                    KeyCode::Enter => {
                        let s = self.status.as_ref()?;
                        return (s.idle_power_off != Some(minutes))
                            .then(|| Action::IdlePowerOff(s.clone(), minutes));
                    }
                    KeyCode::Esc | KeyCode::Char('q') => return None,
                    _ => None,
                };
                let minutes = up.map_or(minutes, |up| {
                    let choices = idle::choices(was);
                    let at = choices.iter().position(|m| *m == minutes).unwrap_or(0);
                    let to = at.saturating_add_signed(if up { 1 } else { -1 });
                    choices[to.min(choices.len() - 1)]
                });
                self.dialog = Some(Dialog::Idle { was, minutes });
                None
            }
            Dialog::Rename {
                path,
                label,
                mut input,
            } => {
                match key.code {
                    KeyCode::Esc => return None,
                    KeyCode::Enter => {
                        let name = input.trim().to_owned();
                        let Some(c) = self.controller_at(&path) else {
                            self.gone(&label);
                            return None;
                        };
                        return Some(Action::Rename(c, name));
                    }
                    KeyCode::Backspace => {
                        input.pop();
                    }
                    KeyCode::Char(ch)
                        if !ch.is_control()
                            && input.chars().count() < ruxone_client::NAME_MAX_CHARS =>
                    {
                        input.push(ch);
                    }
                    _ => {}
                }
                self.dialog = Some(Dialog::Rename { path, label, input });
                None
            }
        }
    }

    /// The service of the selected controller, with what this controller
    /// offers; else the driver service.
    fn chosen_service(&self) -> Option<Status> {
        let s = self.status.as_ref()?;
        Some(match self.selected_controller() {
            Some(c) => s.for_controller(c),
            None => s.clone(),
        })
    }

    /// Whether the driver lacks `feature`, for the selected controller or
    /// itself; then a toast says so.
    fn lacks(&mut self, feature: &str, of_controller: bool, now: Instant) -> bool {
        let service = if of_controller {
            self.chosen_service()
        } else {
            self.status.clone()
        };
        let why = service.and_then(|s| wording::not_offered(&s, feature));
        if let Some(why) = why {
            self.toast(wording::sentence(why), Level::Warn, now);
        }
        why.is_some()
    }

    /// Why the running driver has no use for `key` (as the key line and the
    /// help name it); `None` when it has. The keys for a controller depend on
    /// what the service offers for the selected one.
    pub fn key_off(&self, key: &str) -> Option<&'static str> {
        let s = &if matches!(key, "p" | "w" | "s") {
            self.status.clone()?
        } else {
            self.chosen_service()?
        };
        let not = |feature| wording::not_offered(s, feature);
        match key {
            "p" => not(features::PAIRING),
            "r" => not(features::RUMBLE),
            "i" => wording::identify_not_offered(s),
            "n" => not(features::NAMES),
            "x" => not(features::POWER_OFF),
            "t" => not(features::TRIGGER_RUMBLE).or_else(|| not(features::SERIAL)),
            "c" => not(features::CHATPAD).or_else(|| not(features::SERIAL)),
            "o" => not(features::PROFILES),
            "g" => not(features::GUIDE_LED),
            "w" => not(features::WAKE),
            "s" => wording::no_idle_setting(s),
            "m" => not(features::TUNING).or_else(|| not(features::PREVIEW)),
            _ => None,
        }
    }

    /// The setting `u` would undo for the selected controller.
    pub fn undo_setting(&self) -> Option<Setting> {
        let (path, changes) = self.tune_undo.as_ref()?;
        let (setting, _) = changes.first()?;
        (self.selected.as_ref() == Some(path)).then_some(*setting)
    }

    /// Why the running driver cannot change `row` of the Tune view.
    pub fn tune_row_off(&self, row: TuneRow) -> Option<&'static str> {
        let s = &self.chosen_service()?;
        match row {
            TuneRow::GuideLight => wording::not_offered(s, features::GUIDE_LED),
            TuneRow::Setting(setting) => wording::setting_not_offered(s, setting),
        }
    }

    /// The value the Tune view shows: a change not yet reported, else the
    /// service's.
    pub fn tune_value(&self, c: &Controller, s: Setting) -> TuneValue {
        self.tune.tuning(c).get(s)
    }

    /// A key in the Tune view: `None` when the view does not use it,
    /// `Some(action)` when it does.
    fn tune_key(&mut self, key: KeyEvent, now: Instant) -> Option<Option<Action>> {
        let rows = TuneRow::all();
        let step = match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tune_row = self.tune_row.saturating_sub(1);
                return Some(None);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.tune_row = (self.tune_row + 1).min(rows.len() - 1);
                return Some(None);
            }
            KeyCode::Right | KeyCode::Char('l' | '+' | '=') => Some((true, TUNE_STEP)),
            KeyCode::Left | KeyCode::Char('h' | '-') => Some((false, TUNE_STEP)),
            KeyCode::Char('L') => Some((true, 1)),
            KeyCode::Char('H') => Some((false, 1)),
            KeyCode::Char('0' | 'u') => None,
            KeyCode::Char('m') => {
                self.measure(now);
                return Some(None);
            }
            _ => return None,
        };
        let Some(c) = self.selected_controller().cloned() else {
            return Some(None);
        };
        // `u` changes the setting it undoes, whichever row the cursor is on.
        let undo = self
            .undo_setting()
            .filter(|_| key.code == KeyCode::Char('u'));
        let row = undo.map_or(rows[self.tune_row.min(rows.len() - 1)], TuneRow::Setting);
        let setting = match row {
            TuneRow::GuideLight => {
                if let Some(why) = self
                    .status
                    .as_ref()
                    .and_then(|s| wording::no_guide_light(s, &c))
                {
                    self.toast(format!("No Guide light: {why}"), Level::Warn, now);
                    return Some(None);
                }
                let next = match (step, key.code) {
                    (Some((up, _)), _) => self.guide_lights.shown(&c).step(up),
                    (None, KeyCode::Char('0')) => GuideLightSetting::AT_CONNECT,
                    _ => return Some(None),
                };
                self.guide_lights.want(&c.path, next);
                return Some(self.guide_action(&c.path));
            }
            TuneRow::Setting(s) => s,
        };
        let why = self
            .status
            .as_ref()
            .and_then(|s| wording::no_tuning_of(s, &c, setting));
        if let Some(why) = why {
            self.toast(format!("Cannot tune: {why}"), Level::Warn, now);
            return Some(None);
        }
        if self.leaving_profile(&c.path, now) {
            return Some(None);
        }
        let shown = self.tune_value(&c, setting);
        let next = match (step, key.code) {
            (Some((up, by)), _) => self.tune.tuning(&c).step(setting, up, by),
            (None, KeyCode::Char('0')) => Some(setting.default_value()),
            _ => match self.tune_undo.take() {
                Some((path, changes)) if path == c.path => {
                    self.tune_row = rows
                        .iter()
                        .position(|r| *r == TuneRow::Setting(setting))
                        .unwrap_or(self.tune_row);
                    return Some(self.tune_all(&c, &changes));
                }
                other => {
                    self.tune_undo = other;
                    return Some(None);
                }
            },
        };
        let Some(next) = next.filter(|n| *n != shown) else {
            return Some(None);
        };
        Some(self.tune_all(&c, &[(setting, next)]))
    }

    /// Set these, for `u` to take back together.
    fn tune_all(&mut self, c: &Controller, changes: &[(Setting, TuneValue)]) -> Option<Action> {
        let before = changes
            .iter()
            .map(|(s, _)| (*s, self.tune_value(c, *s)))
            .collect();
        self.tune_undo = Some((c.path.clone(), before));
        for (s, v) in changes {
            self.tune.want(&c.path, *s, *v);
        }
        self.tune_action(&c.path)
    }

    /// Whether the values shown are those of the profile it leaves; then a
    /// toast says so.
    fn leaving_profile(&mut self, path: &str, now: Instant) -> bool {
        let leaving = self.tune.leaving(path, now);
        if leaving {
            self.toast(
                "The profile is still being changed".into(),
                Level::Warn,
                now,
            );
        }
        leaving
    }

    /// Begin to measure the deadzones of the selected controller.
    fn measure(&mut self, now: Instant) {
        let Some((s, c)) = self.status.as_ref().zip(self.selected_controller()) else {
            return;
        };
        let preview = self.preview_for(c);
        if let Some(why) = wording::cannot_measure(s, c, preview) {
            self.toast(format!("Cannot measure: {why}"), Level::Warn, now);
            return;
        }
        let (path, label) = (c.path.clone(), wording::controller_label(c));
        if let Some(p) = preview {
            p.measure_rest();
        }
        self.dialog = Some(Dialog::Deadzones { path, label });
    }

    /// How far the measurement for the controller at `path` is; `None`: its
    /// live input ended.
    pub fn rest(&self, path: &str) -> Option<RestStep> {
        self.preview
            .as_ref()
            .filter(|p| p.controller == path)?
            .rest()
    }

    /// Whether a measurement is on the screen: its time runs, and ends,
    /// also while the sticks send nothing.
    pub fn measuring(&self) -> bool {
        matches!(self.dialog, Some(Dialog::Deadzones { .. }))
    }

    /// The next `SetTuning` call for this controller: what changed here
    /// and was not sent yet, unless one is running.
    fn tune_action(&mut self, path: &str) -> Option<Action> {
        let c = self.controller_at(path)?;
        let changes = self.tune.next(path)?;
        Some(Action::Tune(c, changes))
    }

    /// The next `SetGuideLed` call for this controller, likewise.
    fn guide_action(&mut self, path: &str) -> Option<Action> {
        let c = self.controller_at(path)?;
        let light = self.guide_lights.next(path)?;
        Some(Action::GuideLight(c, light))
    }

    /// Whether a changed setting is on its way to the driver.
    pub fn saving(&self) -> bool {
        let setting = |a: &Action| matches!(a, Action::Tune(..) | Action::GuideLight(..));
        self.pending.iter().any(setting)
    }

    /// After a result: a tuning or light change made meanwhile, to send now.
    pub fn next_change(&mut self) -> Option<Action> {
        let tuning = self.tune.paths().into_iter();
        let next = tuning.filter_map(|p| self.tune_action(&p)).next();
        next.or_else(|| {
            let lights = self.guide_lights.paths().into_iter();
            lights.filter_map(|p| self.guide_action(&p)).next()
        })
    }

    fn controller_at(&self, path: &str) -> Option<Controller> {
        self.status.as_ref()?.controller_by_path(path).cloned()
    }

    fn gone(&mut self, label: &str) {
        self.toast(format!("{label} went away"), Level::Warn, Instant::now());
    }

    /// Whether `action` may start now (not already running); marks it.
    pub fn begin(&mut self, action: &Action) -> bool {
        if self.pending.iter().any(|a| a.same(action)) {
            return false;
        }
        if let Action::Profile(c, _) = action {
            self.tune.leave(&c.path);
        }
        self.pending.push(action.clone());
        true
    }

    fn move_selection(&mut self, by: isize) {
        let paths: Vec<String> = self.controllers().iter().map(|c| c.path.clone()).collect();
        if paths.is_empty() {
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|s| paths.iter().position(|p| p == s))
            .unwrap_or(0);
        let next = at.saturating_add_signed(by).min(paths.len() - 1);
        self.selected = Some(paths[next].clone());
        self.selected_id = self
            .selected_controller()
            .map(|c| c.id.clone())
            .filter(|id| !id.is_empty());
        self.sync_input();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ratatui::crossterm::event::KeyEventKind;

    pub(crate) fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: ratatui::crossterm::event::KeyEventState::NONE,
        }
    }

    pub(crate) fn pad(n: u64, name: &str, state: &str) -> Controller {
        Controller {
            path: format!("/org/ruxone/Manager1/controller{n}"),
            state: state.into(),
            model: "Xbox Series X|S controller".into(),
            id: format!("{n:032x}"),
            id_stable: true,
            name: name.into(),
            slot: n as u8,
            ..Controller::default()
        }
    }

    pub(crate) fn status(mut controllers: Vec<Controller>) -> Status {
        for c in &mut controllers {
            c.owner = ":1.1".into();
        }
        Status {
            controller_wake: "on".into(),
            idle_power_off: None,
            features: None,
            backend: "ruxone-us".into(),
            backend_version: "0.1.0".into(),
            interface_version: "1.1".into(),
            supported_products: vec![0x02fe],
            receivers: vec![Receiver {
                path: "/org/ruxone/Manager1/receiver0".into(),
                state: "ready".into(),
                vendor_id: 0x045e,
                product_id: 0x02fe,
                channel: 165,
                controllers,
                ..Receiver::default()
            }],
            owner: ":1.1".into(),
            ..Status::default()
        }
    }

    fn tunable(n: u64) -> Controller {
        let mut c = pad(n, "Desk", "connected");
        c.tuning
            .values
            .insert(Setting::Rumble, TuneValue::Percent(100));
        c
    }

    fn with_tuning(app: &mut App, changes: &[(Setting, TuneValue)]) {
        let mut s = app.status.clone().unwrap();
        for c in s
            .receivers
            .iter_mut()
            .flat_map(|r| r.controllers.iter_mut())
        {
            c.tuning.values.extend(changes.iter().copied());
        }
        app.on_events(&[], Some(s), "12:00:00", Instant::now());
    }

    #[test]
    fn tune_view_sends_one_call_at_a_time() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(&[], Some(status(vec![tunable(1)])), "12:00:00", now);
        app.on_key(key(KeyCode::Char('2')), now);
        assert_eq!(app.view, View::Tune);
        let c = app.selected_controller().unwrap().clone();
        // Left deadzone up: one call, shown at once.
        let a = app.on_key(key(KeyCode::Right), now).unwrap();
        assert_eq!(
            a,
            Action::Tune(c.clone(), vec![(Setting::LeftInner, TuneValue::Percent(5))])
        );
        assert!(app.begin(&a));
        // Further presses while it runs wait, then go as one call.
        assert!(app.on_key(key(KeyCode::Right), now).is_none());
        assert!(app.on_key(key(KeyCode::Char('L')), now).is_none());
        assert_eq!(
            app.tune_value(&c, Setting::LeftInner),
            TuneValue::Percent(11)
        );
        app.on_result(&a, Ok(String::new()), now);
        let b = app.next_change().unwrap();
        assert_eq!(
            b,
            Action::Tune(
                c.clone(),
                vec![(Setting::LeftInner, TuneValue::Percent(11))]
            )
        );
        assert!(app.begin(&b));
        app.on_result(&b, Ok(String::new()), now);
        assert!(app.next_change().is_none());
        // The service reports it: the overlay goes.
        with_tuning(&mut app, &[(Setting::LeftInner, TuneValue::Percent(11))]);
        assert!(app.tune.paths().is_empty());
        // Undo goes back to 10 (before the last press), 0 to the default.
        let changes = |a: &Action| match a {
            Action::Tune(_, ch) => ch.clone(),
            other => panic!("{other:?}"),
        };
        let u = app.on_key(key(KeyCode::Char('u')), now).unwrap();
        assert_eq!(changes(&u), [(Setting::LeftInner, TuneValue::Percent(10))]);
        app.begin(&u);
        // Refused: the service's value shows again.
        app.on_result(&u, Err(ClientError::Failed("no".into())), now);
        let fresh = app.selected_controller().unwrap().clone();
        assert_eq!(
            app.tune_value(&fresh, Setting::LeftInner),
            TuneValue::Percent(11)
        );
        let d = app.on_key(key(KeyCode::Char('0')), now).unwrap();
        assert_eq!(changes(&d), [(Setting::LeftInner, TuneValue::Percent(0))]);
        // ↑↓ move the row, not the controller.
        app.on_key(key(KeyCode::Down), now);
        app.on_key(key(KeyCode::Down), now);
        assert_eq!(app.tune_row, 2);
        assert_eq!(app.selected.as_deref(), Some(c.path.as_str()));
    }

    #[test]
    fn tune_change_back_while_a_call_runs_is_sent() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(&[], Some(status(vec![tunable(1)])), "12:00:00", now);
        app.on_key(key(KeyCode::Char('2')), now);
        let a = app.on_key(key(KeyCode::Right), now).unwrap();
        assert!(app.begin(&a));
        assert!(app.on_key(key(KeyCode::Left), now).is_none());
        // An unrelated update still reports 0 while 5 is on its way.
        with_tuning(&mut app, &[]);
        app.on_result(&a, Ok(String::new()), now);
        match app.next_change() {
            Some(Action::Tune(_, ch)) => {
                assert_eq!(ch, [(Setting::LeftInner, TuneValue::Percent(0))]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_read_ends_every_earlier_problem() {
        let now = Instant::now();
        let mut app = App::new();
        for problem in [Link::Lost("gone".into()), Link::UnknownMajor(2)] {
            app.set_link(problem);
            app.on_events(&[], None, "t", now);
            assert_eq!(app.link, Link::NoService);
        }
    }

    #[test]
    fn a_name_needs_an_authenticated_controller_with_an_id() {
        let now = Instant::now();
        let mut early = pad(1, "", "connected");
        early.id = String::new();
        early.id_stable = false;
        early.authenticated = Some(false);
        let mut app = App::new();
        app.on_events(&[], Some(status(vec![early.clone()])), "t", now);
        assert_eq!(app.on_key(key(KeyCode::Char('n')), now), None);
        assert_eq!(app.dialog, None);
        let why = wording::no_settings(app.status.as_ref().unwrap(), &early).unwrap();
        assert!(app.toast.unwrap().text.ends_with(&why));
    }

    #[test]
    fn tuning_stays_in_its_profile() {
        let now = Instant::now();
        let mut pad = tunable(1);
        pad.profiles = vec!["Default".into(), "Racing".into()];
        pad.active_profile = "Default".into();
        let mut s = status(vec![pad]);
        s.interface_version = "1.9".into();
        let mut app = App::new();
        app.on_events(&[], Some(s.clone()), "t", now);
        app.on_key(key(KeyCode::Char('2')), now);
        let press = |app: &mut App, code| app.on_key(key(code), now);
        let tune = press(&mut app, KeyCode::Right).unwrap();
        assert!(app.begin(&tune));
        // The next profile waits for the change to be saved.
        assert_eq!(press(&mut app, KeyCode::Char('o')), None);
        app.on_result(&tune, Ok(String::new()), now);
        let switch = press(&mut app, KeyCode::Char('o')).unwrap();
        assert!(matches!(&switch, Action::Profile(_, name) if name == "Racing"));
        // And no change goes out while it is on its way.
        assert!(app.begin(&switch));
        assert_eq!(press(&mut app, KeyCode::Right), None);
        app.on_result(&switch, Ok(String::new()), now);
        // Nor before the values of the next profile are here.
        assert_eq!(press(&mut app, KeyCode::Right), None);
        s.receivers[0].controllers[0].active_profile = "Racing".into();
        app.on_events(&[], Some(s), "t", now);
        // Nothing from the first profile is left, and nothing to undo.
        assert_eq!(app.next_change(), None);
        assert_eq!(app.undo_setting(), None);
        assert_eq!(press(&mut app, KeyCode::Char('u')), None);
    }

    #[test]
    fn guide_lights_go_one_at_a_time() {
        let now = Instant::now();
        let mut s = status(vec![pad(1, "A", "connected")]);
        s.interface_version = "1.8".into();
        // Kept by the driver, set some other time.
        s.receivers[0].controllers[0].tuning.guide = Some((1, 47));
        let mut app = App::new();
        app.on_events(&[], Some(s), "t", now);
        app.on_key(key(KeyCode::Char('g')), now);
        let level = |a: &Action| match a {
            Action::GuideLight(_, light) => light.level,
            other => panic!("{other:?}"),
        };
        let first = app.on_key(key(KeyCode::Left), now).unwrap();
        assert_eq!(level(&first), 8, "from the kept light");
        assert!(app.begin(&first));
        assert_eq!(app.on_key(key(KeyCode::Left), now), None);
        assert_eq!(app.on_key(key(KeyCode::Left), now), None);
        app.on_result(&first, Ok(String::new()), now);
        let last = app.next_change().unwrap();
        assert_eq!(level(&last), 6);
        assert!(app.begin(&last));
        app.on_result(&last, Err(ClientError::Failed("no".into())), now);
        assert_eq!(app.next_change(), None);
        let c = app.selected_controller().unwrap();
        assert_eq!(app.guide_lights.shown(c).level, 9, "the kept one again");
        // The open dialog goes on from there too.
        let next = app.on_key(key(KeyCode::Left), now).unwrap();
        assert_eq!(level(&next), 8);
    }

    #[test]
    fn tune_view_without_tuning_says_why() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(
            &[],
            Some(status(vec![pad(1, "Desk", "connected")])),
            "12:00:00",
            now,
        );
        app.on_key(key(KeyCode::Char('2')), now);
        assert!(app.on_key(key(KeyCode::Right), now).is_none());
        assert!(
            app.current_toast(now)
                .unwrap()
                .text
                .contains("keeps no tuning")
        );
        // The Guide light row still works (interface 1.2 and later).
        let mut s = app.status.clone().unwrap();
        s.interface_version = "1.8".into();
        app.on_events(&[], Some(s), "12:00:00", now);
        app.tune_row = TuneRow::all().len() - 1;
        let a = app.on_key(key(KeyCode::Right), now).unwrap();
        assert!(
            matches!(a, Action::GuideLight(_, g) if g.level == GuideLightSetting::DEFAULT_LEVEL + 1)
        );
    }

    #[test]
    fn tab_chooses_the_receiver_to_pair_with() {
        let now = Instant::now();
        let mut app = App::new();
        let mut s = status(vec![pad(1, "A", "connected")]);
        let mut second = s.receivers[0].clone();
        second.path = "/org/ruxone/Manager1/receiver1".into();
        second.channel = 36;
        second.controllers = vec![pad(2, "B", "connected")];
        s.receivers.push(second);
        app.on_events(&[], Some(s.clone()), "t", now);
        assert_eq!(app.receiver_position(), Some((1, 2)));
        app.on_key(key(KeyCode::Tab), now);
        assert_eq!(app.receiver_position(), Some((2, 2)));
        match app.on_key(key(KeyCode::Char('p')), now) {
            Some(Action::StartPairing(r)) => assert_eq!(r.name(), "receiver1"),
            other => panic!("{other:?}"),
        }
        app.on_key(key(KeyCode::Tab), now);
        assert_eq!(app.receiver().map(|r| r.channel), Some(165));
        // receiver0 unplugged: its object stays, absent; receiver1 is shown.
        s.receivers[0].state = "absent".into();
        s.receivers[0].controllers.clear();
        app.on_events(&[], Some(s.clone()), "t", now);
        assert_eq!(app.receiver().map(Receiver::name), Some("receiver1"));
        assert_eq!(app.receiver_position(), None);
        // Esc stops a window on any receiver.
        s.receivers[1].pairing = true;
        app.on_events(&[], Some(s), "t", now);
        assert!(matches!(
            app.on_key(key(KeyCode::Esc), now),
            Some(Action::StopPairing(r)) if r.name() == "receiver1"
        ));
    }

    #[test]
    fn selection_follows_the_controller() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(
            &[],
            Some(status(vec![
                pad(1, "A", "connected"),
                pad(2, "", "connected"),
            ])),
            "t",
            now,
        );
        assert_eq!(app.selected_controller().unwrap().name, "A");
        app.on_key(key(KeyCode::Down), now);
        assert_eq!(app.selected_controller().unwrap().slot, 2);
        app.on_key(key(KeyCode::Down), now);
        assert_eq!(app.selected_controller().unwrap().slot, 2);
        // Controller 2 reconnects as object 3 with the same ID.
        let mut back = pad(3, "", "connected");
        back.id = format!("{:032x}", 2);
        app.on_events(
            &[],
            Some(status(vec![pad(1, "A", "connected"), back])),
            "t",
            now,
        );
        assert!(app.selected.as_ref().unwrap().ends_with("controller3"));
    }

    #[test]
    fn next_profile_key() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(&[], Some(status(vec![pad(1, "A", "connected")])), "t", now);
        // No profiles from this driver: a toast, no action.
        assert!(app.on_key(key(KeyCode::Char('o')), now).is_none());
        let s = app.status.as_mut().unwrap();
        let c = &mut s.receivers[0].controllers[0];
        c.profiles = vec!["Default".into(), "Racing".into()];
        c.active_profile = "Default".into();
        match app.on_key(key(KeyCode::Char('o')), now) {
            Some(Action::Profile(_, name)) => assert_eq!(name, "Racing"),
            other => panic!("{other:?}"),
        }
        let s = app.status.as_mut().unwrap();
        s.receivers[0].controllers[0].active_profile = "Racing".into();
        match app.on_key(key(KeyCode::Char('o')), now) {
            Some(Action::Profile(_, name)) => assert_eq!(name, "Default", "wraps round"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn actions_and_dialogs() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(
            &[],
            Some(status(vec![
                pad(1, "A", "connected"),
                pad(2, "", "authenticating"),
            ])),
            "t",
            now,
        );
        assert!(matches!(
            app.on_key(key(KeyCode::Char('p')), now),
            Some(Action::StartPairing(_))
        ));
        assert!(matches!(
            app.on_key(key(KeyCode::Char('r')), now),
            Some(Action::Rumble(_))
        ));
        // Trigger rumble: toggles, if the driver has it.
        assert!(app.on_key(key(KeyCode::Char('t')), now).is_none());
        for (state, on) in [("off", true), ("on", false)] {
            let s = app.status.as_mut().unwrap();
            for c in &mut s.receivers[0].controllers {
                c.trigger_rumble = state.into();
            }
            match app.on_key(key(KeyCode::Char('t')), now) {
                Some(Action::TriggerRumble(_, set)) => assert_eq!(set, on),
                other => panic!("{other:?}"),
            }
        }
        // A Chatpad: asks before on, not before off.
        assert!(app.on_key(key(KeyCode::Char('c')), now).is_none());
        assert!(app.dialog.is_none(), "a driver without it");
        let set = |app: &mut App, state: &str| {
            let s = app.status.as_mut().unwrap();
            s.receivers[0].controllers[0].chatpad = state.into();
        };
        set(&mut app, "off");
        for (answer, on) in [
            (KeyCode::Enter, false),
            (KeyCode::Char('n'), false),
            (KeyCode::Char('y'), true),
        ] {
            app.dialog = None;
            assert!(app.on_key(key(KeyCode::Char('c')), now).is_none());
            assert!(matches!(app.dialog, Some(Dialog::Chatpad { .. })));
            let action = app.on_key(key(answer), now);
            assert_eq!(matches!(action, Some(Action::Chatpad(_, true))), on);
        }
        set(&mut app, "on");
        assert!(matches!(
            app.on_key(key(KeyCode::Char('c')), now),
            Some(Action::Chatpad(_, false))
        ));
        // Rename: type, then Enter.
        assert!(app.on_key(key(KeyCode::Char('n')), now).is_none());
        app.on_key(key(KeyCode::Backspace), now);
        for c in "Desk".chars() {
            app.on_key(key(KeyCode::Char(c)), now);
        }
        match app.on_key(key(KeyCode::Enter), now) {
            Some(Action::Rename(c, name)) => assert_eq!((c.slot, name.as_str()), (1, "Desk")),
            other => panic!("{other:?}"),
        }
        // Disconnect asks once.
        assert!(app.on_key(key(KeyCode::Char('x')), now).is_none());
        assert!(matches!(app.dialog, Some(Dialog::Disconnect { .. })));
        assert!(app.on_key(key(KeyCode::Char('n')), now).is_none());
        assert!(app.dialog.is_none());
        app.on_key(key(KeyCode::Char('x')), now);
        assert!(matches!(
            app.on_key(key(KeyCode::Char('y')), now),
            Some(Action::Disconnect(_))
        ));
        // Not connected yet: no rumble, a toast instead.
        app.on_key(key(KeyCode::Down), now);
        assert!(app.on_key(key(KeyCode::Char('r')), now).is_none());
        assert!(
            app.current_toast(now)
                .unwrap()
                .text
                .contains("not connected")
        );
        // Views and quit.
        app.on_key(key(KeyCode::Char('5')), now);
        assert_eq!(app.view, View::Overview, "no fifth view");
        app.on_key(key(KeyCode::Char('4')), now);
        assert_eq!(app.view, View::Advanced);
        assert_eq!(
            app.on_key(key(KeyCode::Char('e')), now),
            Some(Action::ExportDiagnostics)
        );
        app.on_key(key(KeyCode::Char('q')), now);
        assert!(app.quit);
    }

    #[test]
    fn guide_light_and_wake() {
        let now = Instant::now();
        let mut app = App::new();
        let mut s = status(vec![pad(1, "A", "connected"), pad(2, "B", "connecting")]);
        // Interface 1.1: no Guide light yet.
        app.on_events(&[], Some(s.clone()), "t", now);
        assert!(app.on_key(key(KeyCode::Char('g')), now).is_none());
        assert!(app.current_toast(now).unwrap().text.contains("too old"));
        assert!(app.dialog.is_none());
        s.interface_version = "1.7".into();
        app.on_events(&[], Some(s.clone()), "t", now);
        // g opens the choice at the driver's connect setting; each key
        // sends one setting and the dialog stays open.
        assert!(app.on_key(key(KeyCode::Char('g')), now).is_none());
        assert!(app.on_key(key(KeyCode::Char('z')), now).is_none());
        for (code, sent) in [
            (KeyCode::Char('b'), (3, 20)),
            (KeyCode::Right, (3, 26)),
            (KeyCode::Left, (3, 20)),
            (KeyCode::Char('-'), (3, 15)),
            (KeyCode::Char('o'), (0, 0)),
        ] {
            let action = app.on_key(key(code), now).unwrap();
            let Action::GuideLight(c, set) = &action else {
                panic!("{action:?}");
            };
            assert_eq!((c.name.as_str(), set.mode_and_brightness()), ("A", sent));
            app.on_result(&action, Ok(String::new()), now);
        }
        // Brighter from off comes on steady.
        let action = app.on_key(key(KeyCode::Char('+')), now).unwrap();
        assert!(matches!(app.dialog, Some(Dialog::GuideLight { .. })));
        app.on_result(&action, Ok("done".into()), now);
        let set = app.guide_lights.shown(&s.receivers[0].controllers[0]);
        assert_eq!(set.mode_and_brightness(), (1, 20));
        // Esc closes; g opens again at the setting made here.
        assert!(app.on_key(key(KeyCode::Esc), now).is_none());
        assert!(app.dialog.is_none());
        app.on_key(key(KeyCode::Char('g')), now);
        assert!(matches!(app.dialog, Some(Dialog::GuideLight { .. })));
        app.on_key(key(KeyCode::Enter), now);
        assert!(app.dialog.is_none());
        // Not connected yet: refused.
        app.on_key(key(KeyCode::Down), now);
        assert!(app.on_key(key(KeyCode::Char('g')), now).is_none());
        assert!(
            app.current_toast(now)
                .unwrap()
                .text
                .contains("not connected")
        );
        // A reconnect is a new object: the remembered light is dropped.
        app.on_events(&[], Some(status(vec![])), "t", now);
        assert_eq!(
            app.guide_lights.shown(&s.receivers[0].controllers[0]),
            GuideLightSetting::AT_CONNECT
        );

        // Wake toggles; refused with a hint when not authorized.
        let action = app.on_key(key(KeyCode::Char('w')), now).unwrap();
        assert!(matches!(action, Action::Wake(_, false)));
        app.on_result(&action, Err(ClientError::NotAuthorized("no".into())), now);
        let toast = &app.current_toast(now).unwrap().text;
        assert!(toast.contains("sudo ruxonectl wake off"), "{toast}");
        // A second w while the first waits for polkit is not sent again,
        // even after the status changed meanwhile.
        let first = app.on_key(key(KeyCode::Char('w')), now).unwrap();
        assert!(app.begin(&first));
        let mut changed = app.status.clone().unwrap();
        changed.backend_version = "other".into();
        app.on_events(&[], Some(changed), "t", now);
        let second = app.on_key(key(KeyCode::Char('w')), now).unwrap();
        assert!(!app.begin(&second));
        app.on_result(&second, Ok(String::new()), now);
        assert!(app.pending.is_empty());
        for (wake, why) in [("unsupported", "cannot do it"), ("", "too old")] {
            let mut s = status(vec![]);
            s.controller_wake = wake.into();
            app.on_events(&[], Some(s), "t", now);
            assert!(app.on_key(key(KeyCode::Char('w')), now).is_none());
            assert!(app.current_toast(now).unwrap().text.contains(why));
        }
    }

    #[test]
    fn idle_time_is_chosen_then_sent() {
        let now = Instant::now();
        let mut app = App::new();
        let mut s = status(vec![]);
        app.on_events(&[], Some(s.clone()), "t", now);
        app.on_key(key(KeyCode::Char('s')), now);
        assert!(app.current_toast(now).unwrap().text.contains("too old"));
        assert!(app.dialog.is_none());

        s.interface_version = "1.13".into();
        s.idle_power_off = Some(15);
        app.on_events(&[], Some(s.clone()), "t", now);
        let chosen = |app: &App| match app.dialog {
            Some(Dialog::Idle { minutes, .. }) => minutes,
            ref other => panic!("{other:?}"),
        };
        // Nothing is sent while choosing, on Esc, or for the time in use.
        app.on_key(key(KeyCode::Char('s')), now);
        assert_eq!(chosen(&app), 15);
        assert!(app.on_key(key(KeyCode::Right), now).is_none());
        assert_eq!(chosen(&app), 30);
        assert!(app.on_key(key(KeyCode::Esc), now).is_none());
        assert!(app.dialog.is_none());
        app.on_key(key(KeyCode::Char('s')), now);
        assert!(app.on_key(key(KeyCode::Enter), now).is_none());
        assert!(app.dialog.is_none());

        // To both ends and no further; never is the longest.
        app.on_key(key(KeyCode::Char('s')), now);
        for _ in 0..20 {
            app.on_key(key(KeyCode::Left), now);
        }
        assert_eq!(chosen(&app), 5);
        for _ in 0..20 {
            app.on_key(key(KeyCode::Right), now);
        }
        assert_eq!(chosen(&app), 0);
        let never = app.on_key(key(KeyCode::Enter), now).unwrap();
        assert!(matches!(never, Action::IdlePowerOff(_, 0)));
        assert!(app.dialog.is_none());

        // One change at a time.
        assert!(app.begin(&never));
        app.on_key(key(KeyCode::Char('s')), now);
        assert!(app.dialog.is_none());
        assert!(app.current_toast(now).unwrap().text.contains("still being"));
        s.backend_version = "other".into();
        assert!(!app.begin(&Action::IdlePowerOff(s.clone(), 30)));
        app.on_result(&never, Err(ClientError::NotAuthorized("no".into())), now);
        let toast = &app.current_toast(now).unwrap().text;
        assert!(toast.ends_with("sudo ruxonectl idle 0"), "{toast}");
        assert!(app.pending.is_empty());

        // Fixed when the driver was started.
        s.features = Some(vec!["wake".into()]);
        app.on_events(&[], Some(s), "t", now);
        app.on_key(key(KeyCode::Char('s')), now);
        assert!(app.dialog.is_none());
        assert!(app.current_toast(now).unwrap().text.contains("fixed"));
    }

    #[test]
    fn pairing_refused_unless_ready_and_esc_stops_it() {
        let now = Instant::now();
        let mut app = App::new();
        let mut s = status(vec![]);
        s.receivers[0].state = "busy".into();
        app.on_events(&[], Some(s.clone()), "t", now);
        assert!(app.on_key(key(KeyCode::Char('p')), now).is_none());
        s.receivers[0].state = "ready".into();
        s.receivers[0].pairing = true;
        app.on_events(&[], Some(s), "t", now);
        assert!(matches!(
            app.on_key(key(KeyCode::Esc), now),
            Some(Action::StopPairing(_))
        ));
    }

    #[test]
    fn events_make_toasts_and_redacted_log() {
        let now = Instant::now();
        let mut app = App::new();
        let c = pad(1, "Lea's pad", "connected");
        app.on_events(
            &[Event::ControllerState {
                controller: c.clone(),
                previous: "authenticating".into(),
            }],
            Some(status(vec![c])),
            "10:00:00",
            now,
        );
        assert_eq!(app.current_toast(now).unwrap().text, "Lea's pad connected");
        assert!(app.current_toast(now + TOAST_FOR).is_none());
        let line = app.log.back().unwrap();
        assert_eq!(line.text, "Lea's pad connected");
        assert_eq!(line.redacted, "Xbox Series X|S controller connected");
        app.on_events(&[Event::ServiceStopped], None, "t", now);
        assert_eq!(app.link, Link::NoService);
        assert!(app.selected.is_none());
    }

    #[test]
    fn slow_connect_is_noticed() {
        let mut c = pad(1, "", "connecting");
        c.connected_since = 1_000_000;
        assert!(!App::connecting_slowly(&c, 2_000_000));
        assert!(App::connecting_slowly(&c, 11_000_000));
        c.state = "connected".into();
        assert!(!App::connecting_slowly(&c, 11_000_000));
    }

    #[test]
    fn selection_returns_to_the_chosen_controller() {
        let now = Instant::now();
        let mut app = App::new();
        let both = || {
            Some(status(vec![
                pad(1, "A", "connected"),
                pad(2, "B", "connected"),
            ]))
        };
        app.on_events(&[], both(), "t", now);
        app.on_key(key(KeyCode::Down), now);
        assert_eq!(app.selected_controller().unwrap().name, "B");
        // B turns off: A is shown meanwhile.
        app.on_events(&[], Some(status(vec![pad(1, "A", "connected")])), "t", now);
        assert_eq!(app.selected_controller().unwrap().name, "A");
        // B comes back later as a new object: selected again.
        let mut back = pad(5, "B", "connected");
        back.id = format!("{:032x}", 2);
        app.on_events(
            &[],
            Some(status(vec![pad(1, "A", "connected"), back])),
            "t",
            now,
        );
        assert_eq!(app.selected_controller().unwrap().slot, 5);
    }

    #[test]
    fn esc_without_receiver_and_dialog_guards() {
        let now = Instant::now();
        let mut app = App::new();
        app.view = View::Advanced;
        app.on_key(key(KeyCode::Esc), now);
        assert_eq!(app.view, View::Overview);
        app.on_events(&[], Some(status(vec![pad(1, "A", "connected")])), "t", now);
        // x twice does not turn it off.
        app.on_key(key(KeyCode::Char('x')), now);
        assert!(app.on_key(key(KeyCode::Char('x')), now).is_none());
        assert!(matches!(app.dialog, Some(Dialog::Disconnect { .. })));
        // The controller leaves while the dialog is open.
        app.on_events(&[], Some(status(vec![])), "t", now);
        assert!(app.on_key(key(KeyCode::Char('y')), now).is_none());
        assert!(app.current_toast(now).unwrap().text.contains("went away"));
        // The same action is not started twice while it runs.
        let a = Action::ExportDiagnostics;
        assert!(app.begin(&a));
        assert!(!app.begin(&a));
        app.on_result(&a, Ok(String::new()), now);
        assert!(app.begin(&a));
    }

    #[test]
    fn another_service_instance_ends_what_was_begun() {
        let now = Instant::now();
        let mut app = App::new();
        app.on_events(&[], Some(status(vec![tunable(1)])), "12:00:00", now);
        app.on_key(key(KeyCode::Char('2')), now);
        // One change runs, another waits.
        let a = app.on_key(key(KeyCode::Right), now).unwrap();
        assert!(app.begin(&a));
        assert!(app.on_key(key(KeyCode::Right), now).is_none());
        app.on_key(key(KeyCode::Char('x')), now);
        assert!(app.dialog.is_some());
        // The restart falls between two reads: the same path, a new owner.
        let mut s = status(vec![tunable(1)]);
        s.owner = ":1.2".into();
        s.receivers[0].controllers[0].owner = ":1.2".into();
        s.features = Some(Vec::new());
        app.on_events(&[], Some(s), "12:00:01", now);
        assert_eq!(app.dialog, None);
        app.on_result(&a, Err(ClientError::NoService), now);
        assert_eq!(app.next_change(), None);
        assert!(app.on_key(key(KeyCode::Char('y')), now).is_none());
        // The help stays open: it is about no controller.
        app.dialog = Some(Dialog::Help { scroll: 0 });
        app.set_link(Link::NoService);
        assert!(app.dialog.is_some());
    }

    #[test]
    fn undo_follows_the_setting_it_restores() {
        let now = Instant::now();
        let mut app = App::new();
        let mut s = status(vec![tunable(1)]);
        let list = features::ALL.iter().filter(|f| **f != "rumble-strength");
        s.features = Some(list.map(|f| (*f).to_owned()).collect());
        app.on_events(&[], Some(s), "12:00:00", now);
        app.on_key(key(KeyCode::Char('2')), now);
        let change = app.on_key(key(KeyCode::Right), now).unwrap();
        app.on_result(&change, Ok(String::new()), now);
        app.tune_row = TuneRow::all()
            .iter()
            .position(|r| *r == TuneRow::Setting(Setting::Rumble))
            .unwrap();
        // The strength itself cannot be changed; the deadzone can go back.
        assert!(app.on_key(key(KeyCode::Left), now).is_none());
        assert!(app.toast.take().unwrap().text.contains("rumble strength"));
        let undo = app.on_key(key(KeyCode::Char('u')), now);
        assert!(matches!(undo, Some(Action::Tune(..))), "{undo:?}");
        assert!(app.toast.is_none());
    }

    #[test]
    fn setup_opens_and_closes() {
        let mut app = App::new();
        let now = Instant::now();
        app.on_events(&[], None, "t", now);
        assert!(app.setup().is_none(), "nothing read yet");
        app.set_facts(Facts::default());
        assert!(app.setup().is_some(), "by itself");
        app.setup_overflow.set(12);
        app.on_key(key(KeyCode::PageDown), now);
        app.on_key(key(KeyCode::PageDown), now);
        assert_eq!(app.setup_scroll, 12);
        app.on_key(key(KeyCode::Up), now);
        assert_eq!(app.setup_scroll, 11);
        // The diagnostics stay in reach.
        app.on_key(key(KeyCode::Char('4')), now);
        assert!(app.setup().is_none());
        app.on_key(key(KeyCode::Char('d')), now);
        assert!(app.setup().is_some());
        app.on_key(key(KeyCode::Esc), now);
        assert!(app.setup().is_none());
        assert_eq!(app.view, View::Advanced);
        // Beside controllers only when opened, and their keys rest.
        app.on_events(
            &[],
            Some(status(vec![pad(1, "Desk", "connected")])),
            "t",
            now,
        );
        app.view = View::Overview;
        assert!(app.setup().is_none());
        app.on_key(key(KeyCode::Char('d')), now);
        assert!(app.setup().is_some());
        assert_eq!(app.on_key(key(KeyCode::Char('r')), now), None);
        app.on_key(key(KeyCode::Char('1')), now);
        assert!(app.setup().is_none());
        assert!(!app.quit);
    }

    #[test]
    fn no_profiles_without_a_list_reads_as_before() {
        let now = Instant::now();
        let mut app = App::new();
        let mut c = pad(1, "", "connected");
        c.id.clear();
        app.on_events(&[], Some(status(vec![c])), "12:00:00", now);
        app.on_key(key(KeyCode::Char('o')), now);
        let text = app.toast.take().unwrap().text;
        assert_eq!(text, "No profiles: this driver keeps no profiles");
    }
}
