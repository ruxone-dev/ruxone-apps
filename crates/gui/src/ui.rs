// SPDX-License-Identifier: GPL-2.0-or-later
//! The window: sidebar, pages, dialogs. A watcher thread follows the
//! service and bus calls run on threads of their own (polkit may take a
//! while); a 33 ms tick on the main loop takes their results, reads the input
//! test and keeps the pairing countdown going.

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
use ruxone_client::diagnostics::{self, Diagnostics};
use ruxone_client::edits::{Changes, Edits};
use ruxone_client::follow::{Update, follow};
use ruxone_client::guide::GuideLights;
use ruxone_client::input::InputTest;
use ruxone_client::installer::{self, InstallError, Phase, Preview, Progress};
use ruxone_client::pairing;
use ruxone_client::pose::Pose;
use ruxone_client::setup::{self, Begun, Facts};
use ruxone_client::wording::{self, now_us};
use ruxone_client::{
    Bus, Client, ClientError, Controller, ControllerState, DEFAULT_PROFILE, Event, GuideLight,
    GuideLightSetting, Link, LiveSource, LiveView, MAX_PROFILES, Receiver as Rcv, RestStep,
    Setting, Status, Stick, StickPreview, TuneValue, features, idle,
};

use crate::deadzone::{self, Measuring};
use crate::drawing;
use crate::firmware::{self, Asked, Work};
use crate::install::{self, Agreed};
use crate::select::{Page, Selection};

/// Collapse to one pane below this width.
const COLLAPSE: &str = "max-width: 760sp";
/// The text line under the drawing changes at most this often (four times
/// a second), so a screen reader can follow it.
const CAPTION_EVERY: Duration = Duration::from_millis(250);
/// How to pair.
const PAIR_HOW: &str =
    "Press the pair button on the controller until its Xbox button flashes fast.";
const PAIR_NOTHING: &str = "No controller found. Try again, and press the pair button until the \
     Xbox button flashes fast.";
const PAIR_FAILED: &str = "A controller was found, but it could not be authenticated. Turn it off \
     and on again, then try again.";
const PAIR_NOT_READY: &str =
    "The receiver is not ready. Check that it is plugged in, then try again.";
const PAIR_NOT_OPENED: &str = "The driver did not start pairing. Try again.";
/// The window is open this long after the driver accepted, or it failed.
const PAIR_OPENS: Duration = Duration::from_secs(5);
const INPUT_RETRY: Duration = Duration::from_secs(3);
const LOG_LINES: usize = 500;
/// How often the installed drivers are looked up while a page shows them.
const FACTS_AGAIN: Duration = Duration::from_secs(3);
/// A number that did not change for this long is sent.
const RESTS: Duration = Duration::from_millis(300);
/// How long the closed window waits for changed settings to be saved.
const LAST_CHANGES: Duration = Duration::from_secs(2);
/// A question asked for from outside waits this long for the service.
const WANTED_FOR: Duration = Duration::from_secs(30);

/// Buttons in the order the remap group shows them, with their labels.
const REMAP: &[(&str, &str)] = &[
    ("a", "A"),
    ("b", "B"),
    ("x", "X"),
    ("y", "Y"),
    ("lb", "LB"),
    ("rb", "RB"),
    ("view", "View"),
    ("menu", "Menu"),
    ("guide", "Guide"),
    ("ls", "Left stick press"),
    ("rs", "Right stick press"),
    ("share", "Share"),
    ("up", "D-pad up"),
    ("down", "D-pad down"),
    ("left", "D-pad left"),
    ("right", "D-pad right"),
    ("p1", "P1 (Elite)"),
    ("p2", "P2 (Elite)"),
    ("p3", "P3 (Elite)"),
    ("p4", "P4 (Elite)"),
];

/// The paddles in [`REMAP`]: rows only for Elite controllers.
const PADDLES: [&str; 4] = ["p1", "p2", "p3", "p4"];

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
    /// What the sidebar shows, by row index.
    nav: Vec<NavItem>,
    guide_lights: GuideLights,
    log: VecDeque<LogLine>,
    /// The last diagnostics export of this run.
    exported: Option<PathBuf>,
    caption_at: Instant,
    /// Opt-in: a text line (and screen reader announcements) reads the
    /// live input.
    describe: bool,
    caption: String,
    /// The page was rebuilt for this status and selection (Advanced looks
    /// different when it was opened than when it stands in).
    shown: Option<(Option<Status>, Link, Selection, Facts, Begun)>,
    /// The firmware installation started here.
    firmware: Option<Work>,
    /// The page the content shows now.
    built: Option<Page>,
}

/// One row of the sidebar.
#[derive(Clone, Debug, PartialEq)]
enum NavItem {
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
fn nav_heading(items: &[NavItem], at: usize) -> Option<&'static str> {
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
    fn page(&self) -> Option<Page> {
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

struct Live {
    picture: gtk::Picture,
    caption: gtk::Label,
}

/// The live stick preview on the page, and what it last drew.
struct PreviewWidgets {
    picture: gtk::Picture,
    note: gtk::Label,
    group: adw::PreferencesGroup,
    drawn: Option<(LiveView, [drawing::StickPicture; 2])>,
}

/// How far the open pairing dialog is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PairStep {
    /// The driver is asked to open its window (a password may be asked for).
    Asked,
    /// It accepted at that time, but no open window was seen yet.
    Accepted(Instant),
    Open,
    /// The window closed at that time. A controller that was let in
    /// connects within the next seconds.
    Closed(Instant),
    /// Over without a controller; the text says why.
    Ended(&'static str),
    Paired,
}

struct Pairing {
    dialog: adw::Dialog,
    text: gtk::Label,
    countdown: gtk::Label,
    bar: gtk::ProgressBar,
    note: gtk::Label,
    /// "Cancel", then "Done" or "Close".
    close: gtk::Button,
    again: gtk::Button,
    receiver: String,
    step: Cell<PairStep>,
}

impl Pairing {
    fn show(&self, step: PairStep) {
        self.step.set(step);
        let (note, close) = match step {
            PairStep::Asked | PairStep::Accepted(_) | PairStep::Open => {
                ("Waiting for a controller", "Cancel")
            }
            PairStep::Closed(_) => ("Looking for the controller…", "Cancel"),
            PairStep::Ended(_) => ("", "Close"),
            PairStep::Paired => ("", "Done"),
        };
        let waiting = matches!(
            step,
            PairStep::Asked | PairStep::Accepted(_) | PairStep::Open
        );
        if waiting {
            self.text.set_label(PAIR_HOW);
        }
        if let PairStep::Ended(why) = step {
            self.text.set_label(why);
        }
        self.note.set_label(note);
        self.note.set_visible(!note.is_empty());
        self.countdown.set_visible(waiting);
        self.bar.set_visible(waiting);
        self.close.set_label(close);
        self.again.set_visible(matches!(step, PairStep::Ended(_)));
        if matches!(step, PairStep::Ended(_) | PairStep::Paired) {
            self.text.announce(
                &self.text.label(),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    fn paired(&self, c: &Controller) {
        self.text.set_label(&format!(
            "{} is paired and ready to use.",
            wording::controller_name_or_model(c)
        ));
        self.show(PairStep::Paired);
    }

    /// What an event says about this pairing.
    fn event(&self, e: &Event, status: Option<&Status>) {
        match e {
            Event::Paired {
                receiver,
                controller,
            } if *receiver == self.receiver => self.paired(controller),
            Event::ControllerAdded { controller } | Event::ControllerState { controller, .. }
                if controller.state() == Some(ControllerState::Failed)
                    && matches!(self.step.get(), PairStep::Open | PairStep::Closed(_)) =>
            {
                let ours = status
                    .and_then(|s| s.receivers.iter().find(|r| r.name() == self.receiver))
                    .is_some_and(|r| r.controllers.iter().any(|c| c.path == controller.path));
                if ours {
                    self.show(PairStep::Ended(PAIR_FAILED));
                }
            }
            _ => {}
        }
    }
}

/// A bus call that waits, as [`Ui::start_call`] runs it.
type Action = Box<dyn FnOnce(&Client) -> Msg + Send>;

pub struct Ui {
    window: adw::ApplicationWindow,
    split: adw::NavigationSplitView,
    nav: gtk::ListBox,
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
        // Once: the rows are rebuilt, the handler looks them up by index.
        let me = Rc::downgrade(&ui);
        ui.nav.connect_row_activated(move |_, row| {
            let Some(ui) = me.upgrade() else { return };
            let Ok(at) = usize::try_from(row.index()) else {
                return;
            };
            let target = ui.model.borrow().nav.get(at).cloned();
            let Some(target) = target else { return };
            match target.page() {
                Some(page) => {
                    {
                        let m = &mut *ui.model.borrow_mut();
                        let on_setup = shows_setup(m) && *m.selection.page() != Page::Setup;
                        if page == Page::Advanced && on_setup {
                            // Setup stands in for the receiver's page, which
                            // has a button of its own there.
                        } else if page == Page::Advanced && m.selection.stands_in() {
                            // Open already: back to what there is to do.
                            m.selection.close();
                        } else {
                            m.selection.open(page, m.status.as_ref());
                        }
                        // The page can be the same, opened by the person.
                        m.shown = None;
                    }
                    ui.refresh();
                    ui.split.set_show_content(true);
                }
                None => ui.pair(),
            }
        });
        // Not a row: the keys would stop there.
        let me = Rc::downgrade(&ui);
        ui.nav.set_header_func(move |row, _| {
            let Some(ui) = me.upgrade() else { return };
            let at = usize::try_from(row.index()).ok();
            let heading = at.and_then(|at| nav_heading(&ui.model.borrow().nav, at));
            let heading = heading.map(|text| {
                gtk::Label::builder()
                    .label(text)
                    .xalign(0.0)
                    .css_classes(["heading", "dim-label", "nav-heading"])
                    .build()
            });
            row.set_header(heading.as_ref());
        });
        // Only Enter opens a page, so the keys move the focus and leave the
        // selection with the page shown.
        ui.nav
            .connect_move_cursor(|nav, step, count, extend, modify| {
                if !modify {
                    nav.stop_signal_emission_by_name("move-cursor");
                    nav.emit_move_cursor(step, count, extend, true);
                }
            });
        let me = Rc::downgrade(&ui);
        ui.nav.connect_row_selected(move |_, row| {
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
        let me = Rc::downgrade(&ui);
        ui.window.connect_focus_widget_notify(move |window| {
            let Some(ui) = me.upgrade() else { return };
            // None: only for as long as a page is being rebuilt.
            let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
                return;
            };
            if window.visible_dialog().is_none() {
                let ours = focus.is_ancestor(&ui.holder) || focus.is_ancestor(&ui.nav);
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
            let Some(place) = ui.place.borrow().clone() else {
                return;
            };
            let me = me.clone();
            glib::idle_add_local_once(move || {
                if let Some(ui) = me.upgrade()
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
        let nav = gtk::ListBox::new();
        nav.add_css_class("navigation-sidebar");
        let side = adw::ToolbarView::new();
        side.add_top_bar(&adw::HeaderBar::new());
        side.set_content(Some(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&nav)
                .build(),
        ));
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
                nav: Vec::new(),
                guide_lights: GuideLights::default(),
                log: VecDeque::new(),
                exported: None,
                caption_at: Instant::now(),
                describe: false,
                caption: String::new(),
                shown: None,
                firmware: None,
                built: None,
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

    /// Read again what is installed, while a page depends on it: the person
    /// may be installing a driver.
    fn update_facts(&self) {
        let used = {
            let m = self.model.borrow();
            m.link.is_without_driver() || *m.selection.page() == Page::Setup
        };
        if !used
            || self
                .facts_at
                .get()
                .is_none_or(|at| at.elapsed() < FACTS_AGAIN)
        {
            return;
        }
        let root = self.root.clone();
        let read = self.start_call(move |_| Msg::Facts(Box::new(Facts::read(&root))));
        self.facts_at.set((!read).then(Instant::now));
    }

    /// Follow the root helper: once at the start, then while it works.
    fn update_install(&self) {
        let (due, known) = {
            let m = self.model.borrow();
            let used = m.facts.has_installer() && !m.install.calling;
            (used && m.install.due(), m.install.available.is_some())
        };
        if !due {
            return;
        }
        if known {
            self.ask_progress();
            return;
        }
        // Until the answer.
        self.model.borrow_mut().install.available = Some(false);
        self.start_call(|cl| Msg::Helper(installer::available(cl.connection())));
    }

    fn ask_progress(&self) {
        if let Ok(mut m) = self.model.try_borrow_mut() {
            m.install.asked();
        }
        self.start_call(|cl| Msg::Progress(installer::progress(cl.connection())));
    }

    fn install_progress(&self, answer: Result<Progress, InstallError>) {
        let told;
        {
            let m = &mut *self.model.borrow_mut();
            // It ends when it is not needed; a call starts it again.
            let Ok(progress) = answer else { return };
            if m.install.progress() == Some(&progress) {
                return;
            }
            let ran = m.install.follows();
            told = m.install.told(progress);
            if ran && !m.install.follows() {
                // The steps by hand are done, or others count now.
                m.begun = Begun::default();
                m.facts = Facts::read(&self.root);
            }
            m.shown = None;
        }
        if let Some(text) = told {
            self.toast_result(&text, true);
        }
    }

    /// A button of the setup page that has the helper do something.
    fn helper_button(
        self: &Rc<Self>,
        label: &str,
        name: &str,
        call: impl Fn(&Client) -> Msg + Clone + Send + 'static,
    ) -> gtk::Button {
        let button = named(gtk::Button::with_label(label), name);
        button.set_valign(gtk::Align::Center);
        button.set_sensitive(self.model.borrow().install.free());
        let me = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(ui) = me.upgrade() else { return };
            if !ui.model.borrow().install.free() || !ui.start_call(call.clone()) {
                return;
            }
            let m = &mut *ui.model.borrow_mut();
            m.install.calling = true;
            m.shown = None;
        });
        button
    }

    fn install_button(self: &Rc<Self>, driver: setup::Driver, label: &str) -> gtk::Button {
        let name = format!("install-{}", driver.name());
        self.helper_button(label, &name, move |cl| {
            Msg::Preview(driver, installer::preview(cl.connection(), driver))
        })
    }

    fn install_preview(
        self: &Rc<Self>,
        driver: setup::Driver,
        seen: Result<Preview, InstallError>,
    ) {
        {
            let m = &mut *self.model.borrow_mut();
            m.install.calling = false;
            m.shown = None;
        }
        let seen = match seen.map(|s| s.refused.map_or(Ok(s), Err)) {
            Ok(Ok(seen)) => seen,
            Ok(Err(reason)) => return self.toast_result(reason.text(), false),
            Err(e) => return self.toast_result(&e.to_string(), false),
        };
        let me = Rc::downgrade(self);
        let removes = seen.removes.clone();
        let dialog = install::dialog(driver, &seen, move |agreed: Agreed| {
            let Some(ui) = me.upgrade() else { return };
            let removes = removes.clone();
            let started = ui.start_call(move |cl| {
                let conn = cl.connection();
                let Agreed { terms, wifi } = agreed;
                Msg::Begun(installer::install(conn, driver, terms, wifi, &removes))
            });
            let m = &mut *ui.model.borrow_mut();
            m.install.calling = started;
            m.shown = None;
        });
        dialog.present(Some(&self.window));
        #[cfg(test)]
        self.install_dialog.replace(Some(dialog));
    }

    /// How far the helper is, or what is left for the person.
    fn install_group(self: &Rc<Self>) -> Option<adw::PreferencesGroup> {
        let m = self.model.borrow();
        let p = m.install.progress()?.clone();
        let running = m.install.running();
        drop(m);
        let driver = p.driver.map_or("The driver", setup::Driver::name);
        let title = match p.phase {
            Phase::Removing => format!("Removing {driver}"),
            Phase::Failed => format!("{driver}: not finished"),
            Phase::RemoveFailed => format!("{driver}: not removed"),
            _ if running || p.phase == Phase::Continuing => format!("Installing {driver}"),
            _ => driver.to_owned(),
        };
        let g = adw::PreferencesGroup::builder().title(title).build();
        let row = text_row(p.text(), "");
        row.set_widget_name("rx-install-progress");
        row.set_title_lines(0);
        if running {
            row.set_subtitle("You can close this window. The work goes on.");
            let spinner = gtk::Spinner::builder().spinning(true).build();
            row.add_prefix(&spinner);
        } else {
            if p.phase.wants_restart() {
                let restart = self.helper_button("Restart", "install-restart", |cl| {
                    Msg::Begun(installer::restart(cl.connection()))
                });
                restart.add_css_class("suggested-action");
                row.add_suffix(&restart);
            }
            if let Some(driver) = p.driver
                && matches!(p.phase, Phase::Failed | Phase::TermsNeeded)
            {
                row.add_suffix(&self.install_button(driver, "Try again"));
            }
            let close = named(gtk::Button::with_label("Close"), "install-close");
            close.set_valign(gtk::Align::Center);
            let me = Rc::downgrade(self);
            close.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    let m = &mut *ui.model.borrow_mut();
                    m.install.dismiss();
                    m.shown = None;
                }
            });
            row.add_suffix(&close);
        }
        g.add(&row);
        Some(g)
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
        {
            let m = &mut *self.model.borrow_mut();
            m.selection.follow(m.status.as_ref());
            m.begun.follow(&m.link, m.status.as_ref(), &m.facts);
            let now = (
                m.status.clone(),
                m.link.clone(),
                m.selection.clone(),
                m.facts.clone(),
                m.begun.clone(),
            );
            if m.shown.as_ref() == Some(&now) {
                return;
            }
            m.shown = Some(now);
        }
        self.build_nav();
        self.build_page();
    }

    /// Mark the row of the page shown.
    fn select_shown(&self) {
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

    fn build_nav(&self) {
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

    fn build_page(self: &Rc<Self>) {
        *self.live.borrow_mut() = None;
        *self.preview.borrow_mut() = None;
        // The new page's caption starts over.
        self.model.borrow_mut().caption.clear();
        let (on_setup, facts, block, page, status, advanced) = {
            let m = self.model.borrow();
            (
                shows_setup(&m),
                m.facts.clone(),
                blocking(&m),
                m.selection.page().clone(),
                m.status.clone(),
                m.selection.advanced_opened(),
            )
        };
        // A blocking state replaces every page but an Advanced the person
        // opened (it says why).
        let (title, child): (String, gtk::Widget) = match (block, page, status) {
            _ if on_setup => ("Driver setup".into(), self.setup_page(&facts)),
            (Some((title, text)), page, status) if page != Page::Advanced || !advanced => {
                let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
                if let Some(command) = wording::command_in(&text) {
                    body.append(&self.command_box(command));
                }
                let receiver = status.as_ref().and_then(Status::receiver);
                if let Some((s, r)) = status.as_ref().zip(receiver)
                    && let Some(button) = self.firmware_button(s, r)
                {
                    button.add_css_class("suggested-action");
                    button.set_halign(gtk::Align::Center);
                    body.append(&button);
                }
                (
                    "ruxone Controllers".into(),
                    self.status_page(&title, &text, &body),
                )
            }
            // Nothing connected yet: how to begin, not the receiver's data.
            (_, Page::Advanced, Some(s))
                if !advanced && !s.present_receivers().iter().any(|r| r.is_ready()) =>
            {
                let state = s.receiver().map_or("No receiver", wording::receiver_title);
                let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
                let page = self.status_page(state, "This page updates by itself.", &body);
                ("ruxone Controllers".into(), page)
            }
            (_, Page::Advanced, Some(s)) if !advanced && s.offers(features::PAIRING) => {
                let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
                let pair = named(pill("Pair a controller", "suggested-action"), "pair-first");
                pair.set_halign(gtk::Align::Center);
                let me = Rc::downgrade(self);
                pair.connect_clicked(move |_| {
                    if let Some(ui) = me.upgrade() {
                        ui.pair();
                    }
                });
                body.append(&pair);
                let mut text = "Press the Xbox button on a controller that was paired before, \
                     or pair a new one."
                    .to_owned();
                // A warning here is about controllers that do not connect.
                let notes = s.present_receivers().into_iter();
                if let Some(note) = notes.filter_map(wording::receiver_note).next() {
                    text.push_str(&format!("\n\n{note}"));
                }
                let page = self.status_page("No controllers connected", &text, &body);
                ("ruxone Controllers".into(), page)
            }
            (_, Page::Controller(path), Some(s)) => match s.controller_by_path(&path) {
                Some(c) => (wording::controller_title(c), self.controller_page(&s, c)),
                None => ("Receiver".into(), self.advanced_page()),
            },
            _ => ("Receiver".into(), self.advanced_page()),
        };
        // The same page again (a status refresh): keep focus and scroll.
        let same = {
            let mut m = self.model.borrow_mut();
            let page = if on_setup {
                Page::Setup
            } else {
                m.selection.page().clone()
            };
            let page = Some(page);
            let same = m.built == page;
            m.built = page;
            same
        };
        self.content.set_title(&title);
        if on_setup && !same {
            // A narrow window shows the sidebar first, where nothing says
            // what to do.
            self.split.set_show_content(true);
        }
        // A status page scrolls by itself.
        if !child.is::<adw::Clamp>() {
            self.holder.set_child(Some(&child));
            return;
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

    /// A page with a title, what to do, `body`, and the way to the receiver's
    /// page with its diagnostics.
    fn status_page(self: &Rc<Self>, title: &str, text: &str, body: &gtk::Box) -> gtk::Widget {
        let details = named(pill("Receiver details", ""), "details");
        details.set_halign(gtk::Align::Center);
        self.opens(&details, Page::Advanced);
        body.append(&details);
        if self.model.borrow().link.is_without_driver() {
            let setup = named(pill("Driver setup", ""), "setup");
            setup.set_halign(gtk::Align::Center);
            self.opens(&setup, Page::Setup);
            body.append(&setup);
        }
        let picture = self.picture(&Pose::idle(""), 0.6);
        body.append(
            &adw::Clamp::builder()
                .maximum_size(240)
                .child(&picture)
                .build(),
        );
        adw::StatusPage::builder()
            .title(glib::markup_escape_text(title))
            .description(marked(text))
            .child(body)
            .build()
            .upcast()
    }

    fn opens(self: &Rc<Self>, button: &gtk::Button, page: Page) {
        let me = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(ui) = me.upgrade() else { return };
            {
                let m = &mut *ui.model.borrow_mut();
                m.selection.open(page.clone(), m.status.as_ref());
                // The page can be the same, now opened by the person.
                m.shown = None;
            }
            ui.refresh();
        });
    }

    /// What is installed, which driver fits, and the commands to install it.
    /// It changes nothing.
    fn setup_page(self: &Rc<Self>, facts: &Facts) -> gtk::Widget {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
        body.set_margin_top(24);
        body.set_margin_bottom(24);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let group = |title: &str, text: &str| {
            adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(title))
                .description(marked(text))
                .build()
        };
        let advice = self.model.borrow().begun.advice(facts);
        let first = group(&advice.title, &advice.text);
        if !advice.links.is_empty() {
            first.add(&links(&advice.links));
        }
        let helper = self.model.borrow().install.available == Some(true) && facts.has_installer();
        if let Some(progress) = self.install_group() {
            body.append(&progress);
        }
        body.append(&first);
        if let Some((driver, label)) = facts.offer().filter(|_| helper) {
            let button = self.install_button(driver, label);
            button.add_css_class("suggested-action");
            button.add_css_class("pill");
            button.set_halign(gtk::Align::Center);
            body.append(&button);
            if !advice.steps.is_empty() {
                body.append(&dim("Or do it by hand:"));
            }
        }
        for (at, step) in advice.steps.iter().enumerate() {
            let g = group(&format!("{}. {}", at + 1, step.title), &step.text);
            if !step.links.is_empty() {
                g.add(&links(&step.links));
            }
            if let Some(command) = &step.command {
                g.add(&self.command_card(command, &format!("copy-{at}"), &step.title));
            }
            body.append(&g);
        }
        let g = group("This computer", "");
        for (title, value) in facts.computer() {
            g.add(&text_row(title, &value));
        }
        body.append(&g);
        let g = group("Installed drivers", "");
        for (name, what, state) in facts.drivers() {
            let row = text_row(&format!("{name}: {state}"), what);
            if let Some(driver) = setup::Driver::parse(name).filter(|_| helper) {
                if facts.has(driver) {
                    let name = format!("remove-{name}");
                    row.add_suffix(&self.helper_button("Remove", &name, move |cl| {
                        Msg::Begun(installer::remove(cl.connection(), driver))
                    }));
                } else if facts.refuses(driver).is_none() {
                    row.add_suffix(&self.install_button(driver, "Install"));
                }
            }
            g.add(&row);
        }
        body.append(&g);
        let g = group("Other ways to connect a controller", "");
        for (how, driver, link) in setup::OTHERS {
            let row = text_row(how, driver);
            if let Some(link) = link {
                let button = gtk::LinkButton::with_label(link.url, link.label);
                button.set_valign(gtk::Align::Center);
                row.add_suffix(&named(button, link.label));
            }
            g.add(&row);
        }
        body.append(&g);
        let details = named(pill("Receiver details", ""), "details");
        details.set_halign(gtk::Align::Center);
        self.opens(&details, Page::Advanced);
        body.append(&details);
        page(&body)
    }

    /// Commands over the whole width, with a button that copies them all.
    fn command_card(self: &Rc<Self>, command: &str, name: &str, what: &str) -> gtk::Widget {
        let card = self.command_box(command);
        card.set_halign(gtk::Align::Fill);
        card.set_margin_top(6);
        if let Some(label) = card.first_child().and_downcast::<gtk::Label>() {
            label.set_hexpand(true);
            label.set_xalign(0.0);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
        if let Some(copy) = card.last_child() {
            copy.set_widget_name(&format!("rx-{name}"));
            copy.update_property(&[gtk::accessible::Property::Label(&format!(
                "Copy the commands of: {what}"
            ))]);
        }
        card
    }

    /// A command to run in a terminal, with a button that copies it.
    fn command_box(self: &Rc<Self>, command: &str) -> gtk::Widget {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.add_css_class("card");
        line.add_css_class("command");
        line.set_halign(gtk::Align::Center);
        line.append(
            &gtk::Label::builder()
                .label(command)
                .selectable(true)
                .wrap(true)
                // One line for the usual ones, also in a narrow window.
                .width_chars(i32::try_from(command.len().min(28)).unwrap_or(28))
                .css_classes(["monospace"])
                .build(),
        );
        let copy = named(
            gtk::Button::builder()
                .label("Copy")
                .valign(gtk::Align::Center)
                .build(),
            "copy",
        );
        let me = Rc::downgrade(self);
        let command = command.to_owned();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&command);
            if let Some(ui) = me.upgrade() {
                ui.toast_result("Command copied", true);
            }
        });
        line.append(&copy);
        line.upcast()
    }

    fn picture(&self, pose: &Pose, scale: f64) -> gtk::Picture {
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

    fn controller_page(self: &Rc<Self>, s: &Status, c: &Controller) -> gtk::Widget {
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

    /// The profile in use, and adding, renaming and removing profiles.
    fn profile_group(self: &Rc<Self>, s: &Status, c: &Controller) -> adw::PreferencesGroup {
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

    /// The live stick preview: where each stick is pushed
    /// and where games get it with the settings below. Painted each tick.
    fn preview_group(self: &Rc<Self>, s: &Status, c: &Controller) -> adw::PreferencesGroup {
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
    fn sync_preview(&self) {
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

    fn paint_preview(&self) {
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
            Page::Advanced | Page::Setup => None,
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

    fn update_measuring(&self) {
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
    fn tuning_groups(self: &Rc<Self>, s: &Status, c: &Controller) -> Vec<adw::PreferencesGroup> {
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
    fn send_waiting_tuning(&self) {
        let paths = self.tune.borrow().paths();
        for path in paths {
            if !self.tune_holding.borrow().contains_key(&path) {
                self.send_tuning(&path);
            }
        }
    }

    /// A number for a new pause.
    fn next_pause(&self) -> u32 {
        let at = self.pauses.get().wrapping_add(1);
        self.pauses.set(at);
        at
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

    /// [`Ui::start_call`] once no setting of this controller is on its way.
    fn call_after_settings(&self, path: &str, f: impl FnOnce(&Client) -> Msg + Send + 'static) {
        self.after_settings
            .borrow_mut()
            .push((path.to_owned(), Box::new(f)));
        self.run_after_settings();
    }

    fn run_after_settings(&self) {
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
    fn send_tuning(&self, path: &str) {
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
    fn send_guide_light(&self, path: &str) {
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

    /// Buttons of the active profile: each row sends a button's key.
    fn remap_group(self: &Rc<Self>, c: &Controller) -> adw::PreferencesGroup {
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

    fn advanced_page(self: &Rc<Self>) -> gtk::Widget {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 24);
        body.set_margin_top(24);
        body.set_margin_bottom(24);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let m = self.model.borrow();
        if let Some(s) = &m.status {
            if let Some(g) = self.settings_group(s) {
                body.append(&g);
            }
            for r in &s.receivers {
                let title = if s.receivers.len() > 1 {
                    format!("Receiver {}", r.name().trim_start_matches("receiver"))
                } else {
                    "Receiver".into()
                };
                let g = adw::PreferencesGroup::builder().title(&title).build();
                g.add(&copy_row(
                    "Adapter",
                    &format!("{:04x}:{:04x}", r.vendor_id, r.product_id),
                ));
                let needed = r.is_present() || !s.does_without_receiver();
                let state = if needed {
                    wording::receiver_title(r)
                } else {
                    wording::RECEIVER_NOT_NEEDED
                };
                g.add(&value_row("State", state));
                if !needed {
                    body.append(&g);
                    continue;
                }
                if let Some(help) =
                    receiver_help(s, r, m.firmware.as_ref()).or_else(|| wording::receiver_note(r))
                {
                    g.set_description(Some(&glib::markup_escape_text(&help)));
                }
                if let Some(button) = self.firmware_button(s, r) {
                    button.set_valign(gtk::Align::Center);
                    g.set_header_suffix(Some(&button));
                }
                g.add(&value_row(
                    "Channel",
                    &if r.channel == 0 {
                        "—".into()
                    } else {
                        r.channel.to_string()
                    },
                ));
                g.add(&copy_row(
                    "Firmware",
                    if r.firmware_name.is_empty() {
                        "—"
                    } else {
                        &r.firmware_name
                    },
                ));
                if r.is_ready() && s.offers(features::PAIRING) {
                    g.add(&value_row("Pairing", &wording::pairing_text(r, now_us())));
                }
                for c in &r.controllers {
                    g.add(&value_row(
                        &format!("Slot {}", c.slot),
                        &wording::controller_title(c),
                    ));
                }
                body.append(&g);
                if let Some(help) = wording::receiver_help(r)
                    && let Some(command) = wording::command_in(&help)
                {
                    body.append(&self.command_box(command));
                }
            }
            if let Some(p) = &s.pads {
                let g = adw::PreferencesGroup::builder()
                    .title("Without a receiver")
                    .build();
                for c in &s.without_receiver {
                    g.add(&value_row(
                        &format!("{}, driver {}", wording::connection(c), c.driver),
                        &wording::controller_title(c),
                    ));
                }
                g.add(&copy_row(
                    "Service",
                    &format!("{} {}", p.backend, p.backend_version),
                ));
                if p.stale {
                    g.set_description(Some(wording::PADS_STALE));
                }
                g.add(&value_row(
                    "Interface",
                    &format!("org.ruxone.Pads1 {}", p.interface_version),
                ));
                body.append(&g);
            }
            if s.driver_runs() {
                let g = adw::PreferencesGroup::builder().title("Driver").build();
                g.add(&copy_row(
                    "Name",
                    &format!("{} {}", s.backend, s.backend_version),
                ));
                g.add(&value_row(
                    "Interface",
                    &format!("org.ruxone.Manager1 {}", s.interface_version),
                ));
                body.append(&g);
            }
            if let Some(e) = &s.driver_problem {
                let g = adw::PreferencesGroup::builder()
                    .title("Driver problem")
                    .description(glib::markup_escape_text(&e.to_string()))
                    .build();
                body.append(&g);
            }
        }
        if m.link != Link::Up
            && let Some((title, text)) = blocking(&m)
        {
            let g = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(&title))
                .description(glib::markup_escape_text(&text))
                .build();
            body.append(&g);
        }
        let g = adw::PreferencesGroup::new();
        let row = adw::ActionRow::builder()
            .title("Driver setup")
            .subtitle("What is installed, and which driver fits this computer")
            .build();
        let open = named(
            gtk::Button::builder()
                .label("Open")
                .valign(gtk::Align::Center)
                .build(),
            "setup",
        );
        self.opens(&open, Page::Setup);
        row.add_suffix(&open);
        g.add(&row);
        body.append(&g);
        body.append(&self.diagnostics_group(m.exported.as_ref()));
        let g = adw::PreferencesGroup::builder().title("Event log").build();
        let log = gtk::Label::builder()
            .xalign(0.0)
            .selectable(true)
            .wrap(true)
            .css_classes(["monospace", "card", "event-log"])
            .build();
        log.set_margin_top(6);
        let text: Vec<String> = m
            .log
            .iter()
            .rev()
            .take(40)
            .map(|l| format!("{}  {}", l.time, l.text))
            .collect();
        let text = text.join("\n");
        log.set_label(if text.is_empty() {
            "Nothing yet."
        } else {
            &text
        });
        g.add(&log);
        body.append(&g);
        page(&body)
    }

    /// What applies to every controller; `None` with a driver too old for
    /// any of it.
    fn settings_group(self: &Rc<Self>, s: &Status) -> Option<adw::PreferencesGroup> {
        let g = adw::PreferencesGroup::builder()
            .title("All controllers")
            .build();
        let wake = wording::controller_wake_short(s);
        if matches!(s.controller_wake.as_str(), "on" | "off")
            && let Some(why) = wording::not_offered(s, features::WAKE)
        {
            // Fixed when the driver was started: shown, not a switch.
            let row = value_row("Guide button wakes the PC", wake.unwrap_or_default());
            row.set_subtitle(&wording::sentence(why));
            g.add(&named(row, "wake"));
        } else if let Some(wake) = wake {
            let row = adw::SwitchRow::builder()
                .title("Guide button wakes the PC")
                .subtitle(match s.controller_wake.as_str() {
                    // The switch says it.
                    "on" | "off" => "From sleep, with a paired controller",
                    _ => wake,
                })
                .active(s.controller_wake == "on")
                .sensitive(wording::no_wake_setting(s).is_none())
                .build();
            let row = named(row, "wake");
            let me = Rc::downgrade(self);
            let st = s.clone();
            row.connect_active_notify(move |r| {
                let on = r.is_active();
                if let Some(ui) = me.upgrade() {
                    let s = st.clone();
                    ui.call(move |cl| {
                        cl.set_controller_wake(&s, on)
                            .map(|()| wording::wake_set(on))
                    });
                }
            });
            g.add(&row);
        }
        if let Some(row) = self.idle_row(s) {
            g.add(&row);
        } else if wake.is_none() {
            return None;
        }
        Some(g)
    }

    /// When idle controllers are switched off; `None` with a driver too old
    /// to say.
    fn idle_row(self: &Rc<Self>, s: &Status) -> Option<adw::PreferencesRow> {
        const TITLE: &str = "Switch off idle controllers";
        let now = s.idle_power_off?;
        if let Some(why) = wording::no_idle_setting(s) {
            if now == 0 {
                return Some(off_row(TITLE, why).upcast());
            }
            // Fixed when the driver was started: shown, not a choice.
            let row = value_row(TITLE, &wording::idle_time(now));
            row.set_subtitle(&wording::sentence(why));
            return Some(named(row, "idle").upcast());
        }
        let choices = idle::choices(now);
        let labels: Vec<String> = choices.iter().map(|m| wording::idle_time(*m)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let at = choices.iter().position(|m| *m == now).unwrap_or(0);
        let row = adw::ComboRow::builder()
            .title(TITLE)
            .subtitle("Saves batteries. A change restarts the countdown")
            .model(&gtk::StringList::new(&labels))
            .selected(u32::try_from(at).unwrap_or(0))
            .build();
        let me = Rc::downgrade(self);
        let st = s.clone();
        row.connect_selected_notify(move |r| {
            let Some(ui) = me.upgrade() else { return };
            let at = usize::try_from(r.selected()).unwrap_or(usize::MAX);
            let Some(&minutes) = choices.get(at) else {
                return;
            };
            let s = st.clone();
            ui.call(move |cl| {
                cl.set_idle_power_off(&s, minutes)
                    .map(|()| wording::idle_set(minutes))
            });
        });
        Some(named(row, "idle").upcast())
    }

    /// The export for bug reports and, once there is one, where it is.
    fn diagnostics_group(self: &Rc<Self>, exported: Option<&PathBuf>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Diagnostics")
            .build();
        let button = |label: &str, name: &str, run: fn(&Rc<Self>)| {
            let b = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .build();
            let me = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(ui) = me.upgrade() {
                    run(&ui);
                }
            });
            named(b, name)
        };
        let row = adw::ActionRow::builder()
            .title("Export diagnostics")
            .subtitle(wording::DIAGNOSTICS_HELP)
            .build();
        row.add_suffix(&button("Export", "export", Self::export_diagnostics));
        group.add(&row);
        if let Some(path) = exported {
            // A path is no markup.
            let row = adw::ActionRow::builder()
                .title("Last export")
                .use_markup(false)
                .subtitle_selectable(true)
                .build();
            row.set_subtitle(&path.display().to_string());
            row.add_suffix(&button(
                "Show in folder",
                "export-folder",
                Self::show_export,
            ));
            group.add(&row);
        }
        group
    }

    fn export_diagnostics(self: &Rc<Self>) {
        match self.write_diagnostics() {
            Ok(path) => {
                self.toast_result("Diagnostics exported", true);
                let mut m = self.model.borrow_mut();
                m.exported = Some(path);
                m.shown = None;
            }
            Err(e) => self.toast_result(&format!("The export failed: {e}"), false),
        }
        self.refresh();
    }

    fn write_diagnostics(&self) -> std::io::Result<PathBuf> {
        let dir = self
            .exports
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no HOME or XDG_STATE_HOME"))?;
        let m = self.model.borrow();
        let diagnostics = Diagnostics {
            app: concat!("ruxone-controllers ", env!("CARGO_PKG_VERSION")),
            created: &local_time("%Y-%m-%dT%H:%M:%S%:z"),
            driver: match (&m.link, &m.status) {
                (Link::Up | Link::NoController, Some(s)) => Ok(s),
                // `ruxone-pads` could be read.
                (_, Some(s)) if s.driver_problem.is_some() => Ok(s),
                (link, _) => Err(link.for_export()),
            },
            events: m
                .log
                .iter()
                .map(|l| (l.time.as_str(), l.redacted.as_str()))
                .collect(),
        };
        diagnostics::write(dir, &local_time("%Y%m%d-%H%M%S"), &diagnostics)
    }

    /// The file manager at the last export.
    fn show_export(self: &Rc<Self>) {
        let Some(path) = self.model.borrow().exported.clone() else {
            return;
        };
        let me = Rc::downgrade(self);
        gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(path))).open_containing_folder(
            Some(&self.window),
            gtk::gio::Cancellable::NONE,
            move |result| {
                if let (Err(e), Some(ui)) = (result, me.upgrade()) {
                    ui.toast(&format!("The folder could not be opened: {}", e.message()));
                }
            },
        );
    }

    /// Follow the selected controller's evdev node while its page is shown.
    fn sync_input(&self) {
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

    fn paint_live(&self) {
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

    /// Why the running driver cannot pair, if so.
    fn no_pairing(&self) -> Option<&'static str> {
        let m = self.model.borrow();
        wording::not_offered(m.status.as_ref()?, features::PAIRING)
    }

    /// The receiver to pair with: the first ready one.
    fn pair_receiver(&self) -> Option<Rcv> {
        let m = self.model.borrow();
        let s = m.status.as_ref()?;
        if !s.offers(features::PAIRING) {
            return None;
        }
        s.present_receivers()
            .into_iter()
            .find(|r| r.is_ready())
            .cloned()
    }

    fn pair(self: &Rc<Self>) {
        let Some(r) = self.pair_receiver() else {
            let why = self.no_pairing().map(wording::sentence);
            self.toast(why.as_deref().unwrap_or("No receiver is ready for pairing"));
            return;
        };
        if self.pairing.borrow().is_some() {
            return;
        }
        // Also while a window is open: the driver starts its time anew, and
        // one that was just cancelled may still be closing.
        self.start_pairing(&r);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.set_margin_top(12);
        body.set_margin_bottom(24);
        body.set_margin_start(24);
        body.set_margin_end(24);
        body.append(&self.picture(&Pose::idle(""), 0.5));
        let text = gtk::Label::builder()
            .label(PAIR_HOW)
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        body.append(&text);
        let countdown = gtk::Label::builder()
            .label("…")
            .css_classes(["pair-countdown"])
            .build();
        body.append(&countdown);
        let bar = gtk::ProgressBar::new();
        body.append(&bar);
        let note = dim("");
        note.set_xalign(0.5);
        body.append(&note);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        let cancel = pill("Cancel", "");
        let again = pill("Try again", "suggested-action");
        buttons.append(&cancel);
        buttons.append(&again);
        body.append(&buttons);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&body));
        let dialog = adw::Dialog::builder()
            .title("Pair a controller")
            .content_width(380)
            .child(&view)
            .build();
        let me = Rc::downgrade(self);
        let name = r.name().to_owned();
        dialog.connect_closed(move |_| {
            let Some(ui) = me.upgrade() else { return };
            let step = ui.pairing.borrow_mut().take().map(|p| p.step.get());
            // Closing stops a window that is still open, or about to. One
            // that is only asked for is stopped when the answer comes.
            let opening = matches!(step, Some(PairStep::Accepted(_)));
            let still = ui
                .model
                .borrow()
                .status
                .as_ref()
                .and_then(|s| s.receivers.iter().find(|r| r.name() == name).cloned())
                .filter(|r| r.pairing || opening);
            if let Some(r) = still {
                ui.call(move |cl| cl.stop_pairing(&r).map(|()| String::new()));
            }
        });
        // Weak: the button is part of the dialog.
        let d = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let me = Rc::downgrade(self);
        again.connect_clicked(move |_| {
            let Some(ui) = me.upgrade() else { return };
            // The receiver this dialog is about, if it can still pair.
            let r = ui.pairing.borrow().as_ref().and_then(|p| {
                let m = ui.model.borrow();
                let mut all = m.status.as_ref()?.receivers.iter();
                all.find(|r| r.name() == p.receiver && r.is_ready())
                    .cloned()
            });
            let r = r.filter(|_| ui.no_pairing().is_none());
            if let Some(p) = ui.pairing.borrow().as_ref() {
                p.show(match &r {
                    Some(_) => PairStep::Asked,
                    None => PairStep::Ended(PAIR_NOT_READY),
                });
            }
            if let Some(r) = r {
                ui.start_pairing(&r);
            }
        });
        let pairing = Pairing {
            dialog: dialog.clone(),
            text,
            countdown,
            bar,
            note,
            close: cancel,
            again,
            receiver: r.name().to_owned(),
            step: Cell::new(PairStep::Asked),
        };
        pairing.show(PairStep::Asked);
        *self.pairing.borrow_mut() = Some(pairing);
        dialog.present(Some(&self.window));
    }

    fn start_pairing(&self, r: &Rcv) {
        let r = r.clone();
        let started = self.start_call(move |cl| {
            let result = cl.start_pairing(&r, 0);
            Msg::PairingAsked(Box::new(r), result)
        });
        if !started {
            self.close_pairing();
        }
    }

    fn close_pairing(&self) {
        // Taken first: closing runs the dialog's own handler.
        let open = self.pairing.borrow_mut().take();
        if let Some(p) = open {
            p.dialog.force_close();
        }
    }

    fn update_pairing(&self) {
        // The window went with its service, or the next driver has none.
        let over = self.model.borrow().status.is_none() || self.no_pairing().is_some();
        // Taken first: closing runs the dialog's own handler.
        let open = over.then(|| self.pairing.borrow_mut().take()).flatten();
        if let Some(p) = open {
            p.dialog.force_close();
            return;
        }
        let p = self.pairing.borrow();
        let Some(p) = p.as_ref() else { return };
        let r = self
            .model
            .borrow()
            .status
            .as_ref()
            .and_then(|s| s.receivers.iter().find(|r| r.name() == p.receiver).cloned());
        let step = p.step.get();
        // How it ended stands until "Try again".
        if matches!(step, PairStep::Ended(_) | PairStep::Paired) {
            return;
        }
        let Some(r) = r.filter(Rcv::is_ready) else {
            p.show(PairStep::Ended(PAIR_NOT_READY));
            return;
        };
        if !r.pairing {
            match step {
                PairStep::Open => p.show(PairStep::Closed(Instant::now())),
                PairStep::Accepted(at) if at.elapsed() > PAIR_OPENS => {
                    p.show(PairStep::Ended(PAIR_NOT_OPENED));
                }
                PairStep::Closed(at) => {
                    let joining = r.controllers.iter().any(|c| {
                        matches!(
                            c.state(),
                            Some(ControllerState::Connecting | ControllerState::Authenticating)
                        )
                    });
                    let wait = if joining {
                        pairing::FINISH
                    } else {
                        pairing::ASSOCIATE
                    };
                    if at.elapsed() > wait {
                        p.show(PairStep::Ended(PAIR_NOTHING));
                    }
                }
                _ => {}
            }
            return;
        }
        if step != PairStep::Open {
            p.show(PairStep::Open);
        }
        let left = wording::seconds_left(r.pairing_ends_at, now_us()).unwrap_or(0);
        let text = format!("{left} s");
        if p.countdown.label() != text {
            p.countdown.set_label(&text);
            p.countdown
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "{left} seconds left to pair"
                ))]);
            #[allow(clippy::cast_precision_loss)]
            let total = f64::from(ruxone_client::pairing_seconds(0).unwrap_or(60)).max(1.0);
            #[allow(clippy::cast_precision_loss)]
            p.bar.set_fraction((left as f64 / total).clamp(0.0, 1.0));
        }
    }

    /// "Download firmware…" for a receiver that waits for it, where the
    /// service can install it. Not while one is being installed.
    fn firmware_button(self: &Rc<Self>, s: &Status, r: &Rcv) -> Option<gtk::Button> {
        if !wording::can_install_firmware(s, r) {
            return None;
        }
        let button = named(pill("Download firmware…", ""), "firmware");
        button.set_sensitive(self.model.borrow().firmware.is_none());
        let me = Rc::downgrade(self);
        let name = r.name().to_owned();
        button.connect_clicked(move |_| {
            if let Some(ui) = me.upgrade() {
                ui.ask_firmware(&name);
            }
        });
        Some(button)
    }

    /// The receiver `name`, if it still waits for firmware that the service
    /// can install.
    fn wants_firmware(&self, name: &str) -> Option<Rcv> {
        let m = self.model.borrow();
        let s = m.status.as_ref()?;
        let r = s.receivers.iter().find(|r| r.name() == name)?;
        wording::can_install_firmware(s, r).then(|| r.clone())
    }

    fn ask_firmware(self: &Rc<Self>, receiver: &str) {
        if self.firmware.borrow().is_some() || self.wants_firmware(receiver).is_none() {
            return;
        }
        let me = Rc::downgrade(self);
        let dialog = firmware::dialog(move |accepted| {
            let Some(ui) = me.upgrade() else { return };
            // Empty when the app closed it: that is no answer.
            let Some((name, _)) = ui.firmware.borrow_mut().take() else {
                return;
            };
            if accepted.is_some() && ui.model.borrow().status.is_none() {
                // Not remembered as asked: the question comes back with the
                // service.
                ui.toast("The driver service does not answer. Nothing was downloaded.");
                return;
            }
            ui.firmware_asked.set();
            if let Some(accepted) = accepted {
                ui.install_firmware(&name, accepted);
            }
        });
        dialog.present(Some(&self.window));
        *self.firmware.borrow_mut() = Some((receiver.to_owned(), dialog));
    }

    fn install_firmware(self: &Rc<Self>, name: &str, accepted: bool) {
        let Some(r) = self.wants_firmware(name) else {
            return;
        };
        let receiver = name.to_owned();
        let started = self.start_call(move |cl| {
            let result = cl.install_firmware(&r, accepted);
            Msg::Firmware(receiver, result)
        });
        if !started {
            return;
        }
        self.set_firmware(Some(Work::started(name)));
        self.refresh();
    }

    /// Shown on the page, which is not rebuilt for it otherwise.
    fn set_firmware(&self, work: Option<Work>) {
        let mut m = self.model.borrow_mut();
        m.firmware = work;
        m.shown = None;
    }

    fn firmware_done(&self, receiver: &str, result: Result<(), ClientError>) {
        match result {
            Ok(()) => {
                self.set_firmware(Some(Work::installed(receiver)));
                self.toast("Firmware installed");
            }
            Err(e) => {
                self.set_firmware(None);
                let dialog = adw::AlertDialog::builder()
                    .heading("The firmware was not installed")
                    .body(wording::firmware_failed(&e))
                    .close_response("close")
                    .build();
                dialog.add_responses(&[("close", "Close")]);
                dialog.present(Some(&self.window));
            }
        }
    }

    /// Ask once when firmware is missing, take the question back when it is
    /// not any more, and offer the download again if the receiver did not
    /// start after an installation.
    fn update_firmware(self: &Rc<Self>) {
        // Counts once, whatever comes of it: a question may be open or a
        // download running, or the receiver has its firmware by now.
        let known = self.model.borrow().status.is_some();
        let wanted = known
            && self
                .firmware_wanted
                .take()
                .is_some_and(|at| at.elapsed() < WANTED_FOR);
        let open = self
            .firmware
            .borrow()
            .as_ref()
            .map(|(name, _)| name.clone());
        if let Some(name) = open {
            // A service that is away for a moment does not take it back.
            if known && self.wants_firmware(&name).is_none() {
                // Taken first: closing runs the dialog's own handler.
                let taken = self.firmware.borrow_mut().take();
                if let Some((_, dialog)) = taken {
                    dialog.force_close();
                }
            }
            return;
        }
        let work = self.model.borrow().firmware.clone();
        if let Some(work) = work {
            if work.over() {
                self.set_firmware(None);
                self.refresh();
            }
            return;
        }
        if self.firmware_asked.get() && !wanted {
            return;
        }
        let first = {
            let m = self.model.borrow();
            let r = m.status.as_ref().and_then(|s| {
                let waiting = |r: &&Rcv| wording::can_install_firmware(s, r);
                let waits = wanted.then(|| s.receivers.iter().find(waiting)).flatten();
                waits.or_else(|| s.receiver())
            });
            r.map(|r| r.name().to_owned())
        };
        if let Some(name) = first {
            self.ask_firmware(&name);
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

/// The setup page is open, or opens by itself ([`Begun::stands_in`]).
fn shows_setup(m: &Model) -> bool {
    let page = m.selection.page();
    let opened_advanced = *page == Page::Advanced && m.selection.advanced_opened();
    // The service may start in the middle of an installation, and how it ended
    // is told here until it is closed. A controller that works comes first.
    let working = m.install.progress().is_some()
        && (m.link.is_without_driver() || !matches!(page, Page::Controller(_)));
    *page == Page::Setup || ((m.begun.stands_in(&m.link) || working) && !opened_advanced)
}

/// Text as markup, with what stands in backticks as code.
fn marked(text: &str) -> String {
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

/// Links in a line that wraps.
fn links(links: &[setup::Link]) -> gtk::Label {
    let all: Vec<String> = links
        .iter()
        .map(|l| {
            let (url, label) = (
                glib::markup_escape_text(l.url),
                glib::markup_escape_text(l.label),
            );
            format!("<a href=\"{url}\">{label}</a>")
        })
        .collect();
    gtk::Label::builder()
        .label(all.join("  ·  "))
        .use_markup(true)
        .wrap(true)
        .xalign(0.0)
        .build()
}

/// A row with a longer value below its title.
fn text_row(title: &str, value: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(value)
        .subtitle_selectable(true)
        .build()
}

/// Title and text of a state that blocks the controller pages.
fn blocking(m: &Model) -> Option<(String, String)> {
    if let Some(problem) = m.link.problem() {
        return Some(problem);
    }
    let s = m.status.as_ref()?;
    // It can be used, whatever the receiver does.
    if !s.without_receiver.is_empty() {
        return None;
    }
    let Some(r) = s.receiver() else {
        return Some((
            "No receiver reported".into(),
            "The driver service runs but reports no receiver.".into(),
        ));
    };
    let help = receiver_help(s, r, m.firmware.as_ref())?;
    Some((wording::receiver_title(r).to_owned(), help))
}

/// What to do about the receiver's state; here the app can do more about
/// missing firmware than the shared text says.
fn receiver_help(s: &Status, r: &Rcv, work: Option<&Work>) -> Option<String> {
    if !wording::can_install_firmware(s, r) {
        return wording::receiver_help(r);
    }
    let work = work.filter(|w| w.receiver == r.name());
    Some(work.map_or_else(|| wording::firmware_offer(r), |w| w.text().to_owned()))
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

fn set_drawing(p: &gtk::Picture, pose: &Pose, scale: f64) {
    let mut palette = if adw::StyleManager::default().is_dark() {
        drawing::dark()
    } else {
        drawing::light()
    };
    if let Some(accent) = system_accent() {
        palette = palette.with_accent(&accent, adw::StyleManager::default().is_dark());
    }
    let svg = drawing::svg(pose, &palette, scale);
    if let Ok(t) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
        p.set_paintable(Some(&t));
    }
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
fn focus_name(w: Option<gtk::Widget>) -> Option<String> {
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

fn find_named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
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
fn focus_on(root: &gtk::Widget, name: &str) {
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
fn name_rest(root: &gtk::Widget) {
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

fn named<W: IsA<gtk::Widget>>(w: W, name: &str) -> W {
    w.set_widget_name(&format!("rx-{name}"));
    w
}

/// Battery as four segments; `None` when unknown. For the eye only, see
/// [`two_lines`].
fn battery_bar(level: &str) -> Option<gtk::LevelBar> {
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
fn two_lines(title: &str, sub: &str, suffix: Option<&gtk::Widget>) -> gtk::Widget {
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
fn place(child: &gtk::Box, alone: Option<&str>) -> gtk::FlowBoxChild {
    let place = gtk::FlowBoxChild::builder()
        .focusable(alone.is_some())
        .child(child)
        .build();
    if let Some(name) = alone {
        place.update_property(&[gtk::accessible::Property::Label(name)]);
    }
    place
}

fn dim(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build()
}

fn pill(label: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().label(label).build();
    b.add_css_class("pill");
    if !class.is_empty() {
        b.add_css_class(class);
    }
    b
}

fn value_row(title: &str, value: &str) -> adw::ActionRow {
    value_row_with(title, value, false)
}

/// A value to select and copy, for a report. Tab stops at it once more.
fn copy_row(title: &str, value: &str) -> adw::ActionRow {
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
fn off_row(title: &str, why: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(wording::sentence(why))
        .sensitive(false)
        .build()
}

/// A page's contents; [`Ui::build_page`] puts them in a scrolled window.
fn page(body: &gtk::Box) -> gtk::Widget {
    adw::Clamp::builder()
        .maximum_size(860)
        .child(body)
        .build()
        .upcast()
}

/// The local time now in a `GDateTime` format.
fn local_time(format: &str) -> String {
    glib::DateTime::now_local()
        .and_then(|t| t.format(format))
        .map(String::from)
        .unwrap_or_default()
}

/// The window itself against services on a private bus. Needs a display
/// (`xvfb-run -a cargo test`); skipped without one, unless
/// `RUXONE_REQUIRE_DISPLAY` is set.
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use ruxone_client::{PreviewState, ReceiverState};
    use ruxone_fake_service::{
        Behaviour, CallLog, FakeInstaller, FakeService, FixedService, Installer, Kernel, Sticks,
        TestBus, Versions, scenario,
    };

    use super::*;

    const WAIT: Duration = Duration::from_secs(10);
    const IDLE: &str = "Switch off idle controllers";

    fn turn(what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < WAIT, "timed out waiting for {what}");
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Run the main loop for a while: what the app does on its own.
    fn rest(time: Duration) {
        let start = Instant::now();
        turn("time to pass", || start.elapsed() >= time);
    }

    /// As at a first start, or as after the question was answered.
    fn asked(before: bool) -> Asked {
        let name = format!("ruxone-gui-asked-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let asked = Asked::load(dir);
        if before {
            asked.set();
        }
        asked
    }

    /// A system that has ruxone-us.
    fn installed() -> PathBuf {
        let root = std::env::temp_dir().join(format!("ruxone-gui-root-{}", std::process::id()));
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
        root
    }

    fn exports() -> PathBuf {
        std::env::temp_dir().join(format!("ruxone-gui-exports-{}", std::process::id()))
    }

    fn all(root: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
        found.push(root.clone());
        let mut child = root.first_child();
        while let Some(c) = child {
            all(&c, found);
            child = c.next_sibling();
        }
    }

    impl Ui {
        fn open_for_test(app: &adw::Application, bus: &TestBus, controllers: usize) -> Rc<Self> {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            let ui = Self::open(app, client, asked(true), Some(exports()), installed());
            turn("the controllers", || {
                let m = ui.model.borrow();
                m.status
                    .as_ref()
                    .is_some_and(|s| s.controllers().count() == controllers)
                    && m.preview
                        .as_ref()
                        .is_some_and(|p| p.state() != PreviewState::Starting)
            });
            ui
        }

        fn widgets(&self) -> Vec<gtk::Widget> {
            let mut found = Vec::new();
            all(self.window.upcast_ref(), &mut found);
            found
        }

        fn row(&self, title: &str) -> adw::ActionRow {
            self.widgets()
                .into_iter()
                .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
                .find(|r| r.title() == title)
                .unwrap_or_else(|| panic!("no row {title}"))
        }

        fn button(&self, label: &str) -> gtk::Button {
            self.widgets()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Button>().ok())
                .find(|b| b.label().is_some_and(|l| l == label))
                .unwrap_or_else(|| panic!("no button {label}"))
        }

        /// The texts on the page and in the sidebar.
        fn says(&self, text: &str) -> bool {
            self.widgets()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Label>().ok())
                .any(|l| l.is_visible() && l.label().contains(text))
        }

        fn open_page(self: &Rc<Self>, page: Page) {
            {
                let m = &mut *self.model.borrow_mut();
                m.selection.open(page, m.status.as_ref());
            }
            self.refresh();
        }
    }

    fn reduced_driver(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let initial = scenario("two-pads").unwrap();
        let _svc = FakeService::start_kernel(
            Some(&bus.address),
            initial,
            Behaviour::default(),
            Kernel::reduced(),
        )
        .unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        rest(Duration::from_millis(500));
        // Greyed, each with its reason.
        for (title, why) in [
            ("Battery", "This driver does not report the battery"),
            ("Guide light", "This driver cannot set the Guide light"),
            (
                "Trigger rumble in games",
                "This driver cannot play a game's rumble on the triggers",
            ),
            ("Chatpad may type", "This driver cannot let a Chatpad type"),
            ("Profile", "This driver keeps no profiles"),
            ("Button remapping", "This driver cannot remap buttons"),
        ] {
            let row = ui.row(title);
            assert!(!row.is_sensitive(), "{title}");
            assert_eq!(row.subtitle().unwrap_or_default(), why);
        }
        assert!(!ui.row("Rumble strength").is_sensitive());
        assert!(ui.says("Cannot tune: this driver keeps no tuning."));
        assert!(!ui.button("Turn off").is_sensitive());
        assert!(ui.says("This driver cannot turn controllers off."));
        // What it has can be used.
        assert!(ui.button("Test rumble").is_sensitive());
        assert!(ui.button("Rename…").is_sensitive());
        ui.open_page(Page::Advanced);
        rest(Duration::from_millis(100));
        assert!(!ui.row("Guide button wakes the PC").is_sensitive());
        let idle = ui.row(IDLE);
        assert!(!idle.is_sensitive());
        assert_eq!(
            idle.subtitle().unwrap_or_default(),
            "This driver does not switch idle controllers off, or was started that way"
        );
        assert_eq!(log.calls(), [], "looking calls nothing");
        assert_eq!(*ui.toasted.borrow(), [""; 0], "no toast at start");

        let first = {
            let m = ui.model.borrow();
            let s = m.status.as_ref().unwrap();
            Page::Controller(s.controllers().next().unwrap().path.clone())
        };
        ui.open_page(first);
        ui.button("Test rumble").emit_clicked();
        turn("the rumble's toast", || !ui.toasted.borrow().is_empty());
        assert!(ui.toasted.borrow()[0].starts_with("Rumbling"));
        assert!(log.called("TestRumble"));
        // It has no light to blink, so Identify only rumbles.
        ui.button("Identify").emit_clicked();
        turn("Identify's toast", || ui.toasted.borrow().len() > 1);
        assert!(ui.toasted.borrow()[1].ends_with(" rumbles now"));
        assert!(log.called("Identify"));
        assert_eq!(log.refused(), []);
        ui.window.close();
    }

    /// Without any driver service, then with one beside it.
    fn on_a_cable(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let address = Some(bus.address.as_str());
        let cable = ruxone_fake_service::cable();
        let pads = FakeService::start_pads(address, cable, Behaviour::default()).unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        rest(Duration::from_millis(300));
        assert!(ui.says(wording::RECEIVER_NOT_NEEDED));
        assert!(!ui.says("not running") && !ui.says("No receiver"));
        let headings = || {
            let rows = (0..).map_while(|at| ui.nav.row_at_index(at));
            rows.filter_map(|row| Some(row.header()?.downcast::<gtk::Label>().ok()?.label()))
                .collect::<Vec<_>>()
        };
        assert_eq!(headings(), ["Cable"]);
        assert!(!ui.button("Turn off").is_sensitive());
        assert!(ui.button("Rename…").is_sensitive());
        assert!(ui.says("it reconnects once"));
        assert!(ui.row("Rumble strength").is_sensitive());
        // The second one is only listed.
        let second = {
            let m = ui.model.borrow();
            m.status.as_ref().unwrap().without_receiver[1].path.clone()
        };
        ui.open_page(Page::Controller(second.clone()));
        assert!(!ui.row("Rumble strength").is_sensitive());
        assert!(ui.says("cannot be tuned on a cable yet"));
        // A driver comes and goes: the page stays.
        let initial = scenario("two-pads").unwrap();
        let driver = FakeService::start(address, initial, Behaviour::default()).unwrap();
        let count = || {
            let m = ui.model.borrow();
            m.status.as_ref().map_or(0, |s| s.controllers().count())
        };
        turn("all four", || count() == 4);
        assert_eq!(headings(), ["Controllers", "Cable"]);
        assert_eq!(
            *ui.model.borrow().selection.page(),
            Page::Controller(second)
        );
        // Its receiver is unplugged: nothing asks for it.
        driver.update(|s| {
            s.controllers.clear();
            s.receiver.state = ReceiverState::Absent;
        });
        turn("the receiver to go", || count() == 2);
        ui.open_page(Page::Advanced);
        assert!(!ui.says("No receiver") && !ui.says("Plug in"));
        drop(driver);
        turn("the driver to go", || {
            let m = ui.model.borrow();
            m.status.as_ref().is_some_and(|s| !s.driver_runs())
        });
        assert!(!ui.says("not running"));
        ui.open_page(Page::Advanced);
        assert!(ui.says("Without a receiver") && ui.says("xpad"));
        // Nothing is left: what to do, for the cable first.
        pads.update(|s| s.controllers.clear());
        turn("nobody", || count() == 0);
        ui.model.borrow_mut().selection.close();
        ui.refresh();
        assert!(ui.says("No controller connected"));
        assert_eq!(headings(), ["Controllers"]);
        assert!(log.refused().is_empty(), "{:?}", log.refused());
        ui.window.close();
    }

    fn driver_without_features(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let initial = scenario("two-pads").unwrap();
        let _svc = FakeService::start_kernel(
            Some(&bus.address),
            initial,
            Behaviour::default(),
            Kernel::new("ruxone_c", &[]),
        )
        .unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        rest(Duration::from_millis(300));
        for label in ["Identify", "Test rumble", "Rename…", "Turn off"] {
            assert!(!ui.button(label).is_sensitive(), "{label}");
        }
        assert!(ui.says("This driver cannot pair controllers"));
        // Tab goes round, although nothing beside the drawing can be used.
        let stops: Vec<_> = (0..24)
            .map(|_| {
                ui.window.child_focus(gtk::DirectionType::TabForward);
                gtk::prelude::GtkWindowExt::focus(&ui.window)
            })
            .collect();
        assert_eq!(stops.iter().flatten().count(), 24);
        assert!(stops.windows(2).all(|two| two[0] != two[1]));
        assert!(stops[..12].contains(&stops[23]), "back to the start");
        let last = ui.model.borrow().nav.len() - 1;
        let pair = ui.nav.row_at_index(i32::try_from(last).unwrap()).unwrap();
        assert!(!pair.is_sensitive());
        assert_eq!(log.calls(), []);
        assert_eq!(*ui.toasted.borrow(), [""; 0]);
        ui.window.close();
    }

    /// A preview without tuning, as a driver without serials has it.
    fn driver_without_serials(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = FakeService::start_kernel(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
            Kernel::new("ruxone", &["input", "rumble-strength", "trigger-rumble"]),
        )
        .unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        rest(Duration::from_millis(300));
        assert!(
            ui.widgets()
                .iter()
                .any(|w| w.widget_name() == "rx-tune-preview")
        );
        assert!(!ui.row("Trigger rumble in games").is_sensitive());
        assert!(!ui.row("Rumble strength").is_sensitive());
        assert!(log.calls().iter().all(|c| c.method == "PreviewInput"));
        assert!(log.called("PreviewInput"));
        assert_eq!(log.refused(), []);
        assert_eq!(*ui.toasted.borrow(), [""; 0]);
        ui.window.close();
    }

    /// The pairing dialog is open when a driver without pairing takes over.
    fn pairing_ends_with_its_service(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let address = Some(bus.address.as_str());
        let pads = || scenario("two-pads").unwrap();
        let first = FakeService::start(address, pads(), Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.pair();
        turn("the pairing window", || {
            let m = ui.model.borrow();
            let r = m.status.as_ref().and_then(Status::receiver);
            r.is_some_and(|r| r.pairing)
        });
        let restart = ui.button("Try again");
        let log = CallLog::start(&bus.address).unwrap();
        drop(first);
        let ruxone_c = Kernel::new("ruxone_c", &[]);
        let _next =
            FakeService::start_kernel(address, pads(), Behaviour::default(), ruxone_c).unwrap();
        turn("the next service", || {
            let m = ui.model.borrow();
            m.status.as_ref().is_some_and(|s| s.backend == "ruxone_c")
        });
        turn("the dialog to close", || ui.pairing.borrow().is_none());
        restart.emit_clicked();
        rest(Duration::from_millis(200));
        // The preview may still say goodbye to the service that left.
        let mut calls = log.calls();
        calls.retain(|c| c.method != "PreviewInput");
        assert_eq!(calls, []);
        ui.window.close();
    }

    /// From the first page to a paired controller, and a window in which
    /// nothing came.
    fn pairing_says_how_it_ended(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let behaviour = Behaviour {
            pair_after: Some(Duration::from_millis(300)),
            step: Duration::from_millis(100),
            ..Behaviour::default()
        };
        let ready = scenario("ready").unwrap();
        let svc = FakeService::start(Some(&bus.address), ready, behaviour).unwrap();
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let ui = Ui::open(app, client, asked(true), None, installed());
        turn("the first page", || ui.says("No controllers connected"));
        assert!(!ui.says("Channel"), "no receiver data at first");
        ui.widgets()
            .into_iter()
            .find(|w| w.widget_name() == "rx-pair-first")
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .unwrap()
            .emit_clicked();
        let step = || ui.pairing.borrow().as_ref().map(|p| p.step.get());
        turn("the controller", || step() == Some(PairStep::Paired));
        assert!(ui.says("Xbox Series X|S controller is paired and ready to use."));
        ui.button("Done").emit_clicked();
        turn("the dialog to close", || step().is_none());

        // Closed without a controller, longer ago than one needs.
        ui.pair();
        turn("the window", || step() == Some(PairStep::Open));
        let long_ago = Instant::now().checked_sub(pairing::FINISH * 2).unwrap();
        turn("the window to close", || {
            let m = ui.model.borrow();
            let r = m.status.as_ref().and_then(Status::receiver);
            r.is_some_and(|r| !r.pairing)
        });
        let p = || ui.pairing.borrow();
        p().as_ref().unwrap().show(PairStep::Closed(long_ago));
        turn("the end", || step() == Some(PairStep::Ended(PAIR_NOTHING)));
        assert!(ui.says("No controller found."));
        assert!(ui.button("Try again").is_visible());

        // It came after all, and that counts.
        turn("the late controller", || step() == Some(PairStep::Paired));
        drop(svc);
        turn("the dialog to go with its service", || step().is_none());

        // The receiver is unplugged meanwhile. "Try again" says so too.
        let ready = scenario("ready").unwrap();
        let svc = FakeService::start(Some(&bus.address), ready, Behaviour::default()).unwrap();
        turn("the next service", || ui.says("No controllers connected"));
        ui.pair();
        turn("the next window", || step() == Some(PairStep::Open));
        svc.update(|s| s.receiver.state = ReceiverState::Absent);
        let ended = Some(PairStep::Ended(PAIR_NOT_READY));
        turn("the end", || step() == ended);
        ui.button("Try again").emit_clicked();
        assert_eq!(step(), ended);
        ui.button("Close").emit_clicked();
        turn("the dialog to close", || step().is_none());

        // While it starts there is nothing to press.
        svc.update(|s| s.receiver.state = ReceiverState::Starting);
        turn("the start", || ui.says("This page updates by itself."));
        assert!(ui.says("Receiver starting") && !ui.says("No controllers connected"));
        // A warning about controllers that do not connect belongs here.
        svc.update(|s| {
            s.receiver.state = ReceiverState::Ready;
            s.receiver.detail = "no beacons counted".into();
        });
        turn("the warning", || ui.says("No beacons counted."));
        assert!(ui.says("No controllers connected"));

        // To the receiver's data and back, until a controller comes.
        ui.button("Receiver details").emit_clicked();
        turn("the data", || ui.says("Channel"));
        ui.nav.row_at_index(0).unwrap().emit_activate();
        turn("the way back", || ui.says("No controllers connected"));
        ui.window.close();
    }

    /// What is typed after "Rename…" is the name, and Enter saves it.
    fn rename_starts_in_the_field(app: &adw::Application) {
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
        let selected = || ui.nav.selected_row().map(|r| r.index());
        let shown = selected();
        ui.nav.select_row(ui.nav.row_at_index(0).as_ref());
        assert_ne!(selected(), shown);
        turn("the page's row", || selected() == shown);
        ui.window.close();
    }

    /// A row stays while what it says does, the keys only move the focus, and
    /// the focus comes back from the pairing dialog, which changes rows.
    fn the_sidebar_keeps_its_rows(app: &adw::Application) {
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

    /// Profiles are added, renamed and removed.
    fn profiles_are_managed(app: &adw::Application) {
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

    /// Another driver has the receiver: the command can be copied.
    fn busy_receiver_shows_the_command(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let busy = scenario("busy").unwrap();
        let _svc = FakeService::start(Some(&bus.address), busy, Behaviour::default()).unwrap();
        let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
        let ui = Ui::open(app, client, asked(true), None, installed());
        turn("the state", || ui.says("Receiver used by another driver"));
        ui.button("Copy").emit_clicked();
        assert_eq!(ui.toasted.borrow().last().unwrap(), "Command copied");
        ui.button("Receiver details").emit_clicked();
        turn("the receiver's page", || ui.says("Event log"));
        ui.window.close();
    }

    /// 1.9 has no list: every row is there and works as before.
    fn older_service(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = FixedService::older(&bus.address).unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 1);
        rest(Duration::from_millis(300));
        for title in [
            "Guide light",
            "Trigger rumble in games",
            "Profile",
            "Rumble strength",
        ] {
            assert!(ui.row(title).is_sensitive(), "{title}");
        }
        for label in ["Test rumble", "Rename…", "Turn off"] {
            assert!(ui.button(label).is_sensitive(), "{label}");
        }
        // Identify came later. It says so, and Tab passes it both ways.
        assert!(!ui.button("Identify").is_sensitive());
        assert!(ui.says("Identify: this driver is too old for it."));
        let tab = |direction| {
            ui.window.child_focus(direction);
            gtk::prelude::GtkWindowExt::focus(&ui.window)
        };
        let rumble = ui.button("Test rumble");
        assert!(rumble.grab_focus());
        for label in ["Rename…", "Turn off"] {
            let next = tab(gtk::DirectionType::TabForward);
            assert_eq!(next, Some(ui.button(label).upcast()), "{label}");
        }
        let below = tab(gtk::DirectionType::TabForward);
        assert!(below.is_some_and(|w| w != ui.button("Turn off")));
        assert!(rumble.grab_focus());
        let above = tab(gtk::DirectionType::TabBackward);
        assert!(above.is_some_and(|w| w != rumble));
        assert!(ui.says("What each button sends in profile Default"));
        // Of the settings only the profile button, the strength of the two
        // curves and the swapped sticks came later.
        assert!(!ui.row("Next profile with Guide and").is_sensitive());
        assert!(!ui.row("Curve strength").is_sensitive());
        assert!(!ui.row("Swap sticks").is_sensitive());
        let missing = ui.widgets().into_iter().filter_map(|w| {
            let label = w.downcast::<gtk::Label>().ok()?.label();
            label.contains("This driver").then_some(label)
        });
        assert_eq!(
            missing.collect::<Vec<_>>(),
            ["This driver is too old for it"; 4]
        );
        assert!(log.called("PreviewInput"), "the preview is asked for");
        assert_eq!(log.refused(), []);
        assert_eq!(*ui.toasted.borrow(), [""; 0]);
        ui.open_page(Page::Advanced);
        let wake = ui.row("Guide button wakes the PC");
        assert!(wake.is_sensitive() && wake.is::<adw::SwitchRow>());
        assert!(!ui.says(IDLE), "too old to say");

        // The same service with a list that lacks only these three.
        let page = {
            let m = &mut *ui.model.borrow_mut();
            let s = m.status.as_mut().unwrap();
            let lacks = [features::WAKE, features::RUMBLE_STRENGTH, features::SERIAL];
            let list = features::ALL.iter().filter(|f| !lacks.contains(f));
            s.features = Some(list.map(|f| (*f).to_owned()).collect());
            Page::Controller(s.controllers().next().unwrap().path.clone())
        };
        ui.refresh();
        let wake = ui.row("Guide button wakes the PC");
        assert!(!wake.is::<adw::SwitchRow>(), "shown, not a switch");
        assert!(ui.says("On (Guide button)") && ui.says("fixed when the driver was started"));
        ui.open_page(page);
        let trigger = ui.row("Trigger rumble in games");
        assert!(!trigger.is_sensitive());
        assert!(trigger.subtitle().unwrap().contains("serial numbers"));
        assert!(ui.row("Guide light").is_sensitive());
        // A listed preview has its place without tuning or an input device.
        {
            let m = &mut *ui.model.borrow_mut();
            let s = m.status.as_mut().unwrap();
            s.receivers[0].controllers[0].tuning = ruxone_client::Tuning::default();
        }
        ui.refresh();
        assert!(
            ui.widgets()
                .iter()
                .any(|w| w.widget_name() == "rx-tune-preview")
        );
        ui.window.close();
    }

    /// A receiver that is ready can still carry a warning. It is shown and
    /// blocks nothing.
    fn ready_with_a_warning(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let mut initial = scenario("two-pads").unwrap();
        initial.receiver.detail = "the radio seems to send no beacons; if no controller \
             connects, unplug the receiver and plug it in again"
            .into();
        let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        assert!(ui.button("Test rumble").is_sensitive());
        ui.open_page(Page::Advanced);
        let warning = "The radio seems to send no beacons;";
        turn("the warning", || ui.says(warning));
        ui.row("Channel");
        svc.update(|s| s.receiver.detail.clear());
        turn("the warning to go", || !ui.says(warning));
        ui.window.close();
    }

    /// On only after a question, off at once.
    fn chatpad_asks_before_it_types(app: &adw::Application) {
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

    /// The service may still authenticate a controller that is in use.
    fn encryption_can_come_later(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let mut initial = scenario("two-pads").unwrap();
        initial.controllers[0].authenticated = false;
        let svc = FakeService::start(Some(&bus.address), initial, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        turn("the note", || ui.says("the link is not encrypted"));
        svc.update(|s| s.controllers[0].authenticated = true);
        turn("the note to go", || !ui.says("the link is not encrypted"));
        ui.window.close();
    }

    fn deadzones_are_measured(app: &adw::Application) {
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

    fn versions_are_shown(app: &adw::Application) {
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

    fn idle_time(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let start = |idle_fixed| {
            let behaviour = Behaviour {
                idle_fixed,
                ..Behaviour::default()
            };
            let pads = scenario("two-pads").unwrap();
            FakeService::start(Some(&bus.address), pads, behaviour).unwrap()
        };
        let svc = start(None);
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.open_page(Page::Advanced);
        let choice = || ui.row(IDLE).downcast::<adw::ComboRow>().unwrap();
        let shown = || {
            let item = choice().selected_item().unwrap();
            item.downcast::<gtk::StringObject>().unwrap().string()
        };
        let reported = |minutes| {
            turn("the idle time", || {
                let m = ui.model.borrow();
                let s = m.status.as_ref();
                s.is_some_and(|s| s.idle_power_off == Some(minutes))
            });
        };
        assert_eq!(shown(), "After 15 min");
        assert!(!log.called("SetIdlePowerOff"), "looking changes nothing");
        choice().set_selected(4);
        reported(60);
        assert_eq!(shown(), "After 1 h");
        turn("the toast", || !ui.toasted.borrow().is_empty());
        assert_eq!(
            *ui.toasted.borrow(),
            ["Idle controllers: switched off after 1 h"]
        );
        // A time that only ruxonectl offers has its place in the list.
        let status = ui.model.borrow().status.clone().unwrap();
        ui.client.set_idle_power_off(&status, 45).unwrap();
        reported(45);
        assert_eq!(shown(), "After 45 min");
        choice().set_selected(choice().model().unwrap().n_items() - 1);
        reported(0);
        assert_eq!(shown(), "Never");
        let mut calls = log.calls();
        calls.retain(|c| c.method == "SetIdlePowerOff");
        assert_eq!(calls.len(), 3, "showing a new time sends nothing");
        assert_eq!(log.refused(), []);

        // Fixed when the driver was started. Offered all the same, the
        // service refuses it and the row shows the time in use again.
        drop(svc);
        let _svc = start(Some(20));
        reported(20);
        let list = |words: Vec<&str>| {
            let words = words.into_iter().map(str::to_owned).collect();
            ui.model.borrow_mut().status.as_mut().unwrap().features = Some(words);
            ui.refresh();
        };
        list(features::ALL.to_vec());
        assert_eq!(shown(), "After 20 min");
        ui.toasted.borrow_mut().clear();
        choice().set_selected(0);
        turn("the refusal", || !ui.toasted.borrow().is_empty());
        assert!(ui.toasted.borrow()[0].contains("command line"));
        assert_eq!(shown(), "After 20 min");
        list(vec![features::WAKE]);
        let row = ui.row(IDLE);
        assert!(!row.is::<adw::ComboRow>(), "shown, not a choice");
        assert!(ui.says("After 20 min") && ui.says("fixed when the driver was started"));
        ui.window.close();
    }

    impl Ui {
        fn open_with_firmware_missing(
            app: &adw::Application,
            bus: &TestBus,
            asked: Asked,
        ) -> Rc<Self> {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            let ui = Self::open(app, client, asked, None, installed());
            turn("the state", || ui.says("Firmware needed"));
            rest(Duration::from_millis(200));
            ui
        }

        fn firmware_dialog(&self) -> Option<adw::AlertDialog> {
            self.firmware.borrow().as_ref().map(|(_, d)| d.clone())
        }

        /// "Not now", as Escape does it. The content is on the screen a few
        /// frames after the dialog; closing it earlier does nothing.
        fn close_question(&self) {
            let dialog = self.firmware_dialog().unwrap();
            turn("the question to open", || self.accept_box().is_mapped());
            dialog.close();
            turn("the answer", || self.firmware_dialog().is_none());
        }

        /// Without a browser.
        fn open_terms(&self) {
            let mut all = self.widgets().into_iter();
            let link = all
                .find_map(|w| w.downcast::<gtk::LinkButton>().ok())
                .unwrap();
            link.connect_activate_link(|_| glib::Propagation::Stop);
            link.emit_clicked();
        }

        /// In the open question: one that was just answered may still be
        /// closing in the window.
        fn accept_box(&self) -> gtk::CheckButton {
            let mut found = Vec::new();
            all(self.firmware_dialog().unwrap().upcast_ref(), &mut found);
            found
                .into_iter()
                .find(|w| w.widget_name() == "rx-firmware-accept")
                .and_then(|w| w.downcast().ok())
                .unwrap()
        }
    }

    fn missing_firmware(bus: &TestBus, answer: Option<&'static str>) -> FakeService {
        let behaviour = Behaviour {
            installer: answer.map(|answer| Installer {
                takes: Duration::from_millis(300),
                answer,
            }),
            ..Behaviour::default()
        };
        let initial = scenario("no-firmware").unwrap();
        FakeService::start(Some(&bus.address), initial, behaviour).unwrap()
    }

    fn firmware_is_asked_for_once(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, Some("ok"));
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        // The first start asks. Nothing is accepted beforehand, and Enter
        // is "Not now".
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active());
        assert!(!dialog.is_response_enabled("download"));
        assert_eq!(dialog.default_response().as_deref(), Some("later"));
        let link = ui
            .widgets()
            .into_iter()
            .find_map(|w| w.downcast::<gtk::LinkButton>().ok())
            .unwrap();
        assert_eq!(link.uri(), wording::FIRMWARE_TERMS);
        assert!(!ui.accept_box().is_sensitive(), "the terms come first");
        ui.open_terms();
        assert!(ui.accept_box().is_sensitive());
        assert!(!ui.accept_box().is_active(), "opening is not accepting");
        ui.accept_box().set_active(true);
        assert!(dialog.is_response_enabled("download"));
        ui.accept_box().set_active(false);
        assert!(!dialog.is_response_enabled("download"));

        // No: nothing is called, nothing asks again, the button stays.
        ui.close_question();
        rest(Duration::from_millis(300));
        assert!(ui.firmware_dialog().is_none());
        assert_eq!(log.calls(), []);
        assert!(ui.says(wording::FIRMWARE_OFFER));
        ui.window.close();
        let ui = {
            let name = format!("ruxone-gui-asked-{}", std::process::id());
            let before = Asked::load(std::env::temp_dir().join(name));
            assert!(before.get(), "remembered for the next start");
            Ui::open_with_firmware_missing(app, &bus, before)
        };
        assert!(ui.firmware_dialog().is_none());

        // Later, with the button: the box is empty again.
        ui.button("Download firmware…").emit_clicked();
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active() && !dialog.is_response_enabled("download"));
        ui.accept_box().set_active(true);
        dialog.emit_by_name::<()>("response", &[&"download"]);
        assert!(ui.says(wording::FIRMWARE_RUNNING));
        assert!(!ui.button("Download firmware…").is_sensitive());
        turn("the installation", || ui.says(wording::FIRMWARE_INSTALLED));
        assert_eq!(*ui.toasted.borrow(), ["Firmware installed"]);
        turn("the receiver", || {
            !ui.says("Firmware needed") && ui.says("Ready")
        });
        let calls: Vec<_> = log.calls().into_iter().map(|c| c.method).collect();
        assert_eq!(calls, ["InstallFirmware"]);
        assert_eq!(log.refused(), []);
        ui.window.close();
    }

    /// A notification's button asks again, and accepts nothing.
    fn firmware_is_asked_for_from_outside(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(true));
        assert!(ui.firmware_dialog().is_none());
        let press = || {
            let name = format!("win.{DOWNLOAD_FIRMWARE}");
            WidgetExt::activate_action(&ui.window, &name, None).unwrap();
            // Until the app dealt with it. One left over would ask again
            // after the question was answered.
            turn("the request", || ui.firmware_wanted.get().is_none());
        };
        press();
        let dialog = ui.firmware_dialog().unwrap();
        assert!(!ui.accept_box().is_active() && !dialog.is_response_enabled("download"));
        // Again while it is open: the same question, once.
        press();
        assert_eq!(ui.firmware_dialog().as_ref(), Some(&dialog));
        ui.close_question();
        rest(Duration::from_millis(100));
        assert!(ui.firmware_dialog().is_none());
        // Too late: nothing to ask, now or when it is missing again.
        svc.update(|s| s.receiver = ruxone_fake_service::ready_receiver());
        turn("the receiver", || !ui.says("Firmware needed"));
        press();
        assert!(ui.firmware_dialog().is_none() && ui.firmware_wanted.get().is_none());
        assert_eq!(log.calls(), []);
        ui.window.close();
    }

    fn firmware_errors_are_shown(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, Some("error download"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(true));
        // Advanced has the button too.
        ui.open_page(Page::Advanced);
        ui.button("Download firmware…").emit_clicked();
        ui.accept_box().set_active(true);
        let dialog = ui.firmware_dialog().unwrap();
        dialog.emit_by_name::<()>("response", &[&"download"]);
        turn("the reason", || {
            ui.says("The download from Microsoft failed; check the internet connection")
        });
        assert!(ui.button("Download firmware…").is_sensitive(), "try again");
        ui.window.close();
    }

    /// As before: the text names the driver's own fetcher.
    fn firmware_without_an_installer(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = missing_firmware(&bus, None);
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        assert!(ui.firmware_dialog().is_none());
        assert!(ui.says("firmware fetcher"));
        let labels = ui.widgets().into_iter().filter_map(|w| w.downcast().ok());
        let mut labels = labels.filter_map(|b: gtk::Button| b.label());
        assert!(!labels.any(|l| l.contains("Download")));
        ui.window.close();
    }

    /// The file appears by other means while the question is open.
    fn firmware_question_goes_with_its_reason(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        assert!(ui.firmware_dialog().is_some());
        svc.update(|s| s.receiver = ruxone_fake_service::ready_receiver());
        turn("the question to go", || ui.firmware_dialog().is_none());
        rest(Duration::from_millis(100));
        assert!(!ui.firmware_asked.get(), "it was not answered");
        ui.window.close();
    }

    /// "Download" while the service is away: said, and asked again later.
    fn firmware_answer_without_the_service(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = missing_firmware(&bus, Some("ok"));
        let ui = Ui::open_with_firmware_missing(app, &bus, asked(false));
        ui.open_terms();
        ui.accept_box().set_active(true);
        let dialog = ui.firmware_dialog().unwrap();
        drop(svc);
        turn("the outage", || ui.model.borrow().status.is_none());
        assert!(ui.firmware_dialog().is_some(), "the question stays");
        dialog.emit_by_name::<()>("response", &[&"download"]);
        dialog.force_close();
        let toasted = ui.toasted.borrow().clone();
        let told = toasted
            .iter()
            .filter(|t| t.contains("Nothing was downloaded"));
        assert_eq!(told.count(), 1, "{toasted:?}");
        assert!(!ui.firmware_asked.get());
        let _svc = missing_firmware(&bus, Some("ok"));
        turn("the question again", || ui.firmware_dialog().is_some());
        assert!(!ui.accept_box().is_active());
        ui.window.close();
    }

    /// The export has the driver and the events, also when the service is
    /// gone, and no names or IDs.
    fn diagnostics_are_exported(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(exports());
        let ui = Ui::open_for_test(app, &bus, 2);
        let pad = ui
            .model
            .borrow()
            .status
            .as_ref()
            .and_then(|s| s.controllers().next().cloned())
            .unwrap();
        ui.client.rename(&pad, "Lea's pad").unwrap();
        turn("the new name", || ui.says("Lea's pad"));
        ui.open_page(Page::Advanced);
        assert!(!ui.says("Last export"));
        let export = || {
            ui.button("Export").emit_clicked();
            let path = ui.model.borrow().exported.clone().unwrap();
            assert!(ui.says(&path.display().to_string()));
            let _ = ui.button("Show in folder");
            std::fs::read_to_string(path).unwrap()
        };
        let text = export();
        assert!(text.contains("app: ruxone-controllers "), "{text}");
        assert!(text.contains("named=yes"), "{text}");
        assert!(text.contains("(name)"), "{text}");
        assert!(!text.contains("Lea"), "{text}");
        assert!(!pad.id.is_empty() && !text.contains(&pad.id), "{text}");
        drop(svc);
        turn("the service to go", || ui.says("Driver not running"));
        ui.open_page(Page::Advanced);
        let text = export();
        assert!(text.contains("driver: not reachable (NoService)"), "{text}");
        assert!(text.contains("Driver service stopped"), "{text}");
        assert_eq!(*ui.toasted.borrow().last().unwrap(), "Diagnostics exported");
        std::fs::remove_dir_all(exports()).unwrap();
        // Nowhere to write: the reason, and no row for a file.
        ui.model.borrow_mut().exported = None;
        std::fs::write(exports(), "").unwrap();
        ui.button("Export").emit_clicked();
        std::fs::remove_file(exports()).unwrap();
        assert!(
            ui.toasted
                .borrow()
                .last()
                .unwrap()
                .starts_with("The export failed")
        );
        assert!(ui.model.borrow().exported.is_none());
        ui.window.close();
    }

    /// The page stays where the person scrolled it, in every frame, while
    /// the service reports what they change.
    fn page_stays_where_it_is(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        rest(Duration::from_millis(300));
        let adjustment = || {
            let page = ui.holder.child().unwrap();
            page.downcast::<gtk::ScrolledWindow>()
                .unwrap()
                .vadjustment()
        };
        let deadzone = || ui.row("Deadzone");
        let top = || {
            let b = deadzone().compute_bounds(&ui.holder).unwrap();
            f64::from(b.y())
        };
        // On a small display there is one pane.
        ui.split.set_show_content(true);
        turn("the first layout", || top() > 300.0);
        adjustment().set_value(adjustment().value() + top() - 200.0);
        rest(Duration::from_millis(200));
        let at = adjustment().value();
        // In a tall window the page ends before the row is that far up.
        let place = top();
        let end = adjustment().upper() - adjustment().page_size();
        assert!(
            at > 100.0 && ((place - 200.0).abs() < 1.0 || (at - end).abs() < 1.0),
            "{at} of {end}, {place}"
        );

        // Every position a frame was drawn at.
        let drawn = Rc::new(RefCell::new(Vec::new()));
        let clock = ui.window.frame_clock().unwrap();
        let (seen, holder) = (Rc::clone(&drawn), ui.holder.clone());
        let handler = clock.connect_after_paint(move |_| {
            let page = holder.child().and_downcast::<gtk::ScrolledWindow>();
            seen.borrow_mut().push(page.unwrap().vadjustment().value());
        });
        let stays = |what: &str| {
            rest(Duration::from_millis(500));
            let drawn = drawn.take();
            assert!(!drawn.is_empty(), "{what}: nothing was drawn");
            assert!(
                drawn.iter().all(|v| (v - at).abs() < 1.0),
                "{what}: the page moved from {at}: {drawn:?}"
            );
            assert!((top() - place).abs() < 1.0, "{what}: {}", top());
        };
        let value = || deadzone().downcast::<adw::SpinRow>().unwrap().value();
        let reported = |percent: u8| {
            turn("the deadzone", || {
                let m = ui.model.borrow();
                let c = m.status.as_ref().and_then(|s| s.controllers().next());
                c.is_some_and(|c| c.tuning.get(Setting::LeftInner) == TuneValue::Percent(percent))
            });
        };
        let has_focus = || focus_name(gtk::prelude::GtkWindowExt::focus(&ui.window));

        for n in 1..=3 {
            // The row's + button focuses its field and raises the value.
            assert!(deadzone().grab_focus());
            // Nothing here keeps the old page: its rows go with it.
            deadzone()
                .downcast::<adw::SpinRow>()
                .unwrap()
                .set_value(f64::from(n));
            reported(n);
            stays("+");
            assert!((value() - f64::from(n)).abs() < 0.1);
            assert_eq!(has_focus(), Some(deadzone().widget_name().to_string()));
        }
        // Reset cannot be used once it is done, so its focus has no place
        // to come back to.
        let reset = ui.button("Reset");
        assert!(reset.grab_focus());
        reset.emit_clicked();
        reported(0);
        stays("Reset");
        // Focus that scrolled out of view, as with the wheel, stays there.
        assert!(ui.button("Test rumble").grab_focus());
        rest(Duration::from_millis(500));
        adjustment().set_value(at);
        rest(Duration::from_millis(100));
        drawn.take();
        let pad = ui.selected().unwrap();
        ui.client.rename(&pad, "Lea's pad").unwrap();
        turn("the new name", || ui.says("Lea's pad"));
        stays("a report");
        assert_eq!(has_focus().as_deref(), Some("rx-rumble"));
        // Another page starts at its top.
        ui.open_page(Page::Advanced);
        rest(Duration::from_millis(100));
        assert!(adjustment().value() < 1.0);
        clock.disconnect(handler);
        ui.window.close();
    }

    /// Quick changes: one call, and no queue of toasts to sit through.
    fn toasts_keep_up(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let _svc = FakeService::start(
            Some(&bus.address),
            scenario("two-pads").unwrap(),
            Behaviour::default(),
        )
        .unwrap();
        let log = CallLog::start(&bus.address).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        ui.split.set_show_content(true);
        let level = || ui.row("Brightness").downcast::<adw::SpinRow>().unwrap();
        for n in [6, 7, 8, 9] {
            level().set_value(f64::from(n));
        }
        turn("the light's toast", || !ui.toasted.borrow().is_empty());
        rest(Duration::from_millis(400));
        assert_eq!(ui.toasted.borrow().len(), 1);
        let mut calls = log.calls();
        calls.retain(|c| c.method != "PreviewInput");
        assert_eq!(calls.len(), 1, "{calls:?}");

        // What is on the screen, or still leaving it.
        let shown = |text: &str| {
            let mut found = Vec::new();
            all(ui.toasts.upcast_ref(), &mut found);
            found
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Label>().ok())
                .any(|l| l.is_mapped() && l.label() == text)
        };
        for n in 1..=5 {
            ui.toast_result(&format!("change {n}"), true);
        }
        let start = Instant::now();
        turn("the last change", || shown("change 5"));
        assert!(start.elapsed() < Duration::from_secs(2));
        // An error is not wiped away by the next result.
        ui.toast_result("refused", false);
        turn("the error", || shown("refused"));
        ui.toast_result("change 6", true);
        rest(Duration::from_millis(500));
        assert!(shown("refused") && !shown("change 6"));
        ui.window.close();
    }

    /// The light the service keeps shows, one set here replaces it, and
    /// nothing of it is left for the next service's controllers.
    fn guide_light_is_the_kept_one(app: &adw::Application) {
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

    /// A percentage and a brightness are sent once they rest. A window closed
    /// before that saves them first, and is gone then.
    fn the_last_change_is_saved(app: &adw::Application) {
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

    /// A page is rebuilt with every change of the service's state, so what
    /// a rebuild leaves behind adds up for as long as the app runs.
    fn old_pages_are_freed(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let pads = scenario("two-pads").unwrap();
        let _svc = FakeService::start(Some(&bus.address), pads, Behaviour::default()).unwrap();
        let ui = Ui::open_for_test(app, &bus, 2);
        let freed = |what: &str, old: Vec<glib::WeakRef<gtk::Widget>>, except: &gtk::Widget| {
            rest(Duration::from_millis(300));
            let mut now = Vec::new();
            all(except, &mut now);
            let mut left: Vec<String> = old
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .filter(|w| !now.contains(w))
                .map(|w| format!("{} {}", w.type_(), w.widget_name()))
                .collect();
            left.sort();
            assert_eq!(left, [""; 0], "{what}");
        };
        let window = ui.window.clone().upcast::<gtk::Widget>();
        let weak = |widgets: Vec<gtk::Widget>| -> Vec<glib::WeakRef<gtk::Widget>> {
            widgets
                .iter()
                .map(gtk::prelude::ObjectExt::downgrade)
                .collect()
        };
        let shown = ui.model.borrow().selection.page().clone();
        for page in [shown, Page::Advanced] {
            ui.open_page(page.clone());
            rest(Duration::from_millis(100));
            let old = weak(ui.widgets());
            ui.model.borrow_mut().shown = None;
            ui.refresh();
            freed(&format!("{page:?}"), old, &window);
        }
        ui.pair();
        turn("the pairing dialog", || ui.pairing.borrow().is_some());
        // Closing does nothing before it is open.
        rest(Duration::from_millis(500));
        let dialog = ui.pairing.borrow().as_ref().unwrap().dialog.clone();
        let mut old = Vec::new();
        all(dialog.upcast_ref(), &mut old);
        let old = weak(old);
        // With the focus inside, something in GTK or libadwaita keeps the
        // content of a closed dialog. Here only the app's own part counts.
        gtk::prelude::GtkWindowExt::set_focus(&ui.window, None::<&gtk::Widget>);
        dialog.close();
        drop(dialog);
        turn("the dialog to close", || {
            let mut now = Vec::new();
            all(&window, &mut now);
            !now.iter().any(|w| w.is::<adw::Dialog>())
        });
        freed("the pairing dialog", old, &window);
        ui.window.close();
    }

    /// Without a service: setup by itself only on a computer without a driver
    /// of ours, today's page with a way to it otherwise.
    fn setup_opens_without_a_driver(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let root = std::env::temp_dir().join(format!("ruxone-gui-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["etc", "usr/bin", "sys/firmware", "proc/sys/kernel"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let os = "ID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora <45>\"\n";
        std::fs::write(root.join("etc/os-release"), os).unwrap();
        std::fs::write(root.join("proc/sys/kernel/osrelease"), "7.3.10\n").unwrap();
        let open = || {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            Ui::open(app, client, asked(true), None, root.clone())
        };
        let ui = open();
        // The name has what would be markup.
        turn("the setup page", || {
            ui.says("Install ruxone") && ui.says("Fedora <45>")
        });
        assert!(ui.says("No driver installed"));
        assert!(!ui.says("The driver runs only while"));
        ui.button("Copy").emit_clicked();
        assert_eq!(ui.toasted.borrow().last().unwrap(), "Command copied");
        assert!(ui.split.shows_content(), "also in a narrow window");
        // Its row leads here; the details stay in reach, and the way back.
        let row = |ui: &Ui| ui.nav.row_at_index(0).unwrap();
        ui.nav.emit_by_name::<()>("row-activated", &[&row(&ui)]);
        assert!(ui.says("Install ruxone"));
        ui.button("Receiver details").emit_clicked();
        turn("the receiver's page", || ui.says("Event log"));
        ui.nav.emit_by_name::<()>("row-activated", &[&row(&ui)]);
        turn("setup again", || ui.says("Install ruxone"));

        // The driver gets installed while the page is open.
        std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
        // The other steps still count, so they stay.
        turn("the driver to be seen", || ui.says("Driver not running"));
        assert!(ui.says("Install ruxone") && ui.says("ruxone-us: Installed, not running"));
        assert!(!ui.says("The driver runs only while"));
        ui.window.close();
        // The next start finds it installed.
        let ui = open();
        turn("today's page", || ui.says("The driver runs only while"));
        ui.button("Driver setup").emit_clicked();
        turn("setup, opened", || ui.says("ruxone-us is installed"));
        // It gives way to the first controller.
        let two = scenario("two-pads").unwrap();
        let svc = FakeService::start(Some(&bus.address), two, Behaviour::default()).unwrap();
        turn("the controllers", || {
            !ui.says("ruxone-us is installed") && ui.model.borrow().status.is_some()
        });
        // Opened beside controllers, it stays.
        ui.open_page(Page::Advanced);
        ui.button("Open").emit_clicked();
        turn("setup, opened", || ui.says("ruxone-us is installed"));
        rest(Duration::from_millis(300));
        assert!(ui.says("ruxone-us is installed"));
        ui.window.close();

        // Installed so fast that the app never read it before the service
        // answered: when that goes, the install steps do not come back.
        drop(svc);
        std::fs::remove_file(root.join("usr/bin/ruxone-usd")).unwrap();
        let ui = open();
        turn("the setup page", || ui.says("Install ruxone"));
        std::fs::write(root.join("usr/bin/ruxone-usd"), "").unwrap();
        let two = scenario("two-pads").unwrap();
        let svc = FakeService::start(Some(&bus.address), two, Behaviour::default()).unwrap();
        turn("the controllers", || ui.model.borrow().status.is_some());
        // As if read just before the installation.
        ui.model.borrow_mut().facts.ruxone_us = setup::Service::Missing;
        drop(svc);
        turn("today's page", || ui.says("The driver runs only while"));
        rest(FACTS_AGAIN * 2);
        assert!(!ui.says("Install ruxone"));
        ui.window.close();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The button, against a helper that only says what it is told.
    fn one_button_installs(app: &adw::Application) {
        let bus = TestBus::start().unwrap();
        let root = std::env::temp_dir().join(format!("ruxone-gui-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["etc", "usr/bin", "sys/firmware", "proc/sys/kernel"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let os = "ID=fedora\nVERSION_ID=45\nPRETTY_NAME=\"Fedora 45\"\n";
        std::fs::write(root.join("etc/os-release"), os).unwrap();
        std::fs::write(root.join("proc/sys/kernel/osrelease"), "7.3.10\n").unwrap();
        let helper = FakeInstaller::start(&bus.address).unwrap();
        helper.script().preview = (vec!["xone".into()], true, false, String::new());
        let open = || {
            let client = Client::connect(&Bus::Address(bus.address.clone())).unwrap();
            Ui::open(app, client, asked(true), None, root.clone())
        };
        let ui = open();
        let has = |ui: &Ui, name: &str| {
            let name = format!("rx-{name}");
            ui.widgets().into_iter().find(|w| w.widget_name() == name)
        };
        turn("the button", || has(&ui, "install-ruxone").is_some());
        assert!(ui.says("Or do it by hand"));
        let press = |ui: &Ui, name: &str| {
            has(ui, name)
                .and_downcast::<gtk::Button>()
                .unwrap()
                .emit_clicked();
        };
        press(&ui, "install-ruxone");
        turn("the summary", || ui.install_dialog.borrow().is_some());
        let dialog = ui.install_dialog.take().unwrap();
        assert!(dialog.body().contains("adapter: xone."));
        // Not before the terms are accepted, which nobody does for them.
        assert!(!dialog.is_response_enabled("install"));
        let extra = dialog.extra_child().unwrap();
        let mut inside = Vec::new();
        all(&extra, &mut inside);
        let accept = inside
            .into_iter()
            .find_map(|w| w.downcast::<gtk::CheckButton>().ok())
            .unwrap();
        assert!(!accept.is_active() && !accept.is_sensitive());
        accept.set_active(true);
        assert!(dialog.is_response_enabled("install"));
        dialog.emit_by_name::<()>("response", &[&"install"]);
        turn("the call", || !helper.script().calls.is_empty());
        assert_eq!(helper.script().calls, ["install ruxone true false xone"]);
        turn("the work", || ui.says(Phase::Checking.text()));
        helper.at("installing", "ruxone", "");
        turn("the next step", || {
            ui.says("Installing ruxone") && ui.says(Phase::Installing.text())
        });
        assert!(!has(&ui, "install-ruxone").unwrap().is_sensitive());
        // It goes on without the window, and a new one finds it.
        ui.window.close();
        let ui = open();
        turn("the work again", || ui.says(Phase::Installing.text()));
        helper.at("failed", "ruxone", "transaction");
        turn("the failure", || ui.says("ruxone: not finished"));
        press(&ui, "install-close");
        turn("it to go", || !ui.says("not finished"));
        ui.window.close();
        // A removal that failed is not tried again by an installation.
        helper.at("remove-failed", "ruxone", "transaction");
        let ui = open();
        turn("the failure", || ui.says("ruxone: not removed"));
        assert!(!ui.widgets().iter().any(|w| {
            let b = w.downcast_ref::<gtk::Button>();
            b.and_then(|b| b.label()).is_some_and(|l| l == "Try again")
        }));
        ui.window.close();
        // Updates first: any restart installs them.
        helper.at("restart-to-update", "ruxone", "");
        let ui = open();
        turn("the restart", || ui.says("installs the updates"));
        assert!(has(&ui, "install-restart").is_some() && has(&ui, "install-close").is_some());
        ui.window.close();
        // After it, the app follows without being asked.
        helper.at("continuing", "ruxone", "");
        let ui = open();
        turn("the wait", || ui.says("goes on in a moment"));
        // Done while the app is open: said once, and today's page is back.
        helper.at("starting", "ruxone", "");
        turn("the last step", || ui.says(Phase::Starting.text()));
        std::fs::write(root.join("usr/bin/ruxoned"), "").unwrap();
        helper.at("plug-in", "ruxone", "");
        turn("today's page", || ui.says("The driver runs only while"));
        assert_eq!(
            *ui.toasted.borrow().last().unwrap(),
            format!("ruxone: {}", Phase::PlugIn.text())
        );
        ui.window.close();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// One test: GTK belongs to the thread that started it.
    #[test]
    fn the_window_follows_the_feature_list() {
        if TestBus::start().is_none() {
            return;
        }
        if adw::init().is_err() {
            assert!(
                std::env::var_os("RUXONE_REQUIRE_DISPLAY").is_none(),
                "RUXONE_REQUIRE_DISPLAY is set but there is no display"
            );
            eprintln!("skipping: no display");
            return;
        }
        let app = adw::Application::builder()
            .application_id("io.github.ruxone_dev.Controllers.Test")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_enable_animations(true);
        page_stays_where_it_is(&app);
        // No other test waits for frames that a busy computer draws late.
        settings.set_gtk_enable_animations(false);
        toasts_keep_up(&app);
        reduced_driver(&app);
        driver_without_features(&app);
        on_a_cable(&app);
        driver_without_serials(&app);
        pairing_ends_with_its_service(&app);
        pairing_says_how_it_ended(&app);
        rename_starts_in_the_field(&app);
        the_sidebar_keeps_its_rows(&app);
        profiles_are_managed(&app);
        busy_receiver_shows_the_command(&app);
        setup_opens_without_a_driver(&app);
        one_button_installs(&app);
        older_service(&app);
        versions_are_shown(&app);
        deadzones_are_measured(&app);
        chatpad_asks_before_it_types(&app);
        encryption_can_come_later(&app);
        ready_with_a_warning(&app);
        idle_time(&app);
        guide_light_is_the_kept_one(&app);
        the_last_change_is_saved(&app);
        old_pages_are_freed(&app);
        firmware_is_asked_for_once(&app);
        firmware_is_asked_for_from_outside(&app);
        firmware_errors_are_shown(&app);
        firmware_without_an_installer(&app);
        firmware_question_goes_with_its_reason(&app);
        firmware_answer_without_the_service(&app);
        diagnostics_are_exported(&app);
    }
}
