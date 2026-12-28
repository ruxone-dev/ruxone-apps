#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Make the release source archive, which builds without a checkout of
# ruxone-us, and with --vendor also the archive of the Cargo dependencies for
# builds without network. Both come from commits, never from the working tree.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: packaging/make-source.sh [--vendor] APPS_COMMIT RUXONE_US_COMMIT OUTPUT_DIRECTORY

The ruxone-us checkout is expected beside this one; RUXONE_US_DIR names another.
EOF
}

vendor=no
case "${1-}" in
  --help | -h) usage; exit 0 ;;
  --vendor) vendor=yes; shift ;;
esac
(($# == 3)) || { usage >&2; exit 2; }

apps=$(cd "$(dirname "$0")/.." && pwd)
us=${RUXONE_US_DIR:-$apps/../ruxone-us}
apps_commit=$(git -C "$apps" rev-parse --verify "$1^{commit}")
us_commit=$(git -C "$us" rev-parse --verify "$2^{commit}")
mkdir -p "$3"
out=$(cd "$3" && pwd)

version=$(git -C "$apps" show "$apps_commit:Cargo.toml" | sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p')
[[ -n $version ]] || { echo "No version in Cargo.toml of $apps_commit." >&2; exit 1; }
name=ruxone-apps-$version

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/$name/ruxone-us"
git -C "$apps" archive --prefix="$name/ruxone-apps/" "$apps_commit" | tar -xf - -C "$work"
# Only what ruxone-ipc needs, at the place where Cargo.toml looks for it.
git -C "$us" archive "$us_commit" Cargo.toml LICENSE NOTICE.md \
  crates/controller crates/ipc crates/protocol | tar -xf - -C "$work/$name/ruxone-us"
printf 'ruxone-apps %s\nruxone-us %s\n' "$apps_commit" "$us_commit" > "$work/$name/COMMITS"

# The same commits always give the same archive.
pack() {
  local archive=$1
  shift
  tar --sort=name --mtime="@$(git -C "$apps" show -s --format=%ct "$apps_commit")" \
    --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX \
    -C "$work" -cf - "$@" | gzip -n > "$out/$archive"
  (cd "$out" && sha256sum "$archive")
}

pack "$name.tar.gz" "$name"
if [[ $vendor == yes ]]; then
  cd "$work/$name/ruxone-apps"
  mkdir -p .cargo
  cargo vendor --locked vendor > .cargo/config.toml
  pack "$name-vendor.tar.gz" "$name/ruxone-apps/vendor" "$name/ruxone-apps/.cargo"
fi
