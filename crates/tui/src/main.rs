// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxone-tui`: the terminal app for the ruxone drivers (status, pairing,
//! controllers, battery, Guide light, wake, rumble and input test, advanced
//! view). It speaks only `org.ruxone.Manager1`; bus calls run off the UI
//! thread.

mod app;
#[cfg(test)]
mod bus_tests;
mod diag;
mod pad;
mod ui;

use std::io::{IsTerminal as _, Write as _};
use std::os::fd::{AsFd as _, OwnedFd};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use clap::Parser;
use ratatui::crossterm::event::{self, Event as TermEvent, KeyEventKind};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::termios::{OptionalActions, SpecialCodeIndex, tcgetattr, tcsetattr};
use ruxone_client::follow::{Update, follow};
use ruxone_client::setup::Facts;
use ruxone_client::{Bus, Client, ClientError, exit, wording};

use crate::app::{Action, App};

#[derive(Parser)]
#[command(
    name = "ruxone-tui",
    version,
    about = "Terminal app for the ruxone Xbox wireless receiver drivers"
)]
struct Cli {
    /// Use the session bus (development: `ruxone-usd --bus session`).
    #[arg(long, conflicts_with = "address")]
    session: bool,
    /// Use the bus at this address (tests).
    #[arg(long, hide = true)]
    address: Option<String>,
}

enum Msg {
    Service(Update),
    Done(Box<Action>, Result<String, ClientError>),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let bus = if let Some(a) = cli.address {
        Bus::Address(a)
    } else if cli.session {
        Bus::Session
    } else {
        Bus::System
    };
    let mut client = match Client::connect(&bus) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ruxone-tui: {e}");
            return ExitCode::from(e.exit_code());
        }
    };
    // polkit may ask through a graphical agent; without one the call fails
    // and the toast says so.
    client.set_interactive(true);
    let (tx, rx) = mpsc::channel();
    let updates = tx.clone();
    follow(client.clone(), move |u| {
        updates.send(Msg::Service(u)).is_ok()
    });

    // SIGTERM/SIGHUP end the loop like q, so the terminal is restored.
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP] {
        let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
    }
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &client, &tx, &rx, &stop);
    let restored = ratatui::try_restore();
    let code = match result {
        // Stopped by a signal: a terminal that went with it is no error.
        Err(e) if !stop.load(Ordering::Relaxed) => {
            let _ = writeln!(std::io::stderr(), "ruxone-tui: {e}");
            exit::ERROR
        }
        _ => exit::OK,
    };
    if restored.is_err() {
        // The terminal is gone (its window was closed). Dropping `terminal`
        // would report that with `eprintln!`, which panics without one.
        std::process::exit(code.into());
    }
    ExitCode::from(code)
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    client: &Client,
    tx: &Sender<Msg>,
    rx: &Receiver<Msg>,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    let theme = ui::Theme::from_env();
    let mut app = App::new();
    app.client = Some(client.clone());
    let input = input()?;
    never_block(&input)?;
    let resized = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGWINCH, Arc::clone(&resized))?;
    app.set_facts(Facts::read(Path::new("/")));
    let mut facts_at = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    let mut dirty = true;
    // The last round had input: ask the reader again even if the terminal
    // has nothing new. It may hold keys that it read but, short of time,
    // did not hand over.
    let mut more = false;
    loop {
        let now = Instant::now();
        // Redraw on changes, and every second for countdowns and toasts.
        if dirty || now.duration_since(last_draw) >= Duration::from_secs(1) {
            terminal.draw(|f| ui::draw(f, &app, theme, now))?;
            last_draw = now;
            dirty = false;
        }
        dirty |= resized.swap(false, Ordering::Relaxed);
        let ready = wait_for_input(&input, if more { Duration::ZERO } else { TICK })?;
        let asked = more || !ready.is_empty();
        more = !ready.is_empty();
        // What was typed so far, then one redraw; a flood of input does not
        // hold up the rest of the loop. Only called with input there: this
        // reader keeps the CPU busy for the last millisecond of its wait.
        let begin = Instant::now();
        while asked && !app.quit && begin.elapsed() < TICK && event::poll(READ_WAIT)? {
            more = true;
            match event::read()? {
                TermEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    if let Some(action) = app.on_key(key, Instant::now()) {
                        start(action, client, tx, &mut app);
                    }
                    dirty = true;
                }
                TermEvent::Resize(..) => dirty = true,
                _ => {}
            }
        }
        if ready.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) {
            return Err(std::io::Error::other("the terminal is gone"));
        }
        while let Ok(msg) = rx.try_recv() {
            receive(msg, client, tx, &mut app);
            dirty = true;
        }
        app.tick(Instant::now());
        if app.needs_facts() && facts_at.elapsed() >= FACTS_AGAIN {
            let facts = Facts::read(Path::new("/"));
            dirty |= app.facts.as_ref() != Some(&facts);
            app.set_facts(facts);
            facts_at = Instant::now();
        }
        if let Some(t) = app.input.as_mut() {
            dirty |= t.poll();
        }
        if let Some(p) = app.preview.as_mut() {
            dirty |= p.poll();
        }
        if app.quit || stop.load(Ordering::Relaxed) {
            break;
        }
    }
    // The last changes wait for the calls before them.
    let end = Instant::now() + LAST_CHANGES;
    while app.saving()
        && let Ok(msg) = rx.recv_timeout(end.saturating_duration_since(Instant::now()))
    {
        receive(msg, client, tx, &mut app);
    }
    Ok(())
}

fn receive(msg: Msg, client: &Client, tx: &Sender<Msg>, app: &mut App) {
    let now = Instant::now();
    match msg {
        Msg::Service(Update::State(events, status)) => {
            app.on_events(&events, status, &clock(), now);
        }
        Msg::Service(Update::Down(link)) => app.set_link(link),
        Msg::Done(action, result) => {
            app.on_result(&action, result, now);
            while let Some(next) = app.next_change() {
                start(next, client, tx, app);
            }
        }
    }
}

/// How often the loop looks for news from the other threads.
const TICK: Duration = Duration::from_millis(50);
/// How often the installed drivers are looked up while a page shows them.
const FACTS_AGAIN: Duration = Duration::from_secs(3);
/// How long quitting waits for changed settings that are not sent yet.
const LAST_CHANGES: Duration = Duration::from_secs(1);

/// How long the reader may take to hand over a key that is there.
const READ_WAIT: Duration = Duration::from_millis(5);

/// Where crossterm reads the keys: standard input, or the controlling
/// terminal when that is something else.
fn input() -> std::io::Result<OwnedFd> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        stdin.as_fd().try_clone_to_owned()
    } else {
        Ok(std::fs::File::open("/dev/tty")?.into())
    }
}

/// Let reads of the terminal return at once when nothing is there. After the
/// start of a key sequence (Alt+[ sends one) crossterm reads on for the rest,
/// and would otherwise hold up the whole app until the next key. Part of the
/// terminal's settings, so it is undone with raw mode; `O_NONBLOCK` would stay
/// with the shell.
fn never_block(input: &OwnedFd) -> std::io::Result<()> {
    let mut settings = tcgetattr(input)?;
    settings.special_codes[SpecialCodeIndex::VMIN] = 0;
    settings.special_codes[SpecialCodeIndex::VTIME] = 0;
    tcsetattr(input, OptionalActions::Now, &settings)?;
    Ok(())
}

/// Wait for input or a signal, `time` at most. Empty without input; `HUP`
/// once the terminal is gone.
fn wait_for_input(input: &OwnedFd, time: Duration) -> std::io::Result<PollFlags> {
    let mut fds = [PollFd::new(input, PollFlags::IN)];
    let time = Timespec::try_from(time).map_err(std::io::Error::other)?;
    match poll(&mut fds, Some(&time)) {
        Ok(_) => Ok(fds[0].revents()),
        Err(Errno::INTR) => Ok(PollFlags::empty()),
        Err(e) => Err(e.into()),
    }
}

/// Run an action: the export here, bus calls on a thread of their own
/// (polkit may take a while to answer).
fn start(action: Action, client: &Client, tx: &Sender<Msg>, app: &mut App) {
    // A second press while the first still runs (or waits for polkit).
    if !app.begin(&action) {
        return;
    }
    if action == Action::ExportDiagnostics {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let created = chrono::Local::now().to_rfc3339();
        let result = diag::write(app, &created, &stamp)
            .map(|p| format!("Diagnostics written to {}", p.display()))
            .map_err(|e| ClientError::Failed(e.to_string()));
        app.on_result(&action, result, Instant::now());
        return;
    }
    let client = client.clone();
    let tx = tx.clone();
    let asked = action.clone();
    let spawned = std::thread::Builder::new()
        .name("ruxone-action".into())
        .spawn(move || {
            let result = match &action {
                Action::StartPairing(r) => client.start_pairing(r, 0).map(|()| String::new()),
                Action::StopPairing(r) => client.stop_pairing(r).map(|()| String::new()),
                Action::Rumble(c) => client
                    .test_rumble(c)
                    .map(|()| format!("Rumbling {}", wording::controller_label(c))),
                Action::Identify(c, text) => client.identify(c).map(|()| text.clone()),
                Action::Disconnect(c) => client
                    .disconnect(c)
                    .map(|()| format!("Turning off {}", wording::controller_label(c))),
                // The rename shows up as an event.
                Action::Rename(c, name) => client.rename(c, name).map(|()| String::new()),
                Action::TriggerRumble(c, on) => client.set_trigger_rumble(c, *on).map(|()| {
                    let label = wording::controller_label(c);
                    let state = if *on { "on" } else { "off" };
                    format!("Trigger rumble of {label}: {state}")
                }),
                Action::Chatpad(c, on) => client
                    .set_chatpad(c, *on)
                    .map(|()| wording::chatpad_set(c, *on)),
                Action::Profile(c, name) => client.select_profile(c, name).map(|()| {
                    let label = wording::controller_label(c);
                    format!("{label} uses profile \"{name}\"")
                }),
                Action::GuideLight(c, light) => client
                    .set_guide_light(c, *light)
                    .map(|()| wording::guide_light_set(c, *light)),
                // The Tune view shows the value; no toast per key.
                Action::Tune(c, changes) => client.set_tuning(c, changes).map(|()| String::new()),
                Action::Wake(s, on) => client
                    .set_controller_wake(s, *on)
                    .map(|()| wording::wake_set(*on)),
                Action::IdlePowerOff(s, minutes) => client
                    .set_idle_power_off(s, *minutes)
                    .map(|()| wording::idle_set(*minutes)),
                Action::ExportDiagnostics => Ok(String::new()),
            };
            let _ = tx.send(Msg::Done(Box::new(action), result));
        });
    if let Err(e) = spawned {
        let e = ClientError::Failed(format!("cannot start: {e}"));
        app.on_result(&asked, Err(e), Instant::now());
    }
}
