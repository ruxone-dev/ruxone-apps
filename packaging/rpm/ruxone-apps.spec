# SPDX-License-Identifier: GPL-2.0-or-later
# openSUSE sets no dist, and its packages would not say what they are for.
%if 0%{?suse_version}
%{!?dist:%global dist .opensuse}
%endif
Name:           ruxone-apps
Version:        0.1.1
Release:        1%{?dist}
Summary:        Terminal apps for the ruxone Xbox wireless receiver drivers
License:        GPL-2.0-or-later
URL:            https://github.com/ruxone-dev/ruxone-apps
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.gz

BuildRequires:  cargo >= 1.92
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  pkgconfig(gtk4) >= 4.14
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  python3
BuildRequires:  systemd-rpm-macros
%if 0%{?suse_version}
BuildRequires:  AppStream
BuildRequires:  dbus-1-daemon
%else
BuildRequires:  appstream
BuildRequires:  dbus-daemon
%endif
# The driver service: ruxone-us, or ruxoned for the kernel drivers.
Recommends:     ruxone-manager1

%description
Status and settings of Xbox controllers that are connected through Microsoft's
Xbox Wireless Adapter with a ruxone driver: the command line ruxonectl, the
terminal app ruxone-tui and the desktop notifications ruxone-notify.

%package -n ruxone-controllers
Summary:        Desktop app for the ruxone Xbox wireless receiver drivers
Recommends:     ruxone-manager1
Requires:       hicolor-icon-theme

%description -n ruxone-controllers
Desktop app to pair, name, test and tune Xbox controllers that are connected
through Microsoft's Xbox Wireless Adapter with a ruxone driver.

%prep
# Both archives have the same top directory.
%autosetup -b 1
# The apps contain crates of ruxone-us, partly ported from xone.
cp ruxone-us/NOTICE.md NOTICE-ruxone-us.md

%build
cd ruxone-apps
CARGO_TARGET_DIR=target make build CARGO='cargo --frozen'
mkdir -p licenses/ruxone-apps licenses/ruxone-controllers
scripts/crate-licenses.py ruxonectl ruxone-tui ruxone-notify > licenses/ruxone-apps/LICENSES-rust.txt
scripts/crate-licenses.py ruxone-gui > licenses/ruxone-controllers/LICENSES-rust.txt

%install
CARGO_TARGET_DIR=target make -C ruxone-apps install DESTDIR="%{buildroot}"

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/*.desktop
appstreamcli validate --no-net %{buildroot}%{_datadir}/metainfo/*.xml
cd ruxone-apps
RUXONE_REQUIRE_DBUS=1 CARGO_TARGET_DIR=target cargo test --frozen --workspace

%post
%systemd_user_post ruxone-notify.service

%preun
%systemd_user_preun ruxone-notify.service

%postun
%systemd_user_postun ruxone-notify.service

%files
%license ruxone-apps/LICENSE ruxone-apps/licenses/ruxone-apps/LICENSES-rust.txt
%doc ruxone-apps/README.md ruxone-apps/NOTICE.md NOTICE-ruxone-us.md
%{_bindir}/ruxonectl
%{_bindir}/ruxone-tui
%{_bindir}/ruxone-notify
%{_userunitdir}/ruxone-notify.service
%{_datadir}/applications/ruxone-tui.desktop

%files -n ruxone-controllers
%license ruxone-apps/LICENSE ruxone-apps/licenses/ruxone-controllers/LICENSES-rust.txt
%doc ruxone-apps/NOTICE.md NOTICE-ruxone-us.md
%{_bindir}/ruxone-controllers
%{_datadir}/applications/io.github.ruxone_dev.Controllers.desktop
%{_datadir}/metainfo/io.github.ruxone_dev.Controllers.metainfo.xml
%{_datadir}/dbus-1/services/io.github.ruxone_dev.Controllers.service
%{_datadir}/icons/hicolor/scalable/apps/io.github.ruxone_dev.Controllers.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.ruxone_dev.Controllers-symbolic.svg

%changelog
* Tue Dec 29 2026 ruxone-apps maintainers <ruxone.dev@gmail.com> - 0.1.1-1
- See CHANGELOG.md in the source archive.
