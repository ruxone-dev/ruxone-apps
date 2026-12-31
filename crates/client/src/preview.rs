// SPDX-License-Identifier: GPL-2.0-or-later
//! The live stick preview of the Tune views: sticks and
//! triggers **before** tuning, from `PreviewInput` / `InputPreview`
//! (interface 1.8), and where the driver's own shaping puts them.
//!
//! The signal belongs to the interface, not to one driver. A service that
//! does not offer it (a kernel backend, a service older than 1.8, a driver
//! that keeps no tuning) leaves the preview [`PreviewState::Unsupported`];
//! apps then fall back to the controller's input device, which shows the
//! input after tuning.
//!
//! Everything that touches the bus runs on threads of the preview, so
//! starting, polling and dropping one never blocks a UI.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ruxone_ipc::shaping::{Curve as DriverCurve, StickTuning, TriggerTuning};
use ruxone_ipc::{CONTROLLER_INTERFACE, features};
use zbus::MatchRule;
use zbus::blocking::MessageIterator;
use zbus::message::Type as MessageType;

use crate::client::Client;
use crate::deadzone::{Rest, RestStep};
use crate::error::ClientError;
use crate::model::{Controller, Status};
use crate::tuning::{Curve, Setting, TuneValue};
use crate::wording;

/// The interface minor version that has `PreviewInput`.
pub const PREVIEW_SINCE: u32 = 8;
/// How long each `PreviewInput` asks for; renewed well before it ends.
const ASK_SECONDS: u32 = 5;
const RENEW: Duration = Duration::from_secs(3);

/// Full deflection of a stick and full pull of a trigger, as signalled.
pub const STICK_FULL: f64 = 32767.0;
pub const TRIGGER_FULL: f64 = 1023.0;

/// One `InputPreview`: sticks −32768 … 32767 with Y up negative (as the
/// input device reports it), triggers 0 … 1023, all before tuning.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RawInput {
    pub left: (i16, i16),
    pub right: (i16, i16),
    pub triggers: (u16, u16),
}

/// Which stick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stick {
    Left,
    Right,
}

impl RawInput {
    pub fn stick(&self, s: Stick) -> (i16, i16) {
        match s {
            Stick::Left => self.left,
            Stick::Right => self.right,
        }
    }

    /// −1 … 1 on both axes (Y down positive, as drawn).
    pub fn stick_unit(&self, s: Stick) -> (f64, f64) {
        let (x, y) = self.stick(s);
        unit(i32::from(x), i32::from(y))
    }

    /// 0 … 1.
    pub fn trigger_unit(&self, s: Stick) -> f64 {
        let v = match s {
            Stick::Left => self.triggers.0,
            Stick::Right => self.triggers.1,
        };
        (f64::from(v) / TRIGGER_FULL).clamp(0.0, 1.0)
    }
}

/// A stick position as −1 … 1 on both axes.
pub fn unit(x: i32, y: i32) -> (f64, f64) {
    let f = |v: i32| (f64::from(v) / STICK_FULL).clamp(-1.0, 1.0);
    (f(x), f(y))
}

/// Where the driver puts a stick with these settings (`get` reads a
/// setting, e.g. a change not yet saved): the driver's own arithmetic.
pub fn shape_stick(get: impl Fn(Setting) -> TuneValue, s: Stick, x: i16, y: i16) -> (i32, i32) {
    let [inner, outer, curve, strength, invert] = match s {
        Stick::Left => [
            Setting::LeftInner,
            Setting::LeftOuter,
            Setting::LeftCurve,
            Setting::LeftCurveStrength,
            Setting::LeftInvertY,
        ],
        Stick::Right => [
            Setting::RightInner,
            Setting::RightOuter,
            Setting::RightCurve,
            Setting::RightCurveStrength,
            Setting::RightInvertY,
        ],
    };
    let pct = |k: Setting, d: u8| get(k).percent().unwrap_or(d);
    let tuning = StickTuning {
        inner: pct(inner, 0).min(50),
        outer: pct(outer, 100).clamp(50, 100),
        curve: match get(curve) {
            TuneValue::Curve(Curve::Smooth) => DriverCurve::Smooth,
            TuneValue::Curve(Curve::Aggressive) => DriverCurve::Aggressive,
            _ => DriverCurve::Linear,
        },
        curve_strength: pct(strength, 100).min(100),
        invert_y: matches!(get(invert), TuneValue::Switch(true)),
    };
    // Keep a valid pair even while a change of the other end is in flight.
    let tuning = StickTuning {
        inner: tuning.inner.min(tuning.outer.saturating_sub(1)),
        ..tuning
    };
    tuning.apply(i32::from(x), i32::from(y))
}

/// Where the driver puts a trigger pull (0 … 1023) with these settings.
pub fn shape_trigger(get: impl Fn(Setting) -> TuneValue, s: Stick, v: u16) -> i32 {
    let (start, end) = match s {
        Stick::Left => (Setting::LeftTriggerStart, Setting::LeftTriggerEnd),
        Stick::Right => (Setting::RightTriggerStart, Setting::RightTriggerEnd),
    };
    let low = get(start).percent().unwrap_or(0).min(50);
    let high = get(end).percent().unwrap_or(100).clamp(50, 100);
    TriggerTuning {
        low: low.min(high.saturating_sub(1)),
        high,
    }
    .apply(i32::from(v))
}

/// Sticks (−1 … 1, Y down positive) and triggers (0 … 1) as drawn. Each
/// stick is the one under the thumb, also with the sticks swapped, so that
/// it fits the settings it is drawn with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Live {
    pub left: (f64, f64),
    pub right: (f64, f64),
    pub triggers: (f64, f64),
}

impl Live {
    /// From what games get: with `swapped` sticks the left axes are the
    /// right stick's.
    #[cfg(feature = "input")]
    fn from_games(
        left: (f64, f64),
        right: (f64, f64),
        triggers: (f64, f64),
        swapped: bool,
    ) -> Self {
        let (left, right) = if swapped {
            (right, left)
        } else {
            (left, right)
        };
        Self {
            left,
            right,
            triggers,
        }
    }

    pub fn stick(&self, s: Stick) -> (f64, f64) {
        match s {
            Stick::Left => self.left,
            Stick::Right => self.right,
        }
    }

    pub fn trigger(&self, s: Stick) -> f64 {
        match s {
            Stick::Left => self.triggers.0,
            Stick::Right => self.triggers.1,
        }
    }
}

/// Where the Tune view's live input comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveSource {
    /// The driver's preview: `raw` before tuning, `out` after.
    Preview,
    /// The input device (no preview from this driver): `out` only.
    InputDevice,
    /// Waiting for the preview or the input device.
    Starting,
    /// Nothing to show, and why.
    Unavailable(String),
}

/// What the Tune view's live picture shows.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveView {
    pub source: LiveSource,
    /// Before tuning (preview only).
    pub raw: Option<Live>,
    /// After tuning: what games see.
    pub out: Option<Live>,
}

impl LiveView {
    /// From a preview sample, with the settings the view shows now.
    pub fn from_preview(sample: RawInput, get: impl Fn(Setting) -> TuneValue) -> Self {
        let raw = Live {
            left: sample.stick_unit(Stick::Left),
            right: sample.stick_unit(Stick::Right),
            triggers: (
                sample.trigger_unit(Stick::Left),
                sample.trigger_unit(Stick::Right),
            ),
        };
        let stick = |s: Stick| {
            let (x, y) = sample.stick(s);
            let (x, y) = shape_stick(&get, s, x, y);
            unit(x, y)
        };
        let trigger = |s: Stick, v: u16| {
            (f64::from(shape_trigger(&get, s, v)) / TRIGGER_FULL).clamp(0.0, 1.0)
        };
        Self {
            source: LiveSource::Preview,
            raw: Some(raw),
            out: Some(Live {
                left: stick(Stick::Left),
                right: stick(Stick::Right),
                triggers: (
                    trigger(Stick::Left, sample.triggers.0),
                    trigger(Stick::Right, sample.triggers.1),
                ),
            }),
        }
    }

    pub fn without(source: LiveSource) -> Self {
        Self {
            source,
            raw: None,
            out: None,
        }
    }
}

/// The Tune views' live input for `c`: the driver's preview (before and
/// after tuning, shaped with `get`), else the input device while the
/// preview is not live (after tuning only: a kernel driver, a refused or
/// failed preview), else why not.
#[cfg(feature = "input")]
pub fn live_view(
    c: &Controller,
    preview: Option<&StickPreview>,
    input: Option<&crate::input::InputTest>,
    get: impl Fn(Setting) -> TuneValue,
) -> LiveView {
    use crate::ControllerState;
    if c.state() != Some(ControllerState::Connected) {
        return LiveView::without(LiveSource::Unavailable(
            "the controller is not connected".into(),
        ));
    }
    let preview = preview.filter(|p| p.controller == c.path);
    let why = match preview.map(StickPreview::state) {
        Some(PreviewState::Live) => {
            if let Some(p) = preview {
                return LiveView::from_preview(p.sample(), get);
            }
            None
        }
        Some(PreviewState::Failed(w) | PreviewState::Unsupported(w)) => Some(w),
        Some(PreviewState::Starting) | None => None,
    };
    let input = input.filter(|t| t.controller == c.path && !c.input_device.is_empty());
    match (input, why) {
        (Some(t), _) if t.view.error.is_none() => {
            let pose = crate::pose::Pose::from_input(&t.view, &c.model);
            LiveView {
                source: LiveSource::InputDevice,
                raw: None,
                out: Some(Live::from_games(
                    pose.left,
                    pose.right,
                    pose.triggers,
                    get(Setting::SwapSticks) == TuneValue::Switch(true),
                )),
            }
        }
        (Some(t), Some(_)) => LiveView::without(LiveSource::Unavailable(
            t.view.error.clone().unwrap_or_default(),
        )),
        (None, Some(why)) => LiveView::without(LiveSource::Unavailable(why)),
        (_, None) => LiveView::without(LiveSource::Starting),
    }
}

/// Where a preview stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreviewState {
    /// Asking the service.
    Starting,
    /// Samples arrive (only when something moves; centred until then).
    Live,
    /// The service has no preview: fall back to the input device.
    Unsupported(String),
    /// It stopped; tried again after a while.
    Failed(String),
}

struct Shared {
    state: PreviewState,
    sample: RawInput,
    /// Bumped on every change, so `poll` can tell.
    generation: u64,
    failed_at: Option<Instant>,
    /// The measurement of the resting sticks, while one is wanted.
    rest: Option<Rest>,
}

/// A running preview of one controller. Dropping it stops the preview
/// (`PreviewInput(0)`) and closes its connection.
pub struct StickPreview {
    /// The controller (object path) it belongs to.
    pub controller: String,
    shared: Arc<Mutex<Shared>>,
    seen: u64,
    stop: Option<Sender<()>>,
    /// Refused before asking the service (see [`refusal`]): worth a new
    /// start once the service reports otherwise.
    prechecked: bool,
}

impl Drop for StickPreview {
    fn drop(&mut self) {
        // Wakes the worker, which says stop and closes the connection.
        drop(self.stop.take());
    }
}

/// Why the service is not even asked for a preview, if so. Without a
/// feature list, a controller without tuning is the sign that there is none.
fn refusal(s: &Status, c: &Controller) -> Option<&'static str> {
    let s = &s.for_controller(c);
    if s.minor_version() < PREVIEW_SINCE {
        Some("the driver service is older than interface 1.8")
    } else if s.features.is_none() && !c.has_tuning() {
        Some("this driver keeps no tuning")
    } else {
        wording::not_offered(s, features::PREVIEW)
    }
}

impl StickPreview {
    /// Start previewing `controller` of `status` (a read of `client`'s
    /// service). A service without the preview is not asked for it.
    pub fn start(client: &Client, status: &Status, controller: &Controller) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            state: PreviewState::Starting,
            sample: RawInput::default(),
            generation: 1,
            failed_at: None,
            rest: None,
        }));
        let mut preview = Self {
            controller: controller.path.clone(),
            shared: Arc::clone(&shared),
            seen: 0,
            stop: None,
            prechecked: false,
        };
        if let Some(why) = refusal(status, controller) {
            preview.prechecked = true;
            preview.set(PreviewState::Unsupported(why.into()));
            return preview;
        }
        let (tx, rx) = mpsc::channel::<()>();
        preview.stop = Some(tx);
        let client = client.clone();
        let c = controller.clone();
        let spawned = std::thread::Builder::new()
            .name("ruxone-preview".into())
            .spawn(move || worker(&client, &c, &shared, &rx));
        if let Err(e) = spawned {
            preview.set(PreviewState::Failed(format!("cannot start a thread: {e}")));
        }
        preview
    }

    fn set(&self, state: PreviewState) {
        let mut s = lock(&self.shared);
        set_state(&mut s, state);
    }

    /// Whether a new preview should replace this one: another controller,
    /// failed `retry` ago, or refused up front although the service now
    /// has what it lacked (tuning reported late, service upgraded).
    pub fn outdated(&self, s: &Status, c: &Controller, retry: Duration) -> bool {
        self.controller != c.path
            || self.failed_for(retry)
            || (self.prechecked && refusal(s, c).is_none())
    }

    /// True when the state or the sample changed since the last call.
    pub fn poll(&mut self) -> bool {
        let g = lock(&self.shared).generation;
        let changed = g != self.seen;
        self.seen = g;
        changed
    }

    pub fn state(&self) -> PreviewState {
        lock(&self.shared).state.clone()
    }

    /// The newest sample; centred until the first one arrives.
    pub fn sample(&self) -> RawInput {
        lock(&self.shared).sample
    }

    /// Live, with its newest sample.
    pub fn live(&self) -> Option<RawInput> {
        let s = lock(&self.shared);
        (s.state == PreviewState::Live).then_some(s.sample)
    }

    /// Begin to measure where the sticks rest (see [`crate::deadzone`]), anew
    /// if one runs. It ends with the preview.
    pub fn measure_rest(&self) {
        lock(&self.shared).rest = Some(Rest::default());
    }

    /// How far the measurement is; `None` without one, or while the
    /// preview is not live.
    pub fn rest(&self) -> Option<RestStep> {
        let s = &mut *lock(&self.shared);
        if s.state != PreviewState::Live {
            return None;
        }
        s.rest.as_mut().map(|r| r.step(Instant::now()))
    }

    /// It failed at least `after` ago (time to start a new one).
    pub fn failed_for(&self, after: Duration) -> bool {
        lock(&self.shared)
            .failed_at
            .is_some_and(|t| t.elapsed() >= after)
    }
}

fn lock(m: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_state(s: &mut Shared, state: PreviewState) {
    if s.state == state {
        return;
    }
    if matches!(state, PreviewState::Failed(_)) {
        s.failed_at.get_or_insert_with(Instant::now);
    }
    s.state = state;
    s.generation += 1;
}

fn fail(shared: &Mutex<Shared>, e: &ClientError) {
    let state = match e {
        // Refused by polkit (an inactive or remote session): asking again
        // every few seconds would not help; the input device stands in.
        ClientError::NotSupported(m) | ClientError::NotAuthorized(m) => {
            PreviewState::Unsupported(m.clone())
        }
        other => PreviewState::Failed(other.to_string()),
    };
    set_state(&mut lock(shared), state);
}

/// Own connection, signal listener, `PreviewInput` renewals; on stop (the
/// preview dropped) `PreviewInput(0)` and the connection closes.
fn worker(parent: &Client, c: &Controller, shared: &Arc<Mutex<Shared>>, stop: &mpsc::Receiver<()>) {
    let client = match parent.own_connection() {
        Ok(c) => c,
        Err(e) => return fail(shared, &e),
    };
    if let Err(e) = listen(&client, c, shared) {
        return fail(shared, &e);
    }
    loop {
        match client.preview_input(c, ASK_SECONDS) {
            Ok(()) => set_state(&mut lock(shared), PreviewState::Live),
            Err(e) => {
                fail(shared, &e);
                client.close();
                return;
            }
        }
        match stop.recv_timeout(RENEW) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = client.preview_input(c, 0);
    client.close();
}

/// A thread that keeps the newest `InputPreview` of `c` from its service.
/// It ends when the connection closes.
fn listen(client: &Client, c: &Controller, shared: &Arc<Mutex<Shared>>) -> Result<(), ClientError> {
    let mut rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(CONTROLLER_INTERFACE)?
        .member("InputPreview")?
        .path(c.path.as_str())?;
    if !c.owner.is_empty() {
        rule = rule.sender(c.owner.as_str())?;
    }
    let iter = MessageIterator::for_match_rule(rule.build(), client.connection(), Some(64))?;
    let shared = Arc::clone(shared);
    std::thread::Builder::new()
        .name("ruxone-preview-in".into())
        .spawn(move || {
            for msg in iter {
                let Ok(msg) = msg else { break };
                let Ok((lx, ly, rx, ry, lt, rt)) =
                    msg.body().deserialize::<(i16, i16, i16, i16, u16, u16)>()
                else {
                    continue;
                };
                let mut s = lock(&shared);
                s.sample = RawInput {
                    left: (lx, ly),
                    right: (rx, ry),
                    triggers: (lt, rt),
                };
                let raw = s.sample;
                if let Some(rest) = s.rest.as_mut() {
                    rest.sample(raw, Instant::now());
                }
                s.generation += 1;
            }
        })
        .map_err(|e| ClientError::Failed(format!("cannot start a thread: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "input")]
    #[test]
    fn swapped_sticks_are_drawn_where_they_are_pushed() {
        let (left, right) = ((0.5, 0.0), (0.0, -1.0));
        let live = Live::from_games(left, right, (0.2, 0.0), false);
        assert_eq!((live.left, live.right), (left, right));
        let live = Live::from_games(left, right, (0.2, 0.0), true);
        assert_eq!((live.left, live.right), (right, left));
        assert_eq!(live.triggers, (0.2, 0.0), "triggers stay");
    }

    #[test]
    fn shaping_follows_the_driver() {
        let defaults = |s: Setting| s.default_value();
        assert_eq!(
            shape_stick(defaults, Stick::Left, 1000, -2000),
            (1000, -2000)
        );
        let tuned = |s: Setting| match s {
            Setting::LeftInner => TuneValue::Percent(20),
            Setting::LeftInvertY => TuneValue::Switch(true),
            other => other.default_value(),
        };
        // Inside the deadzone: centred (then Y mirrored like xone: !0 = -1).
        assert_eq!(shape_stick(tuned, Stick::Left, 3000, 3000), (0, -1));
        // Full deflection stays full.
        assert_eq!(shape_stick(tuned, Stick::Left, 32767, 0), (32767, -1));
        // A curve at half strength is half way between the line and the curve.
        let curved = |strength| {
            move |s: Setting| match s {
                Setting::RightCurve => TuneValue::Curve(Curve::Smooth),
                Setting::RightCurveStrength => TuneValue::Percent(strength),
                other => other.default_value(),
            }
        };
        let right = |strength| shape_stick(curved(strength), Stick::Right, 16384, 0).0;
        assert_eq!([right(0), right(50), right(100)], [16384, 12288, 8192]);
        // The right stick keeps its defaults.
        assert_eq!(shape_stick(tuned, Stick::Right, 3000, 3000), (3000, 3000));
        let trig = |s: Setting| match s {
            Setting::RightTriggerStart => TuneValue::Percent(10),
            Setting::RightTriggerEnd => TuneValue::Percent(90),
            other => other.default_value(),
        };
        assert_eq!(shape_trigger(trig, Stick::Right, 50), 0);
        assert_eq!(shape_trigger(trig, Stick::Right, 1000), 1023);
        assert_eq!(shape_trigger(trig, Stick::Left, 50), 50);
    }

    #[test]
    fn refusals_fall_back_and_failures_retry() {
        let shared = Mutex::new(Shared {
            state: PreviewState::Starting,
            sample: RawInput::default(),
            generation: 0,
            failed_at: None,
            rest: None,
        });
        fail(&shared, &ClientError::NotAuthorized("no".into()));
        assert!(matches!(lock(&shared).state, PreviewState::Unsupported(_)));
        assert!(lock(&shared).failed_at.is_none());
        fail(&shared, &ClientError::NotReady("later".into()));
        assert!(matches!(lock(&shared).state, PreviewState::Failed(_)));
        assert!(lock(&shared).failed_at.is_some());
    }

    #[test]
    fn units() {
        let r = RawInput {
            left: (i16::MAX, i16::MIN),
            right: (0, 0),
            triggers: (1023, 0),
        };
        assert_eq!(r.stick_unit(Stick::Left), (1.0, -1.0));
        assert_eq!(r.stick_unit(Stick::Right), (0.0, 0.0));
        assert!((r.trigger_unit(Stick::Left) - 1.0).abs() < 1e-9);
    }
}
