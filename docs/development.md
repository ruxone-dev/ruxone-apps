# Development

## Parts

| Crate | What |
| --- | --- |
| `crates/client` (`ruxone-client`) | Shared core: blocking D-Bus client, view model, events derived from consecutive reads, controller lookup by name or ID, the redacted diagnostics export, the list of known controller firmware (`known_firmware.rs`, each entry with its source and date), the wording every app shows. The driver setup (`setup.rs`): what is installed, read from system files, and which driver and commands fit. The state of the drivers in a few words, whether it needs the person and which page opens for it (`driver_state.rs`). For the terminal and desktop apps also: following the service (`follow.rs`), tuning changes and Guide lights not reported yet (`edits.rs`, `guide.rs`). |
| `crates/ctl` (`ruxonectl`) | Command line: `status`, `list`, `pair [--wait]`, `stop-pairing`, `rename`, `disconnect`, `identify`, `rumble`, `trigger-rumble`, `chatpad`, `profile`, `remap`, `tune`, `wake`, `idle`, `watch`; `--json` everywhere. |
| `crates/tui` (`ruxone-tui`) | Terminal app: Overview (controllers, receiver, selected controller with its drawing lit from live input, battery, Guide light, trigger rumble and the Chatpad switch; wake with the Guide button, idle time), Tune (stick deadzones, outer edges, curves and invert Y, swapped sticks, trigger ranges, rumble strength and the Guide light, with a live picture of the chosen stick or trigger: where it is pushed and where games get it with the settings shown; `0` default, `u` undo), Test (rumble, live input from the controller's evdev node), Advanced (firmware, channel, slots, event log, redacted diagnostics export); pairing with countdown, identify, rename, disconnect, toasts. |
| `crates/gui` (`ruxone-controllers`) | Desktop app, GTK4 and libadwaita (app id `io.github.ruxone_dev.Controllers`): side bar with the controllers, the drivers and the settings, a controller page around the drawing (lit from live input), identify, Guide light, trigger rumble, the Chatpad switch, stick and trigger tuning with a live stick preview, profiles and button remapping, pairing dialog with countdown, wake with the Guide button and idle time, one panel while no controller is connected, a Drivers page with the driver setup, the adapter's data and the firmware download with Microsoft's terms, a Settings page with the event log and the diagnostics export. Collapses to one pane below 760 px. Needs GTK 4.14 and libadwaita 1.5. |
| `crates/notify` (`ruxone-notify`) | Desktop notifications as a systemd user service (`data/systemd/ruxone-notify.service`): pairing done or timed out, receiver removed, firmware missing, driver error (at most one per 10 min), authentication failed, battery low (or critical, once a driver reports it), with "Download firmware…" where the desktop app is installed; connect/disconnect off by default. |
| `crates/fake-service` | Development only, never packaged: serves the interface with scripted scenarios (`two-pads`, `low-battery`, `busy`, `no-firmware`, …), so the apps can be tried without a receiver; `--backend` and `--features` serve as `ruxoned` does with a kernel driver that has only some features. |

### The desktop app's files

`crates/gui/src/ui.rs` has the window, its state (`Ui`, `Model`) and the tick that takes every result. Each page and dialog is in a file of its own in `crates/gui/src/ui/`, with its part of `impl Ui` and mostly its own checks; those of several pages are in `ui/tests.rs`. All of them run in the one test there, because GTK belongs to the thread that started it: call a new check from it. Which page is shown is decided in `select.rs`: what the person opened stays, otherwise `driver_state.rs` says it, and behind an open dialog nothing changes. The buttons that can be remapped, with their names, are in `ruxone-client` (`buttons.rs`), for every app.

### Two services

`Client::status` reads the driver service `org.ruxone.Manager1` and `org.ruxone.Pads1`, and makes one `Status` of both. Either can be missing, come, go or restart without a change for the other's controllers.

- **What a controller can do** depends on its service and on itself: ask `Status::for_controller(c)`, never the `Status` as a whole. The functions of `wording` that take a controller do so.
- **Is the driver running?** `Status::driver_runs`. A `Status` can be there without it. `Link::Up` means that there is something to show, `Link::NoController` that only `ruxone-pads` runs and has no controller.
- **On cable and receiver at once,** a controller is listed once, on the cable. It is recognised by its `Id`, but only if `serial` is in the cable controller's features: else the `Id` stands for a model.
- **Two controllers can have one `Id`** when they are of one model and have no serial number. Tell them apart by path. `ruxonectl` cannot name one of them.
- **A service that does not answer** (the driver within 5 s, `ruxone-pads` within 2 s) cannot hide the other. While an app follows them, it is shown as it was last read and asked again every 5 s; `Status::driver_problem` and `Pads::stale` say so. A read is an error only if neither service has a state to show.

## Installed files

| Installed paths | Purpose |
| --- | --- |
| `/usr/bin/ruxonectl`, `/usr/bin/ruxone-tui`, `/usr/share/applications/ruxone-tui.desktop` | Command line, terminal app and its launcher entry |
| `/usr/bin/ruxone-controllers`, `/usr/share/applications/io.github.ruxone_dev.Controllers.desktop`, `/usr/share/metainfo/io.github.ruxone_dev.Controllers.metainfo.xml`, `/usr/share/dbus-1/services/io.github.ruxone_dev.Controllers.service`, `/usr/share/icons/hicolor/scalable/apps/io.github.ruxone_dev.Controllers.svg`, `/usr/share/icons/hicolor/symbolic/apps/io.github.ruxone_dev.Controllers-symbolic.svg` | Desktop app, its launcher entry, its description for software centres, the file that lets D-Bus start it for a notification, and its icon |
| `/usr/bin/ruxone-notify`, `/usr/lib/systemd/user/ruxone-notify.service` | Notifications in the user session |

`make install DESTDIR=/path/to/staging` stages the files. `make install-terminal` and `make install-gui` stage the two packages separately; [packaging](../packaging/README.md) has the recipes. The fake service is never installed.

## What was tested

With real controllers, on one `045e:02fe` receiver:

| When, with what | Tested |
| --- | --- |
| 2026-12-02, `ruxone-us` in a test VM, Xbox One and Series S | `ruxonectl`: status, list, pair, rename, rumble, disconnect and watch. TUI: overview, advanced view and live input test. `ruxone-notify`: pairing, pairing timeout, driver stop and receiver removal |
| 2026-12-02, `ruxone-us` on a PC without a VM (Hyprland, swaync) | TUI as the active local user, without a password prompt: pair, rename, rumble, disconnect, export, live input test, and the screens for receiver and driver problems with recovery. `ruxone-notify` through the real notification daemon: paired, no controller found, receiver removed, driver stopped |
| 2026-12-18, `ruxone-us` in a test VM, Series S | Remapping, switching a profile while a button is held, tuning with `ruxonectl` and in the TUI, the TUI's live input and stick preview |
| 2026-12-21, the kernel modules `ruxone` and `ruxone-c` through `ruxoned` in a test VM, Series S | Receiver and battery status, the pairing window, renaming, rumble and Guide light. The desktop app and `ruxone-notify` only started and read the controller list |
| 2026-12-22, `ruxone-us` on a PC without a VM, Xbox One and Series S | Desktop app: with either controller's page open, both were switched off and came back in the opposite order. The app showed the same controller again, with live input from it |
| 2026-12-23, `ruxone-us` on a PC without a VM (Hyprland, swaync), Xbox One and Series S | Desktop app: firmware download from Microsoft with the password typed in a terminal (this desktop has no password dialog, and the app names the command), diagnostics export, menu icon, input drawing and its text, Identify, Guide light, pairing window, button map, stick deadzone, outer edge and curve, turning off, and the name after a reconnect. `ruxone-tui`: Identify, turning off, and the name after a reconnect. `ruxonectl`: Identify, button map, pairing time and features. `ruxone-notify`: the firmware notification and its button |
| 2026-12-26, `ruxone` and `ruxone-c` through `ruxoned` on a laptop without a VM (Fedora 45), Xbox One and Series S | `ruxonectl status`, and Identify in `ruxone-tui` for each controller. Names and settings kept after a reconnect. With `ruxone-c` also the firmware download in the desktop app |
| 2026-12-26 and 2026-12-27, the kernel module `ruxone` through `ruxoned` on a PC without a VM (Arch), Xbox One and Series S | Desktop app: live input; which controller was not recorded. TUI, with the Series S: the drawing on the Overview and in Test follows A, LT and the left stick, with numbers in Test, and the dot in Tune follows the stick |
| 2026-12-27, the kernel module `ruxone` through `ruxoned` on the same PC (swaync), packages 0.1.0-2, Series S | Desktop app: rename, pair, no controller found, a new profile with a deadzone and a button, change and remove it, Guide light. TUI: Guide light. Each app showed the light set in the other, also after the controller was off and on. Both showed five unplugs of the receiver as "No receiver", never as a lost connection. `ruxone-notify`: paired, no controller found, receiver removed. On two replugs and after a sleep it told of a problem that was none; the wrong state came from `ruxoned` |
| 2026-12-27, `ruxone-us` on the same PC (swaync), packages 0.1.0-3, Series S | Desktop app: rename, pair, no controller found, a new profile with a deadzone and a button, change and remove it, Guide light. TUI: Guide light. `ruxone-notify`: paired, no controller found, driver stopped, and receiver removed in two unplugs. In five later unplugs it said once that the driver had stopped and four times nothing; with packages 0.1.0-4, which have the fix, five more gave the right one each. The same day with the kernel module `ruxone` and a newer `ruxoned`: five unplugs gave one notification each, the replugs and a sleep none |
| 2026-12-27, the kernel module `ruxone-c` through `ruxoned` on the same PC (swaync), packages 0.1.0-4, Series S | Desktop app: rename, pair, no controller found, a new profile with a deadzone and a button, change and remove it, Guide light. TUI: Guide light. `ruxone-notify`: paired, no controller found, receiver removed; nothing on five replugs and after a sleep |
| 2026-12-27 and 2026-12-28, `ruxone` and `ruxone-c` through `ruxoned` on a laptop without a VM, from the packages for Arch and Ubuntu (Xubuntu 26.10), Xbox One and Series S | The packages were installed and removed, and `ruxonectl status` showed both controllers. On Xubuntu also Identify in `ruxone-tui` for each controller, and the names were kept over a sleep |
| 2026-12-28, `ruxone-us` and then `ruxone-c` through `ruxoned` on the PC of 2026-12-27 (swaync), packages of 4c0f543, Series S | Desktop app: started from the menu, showed the controller. With `ruxone-c`, both apps showed the unplugged receiver as "No receiver", and `ruxone-notify` told of it once |
| 2026-12-30, `ruxone-us` and then the kernel module `ruxone` through `ruxoned` on the same PC, packages 0.2.0, Series S and Xbox One | With `ruxone-us`, Series S: the desktop app measured the deadzones three times (left 4 to 5 %, right 5 to 6 %), and with them each stick rested in the centre after ten pushes. `ruxone-tui` noticed that a stick was held, and undid the new deadzones. The desktop app showed the strength of a curve, and its drawing followed. With `ruxone`: the driver setup in both apps was right, and the desktop app also noticed the receiver being unplugged and plugged in |

[Features by driver](features.md) sorts the results by feature.

**With a screen reader:** on 2026-12-31 the desktop app was used with Orca 51.2 and the keyboard alone, on Fedora 45 (GTK 4.24, libadwaita 1.10) with the fake service: the controller, receiver and setup pages, and the dialogs for pairing, names, profiles, deadzones, the Chatpad, turning off and the firmware. Not the summary before an installation, and nobody who depends on a screen reader has tried it. A page is rebuilt when the driver reports something new, and the focus comes back by name (`named`, `name_rest`).

**With the fake service only:** everything else, including the battery notifications: they were seen on that desktop, but with a pretend low battery.

**Not seen yet with a kernel module:** the live stick preview in `ruxone-controllers`, and with `ruxone-c` live input and the preview in either app. Tuning, profiles and button maps through `ruxoned` with `ruxone-c` were tested with a script over D-Bus, not with these programs ([results](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/compatibility.md#kernel-service-ruxoned)).

## Trying it without hardware

```sh
cargo build
target/debug/ruxone-fake-service two-pads &     # session bus
target/debug/ruxonectl --session status
target/debug/ruxonectl --session pair --wait    # a fake controller pairs after 3 s
target/debug/ruxone-tui --session
target/debug/ruxone-controllers --session
```

To see the apps with a driver that lacks features (interface 1.10, `Features`):

```sh
target/debug/ruxone-fake-service two-pads --backend ruxone --features pairing,input,rumble,serial,names &
```

The service refuses the rest, as `ruxoned` does. It adds `names` with `serial`, `preview` with `input` and `rumble-strength`, and tuning, profiles and button map with all three. The apps read the list once per read of the service, grey out or hide what is missing with a short reason, and do not call it. A service without the list (1.9 and older) counts as offering everything.

`ruxone-fake-service no-firmware` offers the firmware download and answers it after 3 s. Nothing is downloaded or written. `--install download` (or `mismatch`, `exists`) lets it fail, `--install none` is a service without it. The app asks by itself only once: remove `~/.config/ruxone/firmware-asked` to see the question again.

`ruxone-fake-service --idle-power-off 20` has an idle time that was fixed when the driver was started, so the apps only show it. The fake service never switches a controller off by itself.

`ruxone-fake-service --resting` has two worn sticks that move for 3 s and rest for 9 s, to try measuring the deadzones. Without it the sticks never rest.

`ruxone-fake-service versions` has interface 1.15 and one controller with an old firmware, a hardware version and a link without encryption. It accepts every change and makes none.

`ruxone-fake-service cable` is `ruxone-pads`: it has the bus name `org.ruxone.Pads1`, a Series S that can be tuned and an Elite 2 that is only listed. It runs alone or beside another fake service.

`ruxone-fake-service cycle` steps the receiver through every state; `RUXONE_FAKE_INPUT=/dev/input/eventN` gives the fake controllers an input device for the Test view.

### Driver setup

The page reads `/etc/os-release`, the running kernel, the EFI variables of Secure Boot, `/sys/bus/usb`, `/sys/module`, `modules.dep`, `/usr/src` and the service programs, all without root. It asks nobody on the network. When a distribution release or a kernel version changes what can be built, change `System` and `supports_kernel` in `crates/client/src/setup.rs` together with ruxone.org. The test `commands_are_the_published_ones` compares the commands with `../ruxone-website` and `../ruxone-us` and is skipped without them, as in CI.

The steps that the page began with stay until the service answers (`Begun`): the first install would otherwise take the other steps away.

On 2026-12-30 the page ran as an ordinary user in virtual machines with the kernels of Arch, Debian testing, Fedora 45, Ubuntu 26.04 and 26.10 and openSUSE Tumbleweed, without a driver and without a receiver, and on Fedora also with Secure Boot on. Each recommended the driver that ruxone.org names for it, or ruxone-us with Secure Boot. Other states, such as a receiver, an installed driver or two of them, were tested with recorded files only.

### The install button

On Fedora 44 and 45 the setup page can install, change and remove a driver. The app has no rights: it calls `org.ruxone.Setup1` on the system bus, and the bus starts `ruxone-setup` as root, from the package of the same name.

- **What a caller can say:** one of three driver names, whether Microsoft's terms and the end of a Wi-Fi adapter were accepted, and the packages that the summary said would go. The helper resolves everything again as root and changes nothing if that list differs. polkit asks for the administrator password each time, and only the active user of the computer can ask.
- **Packages** come from the project's COPR only (`REPOSITORY` in `job.rs`), whose key is in the package (`data/setup/copr.gpg`). Every change is first downloaded, then resolved and checked, then made by `dnf` with its signature check, both from the cache only, so that nothing can change in between. The address, the key and the check are given on dnf's command line as well, whatever its files say. `--allowerasing` is never used, and unused packages stay.
- **There is no way back in the middle.** Each step can run again, so "Try again" starts from the top. A power cut can leave packages that RPM counts as installed while their files are empty, so the helper notes what a change brings before it begins (`/var/lib/ruxone-setup/changing`). If the change was cut off, those packages are installed once more before anything else. If a module cannot be built, ruxone-us is installed in its place.
- **A new kernel** would come alone on a system that is not up to date, and may not start. Then all updates are installed first, in Fedora's offline update at the next restart, whoever restarts, and `ruxone-setup-resume.service` goes on afterwards. Updates that somebody else prepared are left alone.
- **Firmware** is downloaded by `ruxone-firmware@.service` of the driver package, only after the person accepted the terms in the summary. Never pass a yes that no person gave, in tests neither.
- **Words, not text:** the apps get phases and reasons from a fixed list (`crates/client/src/installer.rs`). What the programs print is in the journal: `journalctl -u ruxone-setup`.
- **Removing a driver** leaves `ruxone-firmware` installed, as the firmware files would go with it.

The tests use a made-up system (`job_tests.rs`), a private bus (`service_tests.rs`) and, for the window, `FakeInstaller`. `make build-setup` and `make install-setup` are for the Fedora package; `make install` leaves the helper out.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The workspace depends on the `ruxone-ipc` crate of a sibling `../ruxone-us` checkout. At run time the apps also work with an older driver service: the input test needs 1.1, `ruxonectl wake` 1.3, trigger rumble 1.6; several receivers are shown with 1.7, tuning and the kept Guide light need 1.8, profiles and button remapping 1.9, the list of what the driver offers 1.10, identify 1.11, the firmware download 1.12, the idle time 1.13, the note about a link without encryption 1.14, the full firmware version and the hardware version 1.15, the Chatpad switch 1.16, a feature list for each controller 1.17, the strength of a curve 1.18, controllers without a receiver, swapped sticks and the profile button 1.19. Tests that need a bus start a private `dbus-daemon` and are skipped when it is not installed; the desktop app's window test also needs a display and is skipped without one. `RUXONE_REQUIRE_DBUS=1 RUXONE_REQUIRE_DISPLAY=1 xvfb-run -a cargo test --workspace` runs them all without a desktop and fails instead of skipping.

`Check` on GitHub runs the same with both variables on every pull request and every push to `main`.

### CI and ruxone-us

CI checks out `main` of ruxone-us next to this repository. It needs no key, because ruxone-us is public.
