// SPDX-License-Identifier: GPL-2.0-or-later
//! The input test: reads the controller's evdev node (the `InputDevice`
//! the driver reports) on a thread and hands the latest state to the UI.
//! Works with any driver that exposes a Linux gamepad; it only reads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Gamepad codes shown by the test (Linux input-event-codes.h).
pub const BTN_A: u16 = 0x130;
pub const BTN_B: u16 = 0x131;
pub const BTN_X: u16 = 0x133;
pub const BTN_Y: u16 = 0x134;
pub const BTN_TL: u16 = 0x136;
pub const BTN_TR: u16 = 0x137;
pub const BTN_SELECT: u16 = 0x13a;
pub const BTN_START: u16 = 0x13b;
pub const BTN_MODE: u16 = 0x13c;
pub const BTN_THUMBL: u16 = 0x13d;
pub const BTN_THUMBR: u16 = 0x13e;
pub const KEY_RECORD: u16 = 167;
/// Elite paddles: P1 and P2 on the right, P3 and P4 on the left.
pub const BTN_GRIPL: u16 = 0x224;
pub const BTN_GRIPR: u16 = 0x225;
pub const BTN_GRIPL2: u16 = 0x226;
pub const BTN_GRIPR2: u16 = 0x227;
pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_Z: u16 = 0x02;
pub const ABS_RX: u16 = 0x03;
pub const ABS_RY: u16 = 0x04;
pub const ABS_RZ: u16 = 0x05;
pub const ABS_HAT0X: u16 = 0x10;
pub const ABS_HAT0Y: u16 = 0x11;
/// The profile stored in the controller that is in use; 0 is none.
pub const ABS_PROFILE: u16 = 0x21;

/// Buttons in the order the test shows them, with Xbox labels.
pub const BUTTONS: &[(u16, &str)] = &[
    (BTN_A, "A"),
    (BTN_B, "B"),
    (BTN_X, "X"),
    (BTN_Y, "Y"),
    (BTN_TL, "LB"),
    (BTN_TR, "RB"),
    (BTN_SELECT, "View"),
    (BTN_START, "Menu"),
    (BTN_MODE, "Xbox"),
    (BTN_THUMBL, "LS"),
    (BTN_THUMBR, "RS"),
    (KEY_RECORD, "Share"),
    (BTN_GRIPR, "P1"),
    (BTN_GRIPR2, "P2"),
    (BTN_GRIPL, "P3"),
    (BTN_GRIPL2, "P4"),
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Axis {
    pub value: i32,
    pub min: i32,
    pub max: i32,
}

impl Axis {
    /// 0.0 … 1.0 across the whole range, whatever its sign (triggers;
    /// what a gauge can show).
    pub fn fraction(&self) -> f64 {
        if self.max <= self.min {
            return 0.0;
        }
        let v = f64::from(self.value.clamp(self.min, self.max));
        ((v - f64::from(self.min)) / (f64::from(self.max) - f64::from(self.min))).clamp(0.0, 1.0)
    }

    /// -1.0 … 1.0 for a centred axis (stick), 0.0 … 1.0 otherwise.
    pub fn normalized(&self) -> f64 {
        let (min, max) = (f64::from(self.min), f64::from(self.max));
        if max <= min {
            return 0.0;
        }
        let v = f64::from(self.value.clamp(self.min, self.max));
        if self.min < 0 {
            let centre = (min + max) / 2.0;
            ((v - centre) / ((max - min) / 2.0)).clamp(-1.0, 1.0)
        } else {
            ((v - min) / (max - min)).clamp(0.0, 1.0)
        }
    }
}

/// What the test shows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InputView {
    pub device_name: String,
    /// Which of the shown buttons the device has.
    pub has: BTreeSet<u16>,
    pub pressed: BTreeSet<u16>,
    pub axes: BTreeMap<u16, Axis>,
    /// Why reading stopped or could not start.
    pub error: Option<String>,
}

impl InputView {
    /// The value of the profile axis; `None` without that axis.
    pub fn profile(&self) -> Option<i32> {
        self.axes.get(&ABS_PROFILE).map(|a| a.value)
    }
}

/// A running test on one event node. Reads without blocking, so the
/// thread and its file end within a poll interval of the drop.
pub struct InputTest {
    /// The controller (object path) it belongs to.
    pub controller: String,
    pub node: PathBuf,
    updates: Receiver<InputView>,
    pub view: InputView,
    stop: Arc<AtomicBool>,
    failed_at: Option<Instant>,
}

/// How often the reader looks for events and for the stop flag.
const POLL: Duration = Duration::from_millis(15);

impl Drop for InputTest {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl InputTest {
    pub fn start(controller: String, node: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let path = node.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("ruxone-input".into())
            .spawn(move || read_loop(&path, &tx, &flag));
        let mut view = InputView::default();
        let mut failed_at = None;
        if let Err(e) = spawned {
            view.error = Some(format!("cannot start the input reader: {e}"));
            failed_at = Some(Instant::now());
        }
        Self {
            controller,
            node,
            updates: rx,
            view,
            stop,
            failed_at,
        }
    }

    /// It stopped with an error at least `after` ago (time to retry).
    pub fn failed_for(&self, after: Duration) -> bool {
        self.failed_at.is_some_and(|t| t.elapsed() >= after)
    }

    /// Take the newest state; true when it changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.updates.try_recv() {
                Ok(v) => {
                    if v.error.is_some() && self.failed_at.is_none() {
                        self.failed_at = Some(Instant::now());
                    }
                    self.view = v;
                    changed = true;
                }
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Disconnected) => {
                    if self.view.error.is_none() {
                        self.view.error = Some("the input device went away".into());
                        changed = true;
                    }
                    self.failed_at.get_or_insert_with(Instant::now);
                    return changed;
                }
            }
        }
    }
}

fn read_loop(path: &std::path::Path, tx: &mpsc::Sender<InputView>, stop: &AtomicBool) {
    let mut view = InputView::default();
    let mut device = match evdev::Device::open(path) {
        Ok(d) => d,
        Err(e) => {
            view.error = Some(open_error(path, &e));
            let _ = tx.send(view);
            return;
        }
    };
    if let Err(e) = device.set_nonblocking(true) {
        view.error = Some(format!("cannot read {}: {e}", path.display()));
        let _ = tx.send(view);
        return;
    }
    view.device_name = device.name().unwrap_or_default().to_owned();
    if let Some(keys) = device.supported_keys() {
        for &(code, _) in BUTTONS {
            if keys.contains(evdev::KeyCode::new(code)) {
                view.has.insert(code);
            }
        }
    }
    if let Ok(state) = device.get_key_state() {
        view.pressed = BUTTONS
            .iter()
            .map(|&(c, _)| c)
            .filter(|&c| state.contains(evdev::KeyCode::new(c)))
            .collect();
    }
    if let Ok(infos) = device.get_absinfo() {
        for (code, info) in infos {
            view.axes.insert(
                code.0,
                Axis {
                    value: info.value(),
                    min: info.minimum(),
                    max: info.maximum(),
                },
            );
        }
    }
    if tx.send(view.clone()).is_err() {
        return;
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // The synced stream also repairs the state after SYN_DROPPED.
        let events = match device.fetch_events() {
            Ok(events) => events.collect::<Vec<_>>(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(POLL);
                continue;
            }
            Err(e) => {
                view.error = Some(format!("reading stopped: {e}"));
                let _ = tx.send(view);
                return;
            }
        };
        let mut changed = false;
        for ev in events {
            match ev.destructure() {
                evdev::EventSummary::Key(_, code, value) => {
                    if value == 0 {
                        changed |= view.pressed.remove(&code.0);
                    } else {
                        changed |= view.pressed.insert(code.0);
                    }
                }
                evdev::EventSummary::AbsoluteAxis(_, code, value) => {
                    let axis = view.axes.entry(code.0).or_default();
                    changed |= axis.value != value;
                    axis.value = value;
                }
                _ => {}
            }
        }
        if changed && tx.send(view.clone()).is_err() {
            return;
        }
    }
}

fn open_error(path: &std::path::Path, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!(
            "No access to {}. Locally, logind gives the active user access to gamepads; \
             over SSH, add your user to the 'input' group.",
            path.display()
        ),
        std::io::ErrorKind::NotFound => format!("{} does not exist (any more)", path.display()),
        _ => format!("cannot open {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_normalisation() {
        let stick = Axis {
            value: 0,
            min: -32768,
            max: 32767,
        };
        assert!(stick.normalized().abs() < 0.001);
        let full = Axis {
            value: 32767,
            ..stick
        };
        assert!((full.normalized() - 1.0).abs() < 0.001);
        let trigger = Axis {
            value: 512,
            min: 0,
            max: 1023,
        };
        assert!((trigger.normalized() - 0.5).abs() < 0.01);
        assert!(Axis::default().normalized().abs() < f64::EPSILON);
        // A trigger with a signed range still maps to 0 … 1.
        let signed = Axis {
            value: -100,
            min: -32768,
            max: 32767,
        };
        assert!((0.0..=1.0).contains(&signed.fraction()));
        assert!((full.fraction() - 1.0).abs() < 0.001);
    }

    #[test]
    fn missing_node_is_explained() {
        let mut t = InputTest::start("/c1".into(), "/nonexistent/event99".into());
        let start = std::time::Instant::now();
        while t.view.error.is_none() && start.elapsed() < std::time::Duration::from_secs(2) {
            t.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            t.view
                .error
                .clone()
                .unwrap_or_default()
                .contains("does not exist")
        );
        assert!(t.failed_for(Duration::ZERO));
    }
}
