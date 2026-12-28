#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build the package recipes. CI runs this; the package steps run as root in a
# throwaway container of the distribution and install packages there, so do not
# run them on your own machine.
#
#   packaging/ci-build.sh sources OUT       source and vendor archive of HEAD
#   packaging/ci-build.sh arch IN OUT       release recipe, from those archives
#   packaging/ci-build.sh arch-git IN OUT   development recipe, from the checkouts
#   packaging/ci-build.sh rpm IN OUT        Fedora or openSUSE
#   packaging/ci-build.sh deb IN OUT        Debian or Ubuntu
#
# IN and OUT are absolute paths. sources and arch-git need a ruxone-us checkout
# beside this one, or in RUXONE_US_DIR.
set -euo pipefail

usage() { sed -n 's/^#   //p' "$0" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
us=${RUXONE_US_DIR:-$root/../ruxone-us}
what=${1-}
version=$(sed -n 's/^Version: *//p' "$root/packaging/rpm/ruxone-apps.spec")
name=ruxone-apps-$version
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Copy the packages to OUT. Packages with debug symbols are left out;
# openSUSE's can be empty.
keep_packages() {
    local out=$1 package n=0; shift
    for package in "$@"; do
        [[ -f $package ]] || { echo "FAIL: no package $package" >&2; exit 1; }
        case ${package##*/} in
            *-debug-* | *-debuginfo-* | *-debugsource-* | *-dbgsym_*) continue ;;
        esac
        echo "ok: ${package##*/}"
        install -m 0644 "$package" "$out/"
        n=$((n + 1))
    done
    # The terminal apps and the desktop app.
    ((n >= 2)) || { echo "FAIL: $n packages were built, not both" >&2; exit 1; }
}

sources() {
    local out=$1
    RUXONE_US_DIR=$us "$root/packaging/make-source.sh" --vendor HEAD HEAD "$out"
    [[ -f $out/$name.tar.gz && -f $out/$name-vendor.tar.gz ]] ||
        { echo "FAIL: the archives are not called $name" >&2; exit 1; }
    # The archive carries what ruxone-ipc needs from ruxone-us. A crate that
    # make-source.sh leaves out, or an old Cargo.lock, is noticed here.
    tar -xf "$out/$name.tar.gz" -C "$work"
    tar -xf "$out/$name-vendor.tar.gz" -C "$work"
    (cd "$work/$name/ruxone-apps" && cargo metadata --frozen --format-version 1 >/dev/null)
    # ruxone-us knows Microsoft's firmware files by digest and by name.
    "$us/packaging/check-firmware.sh" "$work/$name"
}

arch() {
    local recipe=$1 in=$2 out=$3 build=$work/build repo
    mkdir "$build"
    cp "$root/packaging/arch/$recipe/PKGBUILD" "$build/"
    if [[ $recipe == ruxone-apps ]]; then
        cp "$in/$name.tar.gz" "$build/"
        sed -i "s/REPLACE_WITH_RELEASE_SHA256/$(sha256sum "$in/$name.tar.gz" | cut -d' ' -f1)/" "$build/PKGBUILD"
    fi
    # The recipe's own dependency lists, so that a missing one is noticed. The
    # packages' dependencies are not needed to build them.
    # shellcheck disable=SC2016
    mapfile -t packages < <(bash -c '. "$1" && printf "%s\n" "${makedepends[@]}" "${checkdepends[@]}"' _ "$build/PKGBUILD")
    pacman -Syu --noconfirm --needed base-devel "${packages[@]}"
    # makepkg does not run as root.
    useradd --create-home builder
    chmod 0755 "$work"
    # makepkg clones the default branch of a repository its user owns. The
    # mounted checkouts belong to another user, and that of a pull request is
    # on no branch, so give it copies with HEAD as their only branch.
    if [[ $recipe == ruxone-apps-git ]]; then
        git config --global --add safe.directory '*'
        for repo in "$root" "$us"; do
            git init --quiet --bare --initial-branch=ci "$work/${repo##*/}.git"
            git -C "$work/${repo##*/}.git" fetch --quiet "$repo" "HEAD:refs/heads/ci"
            # Git only warns when the checkout is shallow.
            [[ $(git -C "$work/${repo##*/}.git" rev-parse --verify --quiet ci) == "$(git -C "$repo" rev-parse HEAD)" ]] ||
                { echo "FAIL: $repo needs its whole history" >&2; exit 1; }
        done
    fi
    chown -R builder "$work"
    (cd "$build" && runuser -u builder -- env PKGDEST="$build" \
        RUXONE_APPS_GIT_SOURCE="file://$work/${root##*/}.git" \
        RUXONE_US_GIT_SOURCE="file://$work/${us##*/}.git" makepkg --noconfirm)
    keep_packages "$out" "$build"/*.pkg.tar.*
}

rpm_package() {
    local in=$1 out=$2 top=$work/rpmbuild
    local spec=$root/packaging/rpm/ruxone-apps.spec
    local install
    if command -v zypper >/dev/null; then
        # The image can be newer than the mirrors; then go back to what they have.
        install=(zypper -n install --no-recommends --force-resolution --allow-downgrade)
    else
        # Leave a mirror that is far too slow, instead of waiting for the time limit.
        install=(dnf -y --setopt=minrate=500k --setopt=timeout=15 --setopt=fastestmirror=True install)
    fi
    "${install[@]}" rpm-build systemd-rpm-macros
    mapfile -t packages < <(rpmspec -q --buildrequires "$spec")
    "${install[@]}" "${packages[@]}"
    mkdir -p "$top/SOURCES"
    cp "$in/$name.tar.gz" "$in/$name-vendor.tar.gz" "$top/SOURCES/"
    rpmbuild -ba --define "_topdir $top" "$spec"
    keep_packages "$out" "$top"/RPMS/*/*.rpm
    install -m 0644 "$top"/SRPMS/*.rpm "$out/"
}

deb_package() {
    local in=$1 out=$2 tree=$work/$name
    tar -xf "$in/$name.tar.gz" -C "$work"
    tar -xf "$in/$name-vendor.tar.gz" -C "$work"
    cp -R "$tree/ruxone-apps/packaging/debian" "$tree/debian"
    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends build-essential
    cd "$tree"
    apt-get build-dep -y --no-install-recommends ./
    dpkg-buildpackage -b -us -uc
    keep_packages "$out" "$work"/*.deb
}

case $what in
    sources) (($# == 2)) || usage; sources "$2" ;;
    arch) (($# == 3)) || usage; arch ruxone-apps "$2" "$3" ;;
    arch-git) (($# == 3)) || usage; arch ruxone-apps-git "$2" "$3" ;;
    rpm) (($# == 3)) || usage; rpm_package "$2" "$3" ;;
    deb) (($# == 3)) || usage; deb_package "$2" "$3" ;;
    *) usage ;;
esac
