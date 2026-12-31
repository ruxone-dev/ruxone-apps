// SPDX-License-Identifier: GPL-2.0-or-later
//! Drawing: rounded panels, the focused one in the
//! orange accent, keys as accent blocks, the controller drawn from live
//! input. Besides the accent only the 16 named colours (so the terminal's
//! theme decides); none at all with `NO_COLOR`, where lit parts and keys are
//! in reverse video. One column below 80 columns.

use std::time::Instant;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use ruxone_client::setup::{self, Advice, Facts};
use ruxone_client::wording::{self, now_us};
use ruxone_client::{
    Controller, ControllerState, GuideLightSetting, Link, LiveSource, LiveView, ReceiverState,
    RestStep, Setting, Status, Stick, TuneValue, features,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, Dialog, Level, TuneRow, View};
use crate::pad::{self, Pose};
use ruxone_client::input::{
    ABS_HAT0X, ABS_HAT0Y, ABS_RX, ABS_RY, ABS_RZ, ABS_X, ABS_Y, ABS_Z, BUTTONS, InputView,
};

/// Below this width everything is one column.
pub const NARROW: u16 = 80;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub color: bool,
    /// The accent: orange, its darker ink on light terminals.
    pub accent: Color,
}

/// Orange accent for dark and light terminals: 24-bit, and the nearest of
/// the 256 colours when the terminal does not say it has 24 bits.
const ACCENT_DARK: (Color, Color) = (Color::Rgb(0xff, 0x7a, 0x45), Color::Indexed(209));
const ACCENT_LIGHT: (Color, Color) = (Color::Rgb(0xb8, 0x43, 0x0c), Color::Indexed(166));
/// The accent at half strength, for the half steps of a trigger.
const HALF_DARK: (Color, Color) = (Color::Rgb(0x89, 0x4a, 0x32), Color::Indexed(94));
const HALF_LIGHT: (Color, Color) = (Color::Rgb(0xdf, 0xaa, 0x92), Color::Indexed(180));

impl Theme {
    pub fn from_env() -> Self {
        let var = |k| std::env::var(k).unwrap_or_default();
        let truecolor = matches!(var("COLORTERM").as_str(), "truecolor" | "24bit");
        // `COLORFGBG` ("15;0"): a light background is colour 7 or 15.
        let light = matches!(var("COLORFGBG").rsplit(';').next(), Some("7" | "15"));
        let (rgb, indexed) = if light { ACCENT_LIGHT } else { ACCENT_DARK };
        Self {
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
            accent: if truecolor { rgb } else { indexed },
        }
    }

    /// No colours, as with `NO_COLOR`.
    #[cfg(test)]
    pub fn plain() -> Self {
        Self {
            color: false,
            accent: Color::Reset,
        }
    }

    fn fg(self, c: Color) -> Style {
        if self.color {
            Style::new().fg(c)
        } else {
            Style::new()
        }
    }

    fn level(self, l: Level) -> Style {
        match l {
            Level::Info => Style::new(),
            Level::Good => self.fg(Color::Green),
            Level::Warn => self.fg(Color::Yellow).add_modifier(Modifier::BOLD),
            Level::Bad => self.fg(Color::Red).add_modifier(Modifier::BOLD),
        }
    }

    fn dim(self) -> Style {
        if self.color {
            Style::new().fg(Color::DarkGray)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        }
    }

    /// Borders and lines that are not in focus.
    fn line(self) -> Style {
        self.fg(Color::DarkGray)
    }

    fn accent(self) -> Style {
        self.fg(self.accent)
    }

    /// A key, an active tab or a lit part: a block in the accent; reverse
    /// video without colours.
    fn key(self) -> Style {
        let s = Style::new().add_modifier(Modifier::BOLD);
        if self.color {
            // White on the light theme's darker ink (5.4:1), black on the
            // others.
            let ink = if self.accent == ACCENT_LIGHT.0 {
                Color::White
            } else {
                Color::Black
            };
            s.fg(ink).bg(self.accent)
        } else {
            s.add_modifier(Modifier::REVERSED)
        }
    }

    /// Half lit: the accent mixed with a dark or a light background, with
    /// the ink that reads on it. None without colours.
    fn half(self) -> Option<Style> {
        let (ink, back) = match self.accent {
            _ if !self.color => return None,
            a if a == ACCENT_LIGHT.0 => (Color::Black, HALF_LIGHT.0),
            a if a == ACCENT_LIGHT.1 => (Color::Black, HALF_LIGHT.1),
            a if a == ACCENT_DARK.0 => (Color::White, HALF_DARK.0),
            _ => (Color::White, HALF_DARK.1),
        };
        let s = Style::new().add_modifier(Modifier::BOLD);
        Some(s.fg(ink).bg(back))
    }

    /// The selected row's name: bold, underlined without colours.
    fn chosen(self) -> Style {
        let s = Style::new().add_modifier(Modifier::BOLD);
        if self.color {
            s
        } else {
            s.add_modifier(Modifier::UNDERLINED)
        }
    }

    /// A rounded panel; the focused one has its border and title in the
    /// accent (bold title without colours).
    fn panel(self, title: impl Into<String>, focused: bool) -> Block<'static> {
        let border = if focused { self.accent() } else { self.line() };
        let mut t = Style::new().add_modifier(Modifier::BOLD);
        if focused {
            t = t.patch(self.accent());
        }
        let title = title.into();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(border);
        if title.is_empty() {
            return block;
        }
        block.title(Line::from(vec![
            Span::styled("─ ", border),
            Span::styled(title, t),
            Span::styled(" ", border),
        ]))
    }

    fn pad_styles(self) -> pad::Styles {
        pad::Styles {
            line: self.line(),
            part: Style::new(),
            lit: self.key(),
            half: self.half(),
            dot: self.accent().add_modifier(Modifier::BOLD),
        }
    }

    /// Bar of `width` cells: `━━━●───`, filled to `ratio`.
    fn bar(self, ratio: f64, width: usize) -> Vec<Span<'static>> {
        let width = width.max(1);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let k = ((ratio.clamp(0.0, 1.0) * (width - 1) as f64).round() as usize).min(width - 1);
        vec![
            Span::styled("━".repeat(k), self.accent()),
            Span::styled("●", self.accent().add_modifier(Modifier::BOLD)),
            Span::styled("─".repeat(width - k - 1), self.line()),
        ]
    }
}

pub fn draw(f: &mut Frame<'_>, app: &App, theme: Theme, now: Instant) {
    let area = f.area();
    let narrow = area.width < NARROW;
    let [header, body, toast, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    app.help_overflow.set(help_overflow(area, app, theme));
    draw_header(f, app, theme, header, narrow);
    match (app.setup(), blocking(app)) {
        (Some(facts), _) => draw_setup(f, app, theme, body, facts),
        (None, Some(lines)) if app.view != View::Advanced => draw_blocking(f, theme, body, lines),
        _ => match app.view {
            View::Overview => draw_overview(f, app, theme, body, narrow),
            View::Tune => draw_tune(f, app, theme, body, narrow),
            View::Test => draw_test(f, app, theme, body, narrow),
            View::Advanced => draw_advanced(f, app, theme, body, narrow),
        },
    }
    if let Some(t) = app.current_toast(now) {
        let mark = match t.level {
            Level::Good => "✓ ",
            Level::Warn | Level::Bad => "! ",
            Level::Info => "· ",
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!(" {mark}"), theme.level(t.level)),
                Span::styled(t.text.clone(), theme.level(t.level)),
            ])),
            toast,
        );
    }
    f.render_widget(
        Paragraph::new(key_line(app, theme, narrow, keys.width)),
        keys,
    );
    if let Some(d) = &app.dialog {
        draw_dialog(f, app, theme, d, area);
    }
}

/// A controller is there that needs no receiver, and none is plugged in.
fn without_receiver(app: &App) -> bool {
    app.status
        .as_ref()
        .is_some_and(Status::does_without_receiver)
}

fn receiver_dot(app: &App, theme: Theme) -> Span<'static> {
    let level = match app.receiver().and_then(|r| r.state()) {
        Some(ReceiverState::Ready) => Level::Good,
        Some(ReceiverState::Starting) => Level::Info,
        _ => Level::Warn,
    };
    Span::styled("● ", theme.level(level))
}

fn draw_header(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, narrow: bool) {
    let brand = || Span::styled(" ◆ ruxone ", theme.accent().add_modifier(Modifier::BOLD));
    let mut left = vec![brand()];
    for (i, v) in View::ALL.iter().enumerate() {
        let text = if narrow {
            format!(" {} ", i + 1)
        } else {
            format!(" {} {} ", i + 1, v.title())
        };
        left.push(if *v == app.view {
            Span::styled(text, theme.key())
        } else {
            Span::styled(text, theme.dim())
        });
    }
    let mut right = Vec::new();
    match (&app.link, app.receiver()) {
        (Link::Up, _) if without_receiver(app) => right.push(Span::raw("cable")),
        (Link::NoController, _) => right.push(Span::raw("no controller")),
        (Link::Up, Some(r)) => {
            right.push(receiver_dot(app, theme));
            let mut text = wording::receiver_title(r).to_owned();
            if r.is_ready() && r.channel != 0 {
                text.push_str(&format!(" · ch {}", r.channel));
            }
            right.push(Span::raw(text));
            if r.pairing {
                let left = wording::seconds_left(r.pairing_ends_at, now_us()).unwrap_or(0);
                right.push(Span::styled(
                    format!("  pairing {}:{:02}", left / 60, left % 60),
                    theme.level(Level::Warn),
                ));
            }
        }
        (Link::Up, None) => right.push(Span::raw("No receiver reported")),
        _ => right.push(Span::styled(
            if app.setup().is_some_and(Facts::nothing_installed) {
                "● no driver installed"
            } else {
                "● driver not running"
            },
            theme.level(Level::Warn),
        )),
    }
    if let Some((at, n)) = app.receiver_position() {
        right.push(Span::styled(format!("  receiver {at} of {n}"), theme.dim()));
    }
    right.push(Span::raw(" "));
    // Left and right never overlap: the state wins, the tabs shrink to the
    // view's name and then go.
    let right = Line::from(right);
    let right_w = u16::try_from(right.width())
        .unwrap_or(u16::MAX)
        .min(area.width);
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_w)]).areas(area);
    let mut left = Line::from(left);
    if left.width() > usize::from(left_area.width) {
        left = Line::from(vec![
            brand(),
            Span::styled(format!(" {} ", app.view.title()), theme.key()),
        ]);
    }
    if left.width() <= usize::from(left_area.width) {
        f.render_widget(Paragraph::new(left), left_area);
    }
    f.render_widget(
        Paragraph::new(right).alignment(Alignment::Right),
        right_area,
    );
}

/// As [`wrapped`], and a word that is too long goes on in the next line.
fn wrapped_whole(text: &str, room: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for line in wrapped(text, room) {
        let mut chars: Vec<char> = line.chars().collect();
        while chars.len() > room {
            let rest = chars.split_off(room);
            lines.push(chars.into_iter().collect());
            chars = rest;
        }
        lines.push(chars.into_iter().collect());
    }
    lines
}

/// One command in lines of about `width` columns that a shell still reads
/// as one: broken at spaces outside quotes, with a backslash.
fn wrapped_command(command: &str, width: usize) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut quote = None;
    for c in command.chars() {
        match quote {
            None if c == ' ' => {
                words.push(String::new());
                continue;
            }
            None if c == '\'' || c == '"' => quote = Some(c),
            Some(q) if q == c => quote = None,
            _ => {}
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
    }
    let mut lines: Vec<String> = Vec::new();
    for word in words {
        match lines.last_mut() {
            // Room for the space, the word and " \\".
            Some(line) if line.width() + word.width() + 3 <= width => {
                line.push(' ');
                line.push_str(&word);
            }
            Some(line) => {
                line.push_str(" \\");
                lines.push(word);
            }
            None => lines.push(word),
        }
        // A word that is too long goes on in the next line, except in single
        // quotes, where a shell keeps the backslash.
        while let Some(line) = lines.last_mut()
            && line.width() + 2 > width.max(8)
            && line.is_ascii()
            && !line.contains('\'')
            && !line.contains(' ')
        {
            let rest = line.split_off(width.max(8) - 2);
            if rest.is_empty() {
                break;
            }
            line.push('\\');
            lines.push(rest);
        }
    }
    lines
}

/// The setup page: the text of the desktop app. Without a frame, so that the
/// commands can be copied with the mouse.
fn setup_lines(facts: &Facts, advice: &Advice, theme: Theme, width: usize) -> Vec<Line<'static>> {
    const IN: &str = "   ";
    let room = width.saturating_sub(IN.len()).max(10);
    let heading = |text: String| Line::styled(text, theme.accent().add_modifier(Modifier::BOLD));
    let mut lines = Vec::new();
    let paragraph = |lines: &mut Vec<Line<'static>>, text: &str| {
        if !text.is_empty() {
            let text = wrapped_whole(text, room).into_iter();
            lines.extend(text.map(|l| Line::raw(format!("{IN}{l}"))));
        }
    };
    let links = |lines: &mut Vec<Line<'static>>, links: &[setup::Link]| {
        for l in links {
            for part in wrapped_whole(&format!("{}: {}", l.label, l.url), room) {
                lines.push(Line::styled(format!("{IN}{part}"), theme.dim()));
            }
        }
    };
    lines.push(heading(format!(" {}", advice.title)));
    paragraph(&mut lines, &advice.text);
    links(&mut lines, &advice.links);
    for (at, step) in advice.steps.iter().enumerate() {
        lines.push(Line::raw(""));
        lines.push(heading(format!(" {}. {}", at + 1, step.title)));
        paragraph(&mut lines, &step.text);
        links(&mut lines, &step.links);
        for command in step.command.iter().flat_map(|c| c.lines()) {
            // A word is only cut where no indent gets into it.
            let long = command.split(' ').any(|w| w.width() + 2 > room);
            let (indent, room) = if long { ("", width) } else { (IN, room) };
            for part in wrapped_command(command, room) {
                lines.push(Line::styled(format!("{indent}{part}"), theme.key()));
            }
        }
    }
    let mut rows = |title: &str, rows: Vec<(String, String)>| {
        lines.push(Line::raw(""));
        lines.push(heading(format!(" {title}")));
        for (name, value) in rows {
            paragraph(&mut lines, &format!("{name}: {value}"));
        }
    };
    let computer = facts.computer().into_iter();
    rows(
        "This computer",
        computer.map(|(name, value)| (name.into(), value)).collect(),
    );
    let drivers = facts.drivers().into_iter();
    rows(
        "Installed drivers",
        drivers
            .map(|(name, _, state)| (name.into(), state.into()))
            .collect(),
    );
    let others = setup::OTHERS.into_iter().map(|(how, driver, link)| {
        let link = link.map_or_else(String::new, |l| format!(" ({})", l.url));
        (how.into(), format!("{driver}{link}"))
    });
    rows("Other ways to connect a controller", others.collect());
    lines
}

fn draw_setup(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, facts: &Facts) {
    let lines = setup_lines(
        facts,
        &app.setup_advice(facts),
        theme,
        usize::from(area.width).min(100),
    );
    let over = lines.len().saturating_sub(usize::from(area.height));
    app.setup_overflow.set(over);
    let skip = u16::try_from(app.setup_scroll.min(over)).unwrap_or(u16::MAX);
    f.render_widget(Paragraph::new(lines).scroll((skip, 0)), area);
}

/// Title and text of a state that blocks the normal views.
fn blocking(app: &App) -> Option<(String, String)> {
    if let Some((title, mut text)) = app.link.problem() {
        if app.link.is_without_driver() {
            text.push_str("\n\nPress d for the driver setup: what is installed, and what fits.");
        }
        return Some((title, text));
    }
    // It can be used, whatever the receiver does.
    if app
        .status
        .as_ref()
        .is_some_and(|s| !s.without_receiver.is_empty())
    {
        return None;
    }
    let Some(r) = app.receiver() else {
        return Some((
            "No receiver reported".into(),
            "The driver service runs but reports no receiver.".into(),
        ));
    };
    let help = wording::receiver_help(r)?;
    let mut title = wording::receiver_title(r).to_owned();
    if let Some((at, n)) = app.receiver_position() {
        title.push_str(&format!(" (receiver {at} of {n}, Tab: next)"));
    }
    Some((title, help))
}

fn draw_blocking(f: &mut Frame<'_>, theme: Theme, area: Rect, (title, text): (String, String)) {
    let block = theme.panel("", false);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = inner.width.min(70);
    // Title, blank line, then the text wrapped to `width` (estimated by
    // display width; one spare line for word breaks).
    let height = text.lines().fold(3, |height: u16, line| {
        let w = u16::try_from(line.width()).unwrap_or(u16::MAX);
        height.saturating_add(1 + w / width.max(1) + w / width.max(1) / 4)
    });
    let [_, mid, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(inner);
    let mid = Rect {
        x: inner.x + (inner.width - width) / 2,
        width,
        ..mid
    };
    let mut body = Text::from(vec![
        Line::styled(title, theme.level(Level::Warn)),
        Line::raw(""),
    ]);
    body.extend(text.lines().map(|l| Line::raw(l.to_owned())));
    f.render_widget(
        Paragraph::new(body)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        mid,
    );
}

fn controller_state_span(c: &Controller, theme: Theme) -> Span<'static> {
    match c.state() {
        Some(ControllerState::Connected) => Span::styled("connected", theme.level(Level::Good)),
        Some(ControllerState::Connecting) if App::connecting_slowly(c, now_us()) => {
            Span::styled("connecting (slow)", theme.level(Level::Warn))
        }
        Some(ControllerState::Connecting) => Span::raw("connecting…"),
        Some(ControllerState::Authenticating) => Span::raw("authenticating…"),
        Some(ControllerState::Failed) => Span::styled("failed", theme.level(Level::Bad)),
        None => Span::styled("unknown", theme.dim()),
    }
}

/// `text` cut to `width` terminal columns, with "…" when cut.
fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        if out.width() + ch.width().unwrap_or(0) + 1 > width {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

/// The last `width` columns of `text` (an input field that scrolls).
fn tail(text: &str, width: usize) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut w = 0;
    for ch in text.chars().rev() {
        w += ch.width().unwrap_or(0);
        if w > width {
            break;
        }
        out.push(ch);
    }
    out.into_iter().rev().collect()
}

fn controller_list(app: &App, theme: Theme, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    // Marker (2) + label + space + the longest state ("connecting (slow)").
    let label_w = usize::from(width.saturating_sub(20)).max(10);
    let controllers = app.controllers();
    // Grouped only while there is more than the receiver.
    let grouped = controllers.iter().any(|c| c.is_without_receiver());
    let mut group = None;
    for c in controllers {
        let on = wording::connection(c);
        if grouped && group != Some(on) {
            group = Some(on);
            lines.push(Line::styled(format!(" {on}"), theme.dim()));
        }
        let sel = app.selected.as_deref() == Some(c.path.as_str());
        let label = fit(&wording::controller_short_title(c), label_w);
        let pad = " ".repeat(label_w.saturating_sub(label.width()) + 1);
        let connected = c.state() == Some(ControllerState::Connected);
        let state = match wording::battery_alarm(c).filter(|_| connected) {
            Some(wording::BatteryAlarm::Critical) => {
                Span::styled("battery critical", theme.level(Level::Warn))
            }
            Some(wording::BatteryAlarm::Low) => {
                Span::styled("battery low", theme.level(Level::Warn))
            }
            None => controller_state_span(c, theme),
        };
        lines.push(Line::from(vec![
            Span::styled(if sel { "▸ " } else { "  " }, theme.accent()),
            Span::styled(label, if sel { theme.chosen() } else { Style::new() }),
            Span::raw(pad),
            state,
        ]));
    }
    match app.receiver() {
        Some(r) if r.pairing => {
            let left = wording::seconds_left(r.pairing_ends_at, now_us()).unwrap_or(0);
            lines.push(Line::styled(
                format!("  waiting for a controller… {left} s"),
                theme.level(Level::Warn),
            ));
            lines.push(Line::raw(""));
            // Short lines: the panel is 33 columns wide.
            for text in [
                "Press the pair button",
                "on the controller until",
                "its Xbox button flashes fast.",
            ] {
                lines.push(Line::raw(format!("  {text}")));
            }
        }
        Some(r) if r.is_ready() => {
            if lines.is_empty() {
                lines.push(Line::styled("  No controllers connected.", theme.dim()));
            }
            if app.key_off("p").is_some() {
                return lines;
            }
            lines.push(Line::from(vec![
                Span::styled("  + ", theme.accent()),
                Span::raw("pair a controller  "),
                Span::styled(" p ", theme.key()),
            ]));
        }
        _ => {}
    }
    lines
}

fn draw_overview(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, narrow: bool) {
    if narrow {
        let mut lines = controller_list(app, theme, area.width.saturating_sub(2));
        lines.extend(wake_line(app, theme));
        lines.extend(idle_line(app, theme));
        let n = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let [list, detail] =
            Layout::vertical([Constraint::Length(n.saturating_add(2)), Constraint::Min(0)])
                .areas(area);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(theme.panel("Controllers", true)),
            list,
        );
        if let Some(c) = app.selected_controller() {
            draw_controller(f, app, theme, detail, c, true);
        }
        return;
    }
    let [left, right] =
        Layout::horizontal([Constraint::Length(35), Constraint::Min(30)]).areas(area);
    let recv_h =
        7 + u16::from(wake_line(app, theme).is_some()) + u16::from(idle_line(app, theme).is_some());
    let [list, recv] =
        Layout::vertical([Constraint::Min(5), Constraint::Length(recv_h)]).areas(left);
    let lines = controller_list(app, theme, list.width.saturating_sub(2));
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(theme.panel("Controllers", true)),
        list,
    );
    draw_receiver(f, app, theme, recv);
    match app.selected_controller() {
        Some(c) => draw_controller(f, app, theme, right, c, false),
        None => f.render_widget(
            Paragraph::new(Line::styled(
                if app.key_off("p").is_some() {
                    " A connected controller shows here."
                } else {
                    " Pair a controller to see it here."
                },
                theme.dim(),
            ))
            .block(theme.panel("", false)),
            right,
        ),
    }
}

/// Width of the labels in the rows; the receiver panel uses a shorter one.
const LABEL: usize = 12;
const LABEL_RECEIVER: usize = 9;

fn row(name: &str, value: impl Into<String>) -> Line<'static> {
    row_w(name, value, LABEL)
}

fn row_w(name: &str, value: impl Into<String>, w: usize) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!(" {name:<w$}"),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Span::raw(value.into()),
    ])
}

/// A labelled row that ends with the key that changes it.
fn key_row(name: &str, value: impl Into<String>, key: &str, theme: Theme) -> Line<'static> {
    key_row_w(name, value, key, theme, LABEL)
}

fn key_row_w(
    name: &str,
    value: impl Into<String>,
    key: &str,
    theme: Theme,
    w: usize,
) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!(" {name:<w$}"),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("{}  ", value.into())),
        Span::styled(format!(" {key} "), theme.key()),
    ])
}

/// Whether the Guide button wakes the PC; `None` with a driver older than
/// the setting. It is driver-wide, so it sits with the receiver.
fn wake_line(app: &App, theme: Theme) -> Option<Line<'static>> {
    let s = app.status.as_ref()?;
    let text = wording::controller_wake_short(s)?;
    Some(if wording::no_wake_setting(s).is_some() {
        row_w("Wake", text, LABEL_RECEIVER)
    } else {
        key_row_w("Wake", text, "w", theme, LABEL_RECEIVER)
    })
}

/// When idle controllers are switched off; as [`wake_line`].
fn idle_line(app: &App, theme: Theme) -> Option<Line<'static>> {
    let s = app.status.as_ref()?;
    let text = wording::idle_power_off(s)?;
    Some(if wording::no_idle_setting(s).is_some() {
        row_w("Idle off", text, LABEL_RECEIVER)
    } else {
        key_row_w("Idle off", text, "s", theme, LABEL_RECEIVER)
    })
}

fn draw_receiver(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect) {
    let mut lines = Vec::new();
    if without_receiver(app) {
        lines.push(Line::raw(format!(" {}", wording::RECEIVER_NOT_NEEDED)));
        lines.extend(wake_line(app, theme));
        lines.extend(idle_line(app, theme));
    } else if let (Some(s), Some(r)) = (app.status.as_ref(), app.receiver()) {
        if r.product_id != 0 {
            lines.push(Line::raw(format!(
                " {:04x}:{:04x} Xbox Wireless Adapter",
                r.vendor_id, r.product_id
            )));
        }
        let mut state = vec![
            receiver_dot(app, theme),
            Span::raw(wording::receiver_title(r)),
        ];
        if r.is_ready() && r.channel != 0 {
            state.push(Span::raw(format!(", channel {}", r.channel)));
        }
        lines.push(Line::from([vec![Span::raw(" ")], state].concat()));
        lines.push(row_w(
            "Driver",
            format!("{} {}", s.backend, s.backend_version),
            LABEL_RECEIVER,
        ));
        lines.push(row_w(
            "Firmware",
            if r.firmware_name.is_empty() {
                "none loaded".into()
            } else {
                "loaded".to_owned()
            },
            LABEL_RECEIVER,
        ));
        if r.is_ready() && app.key_off("p").is_none() {
            lines.push(row_w(
                "Pairing",
                wording::pairing_text(r, now_us()),
                LABEL_RECEIVER,
            ));
        }
        lines.extend(wake_line(app, theme));
        lines.extend(idle_line(app, theme));
    }
    f.render_widget(
        Paragraph::new(lines).block(theme.panel("Receiver", false)),
        area,
    );
}

/// The drawing of `c`: live while the input test reads it, at rest otherwise.
fn pose_for(app: &App, c: &Controller) -> Pose {
    match &app.input {
        Some(t) if t.controller == c.path && t.view.error.is_none() => {
            Pose::from_input(&t.view, &c.model)
        }
        _ => Pose::idle(&c.model),
    }
}

/// `lines` centred in `width` columns (the drawing is a fixed size).
fn indent(lines: Vec<Line<'static>>, width: u16, art: u16) -> Vec<Line<'static>> {
    let n = usize::from(width.saturating_sub(art) / 2);
    lines
        .into_iter()
        .map(|mut l| {
            l.spans.insert(0, Span::raw(" ".repeat(n)));
            l
        })
        .collect()
}

/// The drawing that fits `inner` above `rows` lines of text, if any.
fn art_for(
    app: &App,
    theme: Theme,
    c: &Controller,
    inner: Rect,
    rows: usize,
) -> Vec<Line<'static>> {
    let room = usize::from(inner.height).saturating_sub(rows + 1);
    let pose = pose_for(app, c);
    let (art, (w, _)) = if inner.width >= pad::LARGE.0 && room >= usize::from(pad::LARGE.1) {
        (pad::large(&pose, theme.pad_styles()), pad::LARGE)
    } else if inner.width >= pad::COMPACT.0 && room >= usize::from(pad::COMPACT.1) {
        (pad::compact(&pose, theme.pad_styles()), pad::COMPACT)
    } else {
        return Vec::new();
    };
    let mut lines = indent(art, inner.width, w);
    lines.push(Line::raw(""));
    lines
}

/// `text` in lines of `room` columns at most, broken between words.
fn wrapped(text: &str, room: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match rows.last_mut() {
            Some(row) if row.width() + 1 + word.width() <= room => {
                row.push(' ');
                row.push_str(word);
            }
            _ => rows.push(word.to_owned()),
        }
    }
    rows
}

/// A longer text under a row's value, wrapped to stay in its column.
fn note(text: &str, width: u16, theme: Theme) -> Vec<Line<'static>> {
    const INDENT: usize = 13;
    let room = usize::from(width).saturating_sub(INDENT).max(1);
    let rows = wrapped(text, room);
    rows.into_iter()
        .map(|row| Line::styled(format!("{:INDENT$}{row}", ""), theme.dim()))
        .collect()
}

fn draw_controller(
    f: &mut Frame<'_>,
    app: &App,
    theme: Theme,
    area: Rect,
    c: &Controller,
    compact: bool,
) {
    let block = theme.panel(wording::controller_title(c), compact);
    let inner = block.inner(area);
    // Most needed first: the drawing goes above them when there is room,
    // the rest goes below and is cut when there is not.
    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(" State       ", Style::new().add_modifier(Modifier::BOLD)),
        controller_state_span(c, theme),
    ]));
    if let Some(help) = wording::controller_help(c) {
        lines.extend(note(help, inner.width, theme));
    }
    if c.is_without_receiver() {
        lines.push(row("Connection", wording::connection(c)));
        let shared = app
            .status
            .as_ref()
            .and_then(|s| wording::shared_settings(s, c));
        if let Some(shared) = shared {
            lines.extend(note(shared, inner.width, theme));
        }
    }
    if c.connected_since != 0 {
        lines.push(row(
            "Connected",
            wording::duration_since(c.connected_since, now_us()),
        ));
    }
    let service = app.status.as_ref().map(|s| s.for_controller(c));
    let status = service.as_ref();
    if status.is_some_and(Status::has_battery) {
        lines.push(row("Battery", wording::battery_value(c)));
    }
    if status.is_some_and(Status::has_guide_light) && c.state() == Some(ControllerState::Connected)
    {
        let light = wording::guide_light(app.guide_lights.shown(c));
        let light = fit(&light, usize::from(area.width.saturating_sub(21)));
        lines.push(key_row("Guide light", light, "g", theme));
    }
    // A row ends with its key only while the driver has a use for it.
    let changeable = |name: &str, value: String, key: &str| {
        if app.key_off(key).is_some() {
            row(name, value)
        } else {
            key_row(name, value, key, theme)
        }
    };
    if c.has_trigger_rumble() {
        let what = if c.trigger_rumble == "on" {
            "on, follows a game's rumble"
        } else {
            "off"
        };
        lines.push(changeable("Triggers", format!("rumble {what}"), "t"));
    }
    if c.has_chatpad() {
        let what = if c.chatpad == "on" {
            "on, can type"
        } else {
            "off"
        };
        lines.push(changeable("Chatpad", what.to_owned(), "c"));
    }
    if !c.profiles.is_empty() {
        let mut text = c.active_profile.clone();
        if !c.button_map.is_empty() {
            text.push_str(&format!(
                "  {} button{} remapped",
                c.button_map.len(),
                if c.button_map.len() == 1 { "" } else { "s" }
            ));
        }
        if c.profiles.len() > 1 {
            text.push_str(&format!("  ({} of {})", position(c), c.profiles.len()));
        }
        lines.push(changeable("Profile", text, "o"));
    }
    // Why the drawing stays still, for a controller that has input.
    if !c.input_device.is_empty()
        && let Some(problem) = input_problem(app, c)
        && app.input.is_some()
    {
        lines.extend(note(&problem, inner.width, theme));
    }
    let essential = lines.len();
    if !compact {
        // The title is the name, or says that it is not known yet.
        if !c.name.is_empty() || (c.is_identifying() && !c.model.is_empty()) {
            lines.push(row("Model", c.model.clone()));
        }
        if c.product_id != 0 {
            lines.push(row(
                "Device",
                format!("{:04x}:{:04x}", c.vendor_id, c.product_id),
            ));
        }
        if !c.hardware_version.is_empty() {
            lines.push(row("Hardware", c.hardware_version.clone()));
        }
        if !c.firmware().is_empty() {
            lines.push(row("Firmware", c.firmware().to_owned()));
        }
        if let Some(newer) = wording::newer_firmware(c) {
            lines.extend(note(&newer, inner.width, theme));
        }
        lines.push(row(
            "Gamepad",
            if c.input_device.is_empty() {
                "—".to_owned()
            } else {
                c.input_device.clone()
            },
        ));
        let recent: Vec<_> = app
            .log
            .iter()
            .rev()
            .filter(|l| l.controller.as_deref() == Some(c.path.as_str()))
            .take(6)
            .collect();
        if !recent.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                " Recent",
                Style::new().add_modifier(Modifier::BOLD),
            ));
            for l in recent {
                lines.push(Line::from(vec![
                    Span::styled(format!(" {} ", short_time(&l.time)), theme.dim()),
                    Span::styled(l.text.clone(), theme.level(l.level)),
                ]));
            }
        }
    }
    let mut all = art_for(app, theme, c, inner, essential);
    all.extend(lines);
    f.render_widget(
        Paragraph::new(all).wrap(Wrap { trim: false }).block(block),
        area,
    );
}

fn short_time(t: &str) -> &str {
    t.get(..5).unwrap_or(t)
}

/// Why the input test shows nothing, if it does not.
fn input_problem(app: &App, c: &Controller) -> Option<String> {
    if c.input_device.is_empty() {
        let status = app.status.as_ref();
        if let Some(why) =
            status.and_then(|s| wording::not_offered(&s.for_controller(c), features::INPUT))
        {
            return Some(format!("{}.", wording::sentence(why)));
        }
        return Some(if c.state() == Some(ControllerState::Connected) {
            "The driver reports no input device for this controller (driver older than \
             interface 1.1, or /dev/uinput unavailable)."
                .to_owned()
        } else {
            "The controller has no input device until it is connected.".to_owned()
        });
    }
    match &app.input {
        Some(t) => t.view.error.clone(),
        None => Some("Starting…".into()),
    }
}

/// In place of a view that needs a controller.
fn nobody(app: &App, what: &str) -> String {
    let pair = if app.key_off("p").is_some() {
        ""
    } else {
        " Pair one first (p)."
    };
    format!(" No controller to {what}.{pair}")
}

fn draw_tune(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, narrow: bool) {
    let Some(c) = app.selected_controller() else {
        f.render_widget(
            Paragraph::new(nobody(app, "tune")).block(theme.panel("Tune", true)),
            area,
        );
        return;
    };
    let [left, right] = if narrow {
        Layout::vertical([Constraint::Min(8), Constraint::Length(0)]).areas(area)
    } else {
        Layout::horizontal([Constraint::Min(46), Constraint::Length(30)]).areas(area)
    };
    let rows = TuneRow::all();
    let at = app.tune_row.min(rows.len() - 1);
    let no_tuning = app.status.as_ref().and_then(|s| wording::no_tuning(s, c));
    let mut lines = Vec::new();
    let mut chosen_line = 0;
    let mut group = None;
    for (i, row) in rows.iter().enumerate() {
        let title = match row {
            TuneRow::Setting(s) => s.group().title(),
            TuneRow::GuideLight => ruxone_client::tuning::Group::Triggers.title(),
        };
        if group != Some(title) {
            lines.push(Line::styled(
                format!(" {title}"),
                Style::new().add_modifier(Modifier::BOLD),
            ));
            group = Some(title);
        }
        let here = i == at;
        if here {
            chosen_line = lines.len();
        }
        // For every setting, or for this row alone.
        let row_off = match row {
            TuneRow::Setting(_) => no_tuning.or_else(|| app.tune_row_off(*row)),
            TuneRow::GuideLight => app.tune_row_off(*row),
        };
        let (label, value): (&str, Vec<Span<'static>>) = match row {
            TuneRow::GuideLight if row_off.is_some() => {
                ("Guide light", vec![Span::styled("—", theme.dim())])
            }
            TuneRow::Setting(s) => {
                let v = app.tune_value(c, *s);
                let spans = match v {
                    TuneValue::Percent(n) if row_off.is_none() => {
                        let mut b = theme.bar(f64::from(n) / 100.0, 12);
                        b.push(Span::raw(format!(" {n:>3} %")));
                        b
                    }
                    TuneValue::Curve(curve) if row_off.is_none() => {
                        vec![Span::raw(format!("‹ {} ›", curve.label()))]
                    }
                    TuneValue::Switch(on) if row_off.is_none() => {
                        vec![Span::raw(if on { "[x] on" } else { "[ ] off" })]
                    }
                    _ => vec![Span::styled("—", theme.dim())],
                };
                (s.label(), spans)
            }
            TuneRow::GuideLight => {
                let g = app.guide_lights.shown(c);
                let text = match g.light {
                    ruxone_client::GuideLight::Off => "off".to_owned(),
                    ruxone_client::GuideLight::Steady => level_bar(g),
                    ruxone_client::GuideLight::Blinking => format!("{} blink", level_bar(g)),
                };
                ("Guide light", vec![Span::raw(text)])
            }
        };
        let name_style = if here {
            theme.chosen()
        } else if row_off.is_some() {
            theme.dim()
        } else {
            Style::new()
        };
        let mut spans = vec![
            Span::styled(if here { " ▸ " } else { "   " }, theme.accent()),
            Span::styled(format!("{label:<20}"), name_style),
        ];
        spans.extend(value);
        lines.push(Line::from(spans));
    }
    let chosen_off = app.tune_row_off(rows[at]);
    let note = match no_tuning {
        _ if rows[at] == TuneRow::GuideLight && chosen_off.is_some() => Line::styled(
            format!(" {}.", wording::sentence(chosen_off.unwrap_or_default())),
            theme.dim(),
        ),
        None if chosen_off.is_some() => Line::styled(
            format!(" Cannot tune this: {}.", chosen_off.unwrap_or_default()),
            theme.dim(),
        ),
        Some(why) => Line::styled(format!(" Cannot tune: {why}."), theme.dim()),
        None if app.tune.waiting(&c.path) => Line::styled(" Saving…", theme.dim()),
        None if app
            .status
            .as_ref()
            .is_some_and(|s| wording::first_setting(s, c).is_some()) =>
        {
            Line::styled(" With its first setting it reconnects once.", theme.dim())
        }
        None => Line::styled(" Saved for this controller.", theme.dim()),
    };
    let block = theme.panel(format!("Tune · {}", wording::controller_title(c)), true);
    let inner = block.inner(left);
    f.render_widget(block, left);
    // The note stays in sight where the rows have to scroll.
    let below = u16::try_from(lines.len() + 1).unwrap_or(u16::MAX);
    let [list, foot, _] = Layout::vertical([
        Constraint::Length(below.min(inner.height.saturating_sub(1))),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);
    let height = usize::from(list.height.max(1));
    let scroll = u16::try_from(chosen_line.saturating_sub(height - 1)).unwrap_or(0);
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), list);
    f.render_widget(note, foot);
    if right.width > 0 && right.height > 0 {
        draw_tune_about(f, theme, right, app, c, rows[at]);
    }
}

/// Next to the Tune rows: what the chosen one does, its range, and a
/// picture of a stick's deadzones or a trigger's range.
fn draw_tune_about(
    f: &mut Frame<'_>,
    theme: Theme,
    area: Rect,
    app: &App,
    c: &Controller,
    row: TuneRow,
) {
    let TuneRow::Setting(s) = row else {
        let lines = if let Some(why) = app.tune_row_off(row) {
            vec![
                Line::raw(" The light on the Xbox button."),
                Line::raw(""),
                Line::styled(format!(" {}.", wording::sentence(why)), theme.dim()),
            ]
        } else {
            vec![
                Line::raw(" The light on the Xbox button."),
                Line::raw(""),
                Line::styled(
                    format!(" {}", wording::guide_light(app.guide_lights.shown(c))),
                    theme.dim(),
                ),
                Line::raw(""),
                Line::styled(" g: off, steady or blinking", theme.dim()),
            ]
        };
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(theme.panel("Guide light", false)),
            area,
        );
        return;
    };
    let mut lines = vec![
        Line::styled(format!(" {}", s.label()), theme.chosen()),
        Line::raw(format!(" {}.", s.help())),
        Line::raw(""),
    ];
    if let Some((lo, hi)) = s.range() {
        lines.push(Line::styled(
            format!(" {lo}–{hi} %, default {}", s.default_value().text()),
            theme.dim(),
        ));
    } else {
        lines.push(Line::styled(
            format!(" Default {}", s.default_value().text()),
            theme.dim(),
        ));
    }
    lines.push(Line::raw(""));
    let pct = |s: Setting| {
        app.tune_value(c, s)
            .percent()
            .map_or(0.0, |n| f64::from(n) / 100.0)
    };
    let stick = match s.group() {
        ruxone_client::tuning::Group::LeftStick => Some((Setting::LeftInner, Setting::LeftOuter)),
        ruxone_client::tuning::Group::RightStick => {
            Some((Setting::RightInner, Setting::RightOuter))
        }
        ruxone_client::tuning::Group::BothSticks | ruxone_client::tuning::Group::Triggers => None,
    };
    let live = live_view(app, c);
    let side = match s.group() {
        ruxone_client::tuning::Group::LeftStick => Some(Stick::Left),
        ruxone_client::tuning::Group::RightStick => Some(Stick::Right),
        ruxone_client::tuning::Group::BothSticks => None,
        ruxone_client::tuning::Group::Triggers => match s {
            Setting::LeftTriggerStart | Setting::LeftTriggerEnd => Some(Stick::Left),
            Setting::RightTriggerStart | Setting::RightTriggerEnd => Some(Stick::Right),
            _ => None,
        },
    };
    if let (Some((inner, outer)), Some(side)) = (stick, side) {
        let raw = live.raw.map(|l| l.stick(side));
        let out = live.out.map(|l| l.stick(side));
        lines.extend(stick_map(theme, pct(inner), pct(outer), raw, out));
        lines.push(Line::from(vec![
            Span::styled(" ░", theme.level(Level::Warn)),
            Span::raw(" centred  "),
            Span::styled("·", theme.dim()),
            Span::raw(" full"),
        ]));
        if let Some((x, y)) = raw {
            let text = format!(" {}", wording::live_stick_reading(true, (x, y)));
            lines.push(Line::styled(text, theme.dim()));
        }
        if let Some((x, y)) = out {
            let text = format!(" {}", wording::live_stick_reading(false, (x, y)));
            lines.push(Line::styled(text, theme.accent()));
        }
        if live.source != LiveSource::Preview {
            let text = format!(" {}", wording::live_note(&live.source));
            lines.push(Line::styled(text, theme.dim()));
        }
    } else {
        let trigger = match s {
            Setting::LeftTriggerStart | Setting::LeftTriggerEnd => {
                Some((Setting::LeftTriggerStart, Setting::LeftTriggerEnd))
            }
            Setting::RightTriggerStart | Setting::RightTriggerEnd => {
                Some((Setting::RightTriggerStart, Setting::RightTriggerEnd))
            }
            _ => None,
        };
        if let (Some((start, end)), Some(side)) = (trigger, side) {
            let raw = live.raw.map(|l| l.trigger(side));
            let out = live.out.map(|l| l.trigger(side));
            // ○ where it is pulled; ● where games get it when only that is known.
            let marker = raw.map(|v| (v, true)).or(out.map(|v| (v, false)));
            lines.push(trigger_range(theme, pct(start), pct(end), 24, marker));
            lines.push(Line::styled(" released            pulled", theme.dim()));
            lines.push(Line::raw(""));
            if let Some(v) = raw {
                let text = format!(" {}", wording::live_trigger_reading(true, v));
                lines.push(Line::styled(text, theme.dim()));
            }
            if let Some(v) = out {
                let text = format!(" {}", wording::live_trigger_reading(false, v));
                lines.push(Line::styled(text, theme.accent()));
            }
            if live.source != LiveSource::Preview {
                let text = format!(" {}", wording::live_note(&live.source));
                lines.push(Line::styled(text, theme.dim()));
            }
        }
    }
    let title =
        if side.is_some() && matches!(live.source, LiveSource::Preview | LiveSource::InputDevice) {
            let group = s.group().short_title();
            format!("{group} · {}", wording::live_title(&live.source))
        } else {
            s.group().title().to_owned()
        };
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(theme.panel(title, false)),
        area,
    );
}

/// A stick's travel seen from above: ░ inside the deadzone (reads as
/// centred), · beyond the outer edge (reads as full).
fn stick_map(
    theme: Theme,
    inner: f64,
    outer: f64,
    raw: Option<(f64, f64)>,
    live: Option<(f64, f64)>,
) -> Vec<Line<'static>> {
    const W: i32 = 25;
    const H: i32 = 11;
    #[allow(clippy::cast_possible_truncation)]
    let cell = |(x, y): (f64, f64)| {
        (
            (f64::from(W / 2) + x.clamp(-1.0, 1.0) * f64::from(W / 2)).round() as i32,
            (f64::from(H / 2) + y.clamp(-1.0, 1.0) * f64::from(H / 2)).round() as i32,
        )
    };
    let (raw, live) = (raw.map(cell), live.map(cell));
    let mut out = Vec::new();
    for y in 0..H {
        let mut spans = vec![Span::raw(" ")];
        for x in 0..W {
            let dx = f64::from(x - W / 2) / f64::from(W / 2);
            let dy = f64::from(y - H / 2) / f64::from(H / 2);
            let d = dx.hypot(dy);
            spans.push(if live == Some((x, y)) {
                Span::styled("●", theme.accent().add_modifier(Modifier::BOLD))
            } else if raw == Some((x, y)) {
                Span::styled("○", Style::new().add_modifier(Modifier::BOLD))
            } else if d > 1.0 {
                Span::raw(" ")
            } else if x == W / 2 && y == H / 2 {
                Span::styled("+", theme.accent())
            } else if d < inner {
                Span::styled("░", theme.level(Level::Warn))
            } else if outer < 1.0 && d >= outer {
                Span::styled("·", theme.dim())
            } else {
                Span::styled("─", theme.line())
            });
        }
        out.push(Line::from(spans));
    }
    out
}

/// A trigger's pull: ignored at the start, live, full at the end.
/// With `marker` (a pull 0 … 1, and whether it is the raw one), the
/// trigger's live position is marked: ○ raw, ● as games get it.
fn trigger_range(
    theme: Theme,
    start: f64,
    end: f64,
    width: usize,
    marker: Option<(f64, bool)>,
) -> Line<'static> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let cell = |r: f64| ((r.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    let (a, b) = (cell(start), cell(end).max(cell(start)));
    let at = marker.map(|(p, _)| cell(p).min(width.saturating_sub(1)));
    let raw = marker.is_some_and(|(_, raw)| raw);
    let mut spans = vec![Span::raw(" ")];
    for i in 0..width {
        spans.push(if at == Some(i) && raw {
            Span::styled("○", Style::new().add_modifier(Modifier::BOLD))
        } else if at == Some(i) {
            Span::styled("●", theme.accent().add_modifier(Modifier::BOLD))
        } else if i < a {
            Span::styled("░", theme.level(Level::Warn))
        } else if i < b {
            Span::styled("━", theme.accent())
        } else {
            Span::styled("▓", theme.dim())
        });
    }
    Line::from(spans)
}

/// The Tune view's live input for `c` (see [`ruxone_client::preview::live_view`]).
fn live_view(app: &App, c: &Controller) -> LiveView {
    ruxone_client::preview::live_view(c, app.preview_for(c), app.input.as_ref(), |s| {
        app.tune_value(c, s)
    })
}

fn draw_test(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, narrow: bool) {
    let Some(c) = app.selected_controller() else {
        f.render_widget(
            Paragraph::new(nobody(app, "test")).block(theme.panel("Test", true)),
            area,
        );
        return;
    };
    let [left, right] = if narrow {
        Layout::vertical([Constraint::Min(8), Constraint::Length(12)]).areas(area)
    } else {
        Layout::horizontal([Constraint::Min(46), Constraint::Length(30)]).areas(area)
    };
    let block = theme.panel(format!("Test · {}", wording::controller_title(c)), true);
    let inner = block.inner(left);
    let problem = input_problem(app, c);
    let mut lines = art_for(app, theme, c, inner, 2);
    lines.push(match &problem {
        Some(p) => Line::raw(format!(" {p}")),
        None => Line::styled(" Press anything; it lights up here.", theme.dim()),
    });
    lines.push(Line::styled(
        format!(
            " Input from {}",
            if c.input_device.is_empty() {
                "—"
            } else {
                c.input_device.as_str()
            }
        ),
        theme.dim(),
    ));
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        left,
    );
    let view = app
        .input
        .as_ref()
        .filter(|_| problem.is_none())
        .map(|t| &t.view);
    draw_input(f, app, theme, right, view);
}

/// The readout next to the drawing: triggers, sticks, pressed buttons.
fn draw_input(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, v: Option<&InputView>) {
    let block = theme.panel("Readout", false);
    let width = usize::from(block.inner(area).width);
    let empty = InputView::default();
    let v = v.unwrap_or(&empty);
    let axis = |code| v.axes.get(&code).copied().unwrap_or_default();
    let mut lines = Vec::new();
    for (code, name) in [(ABS_Z, "LT"), (ABS_RZ, "RT")] {
        let ratio = axis(code).fraction();
        let mut l = vec![Span::raw(format!(" {name} "))];
        l.extend(theme.bar(ratio, width.saturating_sub(11)));
        l.push(Span::raw(format!("{:>5.0} %", ratio * 100.0)));
        lines.push(Line::from(l));
    }
    lines.push(Line::raw(""));
    let stick = |x, y| {
        format!(
            "x {:+.2}  y {:+.2}",
            axis(x).normalized(),
            axis(y).normalized()
        )
    };
    for (name, x, y) in [("LS", ABS_X, ABS_Y), ("RS", ABS_RX, ABS_RY)] {
        lines.push(Line::from(vec![
            Span::raw(format!(" {name} ")),
            Span::styled(stick(x, y), theme.accent()),
        ]));
    }
    let hat = |code| axis(code).value.signum();
    let dpad = match (hat(ABS_HAT0X), hat(ABS_HAT0Y)) {
        (0, 0) => "·",
        (0, -1) => "↑",
        (0, 1) => "↓",
        (-1, 0) => "←",
        (1, 0) => "→",
        (-1, -1) => "↖",
        (1, -1) => "↗",
        (-1, 1) => "↙",
        _ => "↘",
    };
    lines.push(Line::from(vec![
        Span::raw(" D-pad "),
        Span::styled(dpad, theme.accent()),
    ]));
    lines.push(Line::raw(""));
    lines.push(Line::styled(" Pressed", theme.dim()));
    let pressed: Vec<&str> = BUTTONS
        .iter()
        .filter(|(code, _)| v.pressed.contains(code))
        .map(|(_, label)| *label)
        .collect();
    lines.push(Line::styled(
        format!(
            " {}",
            if pressed.is_empty() {
                "–".to_owned()
            } else {
                pressed.join(" ")
            }
        ),
        theme.accent().add_modifier(Modifier::BOLD),
    ));
    lines.push(Line::raw(""));
    lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled(" r ", key_style(app, theme, "r")),
        Span::styled(" rumble, 0.6 s", what_style(app, theme, "r")),
    ]));
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        area,
    );
}

fn draw_advanced(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect, narrow: bool) {
    let [info, events] = if narrow {
        Layout::vertical([Constraint::Length(14), Constraint::Min(3)]).areas(area)
    } else {
        Layout::horizontal([Constraint::Length(46), Constraint::Min(30)]).areas(area)
    };
    let mut lines = Vec::new();
    if let Some(s) = &app.status {
        lines.extend(driver_lines(s));
    } else {
        lines.push(Line::styled(" Driver not running.", theme.dim()));
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled(" e ", theme.key()),
        Span::raw(" export diagnostics"),
    ]));
    lines.push(Line::styled(
        "   (redacted: no MAC, serials, IDs or names)",
        theme.dim(),
    ));
    f.render_widget(
        Paragraph::new(lines).block(theme.panel("Advanced", false)),
        info,
    );

    draw_events(f, app, theme, events);
}

/// The receivers and the driver, for the advanced view.
fn driver_lines(s: &Status) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for r in &s.receivers {
        // Numbered by object, as `ruxonectl status` does.
        let label = if s.receivers.len() > 1 {
            format!("Receiver {}", r.name().trim_start_matches("receiver"))
        } else {
            "Receiver".into()
        };
        lines.push(row(
            &label,
            if r.is_present() || !s.does_without_receiver() {
                format!("{:04x}:{:04x}  {}", r.vendor_id, r.product_id, r.state)
            } else {
                wording::RECEIVER_NOT_NEEDED.into()
            },
        ));
        if !r.state_detail.is_empty() {
            lines.push(row("Detail", r.state_detail.clone()));
        }
        lines.push(row(
            "Firmware",
            if r.firmware_name.is_empty() {
                "—".into()
            } else {
                r.firmware_name.clone()
            },
        ));
        if let (Some(a), Some(b)) = (r.firmware_sha256.get(..8), r.firmware_sha256.get(56..))
            && r.firmware_sha256.len() == 64
        {
            lines.push(row("SHA-256", format!("{a}…{b}")));
        }
        lines.push(row(
            "Channel",
            if r.channel == 0 {
                "—".into()
            } else {
                r.channel.to_string()
            },
        ));
        for c in &r.controllers {
            lines.push(row(
                "Slot",
                format!("{}  {}", c.slot, wording::controller_title(c)),
            ));
        }
    }
    if let Some(p) = &s.pads {
        for c in &s.without_receiver {
            lines.push(row(
                wording::connection(c),
                format!("{}  {}", c.driver, wording::controller_title(c)),
            ));
        }
        lines.push(row(
            "Service",
            format!(
                "{} {}, interface {}",
                p.backend, p.backend_version, p.interface_version
            ),
        ));
        if p.stale {
            lines.push(row("Problem", wording::PADS_STALE));
        }
    }
    if let Some(e) = &s.driver_problem {
        lines.push(row("Problem", e.to_string()));
    }
    if !s.driver_runs() {
        return lines;
    }
    lines.push(row(
        "Driver",
        format!("{} {}", s.backend, s.backend_version),
    ));
    lines.push(row(
        "Interface",
        format!("org.ruxone.Manager1 {}", s.interface_version),
    ));
    let products: Vec<String> = s
        .supported_products
        .iter()
        .map(|p| format!("045e:{p:04x}"))
        .collect();
    lines.push(row("Supports", products.join(", ")));
    // Also here: the Overview is replaced while no receiver is ready.
    if let Some(wake) = wording::controller_wake_short(s) {
        let key = if s.offers(features::WAKE) { " (w)" } else { "" };
        lines.push(row("Wake", format!("{wake}{key}")));
    }
    if let Some(idle) = wording::idle_power_off(s) {
        let key = if wording::no_idle_setting(s).is_none() {
            " (s)"
        } else {
            ""
        };
        lines.push(row("Idle off", format!("{idle}{key}")));
    }
    lines
}

/// The event log of the advanced view.
fn draw_events(f: &mut Frame<'_>, app: &App, theme: Theme, area: Rect) {
    let height = usize::from(area.height.saturating_sub(2));
    let end = app.log.len().saturating_sub(app.log_scroll);
    let start = end.saturating_sub(height);
    let log: Vec<Line> = app
        .log
        .range(start..end)
        .map(|l| {
            Line::from(vec![
                Span::styled(format!(" {} ", l.time), theme.dim()),
                Span::styled(l.text.clone(), theme.level(l.level)),
            ])
        })
        .collect();
    let title = if app.log_scroll == 0 {
        "Events · following".to_owned()
    } else {
        format!("Events · scrolled {} up, f follows", app.log_scroll)
    };
    f.render_widget(Paragraph::new(log).block(theme.panel(title, true)), area);
}

/// A key the driver has no use for is greyed, no accent block.
fn key_style(app: &App, theme: Theme, key: &str) -> Style {
    if off_here(app, key) {
        theme.dim()
    } else {
        theme.key()
    }
}

/// The text beside [`key_style`]'s key.
fn what_style(app: &App, theme: Theme, key: &str) -> Style {
    if off_here(app, key) {
        theme.dim()
    } else {
        Style::new()
    }
}

/// The driver has no use for `key`: anywhere, or on the Tune view's row.
fn off_here(app: &App, key: &str) -> bool {
    let rows = TuneRow::all();
    let row = rows[app.tune_row.min(rows.len() - 1)];
    let row = match key {
        _ if app.view != View::Tune => None,
        "←→" | "0" => Some(row),
        "u" => Some(app.undo_setting().map_or(row, TuneRow::Setting)),
        _ => None,
    };
    app.key_off(key).is_some() || row.is_some_and(|r| app.tune_row_off(r).is_some())
}

fn key_line(app: &App, theme: Theme, narrow: bool, width: u16) -> Line<'static> {
    let mut pairs: Vec<(&str, &str)> = if let Some(d) = &app.dialog {
        match d {
            Dialog::Help { .. } if app.help_overflow.get() > 0 => {
                vec![("↑↓", "scroll"), ("other key", "close")]
            }
            Dialog::Help { .. } => vec![("any key", "close")],
            Dialog::Rename { .. } => vec![("enter", "save"), ("esc", "cancel")],
            Dialog::Disconnect { .. } => vec![("y", "turn off"), ("n", "keep")],
            Dialog::Chatpad { .. } => vec![("y", "let it type"), ("n", "keep it off")],
            Dialog::Deadzones { path, .. } => {
                let done = matches!(app.rest(path), Some(RestStep::Done(_)));
                let there =
                    (app.status.as_ref()).is_some_and(|s| s.controller_by_path(path).is_some());
                let mut v = vec![("esc", "cancel")];
                if there {
                    v.insert(0, ("m", "measure again"));
                }
                if done {
                    v.insert(0, ("enter", "set"));
                }
                v
            }
            Dialog::GuideLight { .. } => vec![
                ("o", "off"),
                ("s", "steady"),
                ("b", "blinking"),
                ("←→", "brightness"),
                ("esc", "close"),
            ],
            Dialog::Idle { .. } => vec![("←→", "time"), ("enter", "save"), ("esc", "cancel")],
        }
    } else {
        // Esc stops the shown receiver's window, or another one's.
        let pairing = app
            .status
            .as_ref()
            .is_some_and(|s| s.receivers.iter().any(|r| r.pairing));
        let mut v = Vec::new();
        let setup = app.setup().is_some();
        if pairing && !setup {
            v.push(("esc", "stop pairing"));
        }
        if app.receiver_position().is_some() && !setup {
            v.push(("tab", "next receiver"));
        }
        match app.view {
            _ if setup => {
                if app.setup_overflow.get() > 0 {
                    v.push(("↑↓", "scroll"));
                }
                if app.setup_opened {
                    v.push(("esc", "close"));
                }
            }
            View::Advanced => {
                v.extend([("PgUp/PgDn", "scroll"), ("f", "follow"), ("e", "export")]);
            }
            _ if app.link.is_without_driver() => v.push(("d", "driver setup")),
            _ if blocking(app).is_some() => {}
            View::Test => v.extend([("↑↓", "select"), ("r", "rumble")]),
            View::Tune => v.extend([
                ("↑↓", "move"),
                ("←→", "change"),
                ("m", "measure deadzones"),
                ("0", "default"),
                ("u", "undo"),
            ]),
            _ => {
                v.push(("↑↓", "select"));
                if !pairing {
                    v.push(("p", "pair"));
                }
                if !narrow {
                    v.extend([("i", "identify"), ("n", "rename"), ("x", "turn off")]);
                }
            }
        }
        if !narrow {
            v.push(("1-4", "view"));
        }
        v.extend([("?", "help"), ("q", "quit")]);
        v
    };
    // Most used first; what does not fit goes, `?` and `q` stay last.
    let cost = |(k, w): &(&str, &str)| k.width() + w.width() + 4;
    while pairs.len() > 2 && pairs.iter().map(cost).sum::<usize>() > usize::from(width) {
        pairs.remove(pairs.len() - 3);
    }
    let mut spans = Vec::new();
    for (k, what) in pairs {
        // A dialog's keys are its own (`n` there is "keep", not "rename").
        let (key, text) = if app.dialog.is_some() {
            (theme.key(), Style::new())
        } else {
            (key_style(app, theme, k), what_style(app, theme, k))
        };
        spans.push(Span::styled(format!(" {k} "), key));
        spans.push(Span::styled(format!(" {what} "), text));
    }
    Line::from(spans)
}

/// `▮▮▮▮▮▯▯▯▯`: the level of the Guide light's brightness.
fn level_bar(s: GuideLightSetting) -> String {
    let n = usize::from(GuideLightSetting::levels());
    let on = usize::from(s.level).min(n);
    format!("{}{}", "▮".repeat(on), "▯".repeat(n - on))
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// 1-based place of the active profile in the list.
fn position(c: &Controller) -> usize {
    c.profiles
        .iter()
        .position(|p| *p == c.active_profile)
        .map_or(1, |i| i + 1)
}

/// Every key, as `?` lists them.
const KEYS: [(&str, &str); 21] = [
    ("1 2 3 4", "Overview, Tune, Test, Advanced"),
    ("↑ ↓  j k", "select a controller; a row in Tune"),
    ("← →  h l", "change the row in Tune (H L: by 1 %)"),
    ("0  u  m", "Tune: default; undo; measure deadzones"),
    ("p", "start pairing"),
    ("esc", "stop pairing; back to Overview"),
    ("tab", "next receiver, when there are several"),
    ("i", "identify it by rumble and light"),
    ("r", "test rumble"),
    ("t", "trigger rumble in games: on or off"),
    ("c", "a Chatpad may type: on or off"),
    ("o", "next profile (ruxonectl profile, remap)"),
    ("g", "Guide light and its brightness"),
    ("w", "Guide button wakes the PC: on or off"),
    ("s", "when idle controllers are switched off"),
    ("n", "rename the controller"),
    ("x", "turn the controller off (asks once)"),
    ("e", "export diagnostics (Advanced)"),
    ("d", "driver setup"),
    ("PgUp PgDn f", "scroll / follow the event log"),
    ("q  ctrl-c", "quit"),
];
/// Width of the key column in the help, with the space before it.
const KEY_COLUMN: usize = 14;

/// The help's lines, `width` columns wide: what a key does goes on below
/// itself where the terminal is too narrow for one line. A key the driver
/// has no use for is greyed and says so.
fn help_lines(app: &App, theme: Theme, width: u16) -> Vec<Line<'static>> {
    let room = usize::from(width).saturating_sub(KEY_COLUMN).max(1);
    let mut lines = Vec::new();
    for (key, what) in KEYS {
        let off = app.key_off(key).is_some();
        let (key_style, text_style) = if off {
            (theme.dim(), theme.dim())
        } else {
            (theme.accent().add_modifier(Modifier::BOLD), Style::new())
        };
        let what = if off {
            format!("{what}: not with this driver")
        } else {
            what.to_owned()
        };
        let mut key = key;
        let mut text = String::new();
        let mut push = |text: &mut String| {
            lines.push(Line::from(vec![
                Span::styled(format!(" {key:<w$}", w = KEY_COLUMN - 1), key_style),
                Span::styled(std::mem::take(text), text_style),
            ]));
            key = "";
        };
        for word in what.split(' ') {
            if !text.is_empty() && text.width() + 1 + word.width() > room {
                push(&mut text);
            }
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
        push(&mut text);
    }
    lines
}

/// The help box above the key line: as high as its lines, or as the
/// terminal allows, and then it scrolls.
fn help_box(area: Rect, app: &App, theme: Theme) -> (Rect, Vec<Line<'static>>) {
    let above = Rect {
        height: area.height.saturating_sub(1),
        ..area
    };
    let width = DIALOG_WIDTH.min(above.width);
    let lines = help_lines(app, theme, width.saturating_sub(2));
    let rect = centered(above, width, box_height(&lines));
    (rect, lines)
}

/// Lines of the help that do not fit into a terminal of size `area`.
fn help_overflow(area: Rect, app: &App, theme: Theme) -> usize {
    let (rect, lines) = help_box(area, app, theme);
    lines
        .len()
        .saturating_sub(usize::from(rect.height.saturating_sub(2)))
}

fn draw_help(f: &mut Frame<'_>, app: &App, theme: Theme, scroll: usize, area: Rect) {
    let (rect, mut lines) = help_box(area, app, theme);
    let scroll = scroll.min(help_overflow(area, app, theme));
    lines.drain(..scroll);
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).block(theme.panel("Keys", true)), rect);
}

const DIALOG_WIDTH: u16 = 56;

/// The height of a box around `lines`, with its border.
fn box_height(lines: &[Line<'_>]) -> u16 {
    u16::try_from(lines.len() + 2).unwrap_or(u16::MAX)
}

fn draw_dialog(f: &mut Frame<'_>, app: &App, theme: Theme, d: &Dialog, area: Rect) {
    let (title, lines) = match d {
        Dialog::Help { scroll } => return draw_help(f, app, theme, *scroll, area),
        Dialog::Rename { label, input, .. } => (
            format!(" Rename {label} "),
            vec![
                Line::raw(" Name (empty removes it):"),
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        format!("{}▏", tail(input, 50)),
                        Style::new().add_modifier(Modifier::BOLD),
                    ),
                ]),
            ],
        ),
        Dialog::GuideLight { path, label } => {
            let controller = app
                .status
                .as_ref()
                .and_then(|s| Some((s, s.controller_by_path(path)?)));
            let setting = controller.map_or(GuideLightSetting::AT_CONNECT, |(_, c)| {
                app.guide_lights.shown(c)
            });
            let lasts = controller.map_or("The controller went away", |(s, c)| {
                wording::guide_light_lasts(s, c)
            });
            (
                format!(" Guide light of {label} "),
                vec![
                    Line::from(vec![
                        Span::raw(" Now: "),
                        Span::styled(
                            wording::guide_light(setting),
                            Style::new().add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(" ← → ", theme.key()),
                        Span::raw(" brightness  "),
                        Span::raw(level_bar(setting)),
                    ]),
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(" o ", theme.key()),
                        Span::raw(" off   "),
                        Span::styled(" s ", theme.key()),
                        Span::raw(" steady   "),
                        Span::styled(" b ", theme.key()),
                        Span::raw(" blinking"),
                    ]),
                    Line::styled(format!(" {lasts}. Esc closes."), theme.dim()),
                ],
            )
        }
        Dialog::Deadzones { path, label } => {
            let step = app.rest(path);
            let room = usize::from(DIALOG_WIDTH.min(area.width)).saturating_sub(4);
            let c = app.status.as_ref().and_then(|s| s.controller_by_path(path));
            let text = match c {
                Some(_) => wording::rest_text(step),
                None => "The controller went away.".into(),
            };
            let mut lines: Vec<_> = match (step, c) {
                (Some(RestStep::Done(n)), Some(c)) => {
                    wording::suggested_deadzones(n, &app.tune.tuning(c))
                        .map(|l| Line::styled(format!(" {l}"), theme.chosen()))
                        .into()
                }
                _ => {
                    let far = match step {
                        Some(RestStep::Watching(far)) => far,
                        _ => 0.0,
                    };
                    let mut bar = vec![Span::raw(" ")];
                    bar.extend(theme.bar(far, room.min(30)));
                    vec![Line::from(bar), Line::raw("")]
                }
            };
            lines.extend((wrapped(&text, room).into_iter()).map(|l| Line::raw(format!(" {l}"))));
            (format!(" Deadzones of {label} "), lines)
        }
        Dialog::Idle { minutes, .. } => (
            " Switch off idle controllers ".to_owned(),
            vec![
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(" ← → ", theme.key()),
                    Span::raw(" "),
                    Span::styled(
                        wording::idle_time(*minutes),
                        Style::new().add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::styled(" One time for all controllers.", theme.dim()),
                Line::styled(" A change restarts their countdown.", theme.dim()),
                Line::styled(" Other times: ruxonectl idle MINUTES", theme.dim()),
            ],
        ),
        Dialog::Chatpad { label, .. } => {
            let room = usize::from(DIALOG_WIDTH.min(area.width)).saturating_sub(4);
            let mut lines = wrapped(&format!("Let a Chatpad on {label} type?"), room);
            lines.push(String::new());
            lines.extend(wrapped(wording::CHATPAD_RISK, room));
            (
                " Chatpad ".to_owned(),
                lines
                    .into_iter()
                    .map(|l| Line::raw(format!(" {l}")))
                    .collect(),
            )
        }
        Dialog::Disconnect { label, .. } => (
            " Turn off ".to_owned(),
            vec![
                Line::raw(format!(" Turn off {label}?")),
                Line::styled(" Press its Xbox button to connect it again.", theme.dim()),
            ],
        ),
    };
    let rect = centered(area, DIALOG_WIDTH, box_height(&lines));
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(theme.panel(title.trim().to_owned(), true)),
        rect,
    );
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::app::tests::{key, pad, status};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;

    pub(crate) fn render(app: &App, width: u16, height: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        t.draw(|f| draw(f, app, Theme::plain(), Instant::now()))
            .unwrap();
        let buf = t.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn overview_shows_versions_and_a_link_without_encryption() {
        let mut c = pad(1, "Couch", "connected");
        c.firmware_version = "5.23".into();
        let out = render(&up(vec![c.clone()]), 120, 40);
        assert!(out.contains("Firmware    5.23 "), "{out}");
        assert!(!out.contains("Hardware"), "{out}");
        assert!(!out.contains("encrypted"), "{out}");
        c.firmware_version_full = "5.23.6.0".into();
        c.hardware_version = "5.1.0.0".into();
        c.authenticated = Some(false);
        let app = up(vec![c]);
        let out = render(&app, 120, 40);
        assert!(out.contains("Firmware    5.23.6.0"), "{out}");
        assert!(out.contains("Hardware    5.1.0.0"), "{out}");
        assert!(out.contains("Works, but the link is not"), "{out}");
        assert!(!out.contains("Newer version"), "{out}");
        // Wherever a drawing is shown, the wrapped text left room for the
        // rows below it.
        for height in 10..45 {
            let out = render(&app, 80, height);
            if out.contains("◉") {
                assert!(out.contains("in its name."), "{height}: {out}");
            }
        }
    }

    /// `controllers` on a cable, beside the state of the driver service.
    fn with_cable(mut s: ruxone_client::Status, controllers: Vec<Controller>) -> App {
        s.pads = Some(ruxone_client::Pads {
            backend: "ruxone-pads".into(),
            interface_version: "1.19".into(),
            owner: ":1.9".into(),
            ..ruxone_client::Pads::default()
        });
        s.without_receiver = controllers;
        for c in &mut s.without_receiver {
            c.path = c.path.replace("Manager1", "Pads1");
            c.connection = "cable".into();
            c.driver = "xpad".into();
            c.owner = ":1.9".into();
            c.features = Some(vec!["input".into(), "names".into(), "serial".into()]);
        }
        let mut app = App::new();
        app.on_events(&[], Some(s), "10:00:00", Instant::now());
        app
    }

    #[test]
    fn a_controller_on_a_cable_needs_no_receiver() {
        let alone = ruxone_client::Status {
            features: Some(Vec::new()),
            ..Default::default()
        };
        let mut unplugged = status(vec![]);
        unplugged.receivers[0].state = "absent".into();
        for (s, width) in [(alone.clone(), 120), (alone.clone(), 60), (unplugged, 120)] {
            let out = render(&with_cable(s, vec![pad(1, "Desk", "connected")]), width, 40);
            assert!(out.contains("Desk"), "{out}");
            assert!(out.contains("Connection  Cable"), "{out}");
            assert!(!out.contains("not running"), "{out}");
            assert!(!out.contains("No receiver"), "{out}");
        }
        let out = render(&with_cable(alone, vec![]), 120, 40);
        assert!(out.contains("No controller connected"), "{out}");
        assert!(out.contains("USB cable"), "{out}");
    }

    #[test]
    fn both_kinds_are_grouped_and_each_has_its_own_keys() {
        let now = Instant::now();
        let mut s = status(vec![pad(1, "Couch", "connected")]);
        s.interface_version = "1.19".into();
        let mut app = with_cable(s, vec![pad(1, "Desk", "connected")]);
        app.status.as_mut().unwrap().without_receiver[0].id = "ab".repeat(16);
        let out = render(&app, 120, 40);
        let at = |what: &str| out.find(what).unwrap_or_else(|| panic!("{what}: {out}"));
        assert!(
            at("▸ Couch") < at(" Cable") && at(" Cable") < at("  Desk"),
            "{out}"
        );
        assert_eq!(app.key_off("x"), None);
        app.on_key(key(KeyCode::Down), now);
        assert_eq!(app.selected_controller().unwrap().name, "Desk");
        assert!(app.key_off("x").is_some() && app.key_off("p").is_none());
        // The receiver's driver restarts under an open dialog.
        app.on_key(key(KeyCode::Char('n')), now);
        let mut next = app.status.clone().unwrap();
        next.owner = ":1.2".into();
        app.on_events(&[], Some(next.clone()), "10:00:01", now);
        assert!(matches!(app.dialog, Some(Dialog::Rename { .. })));
        next.pads = None;
        next.without_receiver.clear();
        app.on_events(&[], Some(next), "10:00:02", now);
        assert!(app.dialog.is_none());
    }

    /// Two of a model without serial numbers have one ID.
    #[test]
    fn controllers_with_one_id_can_each_be_chosen() {
        let mut app = with_cable(
            status(vec![]),
            vec![pad(1, "", "connected"), pad(2, "", "connected")],
        );
        for c in &mut app.status.as_mut().unwrap().without_receiver {
            c.id = "ab".repeat(16);
        }
        let s = app.status.clone();
        app.on_events(&[], s.clone(), "10:00:00", Instant::now());
        app.on_key(key(KeyCode::Down), Instant::now());
        let chosen = app.selected.clone();
        app.on_events(&[], s, "10:00:00", Instant::now());
        assert_eq!(app.selected, chosen);
        assert!(chosen.unwrap().ends_with("controller2"));
    }

    #[test]
    fn overview_says_that_a_newer_firmware_is_known() {
        let mut c = pad(1, "Couch", "connected");
        (c.vendor_id, c.product_id) = (0x045e, 0x0b12);
        c.firmware_version_full = "5.17.3202.0".into();
        let out = render(&up(vec![c]), 120, 40);
        assert!(out.contains("Newer version known: "), "{out}");
    }

    #[test]
    fn help_shows_every_key() {
        let mut app = up(vec![]);
        app.status.as_mut().unwrap().interface_version = "1.13".into();
        app.status.as_mut().unwrap().idle_power_off = Some(15);
        app.dialog = Some(Dialog::Help { scroll: 0 });
        // 24 rows are just enough; then the whole list is there at once.
        for (width, height) in [(100, 40), (80, 24), (56, 24)] {
            let out = render(&app, width, height);
            for (key, what) in KEYS {
                assert!(out.contains(&format!("{key:<13}{what}")), "{key}: {out}");
            }
            assert!(out.contains("╰"), "{out}");
            assert!(out.contains("any key  close"), "{out}");
        }
        // Too low: it scrolls to the end and no further.
        let now = Instant::now();
        let out = render(&app, 80, 14);
        assert!(out.contains("Overview, Tune, Test"), "{out}");
        assert!(!out.contains("ctrl-c"), "{out}");
        assert!(out.contains("↑↓  scroll"), "{out}");
        for _ in 0..30 {
            app.on_key(key(KeyCode::Down), now);
        }
        let out = render(&app, 80, 14);
        assert!(out.contains("q  ctrl-c    quit"), "{out}");
        assert!(!out.contains("Overview, Tune, Test"), "{out}");
        app.on_key(key(KeyCode::Up), now);
        assert!(!render(&app, 80, 14).contains("ctrl-c"), "no dead presses");
        // Taller again: everything, and any key closes.
        assert!(render(&app, 80, 24).contains("Overview, Tune, Test"));
        app.on_key(key(KeyCode::Down), now);
        assert!(app.dialog.is_none());
        // Too narrow for a line: the text goes on below.
        app.dialog = Some(Dialog::Help { scroll: 0 });
        let out = render(&app, 40, 42);
        assert!(out.contains("next profile"), "{out}");
        assert!(out.contains(" remap)"), "{out}");
        assert!(out.contains("ctrl-c"), "{out}");
        for (width, height) in [(1, 1), (10, 3), (15, 5)] {
            render(&app, width, height);
        }
    }

    /// Whether the text `what` is drawn in the greyed style (dim, no
    /// accent block) at its first place on the screen.
    fn greyed(app: &App, what: &str) -> bool {
        let mut t = Terminal::new(TestBackend::new(120, 40)).unwrap();
        t.draw(|f| draw(f, app, Theme::plain(), Instant::now()))
            .unwrap();
        let buf = t.backend().buffer();
        let want: Vec<String> = what.chars().map(String::from).collect();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width.saturating_sub(want.len() as u16) {
                let here = |i: usize| &buf[(x + i as u16, y)];
                if want.iter().enumerate().all(|(i, w)| here(i).symbol() == w) {
                    let style = here(0).modifier;
                    return style.contains(Modifier::DIM) && !style.contains(Modifier::REVERSED);
                }
            }
        }
        panic!("{what} is not on the screen");
    }

    #[test]
    fn keys_the_driver_lacks_are_greyed() {
        let mut app = up(vec![pad(1, "Couch", "connected")]);
        assert!(greyed(&app, "i  identify"), "the service is too old for it");
        app.status.as_mut().unwrap().interface_version = "1.11".into();
        for what in ["p  pair ", "i  identify", "n  rename", "x  turn off"] {
            assert!(!greyed(&app, what), "{what}");
        }
        app.status.as_mut().unwrap().features = Some(vec!["names".into()]);
        for what in ["p  pair ", "i  identify", "x  turn off"] {
            assert!(greyed(&app, what), "{what}");
        }
        assert!(!greyed(&app, "n  rename"));
        let out = render(&app, 120, 40);
        assert!(!out.contains("pair a controller"), "{out}");
        assert!(!out.contains("Pairing"), "{out}");
        // The help says it in words too, also where it wraps.
        app.dialog = Some(Dialog::Help { scroll: 0 });
        let out = render(&app, 120, 60);
        assert!(out.contains("test rumble: not with this driver"), "{out}");
        assert!(!out.contains("rename the controller:"), "{out}");
        app.dialog = None;
        // Tune: the settings and the Guide light are features of their own.
        app.view = View::Tune;
        assert!(greyed(&app, "←→  change"));
        app.tune_row = TuneRow::all().len() - 1;
        assert!(greyed(&app, "←→  change"));
        let out = render(&app, 120, 40);
        assert!(
            out.contains("This driver cannot set the Guide light."),
            "{out}"
        );
        assert!(greyed(&app, "u  undo"));
        app.status.as_mut().unwrap().features = Some(vec!["guide-led".into()]);
        assert!(!greyed(&app, "←→  change"));
        let out = render(&app, 120, 40);
        assert!(out.contains("this driver keeps no tuning."), "{out}");
    }

    #[test]
    fn profile_row() {
        let mut c = pad(1, "Desk", "connected");
        c.profiles = vec!["Default".into(), "Racing".into()];
        c.active_profile = "Racing".into();
        c.button_map = [("a".to_owned(), "b".to_owned())].into_iter().collect();
        let out = render(&up(vec![c]), 100, 30);
        assert!(
            out.contains("Profile     Racing  1 button remapped  (2 of 2)   o "),
            "{out}"
        );
        // Older drivers: no row.
        assert!(!render(&up(vec![pad(1, "Desk", "connected")]), 100, 30).contains("Profile  "));
    }

    fn up(controllers: Vec<Controller>) -> App {
        let mut app = App::new();
        app.on_events(&[], Some(status(controllers)), "10:00:00", Instant::now());
        app
    }

    #[test]
    fn tune_view_wide_and_narrow() {
        let mut c = pad(1, "Desk", "connected");
        c.tuning.values.insert(
            ruxone_client::Setting::LeftInner,
            ruxone_client::TuneValue::Percent(15),
        );
        let mut app = up(vec![c]);
        app.view = View::Tune;
        let wide = render(&app, 100, 26);
        assert!(wide.contains("Tune · Desk"), "{wide}");
        assert!(wide.contains("Left stick"), "{wide}");
        assert!(wide.contains("▸ Deadzone"), "{wide}");
        assert!(wide.contains(" 15 %"), "{wide}");
        assert!(wide.contains("‹ Linear ›"), "{wide}");
        assert!(wide.contains("░"), "{wide}");
        assert!(wide.contains("Saved for this controller"), "{wide}");
        let narrow = render(&app, 60, 24);
        assert!(narrow.contains("Deadzone"), "{narrow}");
        // Kernel driver: rows greyed, the reason shown.
        let app = up(vec![pad(1, "Desk", "connected")]);
        let mut app = app;
        app.view = View::Tune;
        for (width, height) in [(100, 26), (80, 24)] {
            let none = render(&app, width, height);
            assert!(none.contains("Cannot tune"), "{none}");
        }
    }

    #[test]
    fn curve_strength_on_a_small_terminal() {
        use ruxone_client::{Setting, TuneValue};
        let mut c = pad(1, "Desk", "connected");
        c.tuning
            .values
            .insert(Setting::LeftCurveStrength, TuneValue::Percent(35));
        let mut app = up(vec![c]);
        app.view = View::Tune;
        let rows = TuneRow::all();
        let strength = TuneRow::Setting(Setting::LeftCurveStrength);
        let mut with = |version: &str, row: usize| {
            app.tune_row = row;
            if let Some(s) = app.status.as_mut() {
                s.interface_version = version.into();
            }
            render(&app, 80, 24)
        };
        let at = rows.iter().position(|r| *r == strength).unwrap_or(0);
        let new = with("1.18", at);
        assert!(new.contains("▸ Curve strength"), "{new}");
        assert!(new.contains(" 35 %"), "{new}");
        assert!(new.contains("Saved for this controller"), "{new}");
        // The last row and the note are both in sight.
        let last = with("1.18", rows.len() - 1);
        assert!(last.contains("▸ Guide light"), "{last}");
        assert!(last.contains("Saved for this controller"), "{last}");
        let old = with("1.17", at);
        assert!(!old.contains(" 35 %"), "{old}");
        assert!(
            old.contains("Cannot tune this: this driver is too old"),
            "{old}"
        );
        // Swapped sticks came one version later.
        let swap = TuneRow::Setting(Setting::SwapSticks);
        let at = rows.iter().position(|r| *r == swap).unwrap_or(0);
        let new = with("1.19", at);
        assert!(new.contains("Both sticks"), "{new}");
        assert!(new.contains("▸ Swap sticks"), "{new}");
        assert!(new.contains("[ ] off"), "{new}");
        let old = with("1.18", at);
        assert!(
            old.contains("Cannot tune this: this driver is too old"),
            "{old}"
        );
    }

    #[test]
    fn overview_wide_and_narrow() {
        let mut c = pad(1, "Living room", "connected");
        c.input_device = "/dev/input/event21".into();
        let app = up(vec![c, pad(2, "", "authenticating")]);
        let wide = render(&app, 100, 24);
        assert!(wide.contains("1 Overview"), "{wide}");
        assert!(wide.contains("Ready · ch 165"), "{wide}");
        assert!(wide.contains("▸ Living room"), "{wide}");
        assert!(wide.contains("authenticating…"), "{wide}");
        assert!(wide.contains("/dev/input/event21"), "{wide}");
        assert!(wide.contains("045e:02fe Xbox Wireless Adapter"), "{wide}");
        let narrow = render(&app, 60, 24);
        assert!(!narrow.contains("3 Test"), "{narrow}");
        assert!(wide.contains("2 Tune"), "{wide}");
        assert!(wide.contains("3 Test"), "{wide}");
        assert!(wide.contains("4 Advanced"), "{wide}");
        assert!(narrow.contains("Living room"), "{narrow}");
        assert!(!narrow.contains("Xbox Wireless Adapter"), "{narrow}");
    }

    #[test]
    fn half_step_differs_in_every_theme() {
        assert!(Theme::plain().pad_styles().half.is_none());
        for accent in [ACCENT_DARK.0, ACCENT_DARK.1, ACCENT_LIGHT.0, ACCENT_LIGHT.1] {
            let s = Theme {
                color: true,
                accent,
            }
            .pad_styles();
            let half = s.half.unwrap();
            assert!(half.bg.is_some() && half.bg != s.lit.bg, "{accent:?}");
            // 24-bit shades only where the terminal has them.
            assert_eq!(
                matches!(half.bg, Some(Color::Rgb(..))),
                matches!(accent, Color::Rgb(..)),
                "{accent:?}"
            );
        }
    }

    #[test]
    fn overview_shows_live_input() {
        let mut c = pad(1, "Desk", "connected");
        c.input_device = "/nonexistent/event21".into();
        let mut app = up(vec![c]);
        for (view, reads) in [
            (View::Advanced, false),
            (View::Test, true),
            (View::Overview, true),
        ] {
            app.view = view;
            app.sync_input();
            assert_eq!(app.input.is_some(), reads, "{}", view.title());
        }
        for (w, h) in [(100, 40), (60, 40)] {
            app.input.as_mut().unwrap().view = InputView::default();
            let rest = render(&app, w, h);
            let input = app.input.as_mut().unwrap();
            input.view.axes.insert(
                ABS_X,
                ruxone_client::input::Axis {
                    value: 32767,
                    min: -32768,
                    max: 32767,
                },
            );
            assert_ne!(render(&app, w, h), rest, "{rest}");
            // A drawing that cannot follow the controller says why.
            let input = app.input.as_mut().unwrap();
            input.view.error = Some("No access to the gamepad".into());
            let failed = render(&app, w, h);
            assert!(failed.contains("No access to the gamepad"), "{failed}");
        }
    }

    #[test]
    fn battery_guide_light_and_wake() {
        let mut c = pad(1, "Desk", "connected");
        c.battery_type = "standard".into();
        c.battery_level = "high".into();
        c.charging_state = "discharging".into();
        let mut s = status(vec![c, pad(2, "", "connected")]);
        // Interface 1.1 does not have them: hidden.
        let mut app = App::new();
        app.on_events(&[], Some(s.clone()), "t", Instant::now());
        let old = render(&app, 100, 24);
        assert!(!old.contains("Battery"), "{old}");
        assert!(!old.contains("Guide light"), "{old}");
        assert!(old.contains("On (Guide button)   w "), "{old}");
        s.interface_version = "1.7".into();
        app.on_events(&[], Some(s.clone()), "t", Instant::now());
        let out = render(&app, 100, 24);
        assert!(out.contains("Battery     high"), "{out}");
        assert!(
            out.contains("Guide light steady, brightness 5 of 9   g "),
            "{out}"
        );
        assert!(out.contains("Wake     On (Guide button)   w "), "{out}");
        let narrow = render(&app, 60, 30);
        assert!(narrow.contains("Battery     high"), "{narrow}");
        assert!(
            narrow.contains("Wake     On (Guide button)   w "),
            "{narrow}"
        );
        // The second pad: battery unknown; light set here is shown.
        app.on_key(
            crate::app::tests::key(ratatui::crossterm::event::KeyCode::Down),
            Instant::now(),
        );
        let path = app.selected.clone().unwrap();
        app.guide_lights.want(
            &path,
            GuideLightSetting::AT_CONNECT
                .with_light(ruxone_client::GuideLight::Blinking)
                .step(true),
        );
        let out = render(&app, 100, 24);
        assert!(out.contains("Battery     unknown"), "{out}");
        assert!(
            out.contains("Guide light blinking, brightness 6 of 9   g "),
            "{out}"
        );
        // Wake the driver cannot change: shown without the key; older: gone.
        s.controller_wake = "unsupported".into();
        app.on_events(&[], Some(s.clone()), "t", Instant::now());
        let out = render(&app, 100, 24);
        assert!(out.contains("Wake     Not supported   "), "{out}");
        s.controller_wake = String::new();
        app.on_events(&[], Some(s), "t", Instant::now());
        assert!(!render(&app, 100, 24).contains("Wake  "));
        app.dialog = Some(Dialog::GuideLight {
            path: String::new(),
            label: "Desk".into(),
        });
        let out = render(&app, 100, 24);
        assert!(out.contains("Guide light of Desk"), "{out}");
        assert!(out.contains(" o  off    s  steady    b  blinking"), "{out}");
        assert!(out.contains(" ← →  brightness  ▮▮▮▮▮▯▯▯▯"), "{out}");
        assert!(out.contains("Now: steady, brightness 5 of 9"), "{out}");
        // How long a light lasts depends on the driver.
        for (version, lasts) in [
            ("1.7", "Until the controller reconnects"),
            ("1.8", "Kept for this controller"),
        ] {
            let mut s = status(vec![pad(1, "Desk", "connected")]);
            s.interface_version = version.into();
            s.receivers[0].controllers[0].tuning.guide = Some((1, 47));
            let mut app = App::new();
            app.on_events(&[], Some(s), "t", Instant::now());
            let key = ratatui::crossterm::event::KeyCode::Char('g');
            app.on_key(crate::app::tests::key(key), Instant::now());
            let out = render(&app, 100, 24);
            assert!(out.contains(lasts), "{out}");
            assert!(out.contains("Now: steady, brightness 9 of 9"), "{out}");
        }
        // The refused-wake hint fits 80 columns.
        app.dialog = Some(Dialog::Help { scroll: 0 });
        let out = render(&app, 80, 24);
        assert!(out.contains("trigger rumble in games: on or off"), "{out}");
        assert!(
            out.contains("Guide button wakes the PC: on or off"),
            "{out}"
        );
        app.dialog = None;
        let wake = crate::app::Action::Wake(app.status.clone().unwrap(), true);
        app.on_result(
            &wake,
            Err(ruxone_client::ClientError::NotAuthorized("no".into())),
            Instant::now(),
        );
        let out = render(&app, 80, 24);
        assert!(out.contains("sudo ruxonectl wake on"), "{out}");
        // Wake is also in Advanced (Overview is replaced without a receiver).
        let mut s = app.status.clone().unwrap();
        s.controller_wake = "off".into();
        s.receivers[0].state = "absent".into();
        app.on_events(&[], Some(s), "t", Instant::now());
        app.view = View::Advanced;
        assert!(render(&app, 100, 24).contains("Wake        Off (w)"));
        app.view = View::Overview;
        app.dialog = Some(Dialog::GuideLight {
            path: String::new(),
            label: "Desk".into(),
        });
        let out = render(&app, 100, 24);
        assert!(out.contains("Guide light of Desk"), "{out}");
        assert!(out.contains(" o  off    s  steady    b  blinking"), "{out}");
    }

    #[test]
    fn idle_time() {
        let now = Instant::now();
        let mut s = status(vec![pad(1, "Desk", "connected")]);
        let mut app = App::new();
        app.on_events(&[], Some(s.clone()), "t", now);
        assert!(!render(&app, 100, 24).contains("Idle off"), "too old");
        s.interface_version = "1.13".into();
        // The longest text there is keeps its key beside the border.
        for (minutes, text) in [
            (15, "After 15 min"),
            (0, "Never"),
            (1439, "After 23 h 59 min"),
        ] {
            s.idle_power_off = Some(minutes);
            app.on_events(&[], Some(s.clone()), "t", now);
            for (width, height) in [(100, 24), (80, 24), (60, 30), (40, 24)] {
                let out = render(&app, width, height);
                let want = format!("Idle off {text}   s ");
                assert!(out.contains(&want), "{width}: {out}");
                assert!(out.contains("Wake     On (Guide button)   w "), "{out}");
            }
        }
        app.on_key(key(KeyCode::Char('s')), now);
        app.on_key(key(KeyCode::Right), now);
        for width in [100, 60, 40] {
            let out = render(&app, width, 24);
            assert!(out.contains("restarts their countdown."), "{out}");
            assert!(out.contains("Switch off idle controllers"), "{out}");
            assert!(out.contains(" ← →  Never"), "{out}");
            assert!(out.contains("ruxonectl idle MINUTES"), "{out}");
            assert!(out.contains(" enter  save"), "{out}");
        }
        app.dialog = None;
        app.view = View::Advanced;
        let out = render(&app, 100, 24);
        assert!(out.contains("Idle off    After 23 h 59 min (s)"), "{out}");
        // Fixed when the driver was started: shown without the key.
        s.features = Some(vec!["wake".into()]);
        app.on_events(&[], Some(s), "t", now);
        let out = render(&app, 100, 24);
        assert!(out.contains("Idle off    After 23 h 59 min  "), "{out}");
        app.view = View::Overview;
        let out = render(&app, 100, 24);
        assert!(out.contains("Idle off After 23 h 59 min  "), "{out}");
        assert!(!out.contains("min   s "), "{out}");
    }

    #[test]
    fn blocking_states() {
        let mut app = App::new();
        app.on_events(&[], None, "t", Instant::now());
        let out = render(&app, 90, 20);
        assert!(out.contains("Driver not running"), "{out}");
        assert!(out.contains("ruxoned"), "{out}");
        for (width, height) in [(90, 20), (60, 24), (40, 24)] {
            let out = render(&app, width, height);
            let flat = out.replace('│', " ");
            let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("updates by itself."), "{width}: {out}");
        }
        assert!(!out.contains("p pair"), "{out}");

        let mut s = status(vec![]);
        s.receivers[0].state = "busy".into();
        s.receivers[0].state_detail = "receiver bound to xone-dongle".into();
        let mut app = App::new();
        app.on_events(&[], Some(s.clone()), "t", Instant::now());
        let out = render(&app, 90, 20);
        assert!(out.contains("Receiver used by another driver"), "{out}");
        // The borders of wrapped lines are dropped before comparing.
        let flat = out.replace('│', " ");
        let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("modprobe -r xone_dongle"), "{out}");

        s.receivers[0].state = "no-firmware".into();
        app.on_events(&[], Some(s), "t", Instant::now());
        assert!(render(&app, 90, 20).contains("Firmware needed"));

        app.set_link(Link::UnknownMajor(2));
        assert!(render(&app, 90, 20).contains("interface version 2"));
    }

    #[test]
    fn setup_page_keeps_commands_whole() {
        let command = "echo 'blacklist mt76x2u' | sudo tee -a /etc/modprobe.d/ruxone-us.conf";
        assert_eq!(wrapped_command(command, 80), [command]);
        for width in [10, 30, 40] {
            let lines = wrapped_command(command, width);
            assert!(lines.len() > 1 && lines.join("\n").contains("'blacklist mt76x2u'"));
            // As a shell reads it.
            assert_eq!(lines.join("\n").replace("\\\n", ""), command);
        }
        let clone = "git clone https://aur.archlinux.org/xone-dongle-firmware.git";
        for width in [8, 20, 40, 52, 60] {
            let lines = wrapped_command(clone, width);
            assert!(
                lines.iter().all(|l| l.width() <= width),
                "{width}: {lines:?}"
            );
            assert_eq!(lines.join("\n").replace("\\\n", ""), clone);
        }
        let mut app = App::new();
        app.set_facts(Facts::default());
        app.on_events(&[], None, "t", Instant::now());
        for (width, height) in [(100, 30), (60, 24), (40, 12), (12, 4), (1, 1)] {
            app.setup_scroll = 0;
            let first = render(&app, width, height);
            app.setup_scroll = usize::MAX;
            let last = render(&app, width, height);
            if width >= 40 {
                assert!(first.contains("no driver installed"), "{first}");
                assert!(first.contains("Install ruxone-us"), "{first}");
                assert!(last.contains("xone"), "{last}");
                assert!(
                    last.replace(['\n', ' '], "")
                        .contains("dlundqvist/xone#readme)"),
                    "{last}"
                );
                assert!(last.contains("scroll"), "{last}");
            }
        }
    }

    #[test]
    fn pairing_and_dialogs() {
        let mut s = status(vec![pad(1, "Desk", "connected")]);
        s.receivers[0].pairing = true;
        s.receivers[0].pairing_ends_at = now_us() + 42_000_000;
        let mut app = App::new();
        app.on_events(&[], Some(s), "t", Instant::now());
        let out = render(&app, 100, 24);
        assert!(out.contains("pairing 0:4"), "{out}");
        assert!(out.contains("Press the pair button"), "{out}");
        assert!(out.contains(" esc  stop pairing"), "{out}");
        app.dialog = Some(Dialog::Disconnect {
            path: String::new(),
            label: "Desk".into(),
        });
        assert!(render(&app, 100, 24).contains("Turn off Desk?"));
        // The whole text of the risk, also on a small terminal.
        app.dialog = Some(Dialog::Chatpad {
            path: String::new(),
            label: "Desk".into(),
        });
        for width in [100, 60] {
            let out = render(&app, width, 24);
            assert!(out.contains("Let a Chatpad on Desk type?"), "{out}");
            assert!(out.contains("can know that number."), "{out}");
            assert!(out.contains("let it type"), "{out}");
        }
    }

    #[test]
    fn test_and_advanced_views() {
        let mut app = up(vec![pad(1, "Desk", "connected")]);
        app.view = View::Test;
        let out = render(&app, 100, 24);
        assert!(out.contains("no input device"), "{out}");
        app.view = View::Advanced;
        let out = render(&app, 100, 24);
        assert!(out.contains("org.ruxone.Manager1 1.1"), "{out}");
        assert!(out.contains("1  Desk"), "{out}");
        assert!(out.contains("export diagnostics"), "{out}");
    }

    #[test]
    fn narrow_blocking_keeps_the_command_and_header_does_not_overlap() {
        let mut s = status(vec![]);
        s.receivers[0].state = "busy".into();
        s.receivers[0].state_detail = "receiver bound to mt76x2u".into();
        let mut app = App::new();
        app.on_events(&[], Some(s), "t", Instant::now());
        for width in [40, 60, 82] {
            let out = render(&app, width, 24);
            let flat = out.replace('│', " ");
            let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                flat.contains("`sudo modprobe -r mt76x2u`"),
                "{width}: {out}"
            );
            assert!(flat.contains("blacklist"), "{width}: {out}");
            let header = out.lines().next().unwrap_or_default();
            assert!(
                header.contains("● Receiver used by another driver"),
                "{width}: {header}"
            );
            assert!(!header.contains("Advan●"), "{width}: {header}");
        }
        // Zero receivers while the service runs.
        let mut none = status(vec![]);
        none.receivers.clear();
        let mut app = App::new();
        app.on_events(&[], Some(none), "t", Instant::now());
        assert!(render(&app, 90, 20).contains("No receiver reported"));
        // Tiny terminals do not panic.
        for (w, h) in [(0, 0), (1, 1), (10, 5), (20, 3)] {
            render(&app, w, h);
        }
    }

    #[test]
    fn wide_names_and_bad_hashes() {
        let mut c = pad(1, "コントローラーのなまえがながい", "connected");
        c.input_device = String::new();
        let mut app = up(vec![c, pad(2, "", "connected")]);
        let out = render(&app, 100, 24);
        assert!(out.contains("…"), "{out}");
        let mut s = app.status.clone().unwrap();
        s.receivers[0].firmware_sha256 = "é".repeat(32);
        app.on_events(&[], Some(s), "t", Instant::now());
        app.view = View::Advanced;
        render(&app, 100, 24);
    }

    #[test]
    fn signed_trigger_does_not_panic() {
        let mut v = InputView::default();
        v.axes.insert(
            ABS_Z,
            ruxone_client::input::Axis {
                value: -100,
                min: -32768,
                max: 32767,
            },
        );
        let mut t = Terminal::new(TestBackend::new(70, 8)).unwrap();
        t.draw(|f| draw_input(f, &App::new(), Theme::plain(), f.area(), Some(&v)))
            .unwrap();
    }

    #[test]
    fn input_panel() {
        let mut v = InputView::default();
        v.pressed.insert(ruxone_client::input::BTN_A);
        v.axes.insert(
            ABS_Z,
            ruxone_client::input::Axis {
                value: 1023,
                min: 0,
                max: 1023,
            },
        );
        v.axes.insert(
            ABS_HAT0Y,
            ruxone_client::input::Axis {
                value: -1,
                min: -1,
                max: 1,
            },
        );
        let mut t = Terminal::new(TestBackend::new(30, 14)).unwrap();
        t.draw(|f| draw_input(f, &App::new(), Theme::plain(), f.area(), Some(&v)))
            .unwrap();
        let buf = t.backend().buffer();
        let text: String = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .map(|p| buf[p].symbol().to_owned())
            .collect();
        assert!(text.contains("↑"), "{text}");
        assert!(text.contains("100 %"), "{text}");
        assert!(text.contains(" A "), "{text}");
    }
}
