# Features by driver

What each app feature was tried with, for each driver. State: 2027-01-01. The receiver was always one `045e:02fe`, the controllers an Xbox One (`02ea`) and a Series S (`0b12`). Every other receiver and controller is hardware-unverified.

- **Program names:** that program was used with a real controller or receiver, and a person or the test saw the effect.
- **Service only:** the driver and `ruxoned` did it with a real controller, but the test asked over D-Bus and used none of these programs.
- **Unverified:** tried with the fake service or simulated controllers at most.

The kernel modules ran in a virtual machine, on one laptop and on one PC. A result of one driver never counts for another.

| Feature | ruxone-us | ruxone | ruxone-c |
| --- | --- | --- | --- |
| Status and controller list | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxonectl`, `ruxone-tui` |
| Side bar with controllers, Drivers and Settings | **Unverified** | `ruxone-controllers` | **Unverified** |
| Pairing window, open and close | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxonectl`, `ruxone-controllers` | `ruxonectl`, `ruxone-controllers` |
| Pairing a controller in that window | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxone-controllers` | `ruxone-controllers` |
| Names | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxonectl`, `ruxone-controllers` | As ruxone |
| Turn a controller off | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | Service only | Service only |
| Identify | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxone-tui` | As ruxone |
| Rumble test | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxonectl` | `ruxonectl` |
| Live input | `ruxone-tui`, `ruxone-controllers` | `ruxone-tui`, `ruxone-controllers` | **Unverified** |
| Battery level | Shown; only "high" was seen | Shown; only "high" was seen | As ruxone |
| Guide light | `ruxone-controllers`, `ruxone-tui` | `ruxone-controllers`, `ruxone-tui` | As ruxone |
| Trigger rumble in games, the switch | `ruxone-controllers` | `ruxonectl` | `ruxonectl` |
| Chatpad, the switch | **Unverified** | **Unverified** | **Unverified** |
| Stick deadzones, outer edge and curve | `ruxonectl`, `ruxone-tui`, `ruxone-controllers` | `ruxone-controllers`: deadzone | As ruxone |
| Strength of the curve | Service only; `ruxone-controllers` showed it | **Unverified** | **Unverified** |
| Swapped sticks | `ruxone-controllers` | **Unverified** | **Unverified** |
| Trigger range, invert Y | `ruxonectl` or `ruxone-tui` | **Unverified** | **Unverified** |
| Rumble strength | `ruxonectl` | Service only | **Unverified**, only that the setting is kept |
| Measuring the deadzones | `ruxone-controllers`, `ruxone-tui` | **Unverified** | **Unverified** |
| Driver setup, what is installed | **Unverified** | `ruxone-controllers`, `ruxone-tui` | **Unverified** |
| Driver setup, the install button (Fedora) | **Unverified** | **Unverified** | **Unverified** |
| Live stick preview | `ruxone-tui`, `ruxone-controllers` | `ruxone-tui` | **Unverified** |
| Profiles | `ruxonectl`, `ruxone-controllers` | `ruxone-controllers` | As ruxone |
| Changing the profile with Guide and a button | `ruxone-controllers` | `ruxone-controllers` | **Unverified** |
| Button remapping | `ruxonectl`, `ruxone-controllers` | `ruxone-controllers` | As ruxone |
| Settings come back after a reconnect | Yes | Yes | Yes |
| Switch idle controllers off | Service only | Service only; `ruxone-controllers` set the time | Service only |
| Guide button wakes the PC, the switch | `ruxonectl`, on a PC that slept | Service only | Service only |
| Firmware download | `ruxone-controllers`, without a password dialog on that desktop | **Unverified** | `ruxone-controllers` |
| Diagnostics export | `ruxone-tui`, `ruxone-controllers` | **Unverified** | **Unverified** |
| Notifications: paired, not paired, receiver removed, driver stopped | `ruxone-notify` | `ruxone-notify`, except driver stopped | As ruxone |
| Notification: firmware missing, with its button | `ruxone-notify` | **Unverified** | **Unverified** |
| Notification: battery low | **Unverified**, seen with a pretend battery | **Unverified** | **Unverified** |
| Screens for a missing driver or a busy receiver | `ruxone-tui` | **Unverified** | **Unverified** |
| Several receivers | **Unverified** | **Unverified** | **Unverified** |
| What the driver lacks is greyed out | `ruxone-controllers`, with an older ruxone-us | **Unverified** | **Unverified** |

**Controllers on a USB cable** (through `ruxone-pads`): tried on 2026-12-31 with one Series S, in both apps, with a receiver and without: it is listed once and keeps its name and settings. On 2027-01-01, with `ruxone-controllers`: swapped sticks, the profile button, and the side bar with one controller on the cable and one on the receiver. **Unverified** for other models.

## Where the results are

- [What was tested](development.md#what-was-tested): each run of these programs, with its date.
- [Results of ruxone-us and `ruxoned`](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/compatibility.md), also for the service-only entries.

Change an entry only after a run with a real controller, and add that run to "What was tested".
