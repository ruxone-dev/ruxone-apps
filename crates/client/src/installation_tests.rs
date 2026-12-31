// SPDX-License-Identifier: GPL-2.0-or-later
#![allow(clippy::unwrap_used)]

use super::*;

fn at(phase: Phase) -> Progress {
    by(phase, Driver::Ruxone)
}

fn by(phase: Phase, driver: Driver) -> Progress {
    Progress {
        phase,
        driver: Some(driver),
        reason: None,
    }
}

fn failed(reason: Reason) -> Progress {
    Progress {
        reason: Some(reason),
        ..at(Phase::Failed)
    }
}

fn steps(progress: &Progress) -> Steps {
    match Page::of(progress, None) {
        Some(Page::Steps(steps)) => steps,
        other => panic!("{progress:?}: {other:?}"),
    }
}

fn end(progress: &Progress) -> End {
    match Page::of(progress, None) {
        Some(Page::End(end)) => end,
        other => panic!("{progress:?}: {other:?}"),
    }
}

fn main_button(end: &End) -> Option<(&str, Does)> {
    end.main.as_ref().map(|b| (b.label.as_str(), b.does))
}

#[test]
fn an_end_is_told_once_and_what_is_left_to_do_stays() {
    let mut work = Work {
        available: Some(true),
        ..Work::default()
    };
    assert!(!work.due() && work.free());
    assert_eq!(work.told(at(Phase::Installing)), None);
    assert!(work.due() && !work.free());
    work.dismiss();
    assert!(work.running());
    assert_eq!(
        work.told(at(Phase::PlugIn)),
        Some(format!("ruxone: {}", Phase::PlugIn.text()))
    );
    assert_eq!(work.told(at(Phase::PlugIn)), None);
    // After the restart for updates: it follows, and offers a new start.
    assert_eq!(work.told(at(Phase::Continuing)), None);
    assert!(work.follows() && work.free());
    assert!(work.told(at(Phase::Ready)).is_some());
    assert_eq!(work.progress(), None);
    assert_eq!(work.told(at(Phase::Restart)), None);
    assert!(work.progress().is_some() && !work.due());
    work.dismiss();
    assert!(work.progress().is_none());
}

#[test]
fn a_good_end_has_a_page_only_when_the_work_was_seen() {
    for phase in [Phase::Ready, Phase::PlugIn] {
        let mut work = Work::default();
        // The end of yesterday's work.
        assert_eq!(work.saw(at(phase)), None);
        assert_eq!(work.page(), None);
        assert_eq!(work.saw(at(Phase::Starting)), None);
        assert_eq!(work.saw(at(phase)), None);
        assert!(matches!(work.page(), Some(Page::End(_))));
        // The same answer again changes nothing, until the person is done.
        assert_eq!(work.saw(at(phase)), None);
        assert!(work.page().is_some() && !work.follows());
        work.dismiss();
        assert_eq!(work.saw(at(phase)), None);
        assert_eq!(work.page(), None);
    }
    // What is left to do stays, whoever saw the work.
    for phase in [
        Phase::Replug,
        Phase::Restart,
        Phase::RestartToUpdate,
        Phase::Continuing,
        Phase::TermsNeeded,
        Phase::Failed,
        Phase::RemoveFailed,
    ] {
        let mut work = Work::default();
        assert_eq!(work.saw(at(phase)), None);
        assert!(work.page().is_some(), "{phase:?}");
    }
}

#[test]
fn an_end_without_a_page_is_told_once() {
    for (seen, end) in [
        (Phase::Removing, at(Phase::Removed)),
        (Phase::Checking, failed(Reason::Denied)),
        (Phase::Checking, failed(Reason::Busy)),
    ] {
        let mut work = Work::default();
        assert_eq!(work.saw(end.clone()), None);
        assert_eq!(work.saw(at(seen)), None);
        assert_eq!(
            work.saw(end.clone()),
            Some(format!("ruxone: {}", end.text()))
        );
        assert_eq!(work.page(), None);
        assert_eq!(work.saw(end), None);
    }
}

/// The table "Installation steps" of the design.
#[test]
fn every_phase_at_work_is_a_step() {
    const RUXONE: [&str; 5] = [
        "Checking this computer",
        "Downloading",
        "Building it for this computer",
        "Firmware from Microsoft",
        "Starting the driver",
    ];
    let mut without = RUXONE;
    without[2] = "Installing";
    let repairing = Some("Repairing what the interrupted installation left");
    let minutes = Some("This takes a few minutes");
    for (phase, now, detail) in [
        (Phase::Checking, 0, None),
        (Phase::Downloading, 1, None),
        (Phase::DownloadingUpdate, 1, None),
        (Phase::Repairing, 1, repairing),
        (Phase::Installing, 2, minutes),
        (Phase::Firmware, 3, None),
        (Phase::Starting, 4, None),
    ] {
        for driver in [Driver::Ruxone, Driver::RuxoneC, Driver::RuxoneUs] {
            let builds = driver != Driver::RuxoneUs;
            let page = steps(&by(phase, driver));
            assert_eq!(page.title, format!("Installing {}", driver.name()));
            assert_eq!(page.note, None);
            let texts: Vec<&str> = page.steps.iter().map(|s| s.text).collect();
            assert_eq!(texts, if builds { RUXONE } else { without });
            for (i, step) in page.steps.iter().enumerate() {
                let state = match i {
                    _ if i < now => StepState::Done,
                    _ if i == now => StepState::Now,
                    _ => StepState::Later,
                };
                assert_eq!(step.state, state, "{phase:?} {i}");
                let detail = detail.filter(|_| i == now);
                let detail = detail.filter(|d| builds || Some(*d) != minutes);
                assert_eq!(step.detail, detail, "{phase:?} {i}");
            }
        }
    }
    let removing = steps(&at(Phase::Removing));
    assert_eq!(removing.title, "Removing ruxone");
    let [step] = removing.steps[..] else {
        panic!("{removing:?}")
    };
    assert_eq!(
        (step.text, step.state),
        ("Removing the driver", StepState::Now)
    );
}

#[test]
fn steps_are_shown_exactly_while_the_helper_works() {
    for phase in Phase::ALL {
        let page = Page::of(&at(*phase), None);
        let steps = matches!(page, Some(Page::Steps(_)));
        assert_eq!(steps, phase.running(), "{phase:?}");
    }
}

#[test]
fn a_driver_that_was_not_built_stays_above_the_steps() {
    let note = |work: &Work| match work.page() {
        Some(Page::Steps(steps)) => steps.note,
        other => panic!("{other:?}"),
    };
    let us = |phase| by(phase, Driver::RuxoneUs);
    let c = |phase| by(phase, Driver::RuxoneC);
    let instead = "ruxone-c could not be built, so ruxone-us is installed in its place.";

    // `Fallback` may come and go between two questions.
    for seen in [true, false] {
        let mut work = Work::default();
        work.saw(c(Phase::Installing));
        assert_eq!(note(&work), None);
        if seen {
            work.saw(us(Phase::Fallback));
            assert_eq!(note(&work).as_deref(), Some(instead));
            let Some(Page::Steps(page)) = work.page() else {
                panic!()
            };
            assert_eq!(page.steps[1].state, StepState::Now);
        }
        for phase in [
            Phase::Downloading,
            Phase::Repairing,
            Phase::Installing,
            Phase::Firmware,
            Phase::Starting,
        ] {
            work.saw(us(phase));
            assert_eq!(note(&work).as_deref(), Some(instead), "{phase:?}");
            work.saw(us(phase));
            assert_eq!(note(&work).as_deref(), Some(instead), "{phase:?}");
        }
        // The next work has nothing to do with it.
        work.saw(us(Phase::Ready));
        work.saw(us(Phase::Downloading));
        assert_eq!(note(&work), None);
    }

    // The app was opened later.
    let mut work = Work::default();
    work.saw(us(Phase::Fallback));
    assert_eq!(
        note(&work).as_deref(),
        Some("The kernel module could not be built, so ruxone-us is installed in its place.")
    );

    // Another work, not a replacement.
    let mut work = Work::default();
    work.saw(at(Phase::Removing));
    work.saw(us(Phase::Downloading));
    assert_eq!(note(&work), None);
    work.saw(at(Phase::Installing));
    work.saw(us(Phase::Checking));
    assert_eq!(note(&work), None);
    let mut work = Work::default();
    work.saw(at(Phase::Continuing));
    work.saw(us(Phase::Downloading));
    assert_eq!(note(&work), None);
}

/// The table "Installation steps" again, for the ends.
#[test]
fn every_end_has_its_page() {
    use Does::{Pair, Remove, Restart, Summary};
    let ruxone = Driver::Ruxone;
    let done = Some("Done");
    let later = Some("Later");
    let restart = Some(("Restart now", Restart));
    for (phase, title, main, leave) in [
        (
            Phase::Ready,
            "ruxone is ready",
            Some(("Pair a controller", Pair)),
            done,
        ),
        (Phase::PlugIn, "Plug in the adapter", None, None),
        (
            Phase::Replug,
            "Unplug the adapter and plug it in again",
            None,
            None,
        ),
        (Phase::Restart, "Restart to go on", restart, later),
        (Phase::RestartToUpdate, "Restart to go on", restart, later),
        (
            Phase::Continuing,
            "The installation goes on in a moment",
            None,
            None,
        ),
        (
            Phase::TermsNeeded,
            "The adapter needs its firmware",
            Some(("Install again…", Summary(ruxone))),
            None,
        ),
        (
            Phase::RemoveFailed,
            "ruxone was not removed",
            Some(("Try again", Remove(ruxone))),
            None,
        ),
    ] {
        let page = end(&at(phase));
        assert_eq!(page.title, title);
        assert_eq!(page.text, phase.text());
        assert_eq!(main_button(&page), main, "{phase:?}");
        assert_eq!(page.leave, leave, "{phase:?}");
        assert_eq!(page.failed, phase == Phase::RemoveFailed);
    }
    for phase in [Phase::Idle, Phase::Removed] {
        assert_eq!(Page::of(&at(phase), None), None);
    }
    // The reason, and still a removal.
    let page = end(&Progress {
        reason: Some(Reason::Transaction),
        ..at(Phase::RemoveFailed)
    });
    assert_eq!(page.text, Reason::Transaction.text());
    assert_eq!(main_button(&page), Some(("Try again", Remove(ruxone))));
}

/// The table "When it fails" of the design.
#[test]
fn every_reason_has_its_button() {
    use Does::{Copy, ShowSteps, Summary};
    let ruxone = Driver::Ruxone;
    let us = Some(("Install ruxone-us", Summary(Driver::RuxoneUs)));
    let again = Some(("Try again", Summary(ruxone)));
    let look = Some(("Look again", Summary(ruxone)));
    let copy = Some(("Copy", Copy("sudo dnf offline reboot")));
    let table = [
        (Reason::Build, us),
        (Reason::Load, us),
        (Reason::SecureBoot, us),
        (Reason::Kernel, us),
        (Reason::PackageManager, again),
        (Reason::Firmware, again),
        (Reason::Interrupted, again),
        (Reason::Transaction, again),
        (Reason::Internal, again),
        (Reason::Changed, look),
        (Reason::UpdatesWait, copy),
        (Reason::System, Some(("Show the steps", ShowSteps))),
        (Reason::Wifi, look),
        (Reason::Space, again),
        (Reason::Conflict, again),
        (Reason::FromSource, again),
        (Reason::SwitchedOff, again),
        (Reason::RepositoryChanged, again),
        (Reason::Denied, None),
        (Reason::Busy, None),
    ];
    for reason in Reason::ALL {
        assert!(table.iter().any(|(r, _)| r == reason), "{reason:?}");
    }
    for (reason, main) in table {
        let Some(main) = main else {
            assert_eq!(Page::of(&failed(reason), None), None, "{reason:?}");
            continue;
        };
        let page = end(&failed(reason));
        assert_eq!(main_button(&page), Some(main), "{reason:?}");
        assert_eq!(page.title, "ruxone: not finished");
        assert_eq!(page.text, reason.text());
        assert!(page.failed);
    }
}

#[test]
fn a_newer_helper_leaves_a_button_too() {
    let page = end(&Progress::from_words("polishing", "ruxone", "tired"));
    assert_eq!(page.text, Phase::Failed.text());
    let again = Does::Summary(Driver::Ruxone);
    assert_eq!(main_button(&page), Some(("Try again", again)));
    // A driver that this app cannot install.
    for words in [("failed", ""), ("failed", "space"), ("terms-needed", "")] {
        let page = end(&Progress::from_words(words.0, "xone", words.1));
        assert_eq!(
            main_button(&page),
            Some(("Show the steps", Does::ShowSteps))
        );
    }
}

#[test]
fn the_summary_says_what_comes_and_goes() {
    let kinds = |driver, seen: &Preview| -> Vec<Kind> {
        summary(driver, seen).iter().map(|l| l.kind).collect()
    };
    let text = |driver, seen: &Preview| -> String {
        let lines: Vec<String> = summary(driver, seen).into_iter().map(|l| l.text).collect();
        lines.join("\n")
    };
    let mut seen = Preview {
        removes: vec!["ruxone-us".into(), "xone".into()],
        ..Preview::default()
    };
    use Kind::{Added, Note, Removed, Warning};
    let all = [Added, Removed, Note, Warning];
    assert_eq!(kinds(Driver::Ruxone, &seen), all);
    for part in ["ruxone-us, xone.", "cannot be built", "updated as well"] {
        assert!(text(Driver::Ruxone, &seen).contains(part), "{part}");
    }
    assert_eq!(kinds(Driver::RuxoneUs, &seen), [Added, Removed, Warning]);
    assert!(text(Driver::RuxoneUs, &seen).contains("mt76x2u"));

    // ruxone-us would take the Wi-Fi adapter: a box asks for it, and it does
    // not come in the place of another driver.
    seen.wifi_in_use = true;
    seen.removes.clear();
    assert_eq!(kinds(Driver::RuxoneUs, &seen), [Added]);
    assert_eq!(kinds(Driver::RuxoneC, &seen), [Added, Warning]);
    assert!(!text(Driver::RuxoneC, &seen).contains("ruxone-us"));
}

#[test]
fn boxes_are_asked_only_where_needed() {
    let seen = |needs_terms, wifi_in_use| Preview {
        needs_terms,
        wifi_in_use,
        ..Preview::default()
    };
    use Consent::{Terms, Wifi};
    for driver in [Driver::Ruxone, Driver::RuxoneC] {
        assert_eq!(consents(driver, &seen(false, true)), []);
        assert_eq!(consents(driver, &seen(true, true)), [Terms]);
    }
    let us = Driver::RuxoneUs;
    assert_eq!(consents(us, &seen(false, false)), []);
    assert_eq!(consents(us, &seen(true, false)), [Terms]);
    assert_eq!(consents(us, &seen(false, true)), [Wifi]);
    assert_eq!(consents(us, &seen(true, true)), [Terms, Wifi]);
}
