# ruxone-apps agent instructions

- The status and settings apps for the ruxone drivers: the shared core `ruxone-client`, the CLI `ruxonectl`, the TUI `ruxone-tui`, the desktop app `ruxone-controllers` and the notifier `ruxone-notify`. The driver services `ruxone-usd` and `ruxoned` are in `../ruxone-us`.
- Apps speak only the D-Bus interface `org.ruxone.Manager1` (spec: `../ruxone-us/docs/dbus.md`). They never open the receiver, never load or bind drivers and never run privileged commands; where the user must act (hand the receiver over), they show the command. Missing firmware is installed by the driver service (`InstallFirmware`), only after the person accepted Microsoft's terms in the app at that moment: never tick, store or assume that consent.
- Controllers are addressed by name or stable ID, never by slot. Keep MAC addresses, controller serials and controller IDs out of logs, diagnostics exports and Git.
- Human wording lives in `ruxone-client` (`wording`) so every app says the same thing.
- `crates/fake-service` is a development tool (scripted scenarios on the session bus); it is never packaged.
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`. Tests that need a bus start a private `dbus-daemon` and are skipped (with a message) when it is missing. A test against the fake service is not a hardware result; state what ran against real controllers.
- Use Conventional Commits. The changelog is written from them: end each `feat`, `fix` and `perf` with the line `Hardware: unverified`, `Hardware: none` or `Hardware: tested ...` with what was really tried, and a fix to something unreleased with `Changelog: skip` (`packaging/README.md`, "Commit messages"). Never edit `CHANGELOG.md` or a version by hand. Record the source and licence of ported code in `NOTICE.md`.
- If this checkout sits in a project directory with its own `AGENTS.md` (`../AGENTS.md`), follow that file too.
- Markdown: one line per paragraph or list item, no line wrapping. Run `scripts/lint-md.sh --fix` after changing an `.md` file.
