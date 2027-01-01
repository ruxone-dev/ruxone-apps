# SPDX-License-Identifier: GPL-2.0-or-later
# openSUSE sets no dist, and its packages would not say what they are for.
%if 0%{?suse_version}
%{!?dist:%global dist .opensuse}
%endif
Name:           ruxone-apps
Version:        0.3.0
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
# With a choice, ruxone-us.
Recommends:     (ruxone-manager1 or ruxone-service)
Suggests:       ruxone-us

%description
Status and settings of Xbox controllers that are connected through Microsoft's
Xbox Wireless Adapter with a ruxone driver: the command line ruxonectl, the
terminal app ruxone-tui and the desktop notifications ruxone-notify.

%package -n ruxone-controllers
Summary:        Desktop app for the ruxone Xbox wireless receiver drivers
%if 0%{?suse_version}
# With a choice, ruxone-us.
Recommends:     (ruxone-manager1 or ruxone-service)
Suggests:       ruxone-us
%else
# Its install button brings the driver that fits.
Recommends:     ruxone-setup = %{version}-%{release}
%endif
Requires:       hicolor-icon-theme

%description -n ruxone-controllers
Desktop app to pair, name, test and tune Xbox controllers that are connected
through Microsoft's Xbox Wireless Adapter with a ruxone driver.

%if !0%{?suse_version}
%package -n ruxone-setup
Summary:        Installs a ruxone driver for the desktop app
Requires:       dbus-common
Requires:       dnf5
Requires:       kmod
Requires:       polkit
Requires:       systemd

%description -n ruxone-setup
The part of the desktop app ruxone-controllers that installs, changes and
removes a driver for the Xbox Wireless Adapter. It runs as root only while the
app needs it, asks for the administrator password each time, and takes drivers
only from the project's own package source.
%endif

%prep
# Both archives have the same top directory.
%autosetup -b 1
# The apps contain crates of ruxone-us, partly ported from xone.
cp ruxone-us/NOTICE.md NOTICE-ruxone-us.md

%build
cd ruxone-apps
CARGO_TARGET_DIR=target make build CARGO='cargo --frozen'
%if !0%{?suse_version}
CARGO_TARGET_DIR=target make build-setup CARGO='cargo --frozen'
%endif
mkdir -p licenses/ruxone-apps licenses/ruxone-controllers
scripts/crate-licenses.py ruxonectl ruxone-tui ruxone-notify > licenses/ruxone-apps/LICENSES-rust.txt
scripts/crate-licenses.py ruxone-gui > licenses/ruxone-controllers/LICENSES-rust.txt
%if !0%{?suse_version}
mkdir -p licenses/ruxone-setup
scripts/crate-licenses.py ruxone-setup > licenses/ruxone-setup/LICENSES-rust.txt
%endif

%install
CARGO_TARGET_DIR=target make -C ruxone-apps install DESTDIR="%{buildroot}"
%if !0%{?suse_version}
CARGO_TARGET_DIR=target make -C ruxone-apps install-setup DESTDIR="%{buildroot}"
%endif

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

%if !0%{?suse_version}
# The helper switches this unit on for one restart.
%preun -n ruxone-setup
%systemd_preun ruxone-setup-resume.service
if [ $1 -eq 0 ]; then
  rm -f %{_sharedstatedir}/ruxone-setup/{progress,resume,changing}
fi
%endif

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

%if !0%{?suse_version}
# No restart in an update: the helper may be the one that updates it.
%files -n ruxone-setup
%license ruxone-apps/LICENSE ruxone-apps/licenses/ruxone-setup/LICENSES-rust.txt
%doc ruxone-apps/NOTICE.md NOTICE-ruxone-us.md
%{_libexecdir}/ruxone-setup
%{_datadir}/ruxone-setup/
%{_unitdir}/ruxone-setup.service
%{_unitdir}/ruxone-setup-resume.service
%{_datadir}/dbus-1/system-services/org.ruxone.Setup1.service
%{_datadir}/dbus-1/system.d/org.ruxone.Setup1.conf
%{_datadir}/polkit-1/actions/org.ruxone.setup.policy
%ghost %dir %{_sharedstatedir}/ruxone-setup
%endif

%changelog
* Fri Jan 01 2027 ruxone-apps maintainers <ruxone.dev@gmail.com> - 0.3.0-1
- See CHANGELOG.md in the source archive.
