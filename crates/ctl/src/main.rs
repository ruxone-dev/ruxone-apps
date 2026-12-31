// SPDX-License-Identifier: GPL-2.0-or-later
//! `ruxonectl`: status and control of a ruxone driver from the command
//! line, through `org.ruxone.Manager1`. Plain text for people, `--json` for
//! scripts, `watch` as an event stream for status bars, and the shared
//! exit codes (ruxone-us docs/dbus.md).

use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use ruxone_client::pairing::{ASSOCIATE, FINISH};
use ruxone_client::resolve::{find_controller, find_controller_exact};
use ruxone_client::wording::{self, now_us};
use ruxone_client::{
    Bus, Client, ClientError, Controller, ControllerState, DEFAULT_PROFILE, Event, Status, exit,
    features, idle,
};

#[derive(Parser)]
#[command(
    name = "ruxonectl",
    version,
    about = "Status and control for the ruxone Xbox wireless receiver drivers",
    after_help = "Controllers are addressed by name (or its unique start) or ID (a unique prefix of at least 4 digits, as `list` shows it).\n\
Exit codes: 0 ok, 1 error, 2 usage, 5 no driver service, 6 not authorized, 7 no such controller, 8 unknown interface version."
)]
struct Cli {
    /// Machine-readable output (one JSON object; `watch`: one per line).
    #[arg(long, global = true)]
    json: bool,
    /// Use the session bus (development: `ruxone-usd --bus session`).
    #[arg(long, global = true, conflicts_with = "address")]
    session: bool,
    /// Use the bus at this address (tests).
    #[arg(long, global = true, hide = true)]
    address: Option<String>,
    /// Never ask for a password; fail with exit code 6 instead.
    #[arg(long, global = true)]
    no_ask: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Driver, receiver, pairing and controllers (default).
    Status,
    /// Connected controllers.
    #[command(visible_alias = "ls")]
    List,
    /// Open the pairing window; then press the pair button on the controller.
    Pair {
        /// Seconds the window stays open (default 60, at most 3600).
        #[arg(long, short, default_value_t = 0)]
        timeout: u32,
        /// Wait until a controller paired (exit 0) or the window closed (exit 1).
        #[arg(long, short)]
        wait: bool,
        /// The receiver to pair with (`receiver1` or `1`, as `status` names
        /// it); needed when several are ready.
        #[arg(long, short)]
        receiver: Option<String>,
    },
    /// Close the pairing window (of every receiver, or of `--receiver`).
    StopPairing {
        #[arg(long, short)]
        receiver: Option<String>,
    },
    /// Name a controller ("" clears the name).
    Rename { controller: String, name: String },
    /// Turn a controller off.
    Disconnect { controller: String },
    /// Which one is it? A short rumble, and the Guide light blinks for 3 s.
    Identify { controller: String },
    /// Short rumble on a controller.
    Rumble { controller: String },
    /// Show or set whether a game's rumble also plays on the triggers.
    TriggerRumble {
        controller: String,
        #[arg(value_enum)]
        set: Option<OnOff>,
    },
    /// Show or set whether a Chatpad (keyboard) on this controller may type;
    /// off by default.
    ///
    /// Somebody nearby who knows the controller's serial number could imitate
    /// it and type too, so switch it on only for a controller you use a
    /// Chatpad with. Switching it on asks for an administrator's password.
    Chatpad {
        controller: String,
        #[arg(value_enum)]
        set: Option<OnOff>,
    },
    /// List a controller's profiles, or add, remove, rename or switch them.
    Profile {
        controller: String,
        #[command(subcommand)]
        action: Option<ProfileCmd>,
    },
    /// Show or change the button map of a controller's active profile:
    /// `ruxonectl remap pad a=b b=a p1=x x=off` (a button mapped to itself
    /// is normal again).
    Remap {
        controller: String,
        /// BUTTON=TARGET pairs; buttons: a b x y lb rb view menu guide ls
        /// rs share p1 p2 p3 p4 up down left right; TARGET is a button or
        /// `off`.
        pairs: Vec<String>,
        /// Every button sends its own key again.
        #[arg(long, conflicts_with = "pairs")]
        reset: bool,
    },
    /// Show or change a controller's stick, trigger and rumble tuning:
    /// `ruxonectl tune pad left-inner=15 right-curve=smooth rumble=70`.
    Tune {
        controller: String,
        /// KEY=VALUE pairs; keys: left-inner right-inner (0-50),
        /// left-outer right-outer (50-100), left-curve right-curve
        /// (linear, smooth, aggressive), left-curve-strength
        /// right-curve-strength (0-100, no effect with linear), left-invert-y right-invert-y (on,
        /// off), swap-sticks (on, off), left-trigger-start right-trigger-start (0-50),
        /// left-trigger-end right-trigger-end (50-100), rumble (0-100).
        pairs: Vec<String>,
        /// Every setting back to its default, the Guide light too.
        #[arg(long, conflicts_with = "pairs")]
        reset: bool,
    },
    /// Show or set whether a controller's Guide button wakes the PC.
    Wake {
        #[arg(value_enum)]
        set: Option<OnOff>,
    },
    /// Show or set after how many minutes without use controllers are
    /// switched off.
    Idle {
        /// 1 to 1440, or `never` (also 0). One time for all controllers;
        /// changing it starts their time anew.
        #[arg(value_name = "MINUTES", value_parser = idle_minutes)]
        set: Option<u32>,
    },
    /// Print events as they happen until interrupted.
    Watch,
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// Switch to a profile; it applies at once, also in a game.
    #[command(visible_alias = "use")]
    Select { name: String },
    /// Switch to the next profile (after the last: `Default`).
    Next,
    /// Add a profile that leaves input unchanged.
    Add { name: String },
    /// Remove a profile (not `Default`).
    Remove { name: String },
    /// Rename a profile (not `Default`).
    Rename { name: String, new_name: String },
    /// Show or set the button that switches to the next profile while Guide
    /// is held: a button name as for `remap`, or `off`.
    Button { button: Option<String> },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

fn idle_minutes(text: &str) -> Result<u32, String> {
    if text == "never" {
        return Ok(0);
    }
    idle::parse_minutes(text)
        .ok_or_else(|| format!("expected 1 to {} minutes, or never", idle::IDLE_MAX_MINUTES))
}

/// Fails with the reason when the running driver lacks `feature`, so the
/// service is not asked for what it would refuse.
fn need(s: &Status, feature: &str) -> Result<(), ClientError> {
    match wording::not_offered(s, feature) {
        Some(why) => Err(ClientError::NotSupported(why.into())),
        None => Ok(()),
    }
}

/// What belongs to the driver service or a receiver needs that service, not
/// only the one for controllers on a cable.
fn driver(client: &Client) -> Result<Status, ClientError> {
    let s = client.status()?;
    if s.driver_runs() {
        Ok(s)
    } else {
        Err(s.driver_problem.unwrap_or(ClientError::NoService))
    }
}

/// `s` for `--json`: `backend` is empty without a driver service, which is
/// easy to miss.
fn status_json(s: &Status) -> serde_json::Value {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("driver_running".into(), s.driver_runs().into());
        // A fixed word: the error's text is for people.
        let problem = s.driver_problem.as_ref().map(|e| match e {
            ClientError::UnknownMajor(_) => "unknown-interface",
            _ => "no-answer",
        });
        o.insert("driver_problem".into(), problem.into());
    }
    v
}

fn profile(
    cli: &Cli,
    client: &Client,
    out: &mut impl Write,
    (s, c): (&Status, &Controller),
    action: Option<&ProfileCmd>,
) -> Result<(), ClientError> {
    let label = wording::controller_label(c);
    if let Some(why) = wording::no_profiles(s, c) {
        return Err(ClientError::NotSupported(format!(
            "{label} has no profiles: {why}"
        )));
    }
    match action {
        None if cli.json => json(
            out,
            &serde_json::json!({
                "profiles": c.profiles,
                "active": c.active_profile,
                "button": c.profile_button,
            }),
        ),
        None => {
            for name in &c.profiles {
                let mark = if *name == c.active_profile { "*" } else { " " };
                let _ = writeln!(out, "{mark} {name}");
            }
        }
        Some(ProfileCmd::Select { name }) => {
            client.select_profile(c, name)?;
            say(cli, &format!("{label} uses profile \"{name}\""));
        }
        Some(ProfileCmd::Next) => {
            let name = c.next_profile().unwrap_or(DEFAULT_PROFILE).to_owned();
            client.select_profile(c, &name)?;
            say(cli, &format!("{label} uses profile \"{name}\""));
        }
        Some(ProfileCmd::Add { name }) => {
            client.add_profile(c, name)?;
            say(cli, &format!("Added profile \"{name}\" to {label}"));
        }
        Some(ProfileCmd::Remove { name }) => {
            client.remove_profile(c, name)?;
            say(cli, &format!("Removed profile \"{name}\" from {label}"));
        }
        Some(ProfileCmd::Rename { name, new_name }) => {
            client.rename_profile(c, name, new_name)?;
            say(
                cli,
                &format!("Renamed profile \"{name}\" of {label} to \"{new_name}\""),
            );
        }
        Some(ProfileCmd::Button { button }) => {
            if let Some(why) = wording::no_profile_button(s, c) {
                return Err(ClientError::NotSupported(format!(
                    "{label} cannot change its profile by itself: {why}"
                )));
            }
            let Some(button) = button else {
                if cli.json {
                    json(out, &serde_json::json!({"button": c.profile_button}));
                } else {
                    let _ = writeln!(out, "{}", c.profile_button);
                }
                return Ok(());
            };
            client.set_profile_button(c, button)?;
            let what = if button == "off" {
                "No button of {} changes the profile".replace("{}", &label)
            } else {
                format!("{label}: Guide and {button} switch to the next profile")
            };
            say(cli, &what);
        }
    }
    Ok(())
}

fn remap(
    cli: &Cli,
    client: &Client,
    out: &mut impl Write,
    (s, c): (&Status, &Controller),
    pairs: &[String],
    reset: bool,
) -> Result<(), ClientError> {
    let label = wording::controller_label(c);
    if let Some(why) = wording::no_button_map(s, c) {
        return Err(ClientError::NotSupported(format!(
            "{label} cannot be remapped: {why}"
        )));
    }
    if reset {
        client.reset_button_map(c)?;
        say(
            cli,
            &format!("Every button of {label} sends its own key again"),
        );
        return Ok(());
    }
    if pairs.is_empty() {
        if cli.json {
            json(
                out,
                &serde_json::json!({"profile": c.active_profile, "button_map": c.button_map}),
            );
        } else if c.button_map.is_empty() {
            let _ = writeln!(
                out,
                "Profile \"{}\": every button sends its own key",
                c.active_profile
            );
        } else {
            let _ = writeln!(out, "Profile \"{}\":", c.active_profile);
            for (button, target) in &c.button_map {
                let _ = writeln!(out, "  {button} -> {target}");
            }
        }
        return Ok(());
    }
    let mut map = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let Some((button, target)) = pair.split_once('=') else {
            return Err(ClientError::InvalidArgs(format!(
                "{pair}: expected BUTTON=TARGET"
            )));
        };
        map.push((button.trim().to_lowercase(), target.trim().to_lowercase()));
    }
    client.set_button_map(c, &map)?;
    say(
        cli,
        &format!(
            "Buttons of {label} changed in profile \"{}\": {}",
            c.active_profile,
            map.len()
        ),
    );
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let bus = if let Some(a) = &cli.address {
        Bus::Address(a.clone())
    } else if cli.session {
        Bus::Session
    } else {
        Bus::System
    };
    let result = Client::connect(&bus).and_then(|mut client| {
        client.set_interactive(!cli.no_ask && std::io::stdin().is_terminal());
        run(&cli, &client)
    });
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if cli.json {
                let obj = serde_json::json!({"error": e.to_string(), "exit_code": e.exit_code()});
                eprintln!("{obj}");
            } else {
                eprintln!("ruxonectl: {e}");
                if matches!(e, ClientError::NoService) {
                    eprintln!("{}", wording::NO_SERVICE_HINT);
                }
            }
            ExitCode::from(e.exit_code())
        }
    }
}

fn run(cli: &Cli, client: &Client) -> Result<u8, ClientError> {
    let out = &mut std::io::stdout().lock();
    match cli.command.as_ref().unwrap_or(&Cmd::Status) {
        Cmd::Status => {
            let s = client.status()?;
            if cli.json {
                json(out, &status_json(&s));
            } else {
                print_status(out, &s);
            }
        }
        Cmd::List => {
            let s = client.status()?;
            if cli.json {
                let list: Vec<&Controller> = s.controllers().collect();
                json(out, &list);
            } else {
                print_list(out, &s);
            }
        }
        Cmd::Pair {
            timeout,
            wait,
            receiver,
        } => return pair(cli, client, *timeout, *wait, receiver.as_deref()),
        Cmd::StopPairing { receiver } => {
            let s = driver(client)?;
            need(&s, features::PAIRING)?;
            let targets: Vec<&ruxone_client::Receiver> = match receiver {
                Some(name) => vec![named_receiver(&s, name)?],
                None => {
                    let pairing: Vec<_> = s.receivers.iter().filter(|r| r.pairing).collect();
                    if pairing.is_empty() {
                        match receiver_for_pairing(&s) {
                            Ok(one) => vec![one],
                            // Several and none pairing: nothing to stop.
                            Err(ClientError::InvalidArgs(_)) => Vec::new(),
                            Err(e) => return Err(e),
                        }
                    } else {
                        pairing
                    }
                }
            };
            for r in targets {
                client.stop_pairing(r)?;
            }
            say(cli, "Pairing off");
        }
        Cmd::Rename { controller, name } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            let why = wording::not_offered(&s.for_controller(c), features::NAMES);
            if let Some(why) = why.or_else(|| wording::no_settings(&s, c)) {
                return Err(ClientError::NotSupported(format!(
                    "{} cannot be named: {why}",
                    wording::controller_label(c)
                )));
            }
            let before = wording::controller_label(c);
            client.rename(c, name)?;
            if name.is_empty() {
                say(
                    cli,
                    &format!("Removed the name of {before} ({})", c.short_id()),
                );
            } else {
                say(
                    cli,
                    &format!("Named {before} ({}) \"{name}\"", c.short_id()),
                );
            }
        }
        Cmd::Disconnect { controller } => {
            let s = client.status()?;
            let c = find_controller_exact(&s, controller)?;
            need(&s.for_controller(c), features::POWER_OFF)?;
            client.disconnect(c)?;
            say(
                cli,
                &format!("Turning off {}", wording::controller_label(c)),
            );
        }
        Cmd::Identify { controller } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            // Not connected yet is the service's to say, as for `rumble`.
            if let Some(why) = wording::identify_not_offered(&s.for_controller(c)) {
                return Err(ClientError::NotSupported(why.into()));
            }
            client.identify(c)?;
            say(cli, &wording::identify_started(&s, c));
        }
        Cmd::Rumble { controller } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            need(&s.for_controller(c), features::RUMBLE)?;
            client.test_rumble(c)?;
            say(cli, &format!("Rumbling {}", wording::controller_label(c)));
        }
        Cmd::TriggerRumble { controller, set } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            let label = wording::controller_label(c);
            need(&s.for_controller(c), features::TRIGGER_RUMBLE)?;
            if !c.has_trigger_rumble() {
                return Err(ClientError::NotSupported(
                    "this driver cannot play a game's rumble on the triggers".into(),
                ));
            }
            match set {
                Some(set) => {
                    if let Some(why) = wording::no_settings(&s, c) {
                        return Err(ClientError::NotSupported(format!(
                            "{label} cannot be set: {why}"
                        )));
                    }
                    let on = matches!(set, OnOff::On);
                    client.set_trigger_rumble(c, on)?;
                    let state = if on { "on" } else { "off" };
                    say(cli, &format!("Trigger rumble of {label}: {state}"));
                }
                None if cli.json => {
                    json(
                        out,
                        &serde_json::json!({"trigger_rumble": c.trigger_rumble}),
                    );
                }
                None => {
                    let _ = writeln!(out, "Trigger rumble of {label}: {}", c.trigger_rumble);
                }
            }
        }
        Cmd::Chatpad { controller, set } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            let label = wording::controller_label(c);
            need(&s.for_controller(c), features::CHATPAD)?;
            if !c.has_chatpad() {
                return Err(ClientError::NotSupported(
                    "this driver is too old for a Chatpad setting".into(),
                ));
            }
            match set {
                Some(set) => {
                    if let Some(why) = wording::no_chatpad(&s, c) {
                        return Err(ClientError::NotSupported(format!(
                            "{label} cannot have a Chatpad: {why}"
                        )));
                    }
                    let on = matches!(set, OnOff::On);
                    // Before the password is asked for.
                    if on {
                        say(cli, wording::CHATPAD_RISK);
                    }
                    client.set_chatpad(c, on)?;
                    say(cli, &wording::chatpad_set(c, on));
                }
                None if cli.json => {
                    json(out, &serde_json::json!({"chatpad": c.chatpad}));
                }
                None => {
                    let _ = writeln!(out, "Chatpad of {label}: {}", c.chatpad);
                }
            }
        }
        Cmd::Profile { controller, action } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            profile(cli, client, out, (&s, c), action.as_ref())?;
        }
        Cmd::Remap {
            controller,
            pairs,
            reset,
        } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            remap(cli, client, out, (&s, c), pairs, *reset)?;
        }
        Cmd::Tune {
            controller,
            pairs,
            reset,
        } => {
            let s = client.status()?;
            let c = find_controller(&s, controller)?;
            tune(cli, client, out, (&s, c), pairs, *reset)?;
        }
        Cmd::Wake { set } => {
            let s = driver(client)?;
            if wording::controller_wake(&s).is_none() {
                return Err(ClientError::NotSupported(
                    "this driver is too old for the wake setting".into(),
                ));
            }
            match set {
                Some(set) => {
                    if let Some(why) = wording::not_offered(&s, features::WAKE) {
                        return Err(ClientError::NotSupported(format!(
                            "the wake setting cannot be changed: {why}"
                        )));
                    }
                    let on = matches!(set, OnOff::On);
                    client.set_controller_wake(&s, on)?;
                    let state = if on { "on" } else { "off" };
                    say(cli, &format!("Wake with the Guide button: {state}"));
                }
                None if cli.json => {
                    json(
                        out,
                        &serde_json::json!({"controller_wake": s.controller_wake}),
                    );
                }
                None => {
                    let state = &s.controller_wake;
                    let _ = writeln!(out, "Wake with the Guide button: {state}");
                }
            }
        }
        Cmd::Idle { set } => {
            let s = driver(client)?;
            let Some(now) = s.idle_power_off else {
                return Err(ClientError::NotSupported(
                    "this driver is too old for the idle time".into(),
                ));
            };
            match set {
                Some(minutes) => {
                    if let Some(why) = wording::no_idle_setting(&s) {
                        return Err(ClientError::NotSupported(format!(
                            "the idle time cannot be changed: {why}"
                        )));
                    }
                    client.set_idle_power_off(&s, *minutes)?;
                    say(cli, &wording::idle_set(*minutes));
                }
                None if cli.json => json(out, &serde_json::json!({"idle_power_off": now})),
                None => {
                    let why = wording::no_idle_setting(&s)
                        .map(|why| format!(" ({why})"))
                        .unwrap_or_default();
                    let _ = writeln!(out, "{}{why}", wording::idle_set(now));
                }
            }
        }
        Cmd::Watch => return watch(cli, client),
    }
    Ok(exit::OK)
}

fn tune(
    cli: &Cli,
    client: &Client,
    out: &mut impl Write,
    (s, c): (&Status, &Controller),
    pairs: &[String],
    reset: bool,
) -> Result<(), ClientError> {
    use ruxone_client::Setting;
    let label = wording::controller_label(c);
    if (reset || !pairs.is_empty())
        && let Some(why) = wording::no_tuning(s, c)
    {
        return Err(ClientError::NotSupported(format!(
            "{label} cannot be tuned: {why}"
        )));
    }
    if reset {
        client.reset_tuning(c)?;
        say(cli, &format!("{label}: tuning back to defaults"));
        return Ok(());
    }
    if !pairs.is_empty() {
        let mut changes = Vec::new();
        for pair in pairs {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| ClientError::InvalidArgs(format!("{pair}: use KEY=VALUE")))?;
            let setting = Setting::from_key(key.trim())
                .ok_or_else(|| ClientError::InvalidArgs(format!("unknown setting {key}")))?;
            if let Some(why) = wording::no_tuning_of(s, c, setting) {
                return Err(ClientError::NotSupported(format!("{key}: {why}")));
            }
            changes.push((
                setting,
                setting
                    .parse_value(value)
                    .map_err(ClientError::InvalidArgs)?,
            ));
        }
        client.set_tuning(c, &changes)?;
        say(
            cli,
            &format!("Settings of {label} changed: {}", changes.len()),
        );
        return Ok(());
    }
    if cli.json {
        json(out, &serde_json::json!({ "tuning": c.tuning }));
        return Ok(());
    }
    if let Some(why) = wording::no_tuning(s, c) {
        let _ = writeln!(out, "{label}: no tuning ({why})");
        return Ok(());
    }
    for setting in Setting::ALL {
        let value = c.tuning.get(setting).text();
        let _ = writeln!(out, "{:<20} {value}", setting.key());
    }
    Ok(())
}

fn receiver(s: &Status) -> Result<&ruxone_client::Receiver, ClientError> {
    s.receiver()
        .ok_or_else(|| ClientError::NotFound("the driver reports no receiver".into()))
}

/// `--receiver NAME`.
fn named_receiver<'a>(
    s: &'a Status,
    name: &str,
) -> Result<&'a ruxone_client::Receiver, ClientError> {
    s.receiver_named(name).ok_or_else(|| {
        let names: Vec<&str> = s
            .receivers
            .iter()
            .map(ruxone_client::Receiver::name)
            .collect();
        ClientError::InvalidArgs(format!(
            "no receiver {name}; the driver has {}",
            names.join(", ")
        ))
    })
}

/// The receiver to pair with when none is named: the only ready one, or
/// the one shown first when none is ready (the call then says why not).
fn receiver_for_pairing(s: &Status) -> Result<&ruxone_client::Receiver, ClientError> {
    let ready: Vec<&ruxone_client::Receiver> =
        s.receivers.iter().filter(|r| r.is_ready()).collect();
    match ready.as_slice() {
        [one] => Ok(one),
        [] => receiver(s),
        several => Err(ClientError::InvalidArgs(format!(
            "several receivers are ready ({}); choose one with --receiver",
            several
                .iter()
                .map(|r| r.name())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// A confirmation line; nothing in JSON mode (the exit code says it).
/// A closed stdout (`| true`) is ignored: the action already happened.
fn say(cli: &Cli, text: &str) {
    if !cli.json {
        let _ = writeln!(std::io::stdout().lock(), "{text}");
    }
}

fn json(out: &mut impl Write, value: &impl serde::Serialize) {
    let _ = serde_json::to_writer(&mut *out, value);
    let _ = writeln!(out);
}

fn print_status(out: &mut impl Write, s: &Status) {
    let now = now_us();
    if let Some(e) = &s.driver_problem {
        let _ = writeln!(out, "Problem      {e}");
    }
    if s.driver_runs() {
        let _ = writeln!(
            out,
            "Driver       {} {} · interface {}",
            s.backend, s.backend_version, s.interface_version
        );
        print_receivers(out, s, now);
    } else if s.does_without_receiver() {
        let _ = writeln!(out, "Receiver     {}", wording::RECEIVER_NOT_NEEDED);
    } else if s.driver_problem.is_none() {
        let _ = writeln!(out, "Driver       not running");
        let _ = writeln!(out, "             {}", wording::NO_SERVICE_HINT);
    }
    let Some(p) = &s.pads else { return };
    // Its version also without a controller: for bug reports.
    let _ = writeln!(
        out,
        "Cable        {} {} · interface {}",
        p.backend, p.backend_version, p.interface_version
    );
    print_controllers(out, s, &s.without_receiver, now);
}

fn print_receivers(out: &mut impl Write, s: &Status, now: u64) {
    if let Some(wake) = wording::controller_wake(s) {
        let _ = writeln!(out, "Wake         {wake}");
    }
    if let Some(idle) = wording::idle_power_off(s) {
        let _ = writeln!(out, "Idle off     {idle}");
    }
    if s.does_without_receiver() {
        let _ = writeln!(out, "Receiver     {}", wording::RECEIVER_NOT_NEEDED);
        return;
    }
    if s.receivers.is_empty() {
        let _ = writeln!(out, "Receiver     none reported");
        return;
    }
    let shown = s.present_receivers();
    let several = shown.len() > 1;
    for r in shown {
        // `Receiver 0`, `Receiver 1`, … when there are several.
        let label = if several {
            format!("Receiver {}", r.name().trim_start_matches("receiver"))
        } else {
            "Receiver".into()
        };
        print_receiver(out, s, r, &label, now);
    }
}

fn print_receiver(
    out: &mut impl Write,
    s: &Status,
    r: &ruxone_client::Receiver,
    label: &str,
    now: u64,
) {
    let _ = writeln!(out, "{label:<12} {}", wording::receiver_line(r));
    if let Some(help) = wording::receiver_help(r).or_else(|| wording::receiver_note(r)) {
        let _ = writeln!(out, "             {help}");
    }
    if r.is_ready() && s.offers(features::PAIRING) {
        let _ = writeln!(out, "Pairing      {}", wording::pairing_text(r, now));
    }
    print_controllers(out, s, &r.controllers, now);
}

fn print_controllers(out: &mut impl Write, s: &Status, controllers: &[Controller], now: u64) {
    let _ = writeln!(out, "Controllers  {}", controllers.len());
    let width = controllers
        .iter()
        .map(|c| controller_title(c).chars().count())
        .max()
        .unwrap_or(0);
    for c in controllers {
        let _ = writeln!(out, "  {}", controller_line(c, width, now));
        if let Some(battery) = wording::battery_status(c) {
            let _ = writeln!(out, "    {battery}");
        }
        if let Some(versions) = wording::versions(c) {
            let _ = writeln!(out, "    {versions}");
        }
        if let Some(newer) = wording::newer_firmware(c) {
            let _ = writeln!(out, "    {newer}");
        }
        if let Some(help) = wording::controller_help(c) {
            let _ = writeln!(out, "    {help}");
        }
        if let Some(shared) = wording::shared_settings(s, c) {
            let _ = writeln!(out, "    {shared}");
        }
    }
}

/// `Name (model)`, `Identifying… (model)` or the model alone, padded to
/// `width`.
fn controller_title(c: &Controller) -> String {
    let title = wording::controller_title(c);
    if c.model.is_empty() || title == c.model {
        title
    } else {
        format!("{title} ({})", c.model)
    }
}

fn controller_line(c: &Controller, width: usize, now: u64) -> String {
    let id = if c.id.is_empty() { "-" } else { c.short_id() };
    format!(
        "{:<width$}  {:<14}  {id:<8}  {}",
        controller_title(c),
        wording::controller_state(c),
        wording::duration_since(c.connected_since, now)
    )
    .trim_end()
    .to_owned()
}

fn print_list(out: &mut impl Write, s: &Status) {
    let now = now_us();
    let controllers: Vec<&Controller> = s.controllers().collect();
    if controllers.is_empty() {
        let _ = writeln!(out, "No controllers connected.");
        return;
    }
    let _ = writeln!(
        out,
        "{:<22} {:<28} {:<15} {:<9} {:<9} CONNECTED",
        "NAME", "MODEL", "STATE", "ID", "ON"
    );
    for c in controllers {
        let name = if c.name.is_empty() {
            "-"
        } else {
            c.name.as_str()
        };
        let id = if c.id.is_empty() { "-" } else { c.short_id() };
        let _ = writeln!(
            out,
            "{name:<22} {:<28} {:<15} {id:<9} {:<9} {}",
            c.model,
            wording::controller_state(c),
            wording::connection(c).to_lowercase(),
            wording::duration_since(c.connected_since, now)
        );
    }
}

fn pair(
    cli: &Cli,
    client: &Client,
    timeout: u32,
    wait: bool,
    name: Option<&str>,
) -> Result<u8, ClientError> {
    let seconds = ruxone_client::pairing_seconds(timeout)
        .map_err(|e| ClientError::InvalidArgs(format!("--timeout: {e}")))?;
    let s = driver(client)?;
    need(&s, features::PAIRING)?;
    let r = match name {
        Some(name) => named_receiver(&s, name)?,
        None => receiver_for_pairing(&s)?,
    };
    if !r.is_ready() {
        let what = if wording::receiver_help(r).is_some() {
            "`ruxonectl status` says what to do"
        } else {
            "Try again in a few seconds"
        };
        return Err(ClientError::NotReady(format!(
            "cannot pair now: {}. {what}",
            wording::receiver_title(r).to_lowercase()
        )));
    }
    let ours = r.name().to_owned();
    // Subscribe first, so a quick pairing is not missed.
    let mut watcher = if wait { Some(client.watch()?) } else { None };
    client.start_pairing(r, timeout)?;
    say(
        cli,
        &format!(
            "Pairing on for {seconds} s: press the pair button on the controller until its Xbox button flashes fast."
        ),
    );
    let Some(watcher) = watcher.as_mut() else {
        return Ok(exit::OK);
    };
    // After the window closes, keep waiting: for `ASSOCIATE` while nothing
    // joined, and for controllers that joined until they connect (at most
    // `FINISH`).
    let deadline = Instant::now() + Duration::from_secs(u64::from(seconds)) + FINISH;
    let mut opened = false;
    let mut closed_at: Option<Instant> = None;
    // When the window was due to close (µs since the epoch): a close at
    // that time is a timeout, an earlier one an answered pair request.
    let mut ends_at = 0;
    let mut timed_out = false;
    let mut joining: Vec<String> = Vec::new();
    while Instant::now() < deadline {
        for event in watcher.next(Some(Duration::from_secs(1)))? {
            // Only this receiver's window and controllers.
            let on_ours = |path: &str| {
                watcher
                    .current()
                    .and_then(|s| s.receiver_named(&ours))
                    .is_some_and(|r| r.controllers.iter().any(|c| c.path == path))
            };
            match &event {
                Event::Paired {
                    receiver,
                    controller,
                } if *receiver == ours => {
                    let out = &mut std::io::stdout().lock();
                    if cli.json {
                        json(out, &event);
                    } else {
                        let _ = writeln!(
                            out,
                            "Paired: {} ({})",
                            wording::controller_name_or_model(controller),
                            if controller.id.is_empty() {
                                "ID follows"
                            } else {
                                controller.short_id()
                            }
                        );
                    }
                    return Ok(exit::OK);
                }
                Event::PairingStarted {
                    receiver,
                    ends_at: e,
                } if *receiver == ours => {
                    opened = true;
                    closed_at = None;
                    ends_at = *e;
                }
                Event::PairingStopped { receiver } if opened && *receiver == ours => {
                    closed_at = Some(Instant::now());
                    timed_out = ends_at != 0 && now_us() + 1_000_000 >= ends_at;
                }
                Event::ControllerAdded { controller } if opened && on_ours(&controller.path) => {
                    joining.push(controller.path.clone());
                }
                Event::ControllerRemoved { controller } => {
                    joining.retain(|p| *p != controller.path);
                }
                // Connected without `Paired`: a known controller came back.
                Event::ControllerState { controller, .. }
                    if matches!(
                        controller.state(),
                        Some(ControllerState::Connected | ControllerState::Failed)
                    ) =>
                {
                    joining.retain(|p| *p != controller.path);
                }
                Event::ServiceStopped => return Err(ClientError::NoService),
                _ => {}
            }
        }
        // The window may have opened before the watcher's first read.
        if !opened
            && let Some(r) = watcher.current().and_then(|s| s.receiver_named(&ours))
            && r.pairing
        {
            opened = true;
            ends_at = r.pairing_ends_at;
        }
        let done = closed_at.is_some_and(|at| {
            let waited = at.elapsed();
            waited > FINISH || (joining.is_empty() && (timed_out || waited > ASSOCIATE))
        });
        if done {
            break;
        }
    }
    Err(ClientError::Failed(
        "the pairing window closed; no controller paired".into(),
    ))
}

fn watch(cli: &Cli, client: &Client) -> Result<u8, ClientError> {
    let mut watcher = client.watch()?;
    {
        let out = &mut std::io::stdout().lock();
        match watcher.current() {
            Some(s) if cli.json => {
                let mut v = status_json(s);
                if let Some(o) = v.as_object_mut() {
                    o.insert("event".into(), "status".into());
                    o.insert("time".into(), now_us().into());
                }
                json(out, &v);
            }
            Some(s) => print_status(out, s),
            None if cli.json => json(
                out,
                &serde_json::json!({"event": "service-stopped", "time": now_us()}),
            ),
            None => {
                let _ = writeln!(out, "Driver service not running; waiting for it.");
            }
        }
        let _ = out.flush();
    }
    loop {
        let events = watcher.next(None)?;
        let out = &mut std::io::stdout().lock();
        for e in &events {
            if cli.json {
                let mut v = serde_json::to_value(e).unwrap_or_default();
                if let Some(o) = v.as_object_mut() {
                    o.insert("time".into(), now_us().into());
                }
                json(out, &v);
            } else {
                let _ = writeln!(out, "{}", wording::event_text(e));
            }
        }
        // A closed pipe (`| head`) ends the stream quietly.
        if out.flush().is_err() {
            return Ok(exit::OK);
        }
    }
}
