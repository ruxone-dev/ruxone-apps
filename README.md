# ruxone-apps

Programs to see and set up Xbox controllers that are connected through Microsoft's Xbox Wireless Adapter with a ruxone driver.

| Program | What it is for |
| --- | --- |
| `ruxone-controllers` | Desktop app: pair, name and test controllers, Guide light, stick and trigger tuning, button remapping, profiles |
| `ruxone-tui` | The same in the terminal, also over SSH; it switches profiles, but managing them and remapping buttons is for the other two |
| `ruxonectl` | Commands for scripts and the shell; also adds, renames and removes profiles |
| `ruxone-notify` | Desktop notifications: controller paired, battery low, receiver removed, driver problems |

**Written with AI.** The code, tests and documentation of this project were written with Claude and Codex. A person decides what is built and tries it with real controllers. [What was tested](docs/development.md#what-was-tested) lists what has run on real hardware and what has not.

**Status: early development.** They were tried with real controllers, an Xbox One and a Series S on one receiver: mostly with the driver ruxone-us, and in part with the kernel modules in a virtual machine, on one laptop and on one PC. [What was tested](docs/development.md#what-was-tested) has the details. The [releases](https://github.com/ruxone-dev/ruxone-apps/releases) have packages for some distributions, made with [these recipes](packaging/README.md). On Arch, install `ruxone-us` or `ruxoned` from the [ruxone-us releases](https://github.com/ruxone-dev/ruxone-us/releases) first or with the same command. Fedora 44 and 45 get the apps and `ruxone-us` or `ruxoned` [from COPR](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/install.md#fedora-from-copr). Below is the installation from source.

## Install

1. **Install a driver first.** The apps show no controllers without one. If you have the desktop app already, its [Drivers page](#ruxone-controllers) names the driver for your computer and the commands, and on Fedora it can install it for you. [Which driver to use](https://github.com/ruxone-dev/ruxone/blob/main/docs/comparison.md) helps you choose, also whether you need another driver at all. With [ruxone](https://github.com/ruxone-dev/ruxone) or [ruxone-c](https://github.com/ruxone-dev/ruxone-c) the apps also need the service [`ruxoned`](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/dbus.md#ruxoned); [ruxone-us](https://github.com/ruxone-dev/ruxone-us) needs nothing else.
2. **Get the sources side by side.** The build needs a `ruxone-us` checkout beside this one:

   ```text
   some-directory/
   ├── ruxone-us/
   └── ruxone-apps/
   ```

   ```sh
   git clone https://github.com/ruxone-dev/ruxone-apps    # in some-directory
   cd ruxone-apps
   ```

3. **Build and install** in `ruxone-apps`. You need make and Rust with Cargo: 1.92 or newer for the desktop app, 1.89 without it. The desktop app also needs the development files of GTK 4.14 and libadwaita 1.5 or newer: `gtk4 libadwaita` on Arch, `gtk4-devel libadwaita-devel` on Fedora, `libgtk-4-dev libadwaita-1-dev` on Debian and Ubuntu.

   ```sh
   make build                  # or: make build GUI=no, without the desktop app
   sudo make install           # with GUI=no if you built without it
   ```

4. **Optional, notifications:**

   ```sh
   systemctl --user enable --now ruxone-notify.service
   ```

## First use

Start **ruxone Controllers** from the application menu, or `ruxone-tui` in a terminal (`?` shows the keys). Or use the command line:

```sh
ruxonectl                      # is the driver running, is the receiver ready?
ruxonectl pair --wait          # then hold the pair button on the controller
ruxonectl list                 # name, model and short ID of each controller
ruxonectl rename 9e37 "Couch"  # by the start of its ID (at least 4 digits) or name
ruxonectl identify couch       # which one is it? It rumbles and its light blinks
```

If the receiver's firmware is missing, the desktop app asks once whether to download it from Microsoft. It links to Microsoft's terms; you can accept them after opening that page, and nothing is downloaded before you accept them and enter an administrator password. After "Not now" the button **Download firmware** stays on its page. This needs a driver service with interface 1.12; with an older one, use the command in the driver's README.

If it says that no driver service is running, plug in the receiver: the installed driver runs only while one is there. Without an installed driver, the desktop app opens its Drivers page and `ruxone-tui` the driver setup instead.

## ruxonectl

```sh
ruxonectl pair -r receiver1    # with several receivers: choose one (status shows them)
ruxonectl disconnect couch     # turn it off
ruxonectl tune couch left-inner=15 rumble=70  # deadzone and rumble strength, in percent
ruxonectl tune couch right-curve=smooth right-curve-strength=40  # a weaker curve
ruxonectl tune couch swap-sticks=on  # the left stick works as the right one and the other way round
ruxonectl tune couch --reset   # tuning of the active profile and Guide light back to default
ruxonectl trigger-rumble couch on  # a game's rumble also plays on the triggers (off by default)
ruxonectl chatpad couch on     # a Chatpad on this controller may type (off by default; read the note below)
ruxonectl profile couch add Racing    # a second profile (input unchanged until remapped)
ruxonectl profile couch use Racing    # switch; also `profile couch next`
ruxonectl profile couch button view    # hold Guide and press View for the next profile (`off`: none)
ruxonectl remap couch a=b b=a p1=x    # buttons of the active profile; `x=off` silences one
ruxonectl remap couch --reset         # every button sends its own key again
ruxonectl idle 30              # switch controllers off after 30 minutes without use (`never`: not at all)
sudo ruxonectl wake off        # the Guide button no longer wakes the PC
ruxonectl --json watch         # one JSON event per line, for status bars
```

`ruxonectl COMMAND --help` lists all settings and buttons.

`status` shows each controller's firmware and hardware version as the controller reported them, all four numbers with a driver service of interface 1.15 or newer and the first two of the firmware with an older one. `--json` has them as `firmware_version_full` and `hardware_version`, empty when unknown.

**Chatpad:** a Chatpad types like a keyboard, for every user of the PC and at the login screen, so it is off for every controller until you switch it on for one: `ruxonectl chatpad NAME on`, `c` in the terminal app or **Chatpad may type** on the controller's page. That asks for an administrator's password; switching off does not. The controller is recognised by its serial number. Somebody nearby who knows that number could still imitate it and type, and every PC or console it was connected to can know it. A controller without a serial number cannot have a Chatpad. This needs a driver service with interface 1.16, and no real Chatpad was tried yet.

**"Newer version known":** the apps carry a short list of controller versions known to exist. A controller with an older one gets this note. The list can be out of date, so no note does not mean that the controller is up to date. The apps ask nobody and never write controller firmware: update with Microsoft's Xbox Accessories app on Windows or with an Xbox console.

**"The link is not encrypted":** the controller did not pass authentication (or needs none, as some instruments). It works, but someone nearby could send input in its name. In `--json` this is `authenticated`: `false` for such a controller, `null` when the driver service is older than interface 1.14 and does not say. `watch` has no event for a change of only this or the versions; `status` shows the current values.

With several receivers, `status` shows each one; `pair` needs `--receiver` (`receiver1` or `1`) when more than one is ready, and `stop-pairing` stops every pairing receiver unless one is named. `watch` events about a receiver carry its `receiver` name.

**On a USB cable:** with the package `ruxone-pads` of ruxone-us, `list` and `status` also show Xbox controllers on a cable, with or without a receiver. They can get a name, tuning, profiles and button maps; an Elite or Adaptive Controller or one for the Xbox 360 only a name for now. A controller keeps its settings between receiver and cable if it gives the same serial number for both. One without a serial number shares them with every other of its model on a cable, and `status` says so; with two of those plugged in, `ruxonectl` cannot tell them apart. Pairing, battery, Guide light and turning off are not offered there. In `--json`, `without_receiver` lists these controllers, `pads` is their service (`null` when it does not run), and `driver_running` is `false` when no state of a driver service is there. `driver_problem` is then `null` if none runs, `no-answer` if it cannot be read, or `unknown-interface` if it needs newer apps. Each controller has its `connection` (`receiver`, `cable`), `driver` and own `features`. In `watch`, `pads-started` and `pads-stopped` are about that service; after `pads-stopped` its controllers are not listed any more, but games still get them, without the settings. **Hardware-unverified.**

Controllers are addressed by their name (or a unique start of it; `disconnect` wants the whole name) or the start of their stable ID, never by receiver slot: slots change between sessions. Reading status is open to everyone; pairing, renaming, disconnecting, tuning, the idle time, the rumble test and identify are allowed for the active local user and need an administrator password otherwise (polkit). Changing `wake` needs an administrator. When run from a terminal, `ruxonectl` lets polkit ask; `--no-ask` fails instead (exit code 6). The prompt needs a polkit agent in the session; without one, use `sudo ruxonectl`.

**Idle controllers:** `ruxonectl idle` shows after how many minutes without use a controller is switched off, 15 unless changed. It takes 1 to 1440 minutes or `never`, for all controllers together, and a change starts every controller's time anew. [What counts as use](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/usage.md#idle-controllers) is up to the driver.

Drivers differ in what they support. What the running one lacks, `ruxonectl` refuses with the reason (exit code 1); `ruxonectl --json status` lists what it offers as `features` (`null` with a service older than interface 1.10, which has no such list).

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Error (also: `pair --wait` ended without a paired controller) |
| 2 | Usage |
| 5 | No driver service running (`status`, `list` and `watch`: nor `ruxone-pads`) |
| 6 | Not authorized |
| 7 | No such controller (or several match) |
| 8 | The driver speaks an interface version this app does not know |

## ruxone-tui

| Key | What it does |
| --- | --- |
| `1` `2` `3` `4` | Overview, Tune, Test, Advanced |
| `↑` `↓` | Select a controller; in Tune, a setting |
| `←` `→` | In Tune, change the setting (`H` `L`: by 1 %) |
| `0`, `u` | In Tune, back to the default; undo |
| `m` | In Tune, measure where the sticks rest and set the deadzones to match |
| `tab` | Next receiver, when there are several |
| `p`, `esc` | Start pairing on the shown receiver; stop it |
| `i` | Identify: the controller rumbles and its Guide light blinks for 3 s |
| `r` | Test the rumble |
| `t` | A game's rumble also plays on the triggers: on or off |
| `c` | A Chatpad on this controller may type: on or off |
| `o` | Next profile |
| `g` | Guide light: off, steady or blinking, and nine brightness levels |
| `w` | The Guide button wakes the PC: on or off |
| `s` | When idle controllers are switched off: `←` `→` choose, `enter` saves |
| `n` | Rename the controller |
| `x` | Turn the controller off (asks once) |
| `e` | In Advanced, export diagnostics |
| `d` | Driver setup: what is installed, which driver fits, and the commands; `esc` closes it |
| `PgUp` `PgDn`, `f` | In Advanced, scroll the event log; follow it again |
| `?`, `q` | Show the keys; quit |

- **Driver setup** opens by itself while no ruxone driver is installed. It has the same text as [in the desktop app](#ruxone-controllers).
- **Overview and Test** light up the drawing of the selected controller while you use it, each trigger from its middle outwards as far as you pull it; Test also shows the numbers.
- **Measuring the deadzones:** push both sticks far out once and let go, then leave them alone for five seconds. The program suggests a deadzone for each stick, 3 points above the farthest it saw, and sets them when you press `enter`; `u` takes that back. A deadzone already set does not disturb the measurement. It needs a driver that offers `PreviewInput`.
- **Response curve:** Smooth is finer near the centre, Aggressive quicker. **Curve strength** sets how much of it applies: 100 % is the full curve, 0 % the same as Linear. With Linear it has no effect.
- **Greyed-out keys:** the running driver cannot do that. Pressing one says why.
- **Changing wake** needs an administrator. Without a polkit agent in the session the program says so; `sudo ruxonectl wake on` or `off` works instead.
- **Over SSH** you see the status. Pairing, renaming, tuning, the idle time, tests and disconnecting need an administrator there: without a polkit agent in the session, use `sudo ruxonectl`. The input test reads the controller's `/dev/input/eventN`, which the active local user may do; remote users need the `input` group.
- **Diagnostics** go to `$XDG_STATE_HOME/ruxone/` (default `~/.local/state/ruxone/`), without MAC addresses, serial numbers, controller IDs or names.
- **Colours:** the accent is orange, in 24 bits with `COLORTERM=truecolor` and otherwise from the 256 colours, and darker on a light background (`COLORFGBG`). The rest uses the terminal's 16 colours. `NO_COLOR` turns colours off.
- **Small terminals:** below 80 columns it uses one column and a compact drawing.
- **Older drivers:** battery and Guide light need interface 1.2, the wake setting 1.3, identify 1.11, the idle time 1.13, the note about a link without encryption 1.14, the full firmware version and the hardware version 1.15, the strength of a curve 1.18. With an older one they are hidden or greyed out; the firmware version then has two numbers.

## ruxone-controllers

- **Side bar:** the controllers with their batteries, and below them **Drivers** and **Settings**. Headings say how the controllers are connected when they use more than one way. A dot at **Drivers** means that something there needs you, and the line under it says what.
- **Drivers:** shows your system, kernel, Secure Boot, the adapter and which drivers and services are installed. It recommends one driver and says why. On Fedora 44 and 45 it can install, change and remove a driver for you, after the administrator password. On other systems it changes nothing itself and gives the commands to copy. It opens by itself while no ruxone driver is installed or the adapter cannot be used, unless a controller works. A page that you opened yourself stays, and no page changes behind an open dialog. For xone and xpadneo it links to their own instructions.
- **Controller page:** a drawing whose buttons, triggers and sticks follow the controller while the page is open. It shows what games get, so a remapped button or swapped sticks light up where games see them. "Describe the input in text" under it turns on a line that names the input, also for screen readers, at most four times a second.
- **Pairing:** the window says when a controller has paired, or that none was found.
- **Another driver has the receiver:** the app shows the command that unloads it, with a button to copy it.
- **Adapter data** is on the same page: state, channel, firmware and slots, also a warning of the driver about an adapter that is ready, such as a radio that seems to send nothing. With several adapters each has its own part, and the pairing window names the one it uses.
- **Stick preview:** shows where the stick is and where games get it. With a driver that does not offer `PreviewInput`, it shows only where games get it.
- **Measure deadzones…** beside the stick preview, does the same as `m` in `ruxone-tui` and shows the old and the new values before you set them.
- **Idle controllers:** open **Settings**; **Switch off idle controllers** is at the top, with the switch for waking the PC. It offers 5 minutes to 4 hours and never; `ruxonectl idle` sets any other time.
- **Controllers on a USB cable** have their own heading in the side bar beside others, [as above](#ruxonectl). The first setting of such a controller makes it reconnect once, and the page says so before.
- **Greyed-out rows:** the running driver cannot do that. One line says why.
- **Look:** light and dark. The accent is orange, or the system's where libadwaita 1.6 or newer and the desktop offer one.
- **Keyboard and screen reader:** the app works with the keyboard alone and was tried with the screen reader Orca. In the side bar the arrow keys move and Enter opens.
- **For a bug report,** open **Settings** and press **Export**. It writes the same file to the same place as `e` in `ruxone-tui`. **Show in folder** opens it in the file manager. The event log is there too.
- **For development,** `ruxone-controllers --session` talks to the session bus (the fake service, or `ruxone-usd --bus session`).

## ruxone-notify

Runs in the user session (`systemctl --user enable --now ruxone-notify.service`) and follows the driver on the system bus. Each kind can be switched in `$XDG_CONFIG_HOME/ruxone/notify.toml` (default `~/.config/ruxone/notify.toml`); unknown keys are an error:

```toml
paired = true
pairing_timeout = true
receiver_removed = true
firmware_missing = true
driver_error = true
driver_error_interval_minutes = 10   # at least 10
connected = false
disconnected = false
auth_failed = true
battery_low = true
battery_critical = true   # no driver reports a critical battery yet
```

Changes take effect after `systemctl --user restart ruxone-notify`. A low battery is announced once while the controller is connected, not while it charges, and at most once an hour for the same controller, so reconnecting or a level that goes up and down does not repeat it. A battery that turns critical is announced at once. The notification about missing firmware has a button **Download firmware…** where the desktop app is installed, the driver service can install it and the desktop shows buttons. It opens the app at its question about Microsoft's terms; nothing is downloaded before you accept them there. The log names only the kind of each notification, never controller names.

## Drivers

The apps talk to whichever driver service runs, over the D-Bus interface [`org.ruxone.Manager1`](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/dbus.md). Only one driver can have the receiver. Beside it, or without any receiver, they read [`ruxone-pads`](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/dbus.md#ruxone-pads) for controllers on a cable.

| Driver | With these apps |
| --- | --- |
| [ruxone](https://github.com/ruxone-dev/ruxone), kernel module in Rust | The recommended driver, where it can be built. Through the experimental service `ruxoned`. The apps were tried in part, in a VM, on one laptop and on one PC |
| [ruxone-us](https://github.com/ruxone-dev/ruxone-us), a service without a kernel module | Works without `ruxoned`. The apps were tried most with this one |
| [ruxone-c](https://github.com/ruxone-dev/ruxone-c), kernel module in C | The backup where ruxone cannot be built. As ruxone |

[Which driver to use](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/comparison.md) compares them.

The two kernel modules are shaped like [`xbox_gip`](https://lore.kernel.org/linux-input/20260912030426.2997003-1-vi@endrift.com/), a proposed kernel driver that does not support Microsoft's receiver yet, which would make a later move to it easier; none is decided. The apps talk to the driver service and not to the module, so they are meant to stay the same if that happens.

## Uninstall

```sh
systemctl --user disable --now ruxone-notify.service
sudo make uninstall
```

Each user who enabled `ruxone-notify` disables it the same way; otherwise a stale link to the removed unit stays in their `~/.config/systemd/user/`. `make uninstall` keeps each user's settings and diagnostics: remove `~/.config/ruxone/` and `~/.local/state/ruxone/` for those too. The driver is removed separately, with `scripts/uninstall.sh` in ruxone-us.

## More

[Changes](CHANGELOG.md) lists what is new. [Development](docs/development.md) covers the parts of this repository, the installed files, what was tested, trying the apps without hardware, and the checks. [Contributing](CONTRIBUTING.md) says how to report a problem or send a change.

## License

GPL-2.0-or-later. See [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).

This is an independent project. Microsoft has no part in it and does not endorse it. Microsoft, Xbox and Windows are trademarks of the Microsoft group of companies.
