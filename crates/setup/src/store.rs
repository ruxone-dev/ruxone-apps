// SPDX-License-Identifier: GPL-2.0-or-later
//! What is remembered over a restart, in `/var/lib/ruxone-setup`, which only
//! root can write: where the work is, and what the administrator agreed to.

use std::fs;
use std::path::{Path, PathBuf};

use ruxone_client::installer::{Phase, Progress, Reason};
use ruxone_client::setup::Driver;

use crate::machine::write;

pub const FOLDER: &str = "var/lib/ruxone-setup";

/// What the administrator agreed to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Order {
    pub driver: Driver,
    pub terms: bool,
    pub wifi: bool,
    pub removes: Vec<String>,
}

pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(FOLDER).join(name)
    }

    /// Different after each start of the computer.
    fn boot(&self) -> String {
        let id = fs::read_to_string(self.root.join("proc/sys/kernel/random/boot_id"));
        id.unwrap_or_default().trim().to_owned()
    }

    pub fn set(&self, progress: &Progress) {
        let text = format!(
            "{} {} {} {}\n",
            self.boot(),
            progress.phase.word(),
            progress.driver.map_or("-", Driver::name),
            progress.reason.map_or("-", Reason::word),
        );
        if let Err(e) = write(&self.path("progress"), &text) {
            eprintln!("ruxone-setup: cannot store the progress: {e}");
        }
    }

    /// Where the last work ended, seen by a helper that just started: what
    /// "runs" does so no more.
    pub fn last(&self) -> Progress {
        let idle = Progress {
            phase: Phase::Idle,
            driver: None,
            reason: None,
        };
        let text = fs::read_to_string(self.path("progress")).unwrap_or_default();
        let words: Vec<&str> = text.split_whitespace().collect();
        let [boot, phase, driver, reason] = words[..] else {
            return idle;
        };
        let last = Progress::from_words(phase, driver, reason);
        if last.phase.running() {
            let removing = last.phase == Phase::Removing;
            return Progress {
                phase: if removing {
                    Phase::RemoveFailed
                } else {
                    Phase::Failed
                },
                reason: Some(Reason::Interrupted),
                ..last
            };
        }
        // An end is worth telling until the computer starts again. After the
        // restart for the updates, the unit goes on soon.
        if boot == self.boot() {
            last
        } else if last.phase == Phase::RestartToUpdate && self.order().is_some() {
            Progress {
                phase: Phase::Continuing,
                ..last
            }
        } else {
            idle
        }
    }

    pub fn keep_order(&self, order: &Order) -> std::io::Result<()> {
        let flag = |yes| if yes { "yes" } else { "no" };
        let text = format!(
            "{} {} {} {}\n",
            order.driver.name(),
            flag(order.terms),
            flag(order.wifi),
            order.removes.join(" ")
        );
        write(&self.path("resume"), &text)
    }

    pub fn order(&self) -> Option<Order> {
        let text = fs::read_to_string(self.path("resume")).ok()?;
        let mut words = text.split_whitespace();
        Some(Order {
            driver: Driver::parse(words.next()?)?,
            terms: words.next()? == "yes",
            wifi: words.next()? == "yes",
            removes: words.map(str::to_owned).collect(),
        })
    }

    /// Packages of a change that has not ended: name, version and architecture.
    pub fn unsafe_packages(&self) -> Vec<String> {
        let text = fs::read_to_string(self.path("changing")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    pub fn note_packages(&self, packages: &[String]) -> std::io::Result<()> {
        if packages.is_empty() {
            return match fs::remove_file(self.path("changing")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        write(&self.path("changing"), &(packages.join("\n") + "\n"))
    }

    pub fn drop_order(&self) {
        let _ = fs::remove_file(self.path("resume"));
    }
}
