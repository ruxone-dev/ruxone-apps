# Changelog

## 0.3.0 (2027-01-01)

Swapped sticks and the profile button need ruxone-us or ruxoned 0.4.0, controllers on a USB cable need the new package `ruxone-pads` 0.4.0. Tried on one Arch Linux PC with the slim receiver, a Series S and an Xbox One. What is marked hardware-unverified was tried with simulated controllers only.

### Features

- Show controllers on a USB cable (tested on a Series S) [92eee15]
- A switch to swap the two sticks (tested on a Series S, with ruxone-us and ruxone-controllers) [f80934a]
- Choose a button that changes the profile together with Guide (tested on a Series S, with ruxone-controllers) [6498de1]
- Side bar with the controllers, Drivers and Settings (tested on a Series S and an Xbox One, with ruxone) [323f689]

### Fixes

- Draw no Share button on Elite controllers (hardware-unverified) [ce6f1e9]
- Keep the keyboard focus and say more to screen readers [54a889b]

<!-- commits up to 9fa6a2447bd21ba8ff0bd1816086829fdbdd8434 -->

## 0.2.0 (2026-12-30)

The strength of a response curve needs ruxone-us or ruxoned 0.3.0. The install button is for Fedora 44 and 45 and was tried in virtual machines only, not yet on a real computer. Of the driver setup, only what it shows on a computer with a driver was tried on real hardware. Measuring the deadzones and the strength of a curve were tried on one Arch Linux PC with the slim receiver, a Series S and an Xbox One.

### Features

- Show which driver fits this computer and the commands to install it (hardware-unverified) [797b467]
- Measure where the sticks rest and suggest deadzones [bb6d811]
- Install a driver with one button on Fedora (hardware-unverified) [242bb6b]
- Set the strength of a stick's response curve [c89fd05]

<!-- commits up to a954f3f412deb83ea6d5161620a27b105988d4ae -->

## 0.1.1 (2026-12-29)

### Fixes

- Wait before sending a failed notification again [af5e740]
- Show a setting that another app changed at the same time [2ed95d5]
- Save a percentage or brightness changed just before the window closes [7cfae37]

<!-- commits up to d01413c7a19221246478316f1decb6e1da2b2b89 -->

## 0.1.0 (2026-12-28)

The first release. "Tested" means with one `045e:02fe` receiver, an Xbox One and a Series S controller: mostly with the driver ruxone-us, and in part with the kernel modules ruxone and ruxone-c. `docs/features.md` has the details.

The apps need a driver: ruxone-us, or ruxone or ruxone-c together with the service `ruxoned`. Without one they show nothing.

- `ruxone-controllers`, a desktop app for GTK 4: pair, name and test controllers, with a drawing that follows the buttons, sticks and triggers. Tested, also that a controller's page stays with it when it reconnects.
- `ruxone-tui`, most of the same in the terminal: it switches profiles, but does not manage them or remap buttons. Its drawing also shows how far each trigger is pulled (tested). Tested with an Xbox One and a Series S: status, pairing, names, rumble, switching off and the live input, and with the Series S tuning and the stick preview.
- `ruxonectl`, commands for scripts and the shell, with `--json`. Tested with an Xbox One and a Series S: status, pairing, names, rumble and switching off, and with the Series S tuning, profiles and button remapping.
- `ruxone-notify`, desktop notifications for a paired controller, a removed receiver, a stopped driver and missing firmware (tested), and for driver errors and a low battery (hardware-unverified). They are off until you switch them on with `systemctl --user enable --now ruxone-notify.service`.
- Set the Guide light, stick and trigger tuning and rumble strength. Keep several profiles for each controller and remap its buttons. A game's rumble on the triggers can be turned on. Tested.
- Find out which controller is which: Identify rumbles one and blinks its Guide light (tested).
- Download missing receiver firmware from Microsoft in the desktop app, after you accepted Microsoft's terms (tested). The notification about missing firmware has a button that opens this question.
- Export diagnostics from `ruxone-tui` and the desktop app, without addresses, serial numbers or names.
- Work with ruxone-us, and experimentally with the kernel modules ruxone and ruxone-c through `ruxoned` (tested in a VM, on one laptop and on one PC). What the running driver lacks is greyed out or hidden, with the reason.
- Choose when idle controllers are switched off, whether a controller may wake the PC, and which controllers may use a Chatpad (hardware-unverified from the apps, except waking with `ruxonectl`).
- Show the full firmware and hardware version of a controller, and say when a newer firmware version is known (hardware-unverified in the apps).
- Two packages for Arch, Fedora, openSUSE and Debian/Ubuntu: `ruxone-apps` for the terminal and `ruxone-controllers` for the desktop.

<!-- commits up to e405cd3392eb404003101c4c17b52d2f3d285af8 -->
