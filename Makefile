# SPDX-License-Identifier: GPL-2.0-or-later
CARGO ?= cargo
# `no` leaves out the desktop app and its need for GTK 4 and libadwaita.
GUI ?= yes
BIN ?= $(or $(CARGO_TARGET_DIR),target)/release
WITH_GUI := $(if $(filter no,$(GUI)),,yes)
TERMINAL_APPS := ruxonectl ruxone-tui ruxone-notify
GUI_APP := ruxone-controllers

.PHONY: build install install-terminal install-gui uninstall $(addprefix built-,$(TERMINAL_APPS) $(GUI_APP))
build:
	$(CARGO) build --locked --release -p ruxonectl -p ruxone-tui -p ruxone-notify $(if $(WITH_GUI),-p ruxone-gui)

# Everything is checked before the first file is installed, also with make -j.
.NOTPARALLEL:
install: $(addprefix built-,$(TERMINAL_APPS) $(if $(WITH_GUI),$(GUI_APP))) install-terminal $(if $(WITH_GUI),install-gui)

$(addprefix built-,$(TERMINAL_APPS) $(GUI_APP)): built-%:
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
