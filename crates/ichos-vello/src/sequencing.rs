//! Sequencing: a step sequencer, drum pads and a modulation matrix.

use crate::paint::{Stroke, alpha, mix};
use crate::skin::{Interaction, PadKind, PadLook, SurfaceKind, SurfaceLook};
use crate::theme::Accent;
use crate::ui::{Id, Response, Ui};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

fn default_id(kind: &str, rect: Rect) -> Id {
    Id::new((kind, rect.min.x.to_bits(), rect.min.y.to_bits()))
}

/// The velocity a step lights at when switched on.
const ON: f32 = 0.8;
/// The gap between steps, and between groups of steps.
const GAP: f32 = 4.0;
const GROUP_GAP: f32 = 8.0;

/// A grid of steps: each row a list of velocities, 0 for off. Click a
/// step to switch it, drag to paint steps on (or off, starting from a lit
/// one), scroll over a lit step to change its velocity.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, rows: &mut [Vec<f32>], step: usize) {
/// use ichos_vello::{Pos2, Rect, StepSequencer, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(520.0, 140.0));
/// StepSequencer::new(rows).labels(&["KICK", "SNARE", "HAT", "CLAP"]).playhead(step).show(ui, rect);
/// # }
/// ```
pub struct StepSequencer<'a> {
    rows: &'a mut [Vec<f32>],
    labels: Option<&'a [&'a str]>,
    colors: Option<&'a [Color32]>,
    playhead: Option<usize>,
    group: usize,
    id: Option<Id>,
}

impl std::fmt::Debug for StepSequencer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepSequencer")
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl<'a> StepSequencer<'a> {
    pub fn new(rows: &'a mut [Vec<f32>]) -> Self {
        Self {
            rows,
            labels: None,
            colors: None,
            playhead: None,
            group: 4,
            id: None,
        }
    }

    /// A label per row.
    pub fn labels(mut self, l: &'a [&'a str]) -> Self {
        self.labels = Some(l);
        self
    }

    /// An accent per row.
    pub fn colors(mut self, c: &'a [Color32]) -> Self {
        self.colors = Some(c);
        self
    }

    /// The step playing.
    pub fn playhead(mut self, step: usize) -> Self {
        self.playhead = Some(step);
        self
    }

    /// Steps per group (4 by default).
    pub fn group(mut self, g: usize) -> Self {
        self.group = g.max(1);
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`, the steps sized to fill
    /// it.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let font = theme.typography.label();
        let steps = self.rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let n_rows = self.rows.len().max(1);
        let label_w = self.labels.map_or(0.0, |ls| {
            ls.iter()
                .map(|l| ui.text_size(l, &font).x)
                .fold(0.0, f32::max)
                + 12.0
        });
        let group = self.group;
        let groups = steps.div_ceil(group);
        let grid = Rect::from_min_max(
            rect.min + Vec2::new(label_w + 6.0, 6.0),
            rect.max - Vec2::splat(6.0),
        );
        let cell = Vec2::new(
            (grid.width() - groups.saturating_sub(1) as f32 * GROUP_GAP) / steps as f32 - GAP,
            grid.height() / n_rows as f32 - GAP,
        );
        let cell_rect = |r: usize, s: usize| {
            let x = grid.left() + s as f32 * (cell.x + GAP) + (s / group) as f32 * GROUP_GAP;
            Rect::from_min_size(Pos2::new(x, grid.top() + r as f32 * (cell.y + GAP)), cell)
        };
        let rows_n = self.rows.len();
        let hit = |pos: Pos2| {
            (0..rows_n)
                .flat_map(|r| (0..steps).map(move |s| (r, s)))
                .find(|(r, s)| cell_rect(*r, *s).expand(GAP * 0.5).contains(pos))
        };
        let id = self.id.unwrap_or_else(|| default_id("steps", rect));
        let drag = ui.drag_area(id, |p| hit(p).is_some());
        let hovered = drag.pos.filter(|_| drag.hovered).and_then(hit);
        let rows = self.rows;
        let mut changed = false;
        if drag.started
            && let Some((r, s)) = drag.origin.and_then(hit)
        {
            // Painting switches steps the way the first one went.
            let on = rows[r].get(s).is_none_or(|v| *v <= 0.0);
            *ui.state::<bool>(id) = on;
        }
        if drag.dragging
            && let Some((r, s)) = drag.pos.and_then(hit)
        {
            let on = *ui.state::<bool>(id);
            if let Some(c) = rows[r].get_mut(s) {
                let v = match (on, *c > 0.0) {
                    (true, true) => *c,
                    (true, false) => ON,
                    (false, _) => 0.0,
                };
                changed |= v != *c;
                *c = v;
            }
        }
        if let Some((r, s)) = hovered {
            if ui.input().scroll != 0.0
                && let Some(c) = rows[r].get_mut(s).filter(|c| **c > 0.0)
            {
                *c = (*c + ui.input().scroll * 0.05).clamp(0.05, 1.0);
                changed = true;
            }
            ui.set_cursor(MouseCursor::Hand);
        }

        let mut p = ui.painter();
        if let Some(ph) = self.playhead.filter(|ph| *ph < steps) {
            let col = cell_rect(0, ph)
                .union(cell_rect(rows_n.saturating_sub(1), ph))
                .expand(3.0);
            p.rect_filled(col, 5.0, alpha(pal.text, 0.06));
        }
        for (r, row) in rows.iter().enumerate() {
            let accent = self
                .colors
                .and_then(|c| c.get(r).copied())
                .unwrap_or(pal.accent);
            if let Some(l) = self.labels.and_then(|ls| ls.get(r)) {
                p.text(
                    Pos2::new(rect.left() + 4.0, cell_rect(r, 0).center().y),
                    Align2::LEFT_CENTER,
                    l,
                    &font.color(mix(pal.text_dim, pal.text, 0.4)),
                );
            }
            for s in 0..steps {
                let v = row.get(s).copied().unwrap_or(0.0);
                let on = v > 0.0;
                let playing = self.playhead == Some(s);
                let level = if playing && on {
                    1.0
                } else {
                    v * if playing { 1.0 } else { 0.8 }
                };
                theme.skin.pad(
                    &mut p,
                    &PadLook {
                        rect: cell_rect(r, s),
                        radius: 4.0,
                        on,
                        level,
                        accent,
                        kind: PadKind::Cell,
                        state: Interaction {
                            hovered: hovered == Some((r, s)),
                            ..Interaction::idle()
                        },
                    },
                    pal,
                );
                if playing && !on {
                    p.rect_stroke(
                        cell_rect(r, s).shrink(0.5),
                        4.0,
                        Stroke::new(1.0, alpha(accent, 0.6)),
                    );
                }
            }
        }
        Response {
            rect,
            hovered: hovered.is_some(),
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

/// A grid of performance pads; pad 0 is at the bottom left, as on
/// hardware. How high on a pad you strike sets the velocity.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui) {
/// use ichos_vello::{DrumPads, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(300.0, 300.0));
/// for (pad, velocity) in DrumPads::new(4, 4).show(ui, rect) {
///     // trigger it
/// }
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct DrumPads<'a> {
    cols: usize,
    rows: usize,
    labels: Option<&'a [&'a str]>,
    lit: Option<&'a [f32]>,
    colors: Option<&'a [Color32]>,
}

impl<'a> DrumPads<'a> {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            labels: None,
            lit: None,
            colors: None,
        }
    }

    /// A label per pad.
    pub fn labels(mut self, l: &'a [&'a str]) -> Self {
        self.labels = Some(l);
        self
    }

    /// How lit each pad is (from MIDI or playback, say), 0..=1.
    pub fn lit(mut self, l: &'a [f32]) -> Self {
        self.lit = Some(l);
        self
    }

    /// Accents for the pads, in turn.
    pub fn colors(mut self, c: &'a [Color32]) -> Self {
        self.colors = Some(c);
        self
    }

    /// Each pad's rectangle and index when drawn across `rect`.
    pub fn layout(&self, rect: Rect) -> Vec<(usize, Rect)> {
        let gap = 10.0;
        let pad = Vec2::new(
            (rect.width() + gap) / self.cols as f32 - gap,
            (rect.height() + gap) / self.rows as f32 - gap,
        );
        let mut out = Vec::with_capacity(self.cols * self.rows);
        for r in 0..self.rows {
            for c in 0..self.cols {
                let idx = (self.rows - 1 - r) * self.cols + c;
                let at = rect.min + Vec2::new(c as f32 * (pad.x + gap), r as f32 * (pad.y + gap));
                out.push((idx, Rect::from_min_size(at, pad)));
            }
        }
        out
    }

    /// Handles the mouse and draws them across `rect`; returns this
    /// frame's hits as (pad, velocity).
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Vec<(usize, f32)> {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let pads = self.layout(rect);
        let mut hits = Vec::new();
        let input = ui.input().clone();
        let mut down = None;
        for (idx, pr) in &pads {
            if let Some(at) = input.pressed.filter(|p| pr.contains(*p))
                && ui.pressed_in(*pr)
            {
                let v = (1.0 - (at.y - pr.top()) / pr.height()).clamp(0.05, 1.0);
                hits.push((*idx, 0.3 + 0.7 * v));
            }
            if input.primary_down && input.pointer.is_some_and(|p| pr.contains(p)) {
                down = Some(*idx);
            }
        }
        if pads.iter().any(|(_, r)| ui.hovers(*r)) {
            ui.set_cursor(MouseCursor::Hand);
        }
        let mut p = ui.painter();
        for (idx, pr) in &pads {
            let accent = self
                .colors
                .map_or(pal.accent, |cs| cs[idx % cs.len().max(1)]);
            let pressed = down == Some(*idx);
            let lit = self
                .lit
                .and_then(|l| l.get(*idx).copied())
                .unwrap_or(0.0)
                .max(if pressed { 1.0 } else { 0.0 });
            let hovered = input.pointer.is_some_and(|q| pr.contains(q));
            theme.skin.pad(
                &mut p,
                &PadLook {
                    rect: *pr,
                    radius: 8.0,
                    on: lit > 0.0,
                    level: lit,
                    accent,
                    kind: PadKind::Pad,
                    state: Interaction {
                        hovered,
                        active: pressed,
                        focused: false,
                        enabled: true,
                    },
                },
                pal,
            );
            if let Some(l) = self.labels.and_then(|ls| ls.get(*idx)) {
                let col = if lit > 0.0 {
                    mix(pal.text, Color32::WHITE, 0.5)
                } else {
                    pal.text_dim
                };
                p.text(
                    pr.left_bottom() + Vec2::new(10.0, -9.0),
                    Align2::LEFT_BOTTOM,
                    l,
                    &theme.typography.label().color(col),
                );
            }
        }
        hits
    }
}

/// A grid of modulation amounts, -1..=1, sources down and destinations
/// across (`amounts[source][destination]`). Drag a cell up and down to set
/// it, double-click to clear it.
pub struct ModMatrix<'a> {
    amounts: &'a mut [Vec<f32>],
    sources: &'a [&'a str],
    dests: &'a [&'a str],
    accent: Option<Color32>,
    row_colors: Option<&'a [Color32]>,
    ticks: bool,
    id: Option<Id>,
}

impl std::fmt::Debug for ModMatrix<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModMatrix")
            .field("amounts", &self.amounts)
            .finish_non_exhaustive()
    }
}

impl<'a> ModMatrix<'a> {
    pub fn new(amounts: &'a mut [Vec<f32>], sources: &'a [&'a str], dests: &'a [&'a str]) -> Self {
        Self {
            amounts,
            sources,
            dests,
            accent: None,
            row_colors: None,
            ticks: false,
            id: None,
        }
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// A colour for each source's row, in place of the accent for positive
    /// amounts. Rows past the end of the list use the accent.
    pub fn row_colors(mut self, colors: &'a [Color32]) -> Self {
        self.row_colors = Some(colors);
        self
    }

    /// Draws each cell as a fine scale with a lit centre mark, the amount a
    /// slim bar over it, in place of a plain bar.
    pub fn ticks(mut self, on: bool) -> Self {
        self.ticks = on;
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`, the cells sized to fill
    /// it.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let font = theme.typography.label();
        let src_w = self
            .sources
            .iter()
            .map(|l| ui.text_size(l, &font).x)
            .fold(0.0, f32::max)
            + 14.0;
        let head_h = 22.0;
        let gap = 4.0;
        let (ns, nd) = (self.sources.len(), self.dests.len());
        let size = Vec2::new(
            (rect.width() - src_w) / nd.max(1) as f32 - gap,
            (rect.height() - head_h) / ns.max(1) as f32 - gap,
        );
        let cell = |s: usize, d: usize| {
            Rect::from_min_size(
                rect.min
                    + Vec2::new(
                        src_w + d as f32 * (size.x + gap),
                        head_h + s as f32 * (size.y + gap),
                    ),
                size,
            )
        };
        let hit = |pos: Pos2| {
            (0..ns)
                .flat_map(|s| (0..nd).map(move |d| (s, d)))
                .find(|(s, d)| cell(*s, *d).contains(pos))
        };
        let id = self.id.unwrap_or_else(|| default_id("mod_matrix", rect));
        let drag = ui.drag_area(id, |p| hit(p).is_some());
        let hovered = drag.pos.filter(|_| drag.hovered).and_then(hit);
        if drag.started {
            *ui.state::<Option<(usize, usize)>>(id) = drag.origin.and_then(hit);
        }
        let active = if drag.dragging {
            *ui.state::<Option<(usize, usize)>>(id)
        } else {
            None
        };
        let amounts = self.amounts;
        let mut changed = false;
        if let Some(v) = active.and_then(|(s, d)| amounts.get_mut(s).and_then(|r| r.get_mut(d))) {
            if drag.started && drag.double_clicked {
                changed = *v != 0.0;
                *v = 0.0;
            } else if drag.delta.y != 0.0 {
                let fine = if ui.input().shift { 0.1 } else { 1.0 };
                *v = (*v - drag.delta.y / 100.0 * fine).clamp(-1.0, 1.0);
                changed = true;
            }
        }
        if hovered.is_some() || active.is_some() {
            ui.set_cursor(MouseCursor::NsResize);
        }
        let shown = active.or(hovered);

        let accent = self.accent.unwrap_or(pal.accent);
        let glow = theme.skin.glow();
        let mut p = ui.painter();
        for (d, name) in self.dests.iter().enumerate() {
            let hl = shown.is_some_and(|h| h.1 == d);
            p.text(
                Pos2::new(cell(0, d).center().x, rect.top() + head_h * 0.5),
                Align2::CENTER_CENTER,
                name,
                &font.color(if hl { pal.text } else { pal.text_dim }),
            );
        }
        for (s, name) in self.sources.iter().enumerate() {
            let hl = shown.is_some_and(|h| h.0 == s);
            p.text(
                Pos2::new(rect.left() + 2.0, cell(s, 0).center().y),
                Align2::LEFT_CENTER,
                name,
                &font.color(if hl { pal.text } else { pal.text_dim }),
            );
            for d in 0..nd {
                let r = cell(s, d);
                let v = amounts
                    .get(s)
                    .and_then(|row| row.get(d))
                    .copied()
                    .unwrap_or(0.0);
                theme.skin.surface(
                    &mut p,
                    &SurfaceLook {
                        rect: r,
                        radius: 4.0,
                        kind: SurfaceKind::Well,
                        tint: None,
                    },
                    pal,
                );
                let row = self
                    .row_colors
                    .and_then(|c| c.get(s).copied())
                    .unwrap_or(accent);
                let bar = if self.ticks {
                    r.shrink2(Vec2::new(6.0, (r.height() * 0.5 - 2.0).max(1.0)))
                } else {
                    r.shrink2(Vec2::new(6.0, (r.height() * 0.5 - 4.0).max(2.0)))
                };
                let cx = bar.center().x;
                if self.ticks {
                    // a fine scale, longer at the quarters, lit at the centre
                    let n = 20;
                    let cy = r.center().y;
                    for i in 0..=n {
                        let x = bar.left() + bar.width() * i as f32 / n as f32;
                        let h = if i % 5 == 0 { 4.0 } else { 2.0 };
                        p.line_segment(
                            [Pos2::new(x, cy - h), Pos2::new(x, cy + h)],
                            Stroke::new(1.0, alpha(pal.text_dim, 0.22)),
                        );
                    }
                    p.line_segment(
                        [Pos2::new(cx, cy - 6.0), Pos2::new(cx, cy + 6.0)],
                        Stroke::new(1.5, alpha(row, 0.75)),
                    );
                } else {
                    p.line_segment(
                        [Pos2::new(cx, bar.top()), Pos2::new(cx, bar.bottom())],
                        Stroke::new(1.0, alpha(pal.text_dim, 0.3)),
                    );
                }
                if v.abs() > 0.001 {
                    let x = cx + bar.width() * 0.5 * v;
                    let c = if v > 0.0 { row } else { Accent::ORANGE };
                    let br = Rect::from_min_max(
                        Pos2::new(cx.min(x), bar.top()),
                        Pos2::new(cx.max(x), bar.bottom()),
                    );
                    if glow > 0.0 {
                        p.soft_rect(br, 2.0, alpha(c, 0.3 * glow), 5.0);
                    }
                    p.rect_filled(br, 2.0, c);
                }
                if shown == Some((s, d)) {
                    p.text(
                        r.right_top() + Vec2::new(-3.0, 1.0),
                        Align2::RIGHT_TOP,
                        &format!("{:+.0}", v * 100.0),
                        &font.size(9.0).color(pal.text),
                    );
                }
            }
        }
        Response {
            rect,
            hovered: hovered.is_some(),
            dragged: active.is_some(),
            changed,
            clicked: drag.started,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn painting_steps_on_then_off() {
        let mut b = Bench::new();
        let mut rows = vec![vec![0.0; 4]];
        // Four 41 px steps across 176 px: 6 px in, 4 px gaps.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(192.0, 42.0));
        b.frame(press(20.0, 20.0), |ui| {
            StepSequencer::new(&mut rows).show(ui, rect)
        });
        b.frame(drag_to(110.0, 20.0), |ui| {
            StepSequencer::new(&mut rows).show(ui, rect)
        });
        b.frame(release(110.0, 20.0), |ui| {
            StepSequencer::new(&mut rows).show(ui, rect)
        });
        assert_eq!(rows[0], [ON, 0.0, ON, 0.0]);
        // Starting on a lit step paints off.
        b.frame(press(110.0, 20.0), |ui| {
            StepSequencer::new(&mut rows).show(ui, rect)
        });
        b.frame(drag_to(20.0, 20.0), |ui| {
            StepSequencer::new(&mut rows).show(ui, rect)
        });
        assert_eq!(rows[0], [0.0; 4]);
    }

    #[test]
    fn a_pad_strike_reports_its_velocity() {
        let mut b = Bench::new();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(210.0, 210.0));
        // Two by two, 100 px pads: pad 0 is bottom left.
        let hits = b.frame(press(50.0, 115.0), |ui| DrumPads::new(2, 2).show(ui, rect));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, 0);
        assert!(hits[0].1 > 0.9);
        let hits = b.frame(press(150.0, 95.0), |ui| DrumPads::new(2, 2).show(ui, rect));
        assert_eq!(hits[0].0, 3);
        assert!(hits[0].1 < 0.4);
    }

    #[test]
    fn a_matrix_cell_drags_and_clears() {
        let mut b = Bench::new();
        let mut amounts = vec![vec![0.0; 2]];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 60.0));
        let draw = |ui: &mut Ui<'_>, a: &mut [Vec<f32>]| {
            ModMatrix::new(a, &["LFO"], &["CUT", "RES"]).show(ui, rect)
        };
        b.frame(press(280.0, 40.0), |ui| draw(ui, &mut amounts));
        b.frame(drag_to(280.0, 0.0), |ui| draw(ui, &mut amounts));
        b.frame(release(280.0, 0.0), |ui| draw(ui, &mut amounts));
        assert!((amounts[0][1] - 0.4).abs() < 1e-4);
        let double = Input {
            double_clicked: true,
            ..press(280.0, 40.0)
        };
        b.frame(double, |ui| draw(ui, &mut amounts));
        assert_eq!(amounts[0][1], 0.0);
    }
}
