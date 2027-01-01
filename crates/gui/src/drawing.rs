// SPDX-License-Identifier: GPL-2.0-or-later
//! The desktop app's controller drawing as SVG: drawn from scratch for
//! ruxone, no Microsoft logo (the Guide button is a plain ring). Parts are
//! named like the TUI's, so live input lights them: pressed parts fill with
//! the accent, triggers fill in proportion to the pull, stick caps follow the
//! sticks. Series X|S shows the Share button and the dished D-pad; Xbox One
//! hides both.

use std::fmt::Write;

use ruxone_client::pose::{Part, Pose};

/// Colours of the drawing in one theme.
#[derive(Clone, Debug)]
pub struct Palette {
    pub body: &'static str,
    pub part: &'static str,
    pub line: &'static str,
    pub label: &'static str,
    pub lit: String,
    pub lit_ink: String,
}

/// Orange accent (#ff7a45); the light theme uses the darker ink (#b8430c)
/// so lit parts keep 4.5:1 against the window.
pub fn dark() -> Palette {
    Palette {
        body: "#4a4a51",
        part: "#2e2e33",
        line: "#9a9aa3",
        label: "#ffffff",
        lit: "#ff7a45".into(),
        lit_ink: "#0b1716".into(),
    }
}

pub fn light() -> Palette {
    Palette {
        body: "#f6f6f8",
        part: "#dcdce1",
        line: "#77777f",
        label: "#1e1e22",
        lit: "#b8430c".into(),
        lit_ink: "#ffffff".into(),
    }
}

impl Palette {
    /// Lit parts in the system accent (`#rrggbb`), with black or white ink,
    /// whichever reads better on it. On the light theme the accent is
    /// darkened until it keeps 4.5:1 against the window, as the orange
    /// design does.
    pub fn with_accent(self, accent: &str, dark: bool) -> Self {
        let mut lit = accent.to_owned();
        if !dark {
            let mut t = 0.0;
            while contrast(&lit, WINDOW_LIGHT) < 4.5 && t < 1.0 {
                t += 0.05;
                lit = mix(accent, "#000000", t);
            }
        }
        let ink = if contrast(&lit, "#000000") >= contrast(&lit, "#ffffff") {
            "#000000"
        } else {
            "#ffffff"
        };
        Self {
            lit,
            lit_ink: ink.into(),
            ..self
        }
    }
}

/// The light window the drawing sits on.
const WINDOW_LIGHT: &str = "#fafafb";

fn luminance(hex: &str) -> f64 {
    let (r, g, b) = rgb(hex);
    let lum = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lum(r) + 0.7152 * lum(g) + 0.0722 * lum(b)
}

/// WCAG contrast ratio of two colours.
fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn rgb(hex: &str) -> (u8, u8, u8) {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    let [_, r, g, b] = v.to_be_bytes();
    (r, g, b)
}

/// `a` mixed with `b` by `t` (0 … 1).
fn mix(a: &str, b: &str, t: f64) -> String {
    let (a, b) = (rgb(a), rgb(b));
    let t = t.clamp(0.0, 1.0);
    // Between two bytes, so it stays a byte.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let m = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round() as u8;
    format!("#{:02x}{:02x}{:02x}", m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

/// The drawing, 400×290 units, rendered at `scale` times that in pixels.
pub fn svg(pose: &Pose, p: &Palette, scale: f64) -> String {
    let fill = |part: Part| {
        if pose.lit.contains(&part) {
            p.lit.as_str()
        } else {
            p.part
        }
    };
    let ink = |part: Part| {
        if pose.lit.contains(&part) {
            p.lit_ink.as_str()
        } else {
            p.label
        }
    };
    let f = |part: Part| {
        format!(
            r#"fill="{}" stroke="{}" stroke-width="1.6""#,
            fill(part),
            p.line
        )
    };
    let text = |x: u32, y: u32, t: &str, part: Part, size: u32| {
        format!(
            r#"<text x="{x}" y="{y}" font-family="sans-serif" font-weight="600" font-size="{size}" text-anchor="middle" dominant-baseline="central" fill="{}">{t}</text>"#,
            ink(part)
        )
    };
    let well = |cx: u32, cy: u32, r: u32| {
        format!(
            r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="{}" stroke="{}" stroke-width="1.2" opacity=".7"/>"#,
            p.part, p.line
        )
    };
    let (w, h) = (400.0 * scale, 290.0 * scale);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 400 290">"#
    );
    for (part, d, x, pull) in [
        (
            Part::Lt,
            "M 84 50C84 26 100 14 122 15C137 16 144 27 142 46Z",
            114,
            pose.triggers.0,
        ),
        (
            Part::Rt,
            "M 316 50C316 26 300 14 278 15C263 16 256 27 258 46Z",
            286,
            pose.triggers.1,
        ),
    ] {
        let _ = write!(
            s,
            r#"<path d="{d}" fill="{}" stroke="{}" stroke-width="1.6"/>{}"#,
            mix(p.part, &p.lit, pull),
            p.line,
            text(x, 30, if part == Part::Lt { "LT" } else { "RT" }, part, 10)
        );
    }
    let _ = write!(
        s,
        r#"<path d="M 40 86C48 52 90 38 146 44L150 60C104 56 70 66 52 100Z" {}/>"#,
        f(Part::Lb)
    );
    let _ = write!(
        s,
        r#"<path d="M 360 86C352 52 310 38 254 44L250 60C296 56 330 66 348 100Z" {}/>"#,
        f(Part::Rb)
    );
    let _ = write!(
        s,
        r#"<path d="M 200 64C238 64 266 60 290 58C328 55 350 68 362 94C378 130 394 196 390 236C387 262 364 272 344 262C324 252 310 228 296 208C286 196 270 190 252 190L148 190C130 190 114 196 104 208C90 228 76 252 56 262C36 272 13 262 10 236C6 196 22 130 38 94C50 68 72 55 110 58C134 60 162 64 200 64Z" fill="{}" stroke="{}" stroke-width="2.2" stroke-linejoin="round"/>"#,
        p.body, p.line
    );
    let stick = |s: &mut String, cx: u32, cy: u32, r: u32, part: Part, (x, y): (f64, f64)| {
        s.push_str(&well(cx, cy, r + 9));
        let _ = write!(
            s,
            r#"<g transform="translate({:.1} {:.1})"><circle cx="{cx}" cy="{cy}" r="{r}" fill="{}" stroke="{}" stroke-width="2"/>{}</g>"#,
            x.clamp(-1.0, 1.0) * 12.0,
            y.clamp(-1.0, 1.0) * 12.0,
            if pose.lit.contains(&part) {
                p.lit.as_str()
            } else {
                p.body
            },
            p.line,
            well(cx, cy, r / 2 + 1)
        );
    };
    stick(&mut s, 112, 114, 21, Part::Ls, pose.left);
    if pose.share {
        s.push_str(&well(156, 162, 31));
    }
    let _ = write!(
        s,
        r#"<rect x="148" y="154" width="16" height="16" {}/>"#,
        f(Part::Dpad)
    );
    for (part, x, y, w, h) in [
        (Part::Up, 148, 137, 16, 18),
        (Part::Down, 148, 169, 16, 18),
        (Part::Left, 131, 154, 18, 16),
        (Part::Right, 163, 154, 18, 16),
    ] {
        let _ = write!(
            s,
            r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="4" {}/>"#,
            f(part)
        );
    }
    stick(&mut s, 246, 162, 20, Part::Rs, pose.right);
    for (part, x, y, t) in [
        (Part::Y, 292, 90, "Y"),
        (Part::X, 268, 114, "X"),
        (Part::B, 316, 114, "B"),
        (Part::A, 292, 138, "A"),
    ] {
        let _ = write!(
            s,
            r#"<circle cx="{x}" cy="{y}" r="12.5" {}/>{}"#,
            f(part),
            text(x, y, t, part, 12)
        );
    }
    let _ = write!(
        s,
        r#"<circle cx="200" cy="82" r="15" {}/><circle cx="200" cy="82" r="7" fill="none" stroke="{}" stroke-width="2"/>"#,
        f(Part::Guide),
        p.line
    );
    let _ = write!(
        s,
        r#"<rect x="164" y="108" width="16" height="12" rx="4" {}/>"#,
        f(Part::View)
    );
    let _ = write!(
        s,
        r#"<rect x="220" y="108" width="16" height="12" rx="4" {}/><path d="M 224 111.5h8M224 114h8M224 116.5h8" stroke="{}" stroke-width="1.2"/>"#,
        f(Part::Menu),
        p.line
    );
    if pose.share {
        let _ = write!(
            s,
            r#"<rect x="193" y="128" width="14" height="10" rx="5" {}/>"#,
            f(Part::Share)
        );
    }
    if pose.elite {
        // Paddles on the back, drawn dashed below the grips.
        for (part, x, y, r, label) in [
            (Part::P1, 326, 214, 35, "P1"),
            (Part::P3, 74, 214, -35, "P3"),
            (Part::P2, 306, 238, 35, "P2"),
            (Part::P4, 94, 238, -35, "P4"),
        ] {
            let lx = if x < 200 { x + 24 } else { x - 24 };
            let _ = write!(
                s,
                r#"<ellipse cx="{x}" cy="{y}" rx="15" ry="6" transform="rotate({r} {x} {y})" {} stroke-dasharray="4 3"/>{}"#,
                f(part),
                label_at(lx, y, label, p.label)
            );
        }
    }
    s.push_str("</svg>");
    s
}

/// The adapter as SVG: a plain USB stick, drawn for ruxone as well.
pub fn adapter_svg(p: &Palette, scale: f64) -> String {
    let (w, h) = (60.0 * scale, 82.0 * scale);
    let Palette {
        body, part, line, ..
    } = p;
    let lit = &p.lit;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 60 82" stroke="{line}" stroke-width="2"><rect x="11" y="2" width="38" height="26" rx="3" fill="{part}"/><rect x="19" y="9" width="7" height="7" fill="{line}" stroke="none"/><rect x="34" y="9" width="7" height="7" fill="{line}" stroke="none"/><rect x="3" y="24" width="54" height="56" rx="12" fill="{body}"/><circle cx="30" cy="51" r="10" fill="none" stroke="{lit}" stroke-width="4"/></svg>"#
    )
}

/// A label beside a part, never lit.
fn label_at(x: u32, y: u32, t: &str, ink: &str) -> String {
    format!(
        r#"<text x="{x}" y="{y}" font-family="sans-serif" font-weight="600" font-size="10" text-anchor="middle" dominant-baseline="central" fill="{ink}" opacity=".75">{t}</text>"#
    )
}

/// What a screen reader hears: "A pressed, left trigger 52 %".
pub fn caption(pose: &Pose) -> String {
    let name = |p: &Part| match p {
        Part::A => "A",
        Part::B => "B",
        Part::X => "X",
        Part::Y => "Y",
        Part::Lb => "LB",
        Part::Rb => "RB",
        Part::Ls => "left stick",
        Part::Rs => "right stick",
        Part::Up => "D-pad up",
        Part::Down => "D-pad down",
        Part::Left => "D-pad left",
        Part::Right => "D-pad right",
        Part::View => "View",
        Part::Menu => "Menu",
        Part::Guide => "Guide",
        Part::Share => "Share",
        Part::P1 => "P1",
        Part::P2 => "P2",
        Part::P3 => "P3",
        Part::P4 => "P4",
        Part::Lt | Part::Rt | Part::Dpad => "",
    };
    let pressed: Vec<&str> = pose
        .lit
        .iter()
        .map(name)
        .filter(|n| !n.is_empty())
        .collect();
    let mut out = Vec::new();
    if !pressed.is_empty() {
        out.push(format!("{} pressed", pressed.join(", ")));
    }
    for (pull, which) in [(pose.triggers.0, "left"), (pose.triggers.1, "right")] {
        if pull >= 0.01 {
            out.push(format!("{which} trigger {:.0} %", pull * 100.0));
        }
    }
    if out.is_empty() {
        "Nothing pressed".into()
    } else {
        out.join(", ")
    }
}

/// One stick or trigger of the live preview: its settings (fractions) and
/// where it is (`None` when not known).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StickPicture {
    pub inner: f64,
    pub outer: f64,
    /// Before tuning (−1 … 1, Y down).
    pub raw: Option<(f64, f64)>,
    /// After tuning: what games see.
    pub out: Option<(f64, f64)>,
    pub trigger_start: f64,
    pub trigger_end: f64,
    pub trigger_raw: Option<f64>,
    pub trigger_out: Option<f64>,
}

/// The live stick preview of the Tune rows ("Left stick,
/// live"): per side the stick's travel seen from above, the deadzone
/// shaded, the outer edge dashed, ○ where the stick is pushed and ● where
/// games get it; below it the trigger's range with its pull. 360×220
/// units, rendered at `scale` times that.
pub fn stick_preview_svg(
    sides: [(&str, &str, StickPicture); 2],
    p: &Palette,
    scale: f64,
) -> String {
    let (w, h) = (360.0, 220.0);
    let mut o = String::new();
    let _ = write!(
        o,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {w} {h}" font-family="Cantarell, sans-serif">"#,
        w * scale,
        h * scale
    );
    for (i, (stick, trigger, s)) in sides.iter().enumerate() {
        let cx = 90.0 + 180.0 * f64::from(u8::try_from(i).unwrap_or(0));
        let (cy, r) = (82.0, 66.0);
        let _ = write!(
            o,
            r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="{body}" stroke="{line}" stroke-width="1.5"/>"#,
            body = p.body,
            line = p.line
        );
        if s.inner > 0.0 {
            let _ = write!(
                o,
                r#"<circle cx="{cx}" cy="{cy}" r="{:.1}" fill="{lit}" fill-opacity="0.22"/>"#,
                r * s.inner.clamp(0.0, 1.0),
                lit = p.lit
            );
        }
        if s.outer < 1.0 {
            let _ = write!(
                o,
                r#"<circle cx="{cx}" cy="{cy}" r="{:.1}" fill="none" stroke="{line}" stroke-width="1.2" stroke-dasharray="4 3"/>"#,
                r * s.outer.clamp(0.0, 1.0),
                line = p.line
            );
        }
        let _ = write!(
            o,
            r#"<path d="M{} {cy}H{}M{cx} {}V{}" stroke="{line}" stroke-opacity="0.5" stroke-width="1"/>"#,
            cx - r,
            cx + r,
            cy - r,
            cy + r,
            line = p.line
        );
        let at = |(x, y): (f64, f64)| (cx + x.clamp(-1.0, 1.0) * r, cy + y.clamp(-1.0, 1.0) * r);
        if let Some(raw) = s.raw {
            let (x, y) = at(raw);
            let _ = write!(
                o,
                r#"<circle cx="{x:.1}" cy="{y:.1}" r="6" fill="none" stroke="{label}" stroke-width="2"/>"#,
                label = p.label
            );
        }
        if let Some(out) = s.out {
            let (x, y) = at(out);
            let _ = write!(
                o,
                r#"<circle cx="{x:.1}" cy="{y:.1}" r="6.5" fill="{lit}" stroke="{ink}" stroke-width="1"/>"#,
                lit = p.lit,
                ink = p.lit_ink
            );
        }
        let _ = write!(
            o,
            r#"<text x="{cx}" y="{}" text-anchor="middle" font-size="12" fill="{label}">{stick}</text>"#,
            cy + r + 18.0,
            label = p.label
        );
        // The trigger: ignored at the start, live, full at the end.
        let (x0, bw, by) = (cx - r, 2.0 * r, 190.0);
        let start = s.trigger_start.clamp(0.0, 1.0);
        let end = s.trigger_end.clamp(start, 1.0);
        let _ = write!(
            o,
            r#"<rect x="{x0}" y="{by}" width="{bw}" height="8" rx="4" fill="{part}" stroke="{line}" stroke-width="1"/><rect x="{:.1}" y="{by}" width="{:.1}" height="8" fill="{lit}" fill-opacity="0.45"/>"#,
            x0 + start * bw,
            (end - start) * bw,
            part = p.part,
            line = p.line,
            lit = p.lit
        );
        if let Some(v) = s.trigger_raw {
            let _ = write!(
                o,
                r#"<circle cx="{:.1}" cy="{}" r="5" fill="none" stroke="{label}" stroke-width="2"/>"#,
                x0 + v.clamp(0.0, 1.0) * bw,
                by + 4.0,
                label = p.label
            );
        }
        if let Some(v) = s.trigger_out {
            let _ = write!(
                o,
                r#"<rect x="{x0}" y="{}" width="{:.1}" height="3" rx="1.5" fill="{lit}"/>"#,
                by + 10.0,
                v.clamp(0.0, 1.0) * bw,
                lit = p.lit
            );
        }
        let _ = write!(
            o,
            r#"<text x="{cx}" y="{}" text-anchor="middle" font-size="11" fill="{label}">{trigger}</text>"#,
            by + 26.0,
            label = p.label
        );
    }
    o.push_str("</svg>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_and_share() {
        let mut pose = Pose::idle("Xbox Series X|S");
        pose.lit.insert(Part::A);
        pose.triggers.0 = 0.52;
        let s = svg(&pose, &dark(), 1.0);
        assert!(s.contains(r##"<circle cx="292" cy="138" r="12.5" fill="#ff7a45""##));
        assert!(s.contains(r#"x="193" y="128""#));
        assert!(!svg(&Pose::idle("Xbox One"), &dark(), 1.0).contains(r#"x="193" y="128""#));
        for model in ["Xbox Elite controller", "Xbox Elite Series 2 controller"] {
            assert!(!svg(&Pose::idle(model), &dark(), 1.0).contains(r#"x="193" y="128""#));
        }
        assert!(!s.contains("<ellipse"));
        assert_eq!(
            svg(&Pose::idle("Xbox Elite Series 2"), &dark(), 1.0)
                .matches("<ellipse")
                .count(),
            4
        );
        assert_eq!(caption(&pose), "A pressed, left trigger 52 %");
        assert_eq!(caption(&Pose::idle("")), "Nothing pressed");
    }

    #[test]
    fn accent_ink() {
        assert_eq!(dark().with_accent("#3584e4", true).lit_ink, "#000000");
        assert_eq!(light().with_accent("#1c3f6e", false).lit_ink, "#ffffff");
        // A pale accent is darkened on the light theme until it reads.
        let yellow = light().with_accent("#f6d32d", false);
        assert!(contrast(&yellow.lit, WINDOW_LIGHT) >= 4.5, "{}", yellow.lit);
        assert_eq!(dark().with_accent("#f6d32d", true).lit, "#f6d32d");
    }

    #[test]
    fn mixing() {
        assert_eq!(mix("#000000", "#ffffff", 0.0), "#000000");
        assert_eq!(mix("#000000", "#ff7a45", 1.0), "#ff7a45");
    }
}
