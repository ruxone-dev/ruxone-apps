# Contributing

Issues, test results, documentation, and code are welcome. State the app and its version, the driver and its version, the distribution and desktop, and exact steps. A receiver or controller that does not work belongs to the driver you use: [ruxone](https://github.com/ruxone-dev/ruxone/issues), [ruxone-us](https://github.com/ruxone-dev/ruxone-us/issues) or [ruxone-c](https://github.com/ruxone-dev/ruxone-c/issues). Redact serial numbers, MAC addresses, and personal paths from public logs.

## Pull requests

1. Explain what changes and why, and what you really tested. A test against the fake service or fake files is not a hardware result.
2. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`. [Development](docs/development.md) has what they need and how to try the apps without hardware.
3. Add tests where they protect against a real mistake.
4. Preserve license and copyright notices on ported code. Name the upstream project, source file or commit, and your modifications in the PR and in `NOTICE.md`.
5. This project is itself written with Claude and Codex, so AI help is welcome. Disclose material agent or AI assistance in the PR. The contributor remains responsible for understanding the code, verifying provenance, testing, and responding to review.

## Commit messages

The changelog is written from them, so they follow [a few rules](packaging/README.md#commit-messages). CI checks them.

## Files

Do not commit firmware, captures, logs with addresses or serial numbers, or generated build output.

Markdown files have one line per paragraph or list item, without line wrapping. `scripts/lint-md.sh` checks them and `scripts/lint-md.sh --fix` corrects them. It needs Node.js.
