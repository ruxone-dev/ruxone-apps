// SPDX-License-Identifier: GPL-2.0-or-later
//! What the apps show of an installation by the root helper `ruxone-setup`:
//! the summary before the password, the steps while it works, and what the
//! person can do at the end. Nothing here has rights or draws anything; the
//! helper checks everything again.

use std::time::{Duration, Instant};

use crate::installer::{Phase, Preview, Progress, Reason};
use crate::setup::Driver;

/// How often a running installation is asked for.
const AGAIN: Duration = Duration::from_secs(1);

/// Installs updates that somebody else prepared; a normal restart may not.
pub const INSTALL_UPDATES: &str = "sudo dnf offline reboot";

/// The words beside the box of [`Consent::Wifi`].
pub const WIFI_STOPS: &str = "A Wi-Fi adapter on this computer uses mt76x2u now. It will stop \
     working, and with it perhaps the internet connection. Go on.";

/// What a line of the summary is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Added,
    Removed,
    /// Something that may happen to this computer.
    Warning,
    /// Good to know, and no harm.
    Note,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}

/// What installing `driver` would do, before the password.
pub fn summary(driver: Driver, seen: &Preview) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = |kind, text| lines.push(Line { kind, text });
    let name = driver.name();
    let module = driver != Driver::RuxoneUs;
    if module {
        line(
            Kind::Added,
            format!(
                "{name} and its service ruxoned get installed, and {name} is built for this \
                 computer. That takes a few minutes."
            ),
        );
    } else {
        line(Kind::Added, format!("{name} gets installed and started."));
    }
    if !seen.removes.is_empty() {
        line(
            Kind::Removed,
            format!(
                "Removed, as only one driver can use the adapter: {}.",
                seen.removes.join(", ")
            ),
        );
    }
    if module {
        // The helper does not take the Wi-Fi adapter away without a yes.
        if !seen.wifi_in_use {
            line(
                Kind::Note,
                format!("If {name} cannot be built, ruxone-us is installed in its place."),
            );
        }
        line(
            Kind::Warning,
            "If your system is not up to date, it is updated as well, which needs a restart."
                .to_owned(),
        );
    } else if !seen.wifi_in_use {
        line(
            Kind::Warning,
            "Wi-Fi adapters that need the driver mt76x2u stop working. None is in use now."
                .to_owned(),
        );
    }
    lines
}

/// A box that the person has to tick before the installation can begin.
/// Never ticked beforehand, and never stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Consent {
    /// Microsoft's terms for the firmware. Only after they were opened.
    Terms,
    /// A Wi-Fi adapter in use stops working: [`WIFI_STOPS`].
    Wifi,
}

/// The boxes of the summary, in their order.
pub fn consents(driver: Driver, seen: &Preview) -> Vec<Consent> {
    let mut boxes = Vec::new();
    if seen.needs_terms {
        boxes.push(Consent::Terms);
    }
    if seen.wifi_in_use && driver == Driver::RuxoneUs {
        boxes.push(Consent::Wifi);
    }
    boxes
}

/// What the person agreed to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Agreed {
    pub terms: bool,
    pub wifi: bool,
}

/// What the app knows about the helper.
#[derive(Debug, Default)]
pub struct Work {
    /// The bus can start the helper; `None` until that was asked.
    pub available: Option<bool>,
    progress: Option<Progress>,
    /// What could not be built, so that ruxone-us comes in its place.
    not_built: Option<&'static str>,
    /// A call is on its way: a button would only ask twice.
    pub calling: bool,
    asked: Option<Instant>,
}

impl Work {
    /// Ask the helper now? While it works, and once at the start: an
    /// installation goes on when the app is closed.
    pub fn due(&self) -> bool {
        match self.available {
            None => true,
            Some(false) => false,
            Some(true) => self.follows() && self.asked.is_none_or(|at| at.elapsed() >= AGAIN),
        }
    }

    pub fn asked(&mut self) {
        self.asked = Some(Instant::now());
    }

    /// It works, or goes on soon after a restart.
    pub fn follows(&self) -> bool {
        let goes_on = |p: &Progress| p.phase.running() || p.phase == Phase::Continuing;
        self.progress.as_ref().is_some_and(goes_on)
    }

    pub fn running(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.phase.running())
    }

    /// A new answer, for an app that shows [`Work::page`]. Returns the text of
    /// an end without a page, to be told once.
    ///
    /// The helper reports its last end until the computer restarts, so a good
    /// end counts only when this app saw the work.
    pub fn saw(&mut self, new: Progress) -> Option<String> {
        if self.progress.as_ref() == Some(&new) {
            return None;
        }
        let followed = self.follows();
        self.not_built = self.not_built_by(&new);
        let good = matches!(new.phase, Phase::Ready | Phase::PlugIn);
        let text = brief(&new);
        self.progress = (Page::of(&new, None).is_some() && (followed || !good)).then_some(new);
        text.filter(|_| followed && self.progress.is_none())
    }

    /// A new answer, for an app without a page for a good end: its text is
    /// returned, to be told once.
    pub fn told(&mut self, new: Progress) -> Option<String> {
        let followed = self.follows();
        let done = matches!(new.phase, Phase::Ready | Phase::PlugIn | Phase::Removed);
        let text = brief(&new);
        self.progress = (new.phase != Phase::Idle && !done).then_some(new);
        text.filter(|_| done && followed)
    }

    /// The helper says `Fallback` only for a moment, which is easily missed,
    /// but the driver it works on has changed as well.
    fn not_built_by(&self, new: &Progress) -> Option<&'static str> {
        let instead = new.driver == Some(Driver::RuxoneUs)
            && !matches!(
                new.phase,
                Phase::Idle
                    | Phase::Checking
                    | Phase::Removing
                    | Phase::Removed
                    | Phase::RemoveFailed
            );
        // `Continuing` has tried nothing yet.
        let before = self.progress.as_ref().filter(|_| self.running());
        let before = before.filter(|p| p.phase != Phase::Removing);
        let module = before
            .and_then(|p| p.driver)
            .filter(|d| *d != Driver::RuxoneUs);
        match (instead, module) {
            (false, _) => None,
            (true, Some(module)) => Some(module.name()),
            (true, None) if new.phase == Phase::Fallback => Some("The kernel module"),
            // The same work goes on.
            (true, None) => before.and(self.not_built),
        }
    }

    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    /// What to show now, if anything.
    pub fn page(&self) -> Option<Page> {
        Page::of(self.progress.as_ref()?, self.not_built)
    }

    pub fn dismiss(&mut self) {
        if !self.running() {
            self.progress = None;
        }
    }

    /// Buttons that begin something.
    pub fn free(&self) -> bool {
        self.available == Some(true) && !self.calling && !self.running()
    }
}

/// It may be another driver than the one asked for, or one of a newer helper.
fn name(progress: &Progress) -> &'static str {
    progress.driver.map_or("The driver", Driver::name)
}

fn brief(progress: &Progress) -> Option<String> {
    (progress.phase != Phase::Idle).then(|| format!("{}: {}", name(progress), progress.text()))
}

/// How far the work is, or how it ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Page {
    Steps(Steps),
    End(End),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Steps {
    pub title: String,
    /// Stays above the steps.
    pub note: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub text: &'static str,
    /// More about it, while it runs.
    pub detail: Option<&'static str>,
    pub state: StepState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepState {
    Done,
    Now,
    Later,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct End {
    pub title: String,
    pub text: &'static str,
    /// The one thing to do next.
    pub main: Option<Button>,
    /// The label of the button that only leaves the page, where the design
    /// names one. `Continuing` gets no such button: leaving it stops following
    /// the installation.
    pub leave: Option<&'static str>,
    /// It went wrong: the page offers the diagnostics as well.
    pub failed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Button {
    pub label: String,
    pub does: Does,
}

/// What a button does. Nothing installs without the summary, so a yes is
/// given for what is installed now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Does {
    /// Ask the helper what installing this driver would do, and show the
    /// summary with its boxes.
    Summary(Driver),
    Remove(Driver),
    Restart,
    Pair,
    /// The steps to install a driver by hand.
    ShowSteps,
    /// Show this command, and copy it.
    Copy(&'static str),
}

fn button(label: impl Into<String>, does: Does) -> Button {
    Button {
        label: label.into(),
        does,
    }
}

/// The steps of an installation, in their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Checking,
    Downloading,
    Installing,
    Firmware,
    Starting,
}

impl Stage {
    const ALL: [Self; 5] = [
        Self::Checking,
        Self::Downloading,
        Self::Installing,
        Self::Firmware,
        Self::Starting,
    ];

    fn text(self, driver: Option<Driver>) -> &'static str {
        match self {
            Self::Checking => "Checking this computer",
            Self::Downloading => "Downloading",
            // It has no kernel module.
            Self::Installing if driver == Some(Driver::RuxoneUs) => "Installing",
            Self::Installing => "Building it for this computer",
            Self::Firmware => "Firmware from Microsoft",
            Self::Starting => "Starting the driver",
        }
    }
}

impl Page {
    /// `None` without work, and for an end that a short message tells.
    fn of(progress: &Progress, not_built: Option<&str>) -> Option<Self> {
        let name = name(progress);
        let at = |now: Stage, detail: Option<&'static str>| {
            let step = |stage: Stage| Step {
                text: stage.text(progress.driver),
                detail: detail.filter(|_| stage == now),
                state: match (stage as usize).cmp(&(now as usize)) {
                    std::cmp::Ordering::Less => StepState::Done,
                    std::cmp::Ordering::Equal => StepState::Now,
                    std::cmp::Ordering::Greater => StepState::Later,
                },
            };
            Self::Steps(Steps {
                title: format!("Installing {name}"),
                note: not_built.map(|what| {
                    format!("{what} could not be built, so ruxone-us is installed in its place.")
                }),
                steps: Stage::ALL.map(step).to_vec(),
            })
        };
        let end = |title: String, main, leave| {
            Self::End(End {
                title,
                text: progress.text(),
                main,
                leave,
                failed: false,
            })
        };
        let restart = || {
            let main = button("Restart now", Does::Restart);
            end("Restart to go on".into(), Some(main), Some("Later"))
        };
        // Every phase by name: a new one needs an answer here.
        Some(match progress.phase {
            Phase::Idle | Phase::Removed => return None,
            Phase::Checking => at(Stage::Checking, None),
            Phase::Downloading | Phase::DownloadingUpdate | Phase::Fallback => {
                at(Stage::Downloading, None)
            }
            Phase::Repairing => at(
                Stage::Downloading,
                Some("Repairing what the interrupted installation left"),
            ),
            Phase::Installing => {
                let builds = progress.driver != Some(Driver::RuxoneUs);
                at(
                    Stage::Installing,
                    builds.then_some("This takes a few minutes"),
                )
            }
            Phase::Firmware => at(Stage::Firmware, None),
            Phase::Starting => at(Stage::Starting, None),
            Phase::Removing => Self::Steps(Steps {
                title: format!("Removing {name}"),
                note: None,
                steps: vec![Step {
                    text: Phase::Removing.text(),
                    detail: None,
                    state: StepState::Now,
                }],
            }),
            Phase::Ready => end(
                format!("{name} is ready"),
                Some(button("Pair a controller", Does::Pair)),
                Some("Done"),
            ),
            Phase::PlugIn => end("Plug in the adapter".into(), None, None),
            Phase::Replug => end("Unplug the adapter and plug it in again".into(), None, None),
            Phase::Restart | Phase::RestartToUpdate => restart(),
            Phase::Continuing => end("The installation goes on in a moment".into(), None, None),
            Phase::TermsNeeded => {
                let again = |d| button("Install again…", Does::Summary(d));
                let main = progress.driver.map_or_else(by_hand, again);
                end("The adapter needs its firmware".into(), Some(main), None)
            }
            Phase::Failed => Self::End(End {
                title: format!("{name}: not finished"),
                text: progress.text(),
                main: Some(after(progress.reason, progress.driver)?),
                leave: None,
                failed: true,
            }),
            Phase::RemoveFailed => Self::End(End {
                title: format!("{name} was not removed"),
                text: progress.text(),
                main: progress
                    .driver
                    .map(|d| button("Try again", Does::Remove(d))),
                leave: None,
                failed: true,
            }),
        })
    }
}

fn by_hand() -> Button {
    button("Show the steps", Does::ShowSteps)
}

/// The main button after an installation failed. `None` for a refusal, which
/// has no page: nothing had begun.
fn after(reason: Option<Reason>, driver: Option<Driver>) -> Option<Button> {
    // A newer helper may name a driver that this app does not know.
    let summary = |label: &str| {
        let ask = |d| button(label, Does::Summary(d));
        driver.map_or_else(by_hand, ask)
    };
    let Some(reason) = reason else {
        return Some(summary("Try again"));
    };
    // Every reason by name: a new one needs an answer here.
    Some(match reason {
        Reason::Build | Reason::Load | Reason::SecureBoot | Reason::Kernel => {
            button("Install ruxone-us", Does::Summary(Driver::RuxoneUs))
        }
        Reason::PackageManager
        | Reason::Firmware
        | Reason::Interrupted
        | Reason::Transaction
        | Reason::Internal
        // After the person has done what the text says.
        | Reason::Space
        | Reason::Conflict
        | Reason::FromSource
        | Reason::SwitchedOff
        | Reason::RepositoryChanged => summary("Try again"),
        Reason::Changed | Reason::Wifi => summary("Look again"),
        Reason::UpdatesWait => button("Copy", Does::Copy(INSTALL_UPDATES)),
        Reason::System => by_hand(),
        Reason::Denied | Reason::Busy => return None,
    })
}

#[cfg(test)]
#[path = "installation_tests.rs"]
mod tests;
