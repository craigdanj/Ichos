//! A waveform view with zoom, scroll, selection and a playhead, and a 3-D
//! wavetable view.

use crate::drag::{Axis, Place, drag_value};
use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{SurfaceKind, SurfaceLook};
use crate::ui::{Id, Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

fn screen(ui: &mut Ui<'_>, rect: Rect, radius: f32) {
    let theme = ui.theme().clone();
    theme.skin.surface(
        &mut ui.painter(),
        &SurfaceLook {
            rect,
            radius,
            kind: SurfaceKind::Screen,
            tint: None,
        },
        &theme.palette,
    );
}

/// An audio waveform: drag to select a region (as fractions of the whole
/// clip), double-click to clear it; scroll to move along, and Command
/// (Control) with the wheel to zoom around the pointer.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, samples: &[f32], selection: &mut Option<(f32, f32)>) {
/// use ichos_vello::{Pos2, Rect, Vec2, WaveformView};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(720.0, 160.0));
/// WaveformView::new(samples).selection(selection).duration(2.5).show(ui, rect);
/// # }
/// ```
pub struct WaveformView<'a> {
    samples: &'a [f32],
    selection: Option<&'a mut Option<(f32, f32)>>,
    playhead: Option<f32>,
    duration: Option<f32>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for WaveformView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaveformView")
            .field("samples", &self.samples.len())
            .finish_non_exhaustive()
    }
}

/// The ruler's height.
const RULER_H: f32 = 16.0;

impl<'a> WaveformView<'a> {
    /// Mono samples, -1..=1.
    pub fn new(samples: &'a [f32]) -> Self {
        Self {
            samples,
            selection: None,
            playhead: None,
            duration: None,
            accent: None,
            id: None,
        }
    }

    /// A selection to drag out.
    pub fn selection(mut self, sel: &'a mut Option<(f32, f32)>) -> Self {
        self.selection = Some(sel);
        self
    }

    /// Where playback is, as a fraction of the clip.
    pub fn playhead(mut self, t: f32) -> Self {
        self.playhead = Some(t);
        self
    }

    /// The clip's length in seconds, for the ruler.
    pub fn duration(mut self, secs: f32) -> Self {
        self.duration = Some(secs);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let accent = self.accent.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let plot = Rect::from_min_max(
            rect.min + Vec2::new(8.0, RULER_H + 4.0),
            rect.max - Vec2::new(8.0, 6.0),
        );
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("waveform", rect.min.x.to_bits(), rect.min.y.to_bits())));

        // The view: which part of the clip shows.
        let (mut v0, mut v1) = *ui.state::<(f32, f32)>(id);
        if v1 <= v0 {
            (v0, v1) = (0.0, 1.0);
        }
        let input = ui.input().clone();
        if ui.hovers(rect)
            && input.scroll != 0.0
            && let Some(pos) = input.pointer
        {
            let at = v0 + (v1 - v0) * ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
            if input.command {
                let span =
                    ((v1 - v0) * (1.0 - input.scroll * 0.15).clamp(0.5, 2.0)).clamp(0.002, 1.0);
                let rel = (at - v0) / (v1 - v0);
                v0 = at - span * rel;
                v1 = v0 + span;
            } else {
                let d = -input.scroll * 0.1 * (v1 - v0);
                v0 += d;
                v1 += d;
            }
            let span = v1 - v0;
            if v0 < 0.0 {
                (v0, v1) = (0.0, span);
            }
            if v1 > 1.0 {
                (v0, v1) = ((1.0 - span).max(0.0), 1.0);
            }
        }
        *ui.state::<(f32, f32)>(id) = (v0, v1);
        let t_at = |x: f32| v0 + (v1 - v0) * ((x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        let x_at = |t: f32| plot.left() + plot.width() * (t - v0) / (v1 - v0);

        let mut changed = false;
        let mut sel = None;
        let mut response = Response::new(rect);
        if let Some(selection) = self.selection {
            let drag = ui.drag_area(id.with("select"), |p| rect.contains(p));
            if drag.started && drag.double_clicked {
                *selection = None;
                changed = true;
            } else if drag.dragging
                && !drag.started
                && let (Some(a), Some(p)) = (drag.origin, drag.pos)
            {
                let (a, b) = (t_at(a.x), t_at(p.x));
                *selection = Some((a.min(b), a.max(b)));
                changed = true;
            }
            if drag.hovered || drag.dragging {
                ui.set_cursor(MouseCursor::Text);
            }
            sel = *selection;
            response.hovered = drag.hovered;
            response.dragged = drag.dragging;
            response.clicked = drag.started;
        } else {
            response.hovered = ui.hovers(rect);
        }
        response.changed = changed;

        screen(ui, rect, 10.0);
        let mut p = ui.painter();
        p.clipped(rect.shrink(2.0), |p| {
            let (cy, half) = (plot.center().y, plot.height() * 0.5);
            let font = ty.scale();
            // A tick every 90 px or so.
            let ticks = ((plot.width() / 90.0) as usize).clamp(2, 10);
            for i in 0..=ticks {
                let t = v0 + (v1 - v0) * i as f32 / ticks as f32;
                let x = x_at(t);
                p.line_segment(
                    [
                        Pos2::new(x, rect.top() + 4.0),
                        Pos2::new(x, rect.top() + 10.0),
                    ],
                    Stroke::new(1.0, pal.text_dim),
                );
                p.line_segment(
                    [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                    Stroke::new(1.0, alpha(pal.grid, 0.6)),
                );
                if i < ticks {
                    let label = match self.duration {
                        Some(d) => format!("{:.2}s", t * d),
                        None => format!("{:.0}%", t * 100.0),
                    };
                    p.text(
                        Pos2::new(x + 3.0, rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        &label,
                        &font.color(alpha(pal.text_dim, 0.8)),
                    );
                }
            }
            p.line_segment(
                [Pos2::new(plot.left(), cy), Pos2::new(plot.right(), cy)],
                Stroke::new(1.0, pal.grid),
            );
            if let Some((a, b)) = sel {
                let r = Rect::from_min_max(
                    Pos2::new(x_at(a), plot.top()),
                    Pos2::new(x_at(b), plot.bottom()),
                );
                p.rect_filled(r, 0.0, alpha(accent, 0.16));
                for x in [r.left(), r.right()] {
                    p.line_segment(
                        [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                        Stroke::new(1.0, alpha(accent, 0.8)),
                    );
                }
            }
            let n = self.samples.len();
            if n > 1 {
                let cols = plot.width() as usize;
                let (dim, lit) = (shade(accent, -0.2), mix(accent, Color32::WHITE, 0.35));
                for c in 0..cols {
                    let t0 = v0 + (v1 - v0) * c as f32 / cols as f32;
                    let t1 = v0 + (v1 - v0) * (c + 1) as f32 / cols as f32;
                    let i0 = ((t0 * n as f32) as usize).min(n - 1);
                    let i1 = ((t1 * n as f32) as usize).clamp(i0 + 1, n);
                    let (mut mn, mut mx, mut rms) = (f32::MAX, f32::MIN, 0.0);
                    for s in &self.samples[i0..i1] {
                        mn = mn.min(*s);
                        mx = mx.max(*s);
                        rms += s * s;
                    }
                    rms = (rms / (i1 - i0) as f32).sqrt();
                    let x = plot.left() + c as f32 + 0.5;
                    let col = if sel.is_some_and(|(a, b)| t0 >= a && t0 <= b) {
                        lit
                    } else {
                        dim
                    };
                    p.line_segment(
                        [
                            Pos2::new(x, cy - mx.clamp(-1.0, 1.0) * half),
                            Pos2::new(x, cy - mn.clamp(-1.0, 1.0) * half),
                        ],
                        Stroke::new(1.0, alpha(col, 0.65)),
                    );
                    p.line_segment(
                        [Pos2::new(x, cy - rms * half), Pos2::new(x, cy + rms * half)],
                        Stroke::new(1.0, col),
                    );
                }
            }
            if let Some(ph) = self.playhead.filter(|ph| (v0..=v1).contains(ph)) {
                let x = x_at(ph);
                p.glow_line(
                    Pos2::new(x, rect.top() + 2.0),
                    Pos2::new(x, plot.bottom()),
                    1.5,
                    Color32::WHITE,
                    theme.skin.glow(),
                );
            }
            if v1 - v0 < 0.999 {
                // An overview of where the view is in the clip.
                let bar = Rect::from_min_size(
                    Pos2::new(plot.left(), rect.bottom() - 5.0),
                    Vec2::new(plot.width(), 3.0),
                );
                p.rect_filled(bar, 1.5, alpha(pal.text_dim, 0.2));
                let shown = Rect::from_min_max(
                    Pos2::new(bar.left() + bar.width() * v0, bar.top()),
                    Pos2::new(bar.left() + bar.width() * v1, bar.bottom()),
                );
                p.rect_filled(shown, 1.5, alpha(pal.text_dim, 0.7));
            }
        });
        response
    }
}

/// Frame `pos` (0..=1) of a wavetable at point `i`, between its two
/// nearest frames.
fn frame_at(frames: &[Vec<f32>], pos: f32, i: usize) -> f32 {
    let n = frames.len();
    if n == 1 {
        return frames[0][i];
    }
    let t = pos.clamp(0.0, 1.0) * (n - 1) as f32;
    let a = t.floor() as usize;
    let b = (a + 1).min(n - 1);
    let x = frames[a][i];
    x + (frames[b][i] - x) * t.fract()
}

/// A 3-D wavetable: its frames stacked in perspective, the one at the
/// position bright. Drag up and down or scroll to move the position, a
/// parameter or a number of your own.
pub struct WavetableView<'a> {
    frames: &'a [Vec<f32>],
    position: Binding<'a>,
    live: Option<f32>,
    accent: Option<Color32>,
    label: Option<&'a str>,
}

impl std::fmt::Debug for WavetableView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WavetableView")
            .field("frames", &self.frames.len())
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl<'a> WavetableView<'a> {
    /// `frames`: a waveform per frame, each the same length (at least 2
    /// points), -1..=1. `position` runs across them.
    pub fn new(frames: &'a [Vec<f32>], position: impl Into<Binding<'a>>) -> Self {
        Self {
            frames,
            position: position.into(),
            live: None,
            accent: None,
            label: None,
        }
    }

    /// A position of your own, 0..=1.
    pub fn value(frames: &'a [Vec<f32>], position: &'a mut f32) -> Self {
        Self::new(frames, Binding::value(position, 0.0..=1.0))
    }

    /// The live (modulated) position, drawn as a second bright frame.
    pub fn live(mut self, pos: f32) -> Self {
        self.live = Some(pos);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// The table's name, in the corner.
    pub fn label(mut self, l: &'a str) -> Self {
        self.label = Some(l);
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let accent = self.accent.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let id = match self.position.param() {
            Some(p) => Id::param(p),
            None => Id::new(("wavetable", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        let act = drag_value(
            ui,
            &mut self.position,
            id,
            |p| rect.contains(p),
            Axis::Vertical,
            rect.height() * 1.5,
            Place::new(rect, self.label.or(Some("Wavetable position"))),
        );
        let pos = self.position.normalized();
        screen(ui, rect, 12.0);
        let response = Response {
            rect,
            hovered: act.hovered,
            dragged: act.dragged,
            changed: act.changed,
            clicked: act.clicked,
        };
        if self.frames.is_empty() || self.frames[0].len() < 2 {
            return response;
        }
        let glow = theme.skin.glow();
        let mut p = ui.painter();
        let inner = rect.shrink(14.0);
        // Back frames sit up and to the right.
        let depth = Vec2::new(inner.width() * 0.2, -inner.height() * 0.42);
        let wave_w = inner.width() - depth.x;
        let amp = inner.height() * 0.2;
        let base = Pos2::new(inner.left(), inner.bottom() - amp - 4.0);
        let len = self.frames[0].len();
        let frames = self.frames;
        let line = |pos: f32, origin: Pos2| -> Vec<Pos2> {
            (0..len)
                .map(|i| {
                    origin
                        + Vec2::new(
                            wave_w * i as f32 / (len - 1) as f32,
                            -amp * frame_at(frames, pos, i),
                        )
                })
                .collect()
        };
        p.clipped(rect.shrink(2.0), |p| {
            let n_lines = frames.len().clamp(2, 40);
            for k in (0..n_lines).rev() {
                let t = k as f32 / (n_lines - 1) as f32;
                let near = 1.0 - ((t - pos).abs() * 3.0).min(1.0);
                let c = mix(alpha(pal.text_dim, 0.22), alpha(accent, 0.55), near);
                p.line(&line(t, base + depth * t), Stroke::new(1.0, c));
            }
            if let Some(lv) = self.live.filter(|l| (l - pos).abs() > 0.004) {
                let o = base + depth * lv.clamp(0.0, 1.0);
                p.line(
                    &line(lv, o),
                    Stroke::new(1.5, alpha(mix(accent, Color32::WHITE, 0.5), 0.7)),
                );
            }
            let origin = base + depth * pos;
            let pts = line(pos, origin);
            p.fill_under(&pts, origin.y, alpha(accent, 0.3), alpha(accent, 0.05));
            p.glow_curve(&pts, 2.0, shade(accent, 0.25), glow);
            p.line_segment(
                [base, base + depth],
                Stroke::new(1.0, alpha(pal.text_dim, 0.25)),
            );
            let font = ty.scale();
            p.text(
                rect.right_bottom() + Vec2::new(-10.0, -8.0),
                Align2::RIGHT_BOTTOM,
                &format!("POS {:.0}%", pos * 100.0),
                &font.color(alpha(pal.text_dim, 0.9)),
            );
            if let Some(l) = self.label {
                p.text(
                    rect.left_top() + Vec2::new(10.0, 8.0),
                    Align2::LEFT_TOP,
                    l,
                    &font.color(alpha(pal.screen_text(), 0.75)),
                );
            }
        });
        #[cfg(feature = "egui")]
        if let Some(param) = self.position.param() {
            crate::overlay::param_popup(ui, param, id, rect, None);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn dragging_selects_and_double_click_clears() {
        let mut b = Bench::new();
        let samples = vec![0.5; 1000];
        let mut sel = None;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(216.0, 100.0));
        // The plot is 200 px from x = 8.
        b.frame(press(58.0, 50.0), |ui| {
            WaveformView::new(&samples)
                .selection(&mut sel)
                .show(ui, rect)
        });
        b.frame(drag_to(158.0, 50.0), |ui| {
            WaveformView::new(&samples)
                .selection(&mut sel)
                .show(ui, rect)
        });
        b.frame(release(158.0, 50.0), |ui| {
            WaveformView::new(&samples)
                .selection(&mut sel)
                .show(ui, rect)
        });
        assert_eq!(sel, Some((0.25, 0.75)));
        let double = Input {
            double_clicked: true,
            ..press(100.0, 50.0)
        };
        b.frame(double, |ui| {
            WaveformView::new(&samples)
                .selection(&mut sel)
                .show(ui, rect)
        });
        assert_eq!(sel, None);
    }

    #[test]
    fn command_scroll_zooms_and_scroll_moves() {
        let mut b = Bench::new();
        let samples = vec![0.0; 100];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(216.0, 100.0));
        let id = Id::new("w");
        let zoom = Input {
            scroll: 1.0,
            command: true,
            ..crate::testing::at(108.0, 50.0)
        };
        b.frame(zoom, |ui| WaveformView::new(&samples).id(id).show(ui, rect));
        let view = b.frame(Input::default(), |ui| *ui.state::<(f32, f32)>(id));
        assert!((view.1 - view.0 - 0.85).abs() < 1e-4 && (view.0 - 0.075).abs() < 1e-4);
    }

    #[test]
    fn a_wavetable_position_drags() {
        let mut b = Bench::new();
        let frames = vec![vec![0.0, 1.0, 0.0]; 4];
        let mut pos = 0.0;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
        b.frame(press(50.0, 80.0), |ui| {
            WavetableView::value(&frames, &mut pos).show(ui, rect)
        });
        b.frame(drag_to(50.0, 5.0), |ui| {
            WavetableView::value(&frames, &mut pos).show(ui, rect)
        });
        assert!((pos - 0.5).abs() < 1e-4);
    }
}
