# SPDX-License-Identifier: GPL-2.0-or-later
CARGO ?= cargo
# `no` leaves out the desktop app and its need for GTK 4 and libadwaita.
GUI ?= yes
BIN ?= $(or $(CARGO_TARGET_DIR),target)/release
WITH_GUI := $(if $(filter no,$(GUI)),,yes)
TERMINAL_APPS := ruxonectl ruxone-tui ruxone-notify
GUI_APP := ruxone-controllers
SETUP := ruxone-setup

.PHONY: build build-setup install install-terminal install-gui install-setup uninstall $(addprefix built-,$(TERMINAL_APPS) $(GUI_APP) $(SETUP))
build:
	$(CARGO) build --locked --release -p ruxonectl -p ruxone-tui -p ruxone-notify $(if $(WITH_GUI),-p ruxone-gui)

# Everything is checked before the first file is installed, also with make -j.
.NOTPARALLEL:
install: $(addprefix built-,$(TERMINAL_APPS) $(if $(WITH_GUI),$(GUI_APP))) install-terminal $(if $(WITH_GUI),install-gui)

$(addprefix built-,$(TERMINAL_APPS) $(GUI_APP) $(SETUP)): built-%:
	@test -x "$(BIN)/$*" || { echo "Missing $(BIN)/$*. Run make build before installing." >&2; exit 1; }

# The packages call these two: the desktop app is a package of its own.
install-terminal: $(addprefix built-,$(TERMINAL_APPS))
	for app in $(TERMINAL_APPS); do install -Dm755 "$(BIN)/$$app" "$(DESTDIR)/usr/bin/$$app" || exit 1; done
	install -Dm644 data/systemd/ruxone-notify.service "$(DESTDIR)/usr/lib/systemd/user/ruxone-notify.service"
	install -Dm644 data/applications/ruxone-tui.desktop "$(DESTDIR)/usr/share/applications/ruxone-tui.desktop"

install-gui: built-$(GUI_APP)
	install -Dm755 "$(BIN)/$(GUI_APP)" "$(DESTDIR)/usr/bin/$(GUI_APP)"
	install -Dm644 data/applications/io.github.ruxone_dev.Controllers.desktop "$(DESTDIR)/usr/share/applications/io.github.ruxone_dev.Controllers.desktop"
	install -Dm644 data/metainfo/io.github.ruxone_dev.Controllers.metainfo.xml "$(DESTDIR)/usr/share/metainfo/io.github.ruxone_dev.Controllers.metainfo.xml"
	install -Dm644 data/dbus-1/services/io.github.ruxone_dev.Controllers.service "$(DESTDIR)/usr/share/dbus-1/services/io.github.ruxone_dev.Controllers.service"
	install -Dm644 data/icons/hicolor/scalable/apps/io.github.ruxone_dev.Controllers.svg "$(DESTDIR)/usr/share/icons/hicolor/scalable/apps/io.github.ruxone_dev.Controllers.svg"
	install -Dm644 data/icons/hicolor/symbolic/apps/io.github.ruxone_dev.Controllers-symbolic.svg "$(DESTDIR)/usr/share/icons/hicolor/symbolic/apps/io.github.ruxone_dev.Controllers-symbolic.svg"

# The root helper behind the install button. Only the Fedora package has it: it
# knows no other package manager yet, and nothing here installs it by itself.
build-setup:
	$(CARGO) build --locked --release -p ruxone-setup

install-setup: built-$(SETUP)
	install -Dm755 "$(BIN)/$(SETUP)" "$(DESTDIR)/usr/libexec/$(SETUP)"
	install -Dm644 data/setup/copr.gpg "$(DESTDIR)/usr/share/ruxone-setup/copr.gpg"
	install -Dm644 data/systemd/ruxone-setup.service "$(DESTDIR)/usr/lib/systemd/system/ruxone-setup.service"
	install -Dm644 data/systemd/ruxone-setup-resume.service "$(DESTDIR)/usr/lib/systemd/system/ruxone-setup-resume.service"
	install -Dm644 data/dbus-1/system-services/org.ruxone.Setup1.service "$(DESTDIR)/usr/share/dbus-1/system-services/org.ruxone.Setup1.service"
	install -Dm644 data/dbus-1/system.d/org.ruxone.Setup1.conf "$(DESTDIR)/usr/share/dbus-1/system.d/org.ruxone.Setup1.conf"
	install -Dm644 data/polkit-1/actions/org.ruxone.setup.policy "$(DESTDIR)/usr/share/polkit-1/actions/org.ruxone.setup.policy"

uninstall:
	rm -f -- "$(DESTDIR)/usr/bin/ruxonectl" "$(DESTDIR)/usr/bin/ruxone-tui" \
		"$(DESTDIR)/usr/bin/ruxone-notify" "$(DESTDIR)/usr/bin/ruxone-controllers" \
		"$(DESTDIR)/usr/lib/systemd/user/ruxone-notify.service" \
		"$(DESTDIR)/usr/share/applications/ruxone-tui.desktop" \
		"$(DESTDIR)/usr/share/applications/io.github.ruxone_dev.Controllers.desktop" \
		"$(DESTDIR)/usr/share/metainfo/io.github.ruxone_dev.Controllers.metainfo.xml" \
		"$(DESTDIR)/usr/share/dbus-1/services/io.github.ruxone_dev.Controllers.service" \
		"$(DESTDIR)/usr/share/icons/hicolor/scalable/apps/io.github.ruxone_dev.Controllers.svg" \
		"$(DESTDIR)/usr/share/icons/hicolor/symbolic/apps/io.github.ruxone_dev.Controllers-symbolic.svg"
