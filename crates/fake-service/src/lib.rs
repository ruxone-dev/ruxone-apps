// SPDX-License-Identifier: GPL-2.0-or-later
//! Development only, never packaged: the real `org.ruxone.Manager1` server
//! (`ruxone_ipc::server`) in front of a scripted backend instead of a
//! receiver, plus a private `dbus-daemon` for tests.
//!
//! The backend acts on commands as a driver would (pairing window, a new
//! controller pairing while it is open, disconnect), so apps can be tried
//! and tested without hardware. Nothing it shows is a hardware result.

mod calls;
mod fixed;
mod installer;

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command as Process, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruxone_ipc::chatpad::Chatpads;
use ruxone_ipc::features;
use ruxone_ipc::idle::IdleSetting;
use ruxone_ipc::names::NameStore;
use ruxone_ipc::server::{Authorization, Config, Handle, KernelFeatures, Server, StartError};
use ruxone_ipc::trigger_rumble::TriggerRumble;
use ruxone_ipc::tuning::TuningStore;
use ruxone_ipc::wake::WakeSetting;
use ruxone_ipc::{
    ControllerInfo, ControllerState, IdInfo, ReceiverInfo, ReceiverState, Role, Snapshot,
};
use zbus::blocking::connection::Builder;

pub use calls::{Call, CallLog};
pub use fixed::{FixedService, Versions};
pub use installer::FakeInstaller;
/// What [`FakeService::commands`] lists, and what [`Sticks::At`] shows.
pub use ruxone_ipc::{Command, RawSticks};

/// A private bus (`dbus-daemon`) for one test, stopped on drop.
pub struct TestBus {
    child: Child,
    dir: PathBuf,
    pub address: String,
}

impl TestBus {
    /// `None` (with a note on stderr) when `dbus-daemon` is not installed,
    /// so tests can skip instead of failing on machines without it. With
    /// `RUXONE_REQUIRE_DBUS=1` a missing daemon panics instead, so a run
    /// that must exercise the bus cannot pass silently.
    pub fn start() -> Option<Self> {
        let bus = Self::try_start();
        assert!(
            bus.is_some() || std::env::var_os("RUXONE_REQUIRE_DBUS").is_none(),
            "RUXONE_REQUIRE_DBUS is set but no private dbus-daemon could be started"
        );
        bus
    }

    fn try_start() -> Option<Self> {
        let dir = std::env::temp_dir().join(format!(
            "ruxone-testbus-{}-{}",
            std::process::id(),
            unique()
        ));
        std::fs::create_dir_all(&dir).ok()?;
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
        )
        .ok()?;
        let child = Process::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--nopidfile", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: cannot start dbus-daemon: {e}");
                let _ = std::fs::remove_dir_all(&dir);
                return None;
            }
        };
        let mut line = String::new();
        let read = child
            .stdout
            .take()
            .map(|out| BufReader::new(out).read_line(&mut line));
        if !matches!(read, Some(Ok(n)) if n > 0) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&dir);
            eprintln!("skipping: dbus-daemon printed no address");
            return None;
        }
        Some(Self {
            child,
            dir,
            address: line.trim().to_owned(),
        })
    }
}

impl Drop for TestBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn unique() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Microseconds since the Unix epoch.
pub fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// Between the answered pair request (window closed) and the
/// association, longer than the client's settle time on purpose.
pub const ASSOCIATE_DELAY: Duration = Duration::from_millis(400);

/// What the scripted backend does on its own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Behaviour {
    /// While pairing is open, a new controller pairs after this long
    /// (connecting → authenticating → connected, then its ID).
    pub pair_after: Option<Duration>,
    /// Time per controller step while it connects.
    pub step: Duration,
    /// How long the driver takes to act on a request the service accepted.
    pub react_after: Duration,
    /// The firmware installer; `None`: the service has none, so it does
    /// not offer the download. Read when the service starts.
    pub installer: Option<Installer>,
    /// The idle time as fixed on the driver's command line, in minutes;
    /// `None`: clients can change it. Read when the service starts.
    pub idle_fixed: Option<u32>,
    /// What the preview shows.
    pub sticks: Sticks,
}

/// The sticks and triggers of every controller, for the preview.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sticks {
    /// [`demo_sticks`]: always on the move.
    #[default]
    Moving,
    /// [`resting_sticks`]: moved now and then, else at rest.
    Resting,
    At(RawSticks),
}

impl Sticks {
    fn at(self, t: f64) -> RawSticks {
        match self {
            Sticks::Moving => demo_sticks(t),
            Sticks::Resting => resting_sticks(t),
            Sticks::At(raw) => raw,
        }
    }
}

/// Stands in for `ruxone-firmware@.service`: downloads and writes nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Installer {
    pub takes: Duration,
    /// `ok` or `error WORD` (`docs/dbus.md` of ruxone-us). After `ok` the
    /// receiver starts and is ready a moment later.
    pub answer: &'static str,
}

/// From `ok` to `starting` to `ready`: the driver looks every 5 s; faster
/// here.
const FIRMWARE_FOUND: Duration = Duration::from_millis(500);

/// Answers on a socket of its own until the service stops.
fn run_installer(
    installer: Installer,
    socket: &std::path::Path,
    backend: Arc<Mutex<Backend>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<()>> {
    use std::io::Write;
    let listener = std::os::unix::net::UnixListener::bind(socket)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("fake-installer".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let mut request = String::new();
                let _ = stream.set_nonblocking(false);
                let _ = BufReader::new(&stream).read_line(&mut request);
                let started = Instant::now();
                while started.elapsed() < installer.takes && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = writeln!(stream, "{}", installer.answer);
                drop(stream);
                if installer.answer != "ok" {
                    continue;
                }
                for state in [ReceiverState::Starting, ReceiverState::Ready] {
                    std::thread::sleep(FIRMWARE_FOUND);
                    let mut b = backend.lock().unwrap_or_else(PoisonError::into_inner);
                    b.snapshot.receiver = ReceiverInfo {
                        state,
                        ..ready_receiver()
                    };
                }
            }
        })
}

struct Backend {
    snapshot: Snapshot,
    commands: Vec<Command>,
    /// Accepted requests and when they arrived, oldest first.
    waiting: VecDeque<(Instant, Command)>,
    next_key: u64,
    pairing_since: Option<Instant>,
    /// A pair request was answered: the controller associates then.
    associate_at: Option<Instant>,
    /// Controllers walking through the connect steps: key, next step at.
    joining: Vec<(u64, Instant)>,
    behaviour: Behaviour,
}

/// A kernel driver that has only some features, served as `ruxoned` does:
/// the service refuses the rest and lists what is left.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Kernel {
    /// `ruxone` or `ruxone_c`.
    pub backend: String,
    /// What the module reports (words of [`ruxone_ipc::features`]). The
    /// service adds `names` with `serial`, `preview` with `input` and
    /// `rumble-strength`, and tuning, profiles and button map with all three.
    pub features: Vec<String>,
}

impl Kernel {
    pub fn new(backend: &str, features: &[&str]) -> Self {
        Self {
            backend: backend.into(),
            features: features.iter().map(|&f| f.into()).collect(),
        }
    }

    /// An early kernel module: it pairs, sends input and rumbles, and
    /// little else.
    pub fn reduced() -> Self {
        use features::{INPUT, NAMES, PAIRING, RUMBLE, SERIAL};
        Self::new("ruxone", &[PAIRING, INPUT, RUMBLE, SERIAL, NAMES])
    }

    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    /// `snapshot` without what this driver cannot know.
    fn limit(&self, mut snapshot: Snapshot) -> Snapshot {
        let pairing = self.has(features::PAIRING);
        if !pairing {
            snapshot.receiver.pairing = false;
            snapshot.receiver.pairing_ends_at = 0;
        }
        for c in &mut snapshot.controllers {
            c.paired &= pairing;
            if !self.has(features::SERIAL)
                && let Some(id) = &mut c.id
            {
                id.stable = false;
            }
            if !self.has(features::BATTERY) {
                c.battery = None;
            }
            if !self.has(features::INPUT) {
                c.input_device.clear();
            }
        }
        // Kernel drivers offer headsets through ALSA, not here.
        snapshot.headsets.clear();
        snapshot
    }
}

/// The fake service: the real server, a scripted backend.
pub struct FakeService {
    backend: Arc<Mutex<Backend>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    installer: Option<JoinHandle<()>>,
    socket: Option<PathBuf>,
    server: Option<Server>,
    kernel: Option<Kernel>,
    role: Role,
}

impl FakeService {
    /// Serve on the bus at `address` (`None`: the session bus) and own
    /// the name; nobody is asked for authorization.
    pub fn start(
        address: Option<&str>,
        initial: Snapshot,
        behaviour: Behaviour,
    ) -> Result<Self, StartError> {
        Self::serve(address, initial, behaviour, None, Role::Receivers)
    }

    /// [`Self::start`] as the kernel service, with a driver that has only
    /// the features of `kernel`.
    pub fn start_kernel(
        address: Option<&str>,
        initial: Snapshot,
        behaviour: Behaviour,
        kernel: Kernel,
    ) -> Result<Self, StartError> {
        Self::serve(address, initial, behaviour, Some(kernel), Role::Receivers)
    }

    /// `ruxone-pads`: the service for controllers without a receiver, under
    /// its own name. Give them an origin, as [`on_cable`] does.
    pub fn start_pads(
        address: Option<&str>,
        initial: Snapshot,
        behaviour: Behaviour,
    ) -> Result<Self, StartError> {
        use features::{INPUT, RUMBLE, RUMBLE_STRENGTH, SERIAL};
        let kernel = Kernel::new("ruxone-pads", &[INPUT, RUMBLE, RUMBLE_STRENGTH, SERIAL]);
        Self::serve(address, initial, behaviour, Some(kernel), Role::Pads)
    }

    fn serve(
        address: Option<&str>,
        initial: Snapshot,
        behaviour: Behaviour,
        kernel: Option<Kernel>,
        role: Role,
    ) -> Result<Self, StartError> {
        let pads = role == Role::Pads;
        let builder = match address {
            Some(a) => Builder::address(a)?,
            None => Builder::session()?,
        };
        let tuning = TuningStore::in_memory();
        let socket = behaviour.installer.map(|_| {
            let name = format!("ruxone-fake-firmware-{}-{}", std::process::id(), unique());
            std::env::temp_dir().join(name)
        });
        // With a kernel driver the server drops the settings it has no
        // feature for.
        let config = Config {
            backend: kernel
                .as_ref()
                .map_or_else(|| "ruxone-us".into(), |k| k.backend.clone()),
            backend_version: "0.1.0-fake".into(),
            supported_products: if pads { Vec::new() } else { vec![0x02fe] },
            names: NameStore::in_memory(),
            controller_wake: (!pads).then(|| WakeSetting::in_memory(true)),
            idle_power_off: (!pads).then(|| {
                behaviour
                    .idle_fixed
                    .map_or_else(IdleSetting::in_memory, IdleSetting::fixed)
            }),
            trigger_rumble: (!pads).then(TriggerRumble::in_memory),
            chatpads: (!pads).then(Chatpads::in_memory),
            tuning: Some(tuning.clone()),
            firmware: socket.clone(),
        };
        let server = match &kernel {
            None => Server::serve(builder, config, Authorization::Open, true)?,
            Some(k) => {
                let offers = KernelFeatures {
                    tokens: k.features.iter().cloned().collect::<HashSet<_>>(),
                    lights: (!pads).then_some(tuning),
                };
                let serve = if pads {
                    Server::serve_pads
                } else {
                    Server::serve_kernel
                };
                serve(builder, config, Authorization::Open, true, offers)?
            }
        };
        let next_key = initial.controllers.iter().map(|c| c.key).max().unwrap_or(0) + 1;
        let backend = Arc::new(Mutex::new(Backend {
            snapshot: initial,
            commands: Vec::new(),
            waiting: VecDeque::new(),
            next_key,
            pairing_since: None,
            associate_at: None,
            joining: Vec::new(),
            behaviour,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let handle = server.handle();
        let limits = kernel.clone();
        let thread = {
            let backend = Arc::clone(&backend);
            let stop = Arc::clone(&stop);
            std::thread::Builder::new()
                .name("fake-backend".into())
                .spawn(move || {
                    let started = Instant::now();
                    let mut last_preview = started;
                    while !stop.load(Ordering::Relaxed) {
                        {
                            let mut b = backend.lock().unwrap_or_else(PoisonError::into_inner);
                            while let Some(cmd) = handle.try_command() {
                                b.waiting.push_back((Instant::now(), cmd));
                            }
                            b.react();
                            b.tick();
                            let snapshot = b.snapshot.clone();
                            handle.publish(match &limits {
                                Some(k) => k.limit(snapshot),
                                None => snapshot,
                            });
                            if last_preview.elapsed() >= PREVIEW_GAP {
                                last_preview = Instant::now();
                                let raw = b.behaviour.sticks.at(started.elapsed().as_secs_f64());
                                for c in &b.snapshot.controllers {
                                    if c.state == ControllerState::Connected
                                        && handle.preview_wanted(c.key)
                                    {
                                        handle.preview(c.key, raw);
                                    }
                                }
                            }
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                })
                .map_err(|e| StartError::Bus(zbus::Error::Failure(e.to_string())))?
        };
        let installer = match behaviour.installer.zip(socket.as_ref()) {
            Some((i, path)) => Some(
                run_installer(i, path, Arc::clone(&backend), Arc::clone(&stop))
                    .map_err(|e| StartError::Bus(zbus::Error::Failure(e.to_string())))?,
            ),
            None => None,
        };
        Ok(Self {
            backend,
            stop,
            thread: Some(thread),
            installer,
            socket,
            server: Some(server),
            kernel,
            role,
        })
    }

    /// Another receiver, `receiver<index>`, showing `snapshot` (published
    /// once, not scripted); requests for it arrive at the returned handle.
    pub fn add_receiver(&self, index: u32, snapshot: Snapshot) -> Option<Handle> {
        let handle = self.server.as_ref()?.receiver(index);
        handle.publish(match &self.kernel {
            Some(k) => k.limit(snapshot),
            None => snapshot,
        });
        Some(handle)
    }

    /// Change the backend's state; published on the next pass (≤ 10 ms).
    pub fn update(&self, change: impl FnOnce(&mut Snapshot)) {
        let mut b = self.backend.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut b.snapshot);
    }

    /// Change what the backend does on its own.
    pub fn set_behaviour(&self, behaviour: Behaviour) {
        self.backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .behaviour = behaviour;
    }

    /// The receiver session restarts, as after resume: `starting`, and
    /// every controller object is gone. Returns the controllers as they
    /// were; bring them back with [`Self::reassociate`].
    pub fn restart_session(&self) -> Vec<ControllerInfo> {
        let mut b = self.backend.lock().unwrap_or_else(PoisonError::into_inner);
        b.close_pairing();
        b.associate_at = None;
        b.joining.clear();
        b.snapshot.receiver.state = ReceiverState::Starting;
        b.snapshot.receiver.channel = 0;
        std::mem::take(&mut b.snapshot.controllers)
    }

    /// The receiver is ready and `pad` associated again in the next slot:
    /// a new object with the input node `input_device`, `connected` but
    /// not identified. Returns its key for [`Self::identify`].
    pub fn reassociate(&self, pad: &ControllerInfo, input_device: &str) -> u64 {
        let mut b = self.backend.lock().unwrap_or_else(PoisonError::into_inner);
        b.snapshot.receiver = ready_receiver();
        let key = b.next_key;
        b.next_key += 1;
        let slot = u8::try_from(b.snapshot.controllers.len() + 1).unwrap_or(u8::MAX);
        b.snapshot.controllers.push(ControllerInfo {
            key,
            slot,
            state: ControllerState::Connected,
            id: None,
            paired: false,
            connected_since: now_us(),
            input_device: input_device.to_owned(),
            ..pad.clone()
        });
        key
    }

    /// The ID of controller `key` was read.
    pub fn identify(&self, key: u64, id: Option<IdInfo>) {
        self.update(|s| {
            if let Some(c) = s.controllers.iter_mut().find(|c| c.key == key) {
                c.id = id;
            }
        });
    }

    /// Commands the driver acted on, oldest first.
    pub fn commands(&self) -> Vec<Command> {
        self.backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .commands
            .clone()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot
            .clone()
    }
}

impl Drop for FakeService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in [self.thread.take(), self.installer.take()] {
            let _ = t.map(JoinHandle::join);
        }
        if let Some(server) = self.server.take() {
            // The bus would free the name some time after the connection closes,
            // too late for a test that starts the next service at once.
            let _ = server.connection().release_name(self.role.bus_name());
        }
        if let Some(socket) = &self.socket {
            let _ = std::fs::remove_file(socket);
        }
    }
}

impl Backend {
    /// Act on the requests that waited long enough.
    fn react(&mut self) {
        while let Some((at, cmd)) = self.waiting.front().copied()
            && at.elapsed() >= self.behaviour.react_after
        {
            self.waiting.pop_front();
            self.apply(cmd);
        }
    }

    fn apply(&mut self, cmd: Command) {
        self.commands.push(cmd);
        let r = &mut self.snapshot.receiver;
        match cmd {
            Command::StartPairing { seconds } => {
                r.pairing = true;
                r.pairing_ends_at = now_us() + u64::from(seconds) * 1_000_000;
                self.pairing_since = Some(Instant::now());
            }
            Command::StopPairing => self.close_pairing(),
            Command::Disconnect { controller } => {
                self.snapshot.controllers.retain(|c| c.key != controller);
                self.joining.retain(|(k, _)| *k != controller);
            }
            Command::TestRumble { .. }
            | Command::SetGuideLed { .. }
            | Command::RumbleTriggers { .. } => {}
        }
    }

    fn close_pairing(&mut self) {
        self.snapshot.receiver.pairing = false;
        self.snapshot.receiver.pairing_ends_at = 0;
        self.pairing_since = None;
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let r = &self.snapshot.receiver;
        if r.pairing && r.pairing_ends_at != 0 && now_us() >= r.pairing_ends_at {
            self.close_pairing();
        }
        // A new controller answers the open pairing window: as in the real
        // driver, the window closes when its pair request is answered and
        // the controller associates a little later.
        if let (Some(since), Some(after)) = (self.pairing_since, self.behaviour.pair_after)
            && now.duration_since(since) >= after
            && self.snapshot.controllers.len() < 8
        {
            self.close_pairing();
            self.associate_at = Some(now + ASSOCIATE_DELAY);
        }
        if self.associate_at.is_some_and(|at| now >= at) {
            self.associate_at = None;
            let key = self.next_key;
            self.next_key += 1;
            let used: Vec<u8> = self.snapshot.controllers.iter().map(|c| c.slot).collect();
            let slot = (1..=8).find(|s| !used.contains(s)).unwrap_or(1);
            self.snapshot.controllers.push(ControllerInfo {
                key,
                slot,
                state: ControllerState::Connecting,
                connected_since: now_us(),
                paired: true,
                ..ControllerInfo::default()
            });
            self.joining.push((key, now + self.behaviour.step));
        }
        let step = self.behaviour.step;
        let mut done = Vec::new();
        for (key, at) in &mut self.joining {
            if now < *at {
                continue;
            }
            *at = now + step;
            let Some(c) = self.snapshot.controllers.iter_mut().find(|c| c.key == *key) else {
                done.push(*key);
                continue;
            };
            match c.state {
                ControllerState::Connecting if c.vendor_id == 0 => {
                    c.vendor_id = 0x045e;
                    c.product_id = 0x0b12;
                    c.firmware = Some(0x0517);
                }
                ControllerState::Connecting => c.state = ControllerState::Authenticating,
                ControllerState::Authenticating => {
                    c.state = ControllerState::Connected;
                    c.authenticated = true;
                }
                ControllerState::Connected => {
                    c.id = Some(fake_id(*key));
                    done.push(*key);
                }
                ControllerState::Failed => done.push(*key),
            }
        }
        self.joining.retain(|(k, _)| !done.contains(k));
    }
}

/// The fake's `InputPreview` rate, like the driver's (at most 30 a second).
const PREVIEW_GAP: Duration = Duration::from_millis(34);

/// Made-up stick and trigger motion for the preview at `t` seconds: the
/// left stick circles out to full and back through the centre, the right
/// one sways, the triggers pull in turn.
#[allow(clippy::cast_possible_truncation)]
pub fn demo_sticks(t: f64) -> RawSticks {
    let reach = 0.5 - 0.5 * (t * 0.35).cos();
    let axis = |v: f64| (v.clamp(-1.0, 1.0) * 32767.0).round() as i32;
    let pull = |v: f64| (v.clamp(0.0, 1.0) * 1023.0).round() as i32;
    RawSticks {
        left_x: axis((t * 1.1).cos() * reach),
        left_y: axis((t * 1.1).sin() * reach),
        right_x: axis((t * 0.7).sin() * 0.5),
        right_y: axis((t * 1.6).cos() * 0.35),
        left_trigger: pull((t * 0.9).sin()),
        right_trigger: pull((t * 0.9 + std::f64::consts::PI).sin()),
    }
}

/// Made-up worn sticks at `t` seconds: moved for 3 s, then at rest for 9 s,
/// a little off the centre and never quite still.
#[allow(clippy::cast_possible_truncation)]
pub fn resting_sticks(t: f64) -> RawSticks {
    let axis = |v: f64| (v * 32767.0).round() as i32;
    let turn = t % 12.0;
    if turn < 3.0 {
        let reach = (turn * std::f64::consts::FRAC_PI_3).sin();
        return RawSticks {
            left_x: axis((t * 4.0).cos() * reach),
            left_y: axis((t * 4.0).sin() * reach),
            right_x: axis((t * 3.0).sin() * reach),
            right_y: axis((t * 3.0).cos() * reach),
            ..RawSticks::default()
        };
    }
    RawSticks {
        left_x: axis(0.052 + 0.004 * (t * 23.0).sin()),
        left_y: axis(-0.031 + 0.003 * (t * 17.0).cos()),
        right_x: axis(0.011),
        right_y: axis(0.009 + 0.002 * (t * 19.0).sin()),
        ..RawSticks::default()
    }
}

/// A made-up, stable-looking ID for fake controller `key` (not derived
/// from anything real).
pub fn fake_id(key: u64) -> IdInfo {
    IdInfo {
        hex: format!(
            "{:016x}{:016x}",
            key.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            0xfa4e_0000_0000_0000_u64 | key
        ),
        stable: true,
    }
}

/// A ready receiver on channel 165 with the 02fe firmware.
pub fn ready_receiver() -> ReceiverInfo {
    ReceiverInfo {
        state: ReceiverState::Ready,
        vendor_id: 0x045e,
        product_id: 0x02fe,
        channel: 165,
        firmware_name: "FW_ACC_00U.bin".into(),
        firmware_sha256: "0".repeat(64),
        ..ReceiverInfo::default()
    }
}

/// A connected controller with its ID known.
// `..default()` stays even when every field is set, so the fake builds
// against older and newer `ruxone-ipc` versions of `ControllerInfo`.
#[allow(clippy::needless_update)]
pub fn connected(key: u64, slot: u8, product_id: u16) -> ControllerInfo {
    ControllerInfo {
        key,
        slot,
        state: ControllerState::Connected,
        authenticated: true,
        vendor_id: 0x045e,
        product_id,
        firmware: Some(0x0517),
        battery: Some(ruxone_ipc::BatteryInfo {
            kind: "rechargeable".into(),
            level: "normal".into(),
            charging_state: "charging".into(),
        }),
        id: Some(fake_id(key)),
        connected_since: now_us().saturating_sub(key * 300_000_000),
        paired: false,
        input_device: std::env::var("RUXONE_FAKE_INPUT").unwrap_or_default(),
        ..ControllerInfo::default()
    }
}

/// `pad` on a cable, run by `xpad` and offered by [`FakeService::start_pads`]:
/// tuned like any other, or only listed, as one with a layout that the
/// service does not know.
pub fn on_cable(pad: ControllerInfo, tunable: bool) -> ControllerInfo {
    let known = [features::INPUT, features::RUMBLE, features::NAMES];
    let mut list = known.to_vec();
    if pad.id.as_ref().is_some_and(|id| id.stable) {
        list.push(features::SERIAL);
    }
    if tunable {
        list.extend([
            features::RUMBLE_STRENGTH,
            features::TUNING,
            features::PROFILES,
            features::BUTTON_MAP,
            features::PREVIEW,
        ]);
    }
    ControllerInfo {
        slot: 0,
        firmware: None,
        battery: None,
        origin: Some(ruxone_ipc::Origin {
            connection: ruxone_ipc::connection::CABLE,
            driver: "xpad",
            features: list,
        }),
        ..pad
    }
}

/// A Series S that can be tuned and an Elite 2 that is only listed, both on
/// a cable.
pub fn cable() -> Snapshot {
    Snapshot {
        controllers: vec![
            on_cable(connected(3, 0, 0x0b12), true),
            on_cable(connected(4, 0, 0x0b00), false),
        ],
        ..Snapshot::default()
    }
}

/// Named scenarios for the binary and app tests.
pub fn scenario(name: &str) -> Option<Snapshot> {
    let receiver = |state: ReceiverState, detail: &str| ReceiverInfo {
        state,
        detail: detail.into(),
        ..ReceiverInfo::default()
    };
    Some(match name {
        "two-pads" => Snapshot {
            receiver: ready_receiver(),
            controllers: vec![connected(1, 1, 0x02ea), connected(2, 2, 0x0b12)],
            ..Snapshot::default()
        },
        "low-battery" => {
            let battery = |kind: &str, level: &str, charging: &str| {
                Some(ruxone_ipc::BatteryInfo {
                    kind: kind.into(),
                    level: level.into(),
                    charging_state: charging.into(),
                })
            };
            let mut pads = vec![connected(1, 1, 0x02ea), connected(2, 2, 0x0b12)];
            pads[0].battery = battery("standard", "low", "discharging");
            pads[1].battery = battery("rechargeable", "low", "charging");
            Snapshot {
                receiver: ready_receiver(),
                controllers: pads,
                ..Snapshot::default()
            }
        }
        "ready" => Snapshot {
            receiver: ready_receiver(),
            ..Snapshot::default()
        },
        "absent" => Snapshot {
            receiver: receiver(ReceiverState::Absent, ""),
            ..Snapshot::default()
        },
        "busy" => Snapshot {
            receiver: ReceiverInfo {
                vendor_id: 0x045e,
                product_id: 0x02fe,
                ..receiver(ReceiverState::Busy, "receiver bound to mt76x2u")
            },
            ..Snapshot::default()
        },
        "no-firmware" => Snapshot {
            receiver: ReceiverInfo {
                vendor_id: 0x045e,
                product_id: 0x02fe,
                ..receiver(ReceiverState::NoFirmware, "firmware file not found")
            },
            ..Snapshot::default()
        },
        "failed" => Snapshot {
            receiver: ready_receiver(),
            controllers: vec![
                connected(1, 1, 0x02ea),
                ControllerInfo {
                    state: ControllerState::Failed,
                    authenticated: false,
                    id: None,
                    ..connected(2, 2, 0x0b12)
                },
            ],
            ..Snapshot::default()
        },
        _ => return None,
    })
}

pub const SCENARIOS: &[&str] = &[
    "two-pads",
    "low-battery",
    "ready",
    "absent",
    "busy",
    "no-firmware",
    "failed",
];
