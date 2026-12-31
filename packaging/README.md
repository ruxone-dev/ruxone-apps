# Distribution packaging

Each release has the packages for Arch, Fedora 45, openSUSE Tumbleweed, Debian testing and Ubuntu 26.04. Fedora 44 and 45 also get them [from COPR](https://github.com/ruxone-dev/ruxone-us/blob/main/docs/install.md#fedora-from-copr). No distribution's own repository has them yet, nor the AUR. `Package` on GitHub builds every recipe in a clean container (`packaging/ci-build.sh`) and keeps the packages as downloads of the run for 3 days, for a release, when started by hand and for a pull request that changes packaging files. Before you merge a change to packaging files, `Cargo.lock` or a `Cargo.toml`, run `ruxone-tools/ci/run-local.py ruxone-apps package` in the directory above: it does the same on your own machine. The downloads of a run are unsigned test builds, not releases.

| Package | Contents |
| --- | --- |
| `ruxone-apps` | `ruxonectl`, `ruxone-tui` with its menu entry, `ruxone-notify` with its user service |
| `ruxone-controllers` | Desktop app with its menu entry, icon and AppStream data. The only one that needs GTK 4 and libadwaita |

Each package has the licence texts of the Rust libraries in its programs, in `LICENSES-rust.txt`. `scripts/crate-licenses.py` collects them from the library sources while the package is built. It stops the build if a library brings no text; then add its text as `scripts/crate-licenses/NAME.txt`.

Either package works without the other. Arch also has `ruxone-apps-git` and `ruxone-controllers-git`, built from the current `main`.

## Making a release

Nothing is published until the maintainer merges a release pull request. The changelog and the release notes come from the commit messages, written by [git-cliff](https://git-cliff.org) ([how to write them](#commit-messages)).

1. On GitHub, run **Actions > Prepare release > Run workflow**. An empty version takes the next one: a `feat` or a breaking change raises the second number, everything else the third. From 1.0, a breaking change raises the first. The first release takes the version in the files.
2. It opens the pull request `chore: release VERSION` with the version in every file that has it and the new section of `CHANGELOG.md`. Press **Approve workflows to run**, so that its checks start, and read the text. Run the workflow again to take in later commits. That overwrites the branch, so correct a wording there last, just before you merge.
3. Merge it. `Release` builds and tests all packages again from the merged commit. The checks run again, too. Only when all are built does it ask for your approval: open the run and press **Review deployments** within 3 days, before the built packages are deleted. Then it makes the tag and the GitHub release with the packages, both source archives and `SHA256SUMS`. A change that was merged after the last run of **Prepare release** is in the release and stands in its notes under "Also in this release", but not in `CHANGELOG.md`. Its number does not change any more, so after a new feature run **Prepare release** again first.

If a build fails, nothing is published. Re-run the failed jobs (after 3 days all jobs, as the packages are deleted then), or merge a fix: each push to `main` tries again until the version has its tag. If GitHub refuses to make the release because a workflow changed, a new push to `main` helps, a re-run does not.

**The first release** also has the text under `## Unreleased` in `CHANGELOG.md`, written by hand for everything before `cliff.toml` was added. Do not add to it: later changes come from the commits. After the first release, `scripts/release.py check` refuses text by hand. Correct old notes on the GitHub release page.

`scripts/release.py changes` shows what the changelog would say about the commits so far. Without the workflow, `scripts/release.py prepare` on a new branch does the same as step 1 (it needs Node.js); open the pull request yourself with that title. This also works where the setting below is off, and the checks start on their own.

| To change | Where |
| --- | --- |
| Which packages are published | `publish` in `scripts/release.toml`. If its package no longer builds, also remove its line in `.github/workflows/package.yml`: every job there has to pass |
| Files with the version, for a new recipe | `[[version]]` in `scripts/release.toml`; `scripts/release.py check` fails when they differ |
| What the changelog shows, and how | `cliff.toml`, the same in all four repositories |

**Set up once:** repository Settings > Actions > General > Workflow permissions: turn on **Allow GitHub Actions to create and approve pull requests**. Under Settings > Environments, make `release` with yourself as required reviewer and only the branch `main`. Without it GitHub makes an environment that asks nobody. No access token or secret is needed for the release itself. After it, Fedora COPR and the openSUSE Build Service fetch the new version; [Package registries](https://github.com/ruxone-dev/ruxone-us/blob/main/packaging/README.md#package-registries) of ruxone-us says how that works and what to do when it fails.

Before the first release, also turn on Settings > General > Releases > **Enable release immutability**. GitHub then locks the tag and the files of each release and signs a record of them, which `gh release verify vVERSION` checks. Nothing can be added to such a release later. The packages themselves are not signed.

**ruxone-us first.** The release takes the crates it needs from the `main` of ruxone-us at that moment; the file `COMMITS` in the source archive names both commits. If the apps need something new there, release ruxone-us before them.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/). The changelog is written from the commit messages: `feat`, `fix`, `perf` and `revert` appear with their subject line, so write it for users. Two lines at the end of the message, with the other trailers, say more:

| Line | In the changelog |
| --- | --- |
| `Hardware: unverified`, or no such line | "(hardware-unverified)" |
| `Hardware: tested on a Series S` | "(tested on a Series S)". Only what was really tried |
| `Hardware: none` | Nothing. For a change that hardware cannot affect, such as wording or an installer |
| `Changelog: skip` | The commit is left out. For a fix to something not released yet, such as a review finding |

```text
fix(session): keep the Guide light after a reconnect

Hardware: tested on a Series S
```

Use each of these lines once, after an empty line. A breaking change of any type appears. Merge pull requests with a merge commit: squashing several commits leaves one entry for all of them. To take a change back, write `revert: ...` in place of Git's own `Revert "..."`.

CI checks the messages. Before pushing: `scripts/release.py commits origin/main..HEAD`.

## The driver service

The apps need a service that offers `org.ruxone.Manager1` on D-Bus. Packages of such a service provide the shared name `ruxone-manager1`: `ruxone-us`, and `ruxoned` for the kernel drivers. `ruxone-pads`, for controllers on a cable, offers `org.ruxone.Pads1` instead. All three provide `ruxone-service`. The apps ask for that name, so that each service alone is enough: as a dependency on Arch and as a recommendation on Fedora, openSUSE, Debian and Ubuntu, where `ruxone-manager1` is accepted too because older packages of the services have only that. On Arch, install or update the package of the service first or together with the apps.

The D-Bus policy and the polkit actions belong to the package of the service. The apps install neither.

No package turns on the notifications. Each user does, with `systemctl --user enable --now ruxone-notify.service`. Disable the service before removing the package: otherwise that user's link to it may stay behind.

## Source archives

The build needs the `ruxone-ipc` crate from ruxone-us. `make-source.sh` puts it into the source archive, so that packages build without a checkout of ruxone-us. The release has these archives. To make them yourself, it takes the commit of each repository and writes both into the archive's `COMMITS` file:

```sh
packaging/make-source.sh --vendor RUXONE_APPS_COMMIT RUXONE_US_COMMIT ../release
```

This makes `ruxone-apps-VERSION.tar.gz` and, with `--vendor`, `ruxone-apps-VERSION-vendor.tar.gz` with the Cargo dependencies for builds without network. It prints their SHA-256 sums. The archives contain no firmware.

A distribution can want its own list of the licences of the vendored crates.

## Arch

Copy the source archive beside `arch/ruxone-apps/PKGBUILD`, run `updpkgsums` and build with `makepkg`. For the development recipe, set `RUXONE_APPS_GIT_SOURCE` and `RUXONE_US_GIT_SOURCE` to Git URLs; a local checkout is `file:///absolute/path`.

makepkg checks dependencies of the finished packages only when they are installed. `makepkg --syncdeps` therefore works before `ruxone-us` is installed.

Before submitting to AUR, set the public source, refresh the checksum and generate `.SRCINFO` with `makepkg --printsrcinfo`. Run `namcap` on the recipe and on each package.

## Fedora and openSUSE

`rpm/ruxone-apps.spec` serves both. Put both archives into the RPM source directory and run `rpmbuild -ba ruxone-apps.spec`. The build needs no network. openSUSE sets no `dist` as Fedora does (`.fc45`), so the spec sets it to `.opensuse`, to have it in the name of the file.

## Debian and Ubuntu

The desktop app needs Rust 1.92 or newer. Extract both archives, copy `ruxone-apps/packaging/debian` to `debian` in the top directory and build:

```sh
tar xf ruxone-apps-VERSION.tar.gz
tar xf ruxone-apps-VERSION-vendor.tar.gz
cd ruxone-apps-VERSION
cp -r ruxone-apps/packaging/debian debian
dpkg-buildpackage -b -us -uc
```

For Debian itself, the Debian Rust Team's policy for dependencies applies, and `debian/copyright` needs the form it asks for.

## Tested

On 2026-12-22, in containers without a receiver or a controller:

| Distribution | Built | Tests in the build |
| --- | --- | --- |
| Arch, both recipes | Yes | Passed |
| Fedora 43 | Yes, without network | Passed |
| openSUSE Tumbleweed | Yes, without network | Passed |
| Ubuntu 26.04 | Yes, without network | Passed |

The desktop app's window test needs a display and is skipped in these builds. On each distribution the packages were installed and removed, and the installed programs started against the fake service. Removing them left no file behind and kept the driver package. On Arch and Ubuntu the driver package was the real `ruxone-us`; on Fedora and openSUSE an empty stand-in that provides `ruxone-manager1`.

On 2026-12-26 the packages of both repositories were installed, installed again while in use, exchanged (`ruxoned` for `ruxone-us`) and removed in virtual machines with Fedora 45, Ubuntu 26.04, Arch and openSUSE Tumbleweed, with a simulated receiver. `ruxonectl` showed it; the desktop app was only started with `--help`.

With a real receiver and controllers: the Arch packages on one PC, also an upgrade from 0.1.0-1 to 0.1.0-2 there, and on one laptop test builds of the RPM packages with Fedora 45 and SELinux enforcing, the Arch packages, and the Ubuntu packages on Xubuntu 26.10 (2026-12-26 to 28).

Not tested: Debian itself.
