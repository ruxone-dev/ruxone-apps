// SPDX-License-Identifier: GPL-2.0-or-later
//! The window: sidebar, pages, dialogs. A watcher thread follows the
//! service and bus calls run on threads of their own (polkit may take a
//! while); a 33 ms tick on the main loop takes their results, reads the input
//! test and keeps the pairing countdown going.

mod buttons;
mod controller;
mod driver_setup;
mod firmware_dialog;
mod no_controller;
mod pairing_dialog;
mod profiles;
mod receiver;
mod settings;
mod sidebar;
#[cfg(test)]
mod tests;
mod tuning;
mod widgets;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use ruxone_client::desktop::DOWNLOAD_FIRMWARE;
use ruxone_client::diagnostics;
use ruxone_client::driver_state::{DriverState, Kind};
use ruxone_client::edits::{Changes, Edits};
use ruxone_client::follow::{Update, follow};
use ruxone_client::guide::GuideLights;
use ruxone_client::input::InputTest;
use ruxone_client::installer::{InstallError, Preview, Progress};

use ruxone_client::setup::{self, Begun, Facts};
use ruxone_client::wording;
use ruxone_client::{
    Bus, Client, ClientError, Controller, Event, GuideLightSetting, Link, Receiver as Rcv, Setting,
    Status, StickPreview,
};

use self::controller::Live;
use self::pairing_dialog::{PairStep, Pairing};
use self::sidebar::Side;
use self::tuning::PreviewWidgets;
pub use self::widgets::system_accent;
use self::widgets::{find_named, focus_name, focus_on, local_time, name_rest};
use crate::deadzone::Measuring;
use crate::firmware::{Asked, Work};
use crate::install;
use crate::select::{Page, Selection};

/// Collapse to one pane below this width.
const COLLAPSE: &str = "max-width: 760sp";

const INPUT_RETRY: Duration = Duration::from_secs(3);

const LOG_LINES: usize = 500;

/// A driver service needs this long at most once the adapter is plugged in.
const STARTS_WITHIN: Duration = Duration::from_secs(5);

/// A number that did not change for this long is sent.
const RESTS: Duration = Duration::from_millis(300);

/// How long the closed window waits for changed settings to be saved.
const LAST_CHANGES: Duration = Duration::from_secs(2);

enum Msg {
    Service(Update),
    Done(Result<String, ClientError>),
    /// A `StartPairing` call for this receiver ended.
    PairingAsked(Box<Rcv>, Result<(), ClientError>),
    /// A `SetTuning` call ended: controller path, its changes.
    Tuned(String, Changes, Result<(), ClientError>),
    /// A `SetGuideLed` call ended: controller path, the light.
    Lit(String, GuideLightSetting, Result<String, ClientError>),
    /// A change of the profile ended: controller path.
    Switched(String, Result<String, ClientError>),
    /// A firmware installation ended: the receiver's name.
    Firmware(String, Result<(), ClientError>),
    /// What is installed was read again.
    Facts(Box<Facts>),
    /// Whether the root helper is there.
    Helper(bool),
    Progress(Result<Progress, InstallError>),
    /// What an installation of this driver would do.
    Preview(setup::Driver, Result<Preview, InstallError>),
    /// The helper began, or did not: a call of a button ended.
    Begun(Result<(), InstallError>),
}

/// One event log line. `redacted` leaves out names the user gave (for the
/// diagnostics export).
struct LogLine {
    time: String,
    text: String,
    redacted: String,
}

type Shown = (Option<Status>, Link, Selection, Facts, Begun, DriverState);

struct Model {
    /// What is installed on this computer.
    facts: Facts,
    begun: Begun,
    install: install::Work,
    status: Option<Status>,
    link: Link,
    selection: Selection,
    input: Option<InputTest>,
    /// The live stick preview above the tuning rows (sticks before tuning).
    preview: Option<StickPreview>,
    guide_lights: GuideLights,
    log: VecDeque<LogLine>,
    /// The last diagnostics export of this run.
    exported: Option<PathBuf>,
    caption_at: Instant,
    /// Opt-in: a text line (and screen reader announcements) reads the
    /// live input.
    describe: bool,
    caption: String,
    /// What the page was rebuilt for.
    shown: Option<Shown>,
    /// The firmware installation started here.
    firmware: Option<Work>,
    /// The page the content shows now, and whether it tells what to do.
    built: Option<(Page, bool)>,
    /// A page was shown with the state known.
    told: bool,
    drivers: DriverState,
    /// Since when no service answers although an adapter is plugged in.
    missing: Option<Instant>,
    /// That was different before in this run, so a service may be about to
    /// start; else it had its time.
    was_fine: bool,
}

/// A bus call that waits, as [`Ui::start_call`] runs it.
type Action = Box<dyn FnOnce(&Client) -> Msg + Send>;

pub struct Ui {
    window: adw::ApplicationWindow,
    split: adw::NavigationSplitView,
    /// The controllers in the sidebar, and the places below them.
    nav: Side,
    places: Side,
    /// The text of the event log while that is open.
    log_view: glib::WeakRef<gtk::Label>,
    content: adw::NavigationPage,
    holder: adw::Bin,
    toasts: adw::ToastOverlay,
    /// The named widget that had the focus last, outside of dialogs.
    place: RefCell<Option<String>>,
    client: Client,
    tx: Sender<Msg>,
    model: RefCell<Model>,
    live: RefCell<Option<Live>>,
    preview: RefCell<Option<PreviewWidgets>>,
    pairing: RefCell<Option<Pairing>>,
    /// The open measurement of the deadzones.
    measuring: RefCell<Option<Measuring>>,
    /// The open question about the firmware, and its receiver.
    firmware: RefCell<Option<(String, adw::AlertDialog)>>,
    firmware_asked: Asked,
    /// Asked for from outside (a notification), once the state is known.
    firmware_wanted: Cell<Option<Instant>>,
    /// Where diagnostics go; `None` without a home.
    exports: Option<PathBuf>,
    /// Where the system's files are: `/`, or a recorded system in tests.
    root: PathBuf,
    /// When [`Model::facts`] was read last; `None` while it is being read.
    facts_at: Cell<Option<Instant>>,
    /// Tuning changes not yet reported by the service.
    tune: RefCell<Edits>,
    /// The window was closed and saves the last changes, until then at most.
    closing: Cell<Option<Instant>>,
    /// The percentage rows on the page, to keep a range apart from its
    /// partner as either end moves.
    tune_rows: RefCell<HashMap<Setting, adw::SpinRow>>,
    /// Controllers with a percentage still moving, by path: the latest
    /// pause before it is sent (see [`Ui::tune_changed`]).
    tune_holding: RefCell<HashMap<String, u32>>,
    /// Calls that wait for a controller's settings on their way, by path
    /// (see [`Ui::change_profile`]).
    after_settings: RefCell<Vec<(String, Action)>>,
    /// Shared with each of those calls while it runs.
    after_settings_runs: Arc<()>,
    /// Numbers the pauses.
    pauses: Cell<u32>,
    /// The list of buttons is unfolded; kept across rebuilds.
    remap_open: Cell<bool>,
    /// The toast of the last call's result, and whether the call worked.
    result: RefCell<Option<(adw::Toast, bool)>>,
    /// Controllers with a Guide light still being chosen, like
    /// `tune_holding` (see [`Ui::guide_light_rows`]).
    guide_holding: RefCell<HashMap<String, u32>>,
    /// The last summary before an installation.
    #[cfg(test)]
    install_dialog: RefCell<Option<adw::AlertDialog>>,
    /// Every toast shown.
    #[cfg(test)]
    toasted: RefCell<Vec<String>>,
}

impl Ui {
    pub fn start(app: &adw::Application, session: bool) {
        // Launched again while running: show the window it already has.
        if let Some(w) = app.active_window() {
            w.present();
            return;
        }
        let bus = if session { Bus::Session } else { Bus::System };
        let client = match Client::connect(&bus) {
            Ok(c) => c,
            Err(e) => {
                let w = adw::ApplicationWindow::builder()
                    .application(app)
                    .title("ruxone Controllers")
                    .default_width(480)
                    .default_height(360)
                    .content(
                        &adw::StatusPage::builder()
                            .icon_name("dialog-error-symbolic")
                            .title("No connection")
                            .description(format!("The bus connection failed: {e}"))
                            .build(),
                    )
                    .build();
                w.present();
                return;
            }
        };
        let asked = Asked::load(Asked::directory());
        Self::open(app, client, asked, diagnostics::directory(), "/".into());
    }

    /// As [`Ui::start`], then the question about missing firmware.
    pub fn start_with_firmware(app: &adw::Application, session: bool) {
        Self::start(app, session);
        if let Some(w) = app.active_window() {
            // The window that only reports a failed connection has no such
            // action.
            let _ = WidgetExt::activate_action(&w, &format!("win.{DOWNLOAD_FIRMWARE}"), None);
        }
    }

    /// The window on `client`'s service, kept alive by its tick.
    fn open(
        app: &adw::Application,
        client: Client,
        asked: Asked,
        exports: Option<PathBuf>,
        root: PathBuf,
    ) -> Rc<Self> {
        let (tx, rx) = mpsc::channel();
        let ui = Rc::new(Self::build(app, client, tx, asked, exports, root));
        ui.connect_sidebar();
        let me = Rc::downgrade(&ui);
        ui.window.connect_focus_widget_notify(move |window| {
            let Some(ui) = me.upgrade() else { return };
            // None: only for as long as a page is being rebuilt.
            let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
                return;
            };
            if window.visible_dialog().is_none() {
                let sidebar = ui.split.sidebar();
                let in_sidebar = sidebar.is_some_and(|s| focus.is_ancestor(&s));
                let ours = focus.is_ancestor(&ui.holder) || in_sidebar;
                *ui.place.borrow_mut() = focus_name(ours.then_some(focus));
            }
        });
        // What was behind a dialog can be rebuilt while it is open; then it
        // finds nothing to give the focus back to.
        let me = Rc::downgrade(&ui);
        ui.window.connect_visible_dialog_notify(move |window| {
            let Some(ui) = me.upgrade() else { return };
            if window.visible_dialog().is_some() {
                return;
            }
            let place = ui.place.borrow().clone();
            let me = me.clone();
            glib::idle_add_local_once(move || {
                let Some(ui) = me.upgrade() else { return };
                // The page that had to wait for the dialog.
                ui.refresh();
                if let Some(place) = place
                    && ui.window.visible_dialog().is_none()
                    && focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window)).as_ref()
                        != Some(&place)
                {
                    // Not in a pane that a narrow window hides.
                    let seen = find_named(ui.split.upcast_ref(), &place);
                    if seen.is_none_or(|w| w.is_mapped()) {
                        focus_on(ui.split.upcast_ref(), &place);
                    }
                }
            });
        });
        let me = Rc::downgrade(&ui);
        let download = gtk::gio::ActionEntry::builder(DOWNLOAD_FIRMWARE)
            .activate(move |_: &adw::ApplicationWindow, _, _| {
                if let Some(ui) = me.upgrade() {
                    ui.firmware_wanted.set(Some(Instant::now()));
                }
            })
            .build();
        ui.window.add_action_entries([download]);
        let me = Rc::downgrade(&ui);
        ui.window.connect_close_request(move |_| {
            if me.upgrade().is_some_and(|ui| ui.save_and_close()) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        let updates = ui.tx.clone();
        follow(ui.client.clone(), move |u| {
            updates.send(Msg::Service(u)).is_ok()
        });
        ui.refresh();
        // Light, dark or a new system accent: draw the page again.
        let style = adw::StyleManager::default();
        let me = Rc::downgrade(&ui);
        let redraw = move || {
            if let Some(ui) = me.upgrade() {
                ui.model.borrow_mut().shown = None;
                ui.refresh();
            }
        };
        let r = redraw.clone();
        style.connect_dark_notify(move |_| r());
        for prop in ["accent-color-rgba", "system-supports-accent-colors"] {
            if style.find_property(prop).is_some() {
                let r = redraw.clone();
                style.connect_notify_local(Some(prop), move |_, _| r());
            }
        }
        ui.window.present();
        let tick = Rc::clone(&ui);
        glib::timeout_add_local(Duration::from_millis(33), move || {
            tick.tick(&rx);
            glib::ControlFlow::Continue
        });
        ui
    }

    fn build(
        app: &adw::Application,
        client: Client,
        tx: Sender<Msg>,
        asked: Asked,
        exports: Option<PathBuf>,
        root: PathBuf,
    ) -> Self {
        let (nav, places) = (Side::new(), Side::new());
        let side = adw::ToolbarView::new();
        side.add_top_bar(&adw::HeaderBar::new());
        let lists = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lists.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&nav.list)
                .build(),
        );
        lists.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        lists.append(&places.list);
        side.set_content(Some(&lists));
        let sidebar = adw::NavigationPage::new(&side, "ruxone");

        let holder = adw::Bin::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&holder));
        let main = adw::ToolbarView::new();
        main.add_top_bar(&adw::HeaderBar::new());
        main.set_content(Some(&toasts));
        let content = adw::NavigationPage::new(&main, "ruxone Controllers");

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&sidebar));
        split.set_content(Some(&content));
        split.set_min_sidebar_width(240.0);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("ruxone Controllers")
            .default_width(1000)
            .default_height(720)
            .width_request(360)
            .height_request(294)
            .content(&split)
            .build();
        if let Ok(cond) = adw::BreakpointCondition::parse(COLLAPSE) {
            let bp = adw::Breakpoint::new(cond);
            bp.add_setter(&split, "collapsed", Some(&true.to_value()));
            window.add_breakpoint(bp);
        }
        Self {
            window,
            split,
            nav,
            places,
            log_view: glib::WeakRef::new(),
            content,
            holder,
            toasts,
            place: RefCell::new(None),
            client,
            tx,
            model: RefCell::new(Model {
                facts: Facts::read(&root),
                begun: Begun::default(),
                install: install::Work::default(),
                status: None,
                link: Link::Starting,
                selection: Selection::default(),
                input: None,
                preview: None,
                guide_lights: GuideLights::default(),
                log: VecDeque::new(),
                exported: None,
                caption_at: Instant::now(),
                describe: false,
                caption: String::new(),
                shown: None,
                firmware: None,
                built: None,
                told: false,
                drivers: DriverState::of(
                    &Link::Starting,
                    None,
                    &Facts::default(),
                    &Begun::default(),
                    None,
                    true,
                ),
                missing: None,
                was_fine: false,
            }),
            live: RefCell::new(None),
            preview: RefCell::new(None),
            pairing: RefCell::new(None),
            measuring: RefCell::new(None),
            firmware: RefCell::new(None),
            firmware_asked: asked,
            firmware_wanted: Cell::new(None),
            exports,
            root,
            facts_at: Cell::new(Some(Instant::now())),
            tune: RefCell::new(Edits::default()),
            closing: Cell::new(None),
            tune_rows: RefCell::new(HashMap::new()),
            tune_holding: RefCell::new(HashMap::new()),
            after_settings: RefCell::default(),
            after_settings_runs: Arc::default(),
            pauses: Cell::new(0),
            remap_open: Cell::new(false),
            result: RefCell::new(None),
            guide_holding: RefCell::default(),
            #[cfg(test)]
            install_dialog: RefCell::new(None),
            #[cfg(test)]
            toasted: RefCell::new(Vec::new()),
        }
    }

    fn tick(self: &Rc<Self>, rx: &Receiver<Msg>) {
        let mut changed = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Service(Update::State(events, status)) => {
                    let status = status.map(|s| *s);
                    let time = local_time("%H:%M:%S");
                    for e in &events {
                        let text = wording::event_text(e);
                        if text.is_empty() {
                            continue;
                        }
                        if let Some(p) = self.pairing.borrow().as_ref() {
                            p.event(e, status.as_ref());
                        }
                        if toast_worthy(e) {
                            self.toast(&text);
                        }
                        let mut m = self.model.borrow_mut();
                        m.log.push_back(LogLine {
                            time: time.clone(),
                            text,
                            redacted: wording::event_text(&diagnostics::redact(e)),
                        });
                        while m.log.len() > LOG_LINES {
                            m.log.pop_front();
                        }
                    }
                    let m = &mut *self.model.borrow_mut();
                    m.link = Link::after_read(status.as_ref());
                    m.guide_lights.reported(m.status.as_ref(), status.as_ref());
                    m.status = status;
                    self.tune.borrow_mut().reported(m.status.as_ref());
                }
                Msg::Service(Update::Down(link)) => {
                    let m = &mut *self.model.borrow_mut();
                    m.status = None;
                    m.input = None;
                    m.preview = None;
                    m.link = link;
                    m.guide_lights.reported(None, None);
                    self.tune.borrow_mut().reported(None);
                }
                Msg::Done(result) => self.show_result(result),
                Msg::Lit(path, light, result) => {
                    let ok = result.is_ok();
                    self.model
                        .borrow_mut()
                        .guide_lights
                        .done(&path, light, ok, Instant::now());
                    self.show_result(result);
                    // One chosen meanwhile.
                    if !self.guide_holding.borrow().contains_key(&path) {
                        self.send_guide_light(&path);
                    }
                    self.run_after_settings();
                }
                Msg::Switched(path, result) => {
                    let mut edits = self.tune.borrow_mut();
                    edits.left(&path, result.is_ok(), Instant::now());
                    drop(edits);
                    self.show_result(result);
                }
                Msg::PairingAsked(r, Ok(())) => {
                    let cancelled = {
                        let p = self.pairing.borrow();
                        if let Some(p) = p.as_ref()
                            && p.step.get() == PairStep::Asked
                        {
                            p.show(PairStep::Accepted(Instant::now()));
                        }
                        p.is_none()
                    };
                    if cancelled {
                        self.call(move |cl| cl.stop_pairing(&r).map(|()| String::new()));
                    }
                }
                Msg::PairingAsked(_, Err(e)) => {
                    self.close_pairing();
                    self.toast_result(&e.to_string(), false);
                }
                Msg::Tuned(path, changes, result) => {
                    self.tune
                        .borrow_mut()
                        .done(&path, &changes, result.is_ok(), Instant::now());
                    if let Err(e) = result {
                        self.toast_result(&e.to_string(), false);
                        // The rows show the service's values again.
                        self.model.borrow_mut().shown = None;
                    }
                    // Changes made meanwhile.
                    self.send_waiting_tuning();
                    self.run_after_settings();
                }
                Msg::Firmware(receiver, result) => self.firmware_done(&receiver, result),
                Msg::Helper(there) => {
                    self.model.borrow_mut().install.available = Some(there);
                    self.model.borrow_mut().shown = None;
                    if there {
                        self.ask_progress();
                    }
                }
                Msg::Progress(answer) => self.install_progress(answer),
                Msg::Preview(driver, seen) => self.install_preview(driver, seen),
                Msg::Begun(answer) => {
                    let m = &mut *self.model.borrow_mut();
                    m.install.calling = false;
                    m.shown = None;
                    match answer {
                        Ok(()) => self.ask_progress(),
                        Err(e) => self.toast_result(&e.to_string(), false),
                    }
                }
                Msg::Facts(facts) => {
                    let m = &mut *self.model.borrow_mut();
                    m.facts = *facts;
                    m.begun.facts_read();
                    self.facts_at.set(Some(Instant::now()));
                }
            }
            changed = true;
        }
        {
            let (m, now) = (&mut *self.model.borrow_mut(), Instant::now());
            let light = m.guide_lights.expire(m.status.as_ref(), now);
            if self.tune.borrow_mut().expire(now) || light {
                m.shown = None;
                changed = true;
            }
        }
        if changed {
            self.refresh();
            self.update_log();
        }
        self.sync_input();
        self.paint_live();
        self.paint_preview();
        self.update_pairing();
        self.update_measuring();
        self.update_firmware();
        self.update_facts();
        self.update_install();
        self.finish_closing();
    }

    /// The window is being closed: send what was changed last without
    /// waiting for it to rest. True if that takes a moment; the window is
    /// hidden and goes with [`Ui::finish_closing`].
    fn save_and_close(&self) -> bool {
        self.tune_holding.borrow_mut().clear();
        self.send_waiting_tuning();
        let lights = std::mem::take(&mut *self.guide_holding.borrow_mut());
        for path in lights.keys() {
            self.send_guide_light(path);
        }
        if !self.saving() {
            return false;
        }
        self.closing.set(Some(Instant::now() + LAST_CHANGES));
        self.window.set_visible(false);
        true
    }

    /// Whether a changed setting is on its way to the driver.
    fn saving(&self) -> bool {
        self.tune.borrow().saving()
            || !self.model.borrow().guide_lights.paths().is_empty()
            || !self.after_settings.borrow().is_empty()
            || Arc::strong_count(&self.after_settings_runs) > 1
    }

    fn finish_closing(&self) {
        let Some(end) = self.closing.get() else {
            return;
        };
        if self.window.is_visible() {
            // Started again meanwhile.
            self.closing.set(None);
        } else if !self.saving() || Instant::now() >= end {
            self.closing.set(None);
            self.window.destroy();
        }
    }

    fn toast(&self, text: &str) {
        self.add_toast(text);
    }

    fn add_toast(&self, text: &str) -> adw::Toast {
        #[cfg(test)]
        self.toasted.borrow_mut().push(text.to_owned());
        // A name can hold "&" or "<", which are no markup.
        let toast = adw::Toast::builder().title(text).use_markup(false).build();
        self.toasts.add_toast(toast.clone());
        toast
    }

    /// What a call did. Toasts show one after the other, for seconds each,
    /// so this one takes the place of the last result. An error stays until
    /// it was read, unless it is the same again.
    fn toast_result(&self, text: &str, worked: bool) {
        let last = self.result.take();
        if let Some((toast, worked)) = last
            && (worked || toast.title().is_some_and(|t| t == text))
        {
            toast.dismiss();
        }
        let toast = self.add_toast(text);
        *self.result.borrow_mut() = Some((toast, worked));
    }

    /// A call ended; after a refused one the page shows the service's values
    /// again.
    fn show_result(&self, result: Result<String, ClientError>) {
        match result {
            Ok(text) if text.is_empty() => {}
            Ok(text) => self.toast_result(&text, true),
            Err(e) => {
                self.toast_result(&e.to_string(), false);
                self.model.borrow_mut().shown = None;
            }
        }
    }

    /// Run a bus call on a thread; its result comes back as a toast.
    fn call(&self, f: impl FnOnce(&Client) -> Result<String, ClientError> + Send + 'static) {
        self.start_call(|client| Msg::Done(f(client)));
    }

    /// Run a bus call on a thread, with a message of its own for the result.
    /// False (and a toast) if there is no thread for it.
    fn start_call(&self, f: impl FnOnce(&Client) -> Msg + Send + 'static) -> bool {
        let client = self.client.clone();
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("ruxone-action".into())
            .spawn(move || {
                let _ = tx.send(f(&client));
            });
        if let Err(e) = &spawned {
            self.toast(&format!("cannot start: {e}"));
        }
        spawned.is_ok()
    }

    fn selected(&self) -> Option<Controller> {
        let m = self.model.borrow();
        let Page::Controller(path) = m.selection.page() else {
            return None;
        };
        m.status.as_ref()?.controller_by_path(path).cloned()
    }

    /// Rebuild the sidebar and the page when what they show changed.
    fn refresh(self: &Rc<Self>) {
        // Behind a dialog no other page opens; that waits until it closes.
        let held = self.window.visible_dialog().is_some();
        let (gone, drivers) = {
            let m = &mut *self.model.borrow_mut();
            m.begun.follow(&m.link, m.status.as_ref(), &m.facts);
            m.follow_drivers();
            m.selection.follow(m.status.as_ref(), m.drivers.opens, held);
            let now = (
                m.status.clone(),
                m.link.clone(),
                m.selection.clone(),
                m.facts.clone(),
                m.begun.clone(),
                m.drivers.clone(),
            );
            if m.shown.as_ref() == Some(&now) {
                return;
            }
            m.shown = Some(now);
            let gone = match m.selection.page() {
                Page::Controller(path) => {
                    let s = m.status.as_ref();
                    s.and_then(|s| s.controller_by_path(path)).is_none()
                }
                _ => false,
            };
            (gone, m.drivers.clone())
        };
        self.build_nav(&drivers);
        // A controller that went away behind a dialog: nothing else to show.
        if !gone {
            self.build_page();
        }
    }

    fn build_page(self: &Rc<Self>) {
        *self.live.borrow_mut() = None;
        *self.preview.borrow_mut() = None;
        // The new page's caption starts over.
        self.model.borrow_mut().caption.clear();
        let (facts, page, status, known) = {
            let m = self.model.borrow();
            (
                m.facts.clone(),
                m.selection.page().clone(),
                m.status.clone(),
                m.drivers.kind != Kind::Connecting,
            )
        };
        let controller = match &page {
            Page::Controller(path) => status
                .as_ref()
                .and_then(|s| Some((s, s.controller_by_path(path)?))),
            _ => None,
        };
        let (title, child): (String, gtk::Widget) = match (&page, controller) {
            (_, Some((s, c))) => (wording::controller_title(c), self.controller_page(s, c)),
            (Page::Drivers, _) => ("Drivers".into(), self.drivers_page(&facts)),
            (Page::Settings, _) => ("Settings".into(), self.settings_page()),
            (Page::Controllers | Page::Controller(_), _) => {
                ("Controllers".into(), self.no_controller_page())
            }
        };
        // A narrow window shows the sidebar first, where nothing says what to
        // do about a missing driver, adapter or controller.
        let tells = known && matches!(page, Page::Drivers | Page::Controllers);
        // The same page again (a status refresh): keep focus and scroll.
        let (same, first) = {
            let on_drivers = page == Page::Drivers;
            let now = Some((page, tells));
            let mut m = self.model.borrow_mut();
            let was = std::mem::replace(&mut m.built, now);
            // Later, whoever looks at the sidebar is left there.
            let start = was.as_ref().is_none_or(|(_, told)| !told && !m.told);
            m.told |= known;
            (was == m.built, start || on_drivers)
        };
        self.content.set_title(&title);
        if tells && !same && first {
            self.split.set_show_content(true);
        }
        let kept = same
            .then(|| self.holder.child())
            .flatten()
            .and_downcast::<gtk::ScrolledWindow>()
            .and_then(|sw| sw.child())
            .and_downcast::<gtk::Viewport>();
        let Some(viewport) = kept else {
            name_rest(&child);
            let scrolled = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&child)
                .build();
            self.holder.set_child(Some(&scrolled));
            return;
        };
        // Only the contents change, so the view stays where it is. A
        // viewport scrolls to what gets focus, wanted for Tab but not here:
        // the focus may be out of view, and the new page has no layout yet.
        let focus =
            gtk::prelude::GtkWindowExt::focus(&self.window).filter(|w| w.is_ancestor(&self.holder));
        viewport.set_scroll_to_focus(false);
        // Now: what is around the focus goes with the old page.
        let name = focus_name(focus.clone());
        if focus.is_some() {
            // Or GTK looks for another place itself, later, and scrolls there.
            gtk::prelude::GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
        }
        name_rest(&child);
        viewport.set_child(Some(&child));
        if let Some(name) = name {
            focus_on(&child, &name);
        }
        viewport.set_scroll_to_focus(true);
    }

    /// The person opened `page`.
    fn open_page(self: &Rc<Self>, page: Page) {
        {
            let m = &mut *self.model.borrow_mut();
            m.selection.open(page, m.status.as_ref(), m.drivers.opens);
            // The page can be the same, now opened by the person.
            m.shown = None;
        }
        self.refresh();
        self.split.set_show_content(true);
    }

    fn opens(self: &Rc<Self>, button: &gtk::Button, page: Page) {
        let me = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.open_page(page.clone());
            }
        });
    }
}

impl Model {
    /// Read the state of the drivers off the rest.
    fn follow_drivers(&mut self) {
        let runs = self.status.as_ref().is_some_and(Status::driver_runs);
        let known = self.link.is_without_driver() || self.link == Link::Up;
        if known && !runs && !self.facts.receivers.is_empty() {
            let now = Instant::now();
            self.missing.get_or_insert(now);
        } else {
            self.missing = None;
            self.was_fine |= known;
        }
        let settled =
            !self.was_fine || self.missing.is_some_and(|at| at.elapsed() >= STARTS_WITHIN);
        self.drivers = DriverState::of(
            &self.link,
            self.status.as_ref(),
            &self.facts,
            &self.begun,
            self.install.progress(),
            settled,
        );
    }
}

/// Events that are worth a toast; the rest only goes to the log.
fn toast_worthy(e: &Event) -> bool {
    matches!(
        e,
        Event::ControllerAdded { .. }
            | Event::ControllerRemoved { .. }
            | Event::ServiceStopped
            | Event::ServiceStarted { .. }
            | Event::PadsStopped
    )
}
