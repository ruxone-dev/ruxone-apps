// SPDX-License-Identifier: GPL-2.0-or-later
//! ruxone Controllers (`io.github.ruxone_dev.Controllers`): the desktop app,
//! GTK4 and libadwaita. A sidebar with the
//! controllers, the drivers and the settings, a controller page built around
//! the drawing (lit from live input), pairing in a dialog with a 60 s
//! countdown, and the Drivers page, which opens by itself while the adapter
//! cannot be used. Below 760 px it collapses to one pane. It speaks only `org.ruxone.Manager1`.

mod deadzone;
mod drawing;
mod firmware;
mod install;
mod select;
mod ui;

use std::process::ExitCode;

use adw::prelude::*;
use gtk::gio;
use ruxone_client::desktop::{APP_ID, DOWNLOAD_FIRMWARE};

/// The orange accent of the designs, the default. Where libadwaita 1.6 or
/// later and the desktop offer a system accent, the app follows that
/// instead and these are not loaded.
const CSS: &str = "
@define-color accent_bg_color #ff7a45;
@define-color accent_fg_color #0b1716;
@define-color accent_color #b8430c;
";
const CSS_DARK: &str = "@define-color accent_color #ff7a45;";
/// Always loaded. The dialogs get an edge in the text colour: libadwaita's
/// own is so faint that they blend into the window on a dark theme.
const CSS_BASE: &str = "
.event-log { padding: 12px; }
.nav-heading { padding: 12px 14px 4px 14px; }
.needs-you { background: @accent_color; border-radius: 9999px; }
.battery-low { color: @accent_color; }
.panel { padding: 24px 18px; background-color: mix(@window_bg_color, @accent_bg_color, 0.1); }
.command { padding: 6px 6px 6px 12px; }
.drawing-caption { font-variant-numeric: tabular-nums; }
.pair-countdown { font-size: 2em; font-weight: 700; font-variant-numeric: tabular-nums; }
floating-sheet > sheet { outline: 1px solid alpha(currentColor, 0.4); outline-offset: -1px; }
bottom-sheet > sheet > outline {
  box-shadow: inset 1px 0 alpha(currentColor, 0.4), inset -1px 0 alpha(currentColor, 0.4),
    inset 0 1px alpha(currentColor, 0.4);
}
";

fn main() -> ExitCode {
    // `--session`: the session bus (development: the fake service, or
    // `ruxone-usd --bus session`). GTK's own options are not used.
    let args: Vec<String> = std::env::args().collect();
    let session = args.iter().any(|a| a == "--session");
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage: ruxone-controllers [--session]");
        return ExitCode::SUCCESS;
    }
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(APP_ID);
        let light = gtk::CssProvider::new();
        light.load_from_string(CSS);
        let dark = gtk::CssProvider::new();
        dark.load_from_string(CSS_DARK);
        let Some(display) = gtk::gdk::Display::default() else {
            return;
        };
        let base = gtk::CssProvider::new();
        base.load_from_string(CSS_BASE);
        gtk::style_context_add_provider_for_display(
            &display,
            &base,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        // Orange unless the system offers an accent; checked again when
        // the theme or the system accent changes.
        let style = adw::StyleManager::default();
        let apply = move |s: &adw::StyleManager| {
            let orange = ui::system_accent().is_none();
            gtk::style_context_remove_provider_for_display(&display, &light);
            gtk::style_context_remove_provider_for_display(&display, &dark);
            if orange {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &light,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
                if s.is_dark() {
                    gtk::style_context_add_provider_for_display(
                        &display,
                        &dark,
                        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                    );
                }
            }
        };
        apply(&style);
        let a = apply.clone();
        style.connect_dark_notify(move |s| a(s));
        if style
            .find_property("system-supports-accent-colors")
            .is_some()
        {
            style.connect_notify_local(Some("system-supports-accent-colors"), move |s, _| {
                apply(s);
            });
        }
    });
    // For ruxone-notify, also when D-Bus starts the app for it.
    let download = gio::ActionEntry::builder(DOWNLOAD_FIRMWARE)
        .activate(move |app: &adw::Application, _, _| ui::Ui::start_with_firmware(app, session))
        .build();
    app.add_action_entries([download]);
    app.connect_activate(move |app| ui::Ui::start(app, session));
    // GTK must not see `--session`.
    let gtk_args: Vec<String> = args.into_iter().filter(|a| a != "--session").collect();
    if app.run_with_args(&gtk_args) == gtk::glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
