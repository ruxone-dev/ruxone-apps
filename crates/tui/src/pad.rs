// SPDX-License-Identifier: GPL-2.0-or-later
//! The controller drawing: drawn from scratch for ruxone, no
//! Microsoft logo (the Guide button is a plain ring). Every part is named,
//! so live input lights it: pressed parts in the accent, triggers from
//! their middle outwards as far as they are pulled, stick dots follow the
//! sticks. Large is 42×13, for 80 columns and wider; compact is 24×5.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

pub use ruxone_client::pose::{Part, Pose};

pub const LARGE: (u16, u16) = (42, 13);
pub const COMPACT: (u16, u16) = (24, 5);

/// How each kind of cell is drawn.
#[derive(Clone, Copy, Debug)]
pub struct Styles {
    pub line: Style,
    pub part: Style,
    pub lit: Style,
    /// The columns of a trigger at a half step, between `part` and `lit`.
    /// Without it (no colours) a trigger fills in whole steps.
    pub half: Option<Style>,
    pub dot: Style,
}

/// Below this pull a trigger counts as released.
const PULLED: f64 = 0.02;

/// A trigger in the top row, which fills with its pull: `pairs` columns on
/// either side of the middle, the first at `start`.
#[derive(Clone, Copy)]
struct Trigger {
    start: usize,
    pairs: u8,
    pull: f64,
}

impl Trigger {
    /// How column `col` is lit, if it is.
    fn style(self, col: usize, s: Styles) -> Option<Style> {
        // The pair of columns `col` is in, counted from the middle.
        let i = u8::try_from(col.checked_sub(self.start)?).ok()?;
        let pair = if i < self.pairs {
            self.pairs - 1 - i
        } else {
            i - self.pairs
        };
        if pair >= self.pairs || self.pull < PULLED {
            return None;
        }
        // How far the pull reaches into this pair: 1 and more fills it. The
        // middle is at least half lit from `PULLED` on.
        let reach = self.pull * f64::from(self.pairs) - f64::from(pair);
        let (full, some) = if s.half.is_some() {
            (0.75, 0.25)
        } else {
            (0.5, 0.5)
        };
        if reach >= full {
            Some(s.lit)
        } else if pair == 0 || reach >= some {
            Some(s.half.unwrap_or(s.lit))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Line,
    Part(Part),
    Dot,
}

struct Grid(Vec<Vec<(char, Cell)>>);

impl Grid {
    fn new(rows: &[String], width: usize) -> Self {
        Self(
            rows.iter()
                .map(|r| {
                    let mut v: Vec<_> = r.chars().map(|c| (c, Cell::Line)).collect();
                    v.resize(width, (' ', Cell::Line));
                    v
                })
                .collect(),
        )
    }

    fn put(&mut self, row: usize, col: usize, text: &str, cell: Cell) {
        let Some(r) = self.0.get_mut(row) else { return };
        for (i, ch) in text.chars().enumerate() {
            if let Some(c) = r.get_mut(col + i) {
                *c = (ch, cell);
            }
        }
    }

    fn lines(self, pose: &Pose, s: Styles, triggers: [Trigger; 2]) -> Vec<Line<'static>> {
        self.0
            .into_iter()
            .enumerate()
            .map(|(y, row)| {
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut run = String::new();
                let mut style = None;
                for (x, (ch, cell)) in row.into_iter().enumerate() {
                    let pulled = triggers
                        .iter()
                        .filter(|_| y == 0)
                        .find_map(|t| t.style(x, s));
                    let st = pulled.unwrap_or(match cell {
                        Cell::Line => s.line,
                        Cell::Dot => s.dot,
                        Cell::Part(Part::Lt | Part::Rt) => s.part,
                        Cell::Part(p) if pose.lit.contains(&p) => s.lit,
                        Cell::Part(_) => s.part,
                    });
                    if style.is_some_and(|x| x != st) {
                        spans.push(Span::styled(std::mem::take(&mut run), style.unwrap_or(st)));
                    }
                    style = Some(st);
                    run.push(ch);
                }
                if let Some(st) = style {
                    spans.push(Span::styled(run, st));
                }
                Line::from(spans)
            })
            .collect()
    }
}

fn sp(n: usize) -> String {
    " ".repeat(n)
}

/// Offset of a stick dot inside its well: −`reach` … `reach`.
fn offset(v: f64, reach: f64) -> isize {
    // Bounded by `reach` (≤ 3), so the cast cannot truncate.
    #[allow(clippy::cast_possible_truncation)]
    let o = (v.clamp(-1.0, 1.0) * reach).round() as isize;
    o
}

fn shift(base: usize, by: isize) -> usize {
    base.saturating_add_signed(by)
}

/// The large drawing, 42×13.
pub fn large(pose: &Pose, s: Styles) -> Vec<Line<'static>> {
    let body = format!(" │{}│", sp(38));
    let rows = vec![
        format!("     ╭──────╮{}╭──────╮", sp(16)),
        format!("   ╭─┴──────┴{}┴──────┴─╮", "─".repeat(16)),
        format!("  ╭╯{}╰╮", sp(34)),
        format!(" ╭╯{}╰╮", sp(36)),
        body.clone(),
        body.clone(),
        body.clone(),
        body.clone(),
        body.clone(),
        body,
        format!(" ╰╮{}╭{}╮{}╭╯", sp(10), "─".repeat(14), sp(10)),
        format!("  ╰╮{}╭╯{}╰╮{}╭╯", sp(8), sp(14), sp(8)),
        format!("   ╰{}╯{}╰{}╯", "─".repeat(8), sp(16), "─".repeat(8)),
    ];
    let mut g = Grid::new(&rows, usize::from(LARGE.0));
    let p = Cell::Part;
    g.put(0, 5, "╭─ LT ─╮", p(Part::Lt));
    g.put(0, 29, "╭─ RT ─╮", p(Part::Rt));
    g.put(1, 5, "┴─ LB ─┴", p(Part::Lb));
    g.put(1, 29, "┴─ RB ─┴", p(Part::Rb));
    g.put(2, 20, "◉", p(Part::Guide));
    g.put(3, 17, "▣", p(Part::View));
    g.put(3, 23, "≡", p(Part::Menu));
    if pose.share {
        g.put(4, 20, "↑", p(Part::Share));
    }
    let mut stick = |r: usize, c: usize, part: Part, (x, y): (f64, f64)| {
        g.put(r, c, "╭───────╮", p(part));
        for i in 1..4 {
            g.put(r + i, c, "│       │", p(part));
        }
        g.put(r + 4, c, "╰───────╯", p(part));
        g.put(
            shift(r + 2, offset(y, 1.0)),
            shift(c + 4, offset(x, 3.0)),
            "●",
            Cell::Dot,
        );
    };
    stick(3, 4, Part::Ls, pose.left);
    stick(5, 22, Part::Rs, pose.right);
    g.put(3, 33, "Y", p(Part::Y));
    g.put(4, 30, "X", p(Part::X));
    g.put(4, 36, "B", p(Part::B));
    g.put(5, 33, "A", p(Part::A));
    g.put(7, 15, "▲", p(Part::Up));
    g.put(8, 13, "◀", p(Part::Left));
    g.put(8, 15, "✚", p(Part::Dpad));
    g.put(8, 17, "▶", p(Part::Right));
    g.put(9, 15, "▼", p(Part::Down));
    if pose.elite {
        // Under the grips: P3 and P4 on the left, P1 and P2 on the right.
        g.put(10, 5, "P3", p(Part::P3));
        g.put(11, 5, "P4", p(Part::P4));
        g.put(10, 34, "P1", p(Part::P1));
        g.put(11, 34, "P2", p(Part::P2));
    }
    let trigger = |start, pull| Trigger {
        start,
        pairs: 4,
        pull,
    };
    let triggers = [trigger(5, pose.triggers.0), trigger(29, pose.triggers.1)];
    g.lines(pose, s, triggers)
}

/// The compact drawing, 24×5, below 80 columns.
pub fn compact(pose: &Pose, s: Styles) -> Vec<Line<'static>> {
    let mid = format!("│{}│", sp(22));
    let rows = vec![
        format!("╭{}╮", "─".repeat(22)),
        mid.clone(),
        mid.clone(),
        mid,
        format!("╰{}╯", "─".repeat(22)),
    ];
    let mut g = Grid::new(&rows, usize::from(COMPACT.0));
    let p = Cell::Part;
    g.put(0, 2, "LT", p(Part::Lt));
    g.put(0, 5, "LB", p(Part::Lb));
    g.put(0, 17, "RB", p(Part::Rb));
    g.put(0, 20, "RT", p(Part::Rt));
    g.put(1, 3, "●", p(Part::Ls));
    g.put(1, 9, "▣", p(Part::View));
    g.put(1, 11, "◉", p(Part::Guide));
    g.put(1, 13, "≡", p(Part::Menu));
    g.put(1, 19, "Y", p(Part::Y));
    g.put(2, 17, "X", p(Part::X));
    g.put(2, 21, "B", p(Part::B));
    g.put(3, 19, "A", p(Part::A));
    g.put(3, 6, "✚", p(Part::Dpad));
    g.put(3, 14, "●", p(Part::Rs));
    // One column of the frame on either side fills with the letters.
    let trigger = |start, pull| Trigger {
        start,
        pairs: 2,
        pull,
    };
    let triggers = [trigger(1, pose.triggers.0), trigger(19, pose.triggers.1)];
    g.lines(pose, s, triggers)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ratatui::style::Modifier;

    fn styles() -> Styles {
        Styles {
            line: Style::new(),
            part: Style::new(),
            lit: Style::new().add_modifier(Modifier::REVERSED),
            half: Some(Style::new().add_modifier(Modifier::ITALIC)),
            dot: Style::new().add_modifier(Modifier::BOLD),
        }
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn sizes() {
        let l = large(&Pose::idle("Xbox Series X|S"), styles());
        assert_eq!(l.len(), usize::from(LARGE.1));
        assert!(l.iter().all(|r| r.width() == usize::from(LARGE.0)));
        let c = compact(&Pose::idle(""), styles());
        assert_eq!(c.len(), usize::from(COMPACT.1));
        assert!(c.iter().all(|r| r.width() == usize::from(COMPACT.0)));
    }

    #[test]
    fn paddles_only_on_elite() {
        let elite = text(&large(&Pose::idle("Xbox Elite Series 2"), styles()));
        assert!(elite[10].contains("P3") && elite[10].contains("P1"));
        assert!(elite[11].contains("P4") && elite[11].contains("P2"));
        assert!(
            elite
                .iter()
                .all(|r| r.chars().count() == usize::from(LARGE.0))
        );
        let plain = text(&large(&Pose::idle("Xbox One"), styles()));
        assert!(!plain.iter().any(|r| r.contains("P1")));
    }

    #[test]
    fn share_only_on_series() {
        let series = text(&large(&Pose::idle("Xbox Series X|S"), styles()));
        let one = text(&large(&Pose::idle("Xbox One"), styles()));
        assert!(series[4].contains('↑'));
        assert!(!one[4].contains('↑'));
        for model in ["Xbox Elite controller", "Xbox Elite Series 2 controller"] {
            assert!(!text(&large(&Pose::idle(model), styles()))[4].contains('↑'));
        }
    }

    #[test]
    fn lit_parts_and_stick_dot() {
        let mut pose = Pose::idle("Xbox One");
        pose.lit.insert(Part::A);
        pose.left = (1.0, 0.0);
        let lines = large(&pose, styles());
        let row5: Vec<_> = lines[5].spans.iter().collect();
        assert!(
            row5.iter()
                .any(|s| s.content == "A" && s.style == styles().lit)
        );
        assert_eq!(text(&lines)[5].chars().nth(11), Some('●'));
    }

    /// The top row as `#` lit, `+` half lit, `.` not.
    fn top(lines: &[Line], s: Styles) -> String {
        lines[0]
            .spans
            .iter()
            .flat_map(|span| {
                let mark = if span.style == s.lit {
                    '#'
                } else if Some(span.style) == s.half {
                    '+'
                } else {
                    '.'
                };
                span.content.chars().map(move |_| mark)
            })
            .collect()
    }

    /// LT in the large and the compact drawing at `pull`; RT is at rest.
    fn left(pull: f64, s: Styles) -> (String, String) {
        let mut pose = Pose::idle("Xbox One");
        pose.triggers.0 = pull;
        // The 20% mark of the live input does not decide here.
        pose.lit.extend([Part::Lt, Part::Rt]);
        let (l, c) = (top(&large(&pose, s), s), top(&compact(&pose, s), s));
        assert!(!l[13..].contains(['#', '+']) && !c[5..].contains(['#', '+']));
        assert!(l.starts_with(".....") && c.starts_with('.'));
        (l[5..13].to_owned(), c[1..5].to_owned())
    }

    #[test]
    fn triggers_fill_from_the_middle() {
        for (pull, large, compact) in [
            (0.0, "........", "...."),
            (0.01, "........", "...."),
            (0.02, "...++...", ".++."),
            (0.25, "...##...", ".++."),
            (0.375, "..+##+..", ".##."),
            (0.5, "..####..", ".##."),
            (0.625, ".+####+.", "+##+"),
            (0.75, ".######.", "+##+"),
            (0.875, "+######+", "####"),
            (1.0, "########", "####"),
        ] {
            assert_eq!(
                left(pull, styles()),
                (large.to_owned(), compact.to_owned()),
                "{pull}"
            );
        }
    }

    #[test]
    fn triggers_fill_in_whole_steps_without_colours() {
        let plain = Styles {
            half: None,
            ..styles()
        };
        for (pull, large, compact) in [
            (0.0, "........", "...."),
            (0.02, "...##...", ".##."),
            (0.36, "...##...", ".##."),
            (0.375, "..####..", ".##."),
            (0.8, ".######.", "####"),
            (1.0, "########", "####"),
        ] {
            assert_eq!(
                left(pull, plain),
                (large.to_owned(), compact.to_owned()),
                "{pull}"
            );
        }
    }

    #[test]
    fn right_trigger_mirrors_the_left() {
        let mut pose = Pose::idle("Xbox One");
        pose.triggers.1 = 0.375;
        let l = top(&large(&pose, styles()), styles());
        assert_eq!(l, format!("{}..+##+..{}", ".".repeat(29), ".".repeat(5)));
        let c = top(&compact(&pose, styles()), styles());
        assert_eq!(c, format!("{}.##..", ".".repeat(19)));
    }
}
