//! Dynamics: a compressor's transfer curve, a multiband display with
//! thresholds, and a ring of draggable spans around a big centre knob.

use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{
    HandleLook, Interaction, KnobLook, KnobSize, KnobStyle, PadKind, PadLook, SurfaceKind,
    SurfaceLook,
};
use crate::ui::{Id, Response, Ui};
use crate::value::{Binding, Range};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::f32::consts::TAU;

/// The output level of a soft-knee compressor, in dB.
pub fn compressor_gain(input: f32, threshold: f32, ratio: f32, knee: f32) -> f32 {
    let over = input - threshold;
    if knee > 0.0 && 2.0 * over.abs() <= knee {
        input + (1.0 / ratio - 1.0) * (over + knee / 2.0).powi(2) / (2.0 * knee)
    } else if over > 0.0 {
        threshold + over / ratio
    } else {
        input
    }
}

/// A compressor's static transfer curve, input dB across and output dB
/// up. Drag to set the threshold; scroll over it to change the ratio. Both
/// are parameters or numbers of your own, in dB and as a ratio.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, threshold: &ichos_params::FloatParam, ratio: &ichos_params::FloatParam, level: f32) {
/// use ichos_vello::{CompressorCurve, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::splat(220.0));
/// CompressorCurve::new(threshold, ratio).input_level(level).show(ui, rect);
/// # }
/// ```
pub struct CompressorCurve<'a> {
    threshold: Binding<'a>,
    ratio: Binding<'a>,
    knee: f32,
    floor: f32,
    input: Option<f32>,
    accent: Option<Color32>,
}

impl std::fmt::Debug for CompressorCurve<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompressorCurve")
            .field("threshold", &self.threshold)
            .field("ratio", &self.ratio)
            .finish_non_exhaustive()
    }
}

impl<'a> CompressorCurve<'a> {
    /// `threshold` in dBFS and `ratio` (1 and up).
    pub fn new(threshold: impl Into<Binding<'a>>, ratio: impl Into<Binding<'a>>) -> Self {
        Self {
            threshold: threshold.into(),
            ratio: ratio.into(),
            knee: 6.0,
            floor: -60.0,
            input: None,
            accent: None,
        }
    }

    /// A threshold and ratio of your own.
    pub fn values(threshold: &'a mut f32, ratio: &'a mut f32) -> Self {
        Self::new(
            Binding::value(threshold, -60.0..=0.0),
            Binding::Value {
                value: ratio,
                range: Range::new(1.0..=30.0),
            },
        )
    }

    /// The soft knee's width in dB (6 by default).
    pub fn knee(mut self, db: f32) -> Self {
        self.knee = db.max(0.0);
        self
    }

    /// The lowest dB on both axes (-60 by default).
    pub fn floor(mut self, db: f32) -> Self {
        self.floor = db.min(-6.0);
        self
    }

    /// The input level now, in dBFS: a dot riding the curve.
    pub fn input_level(mut self, db: f32) -> Self {
        self.input = Some(db);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let accent = self.accent.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let plot = rect.shrink(12.0);
        let fl = self.floor;
        let x_at = |db: f32| plot.left() + plot.width() * ((db - fl) / -fl);
        let y_at = |db: f32| plot.bottom() - plot.height() * ((db - fl) / -fl);
        let db_at = |x: f32| fl + (x - plot.left()) / plot.width() * -fl;

        let id = match self.threshold.param() {
            Some(p) => Id::param(p),
            None => Id::new(("compressor", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut changed = false;
        if drag.started {
            self.threshold.begin(ui.host());
        }
        if drag.dragging
            && let Some(pos) = drag.pos
        {
            let t = self.threshold.normalized_of(db_at(pos.x).clamp(fl, 0.0));
            changed |= self.threshold.set(ui.host(), t.clamp(0.0, 1.0));
        }
        if drag.stopped {
            self.threshold.end(ui.host());
        }
        if drag.hovered && !drag.dragging && ui.input().scroll != 0.0 {
            let r = (self.ratio.plain() * (1.0 + ui.input().scroll * 0.1)).clamp(1.0, 30.0);
            let t = self.ratio.normalized_of(r).clamp(0.0, 1.0);
            changed |= self.ratio.set_once(ui.host(), t);
        }
        let (threshold, ratio) = (self.threshold.plain(), self.ratio.plain().max(1.0));
        let handle = Pos2::new(x_at(threshold), y_at(threshold));
        let near = drag.pos.is_some_and(|p| p.distance(handle) < 14.0) && drag.hovered;
        if near || drag.dragging {
            ui.set_cursor(MouseCursor::EwResize);
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 12.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        let mut db = 0.0;
        while db > fl {
            let (x, y) = (x_at(db), y_at(db));
            p.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                Stroke::new(1.0, pal.grid),
            );
            p.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                Stroke::new(1.0, pal.grid),
            );
            db -= 12.0;
        }
        p.line_segment(
            [plot.left_bottom(), plot.right_top()],
            Stroke::new(1.0, alpha(pal.text_dim, 0.35)),
        );
        let pts: Vec<Pos2> = (0..=120)
            .map(|i| {
                let x = fl + -fl * i as f32 / 120.0;
                Pos2::new(
                    x_at(x),
                    y_at(compressor_gain(x, threshold, ratio, self.knee)),
                )
            })
            .collect();
        p.fill_under(
            &pts,
            plot.bottom(),
            alpha(accent, 0.22),
            alpha(accent, 0.22),
        );
        p.glow_curve(&pts, 2.0, shade(accent, 0.2), theme.skin.glow());
        theme.skin.handle(
            &mut p,
            &HandleLook {
                center: handle,
                radius: 6.0,
                color: accent,
                selected: false,
                state: Interaction {
                    hovered: near,
                    active: drag.dragging,
                    focused: false,
                    enabled: true,
                },
            },
            pal,
        );
        if let Some(input) = self.input {
            let input = input.clamp(fl, 0.0);
            let out = compressor_gain(input, threshold, ratio, self.knee);
            p.circle_filled(Pos2::new(x_at(input), y_at(out)), 4.0, Color32::WHITE);
        }
        let font = ty.scale().color(pal.text_dim);
        p.text(
            plot.left_top() + Vec2::new(4.0, 2.0),
            Align2::LEFT_TOP,
            &format!("THR {threshold:.1} dB"),
            &font,
        );
        p.text(
            plot.left_top() + Vec2::new(4.0, 16.0),
            Align2::LEFT_TOP,
            &format!("RATIO {ratio:.1}:1"),
            &font,
        );
        Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

/// One band's column on a [`Multiband`] display.
#[derive(Clone, Debug, PartialEq)]
pub struct MbBand {
    /// Bar heights, 0..=1: the levels of the bins inside the band.
    pub levels: Vec<f32>,
    /// The threshold, 0..=1. Signal above it is drawn bright.
    pub threshold: f32,
    /// Its body and highlight colours.
    pub colors: [Color32; 2],
}

impl MbBand {
    pub fn new(levels: Vec<f32>, threshold: f32, colors: [Color32; 2]) -> Self {
        Self {
            levels,
            threshold,
            colors,
        }
    }
}

/// A multiband dynamics display: a bar graph per band, with a threshold
/// line and badge to drag up and down.
pub struct Multiband<'a> {
    bands: &'a mut [MbBand],
    badge: Option<Box<dyn Fn(usize, f32) -> String + 'a>>,
    id: Option<Id>,
}

impl std::fmt::Debug for Multiband<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Multiband")
            .field("bands", &self.bands)
            .finish_non_exhaustive()
    }
}

impl<'a> Multiband<'a> {
    pub fn new(bands: &'a mut [MbBand]) -> Self {
        Self {
            bands,
            badge: None,
            id: None,
        }
    }

    /// The text on band `i`'s badge for threshold `t` (by default, `t` on a
    /// scale of 0 to 12).
    pub fn badge(mut self, f: impl Fn(usize, f32) -> String + 'a) -> Self {
        self.badge = Some(Box::new(f));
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
        let glow = theme.skin.glow();
        let plot = rect.shrink2(Vec2::new(8.0, 10.0));
        let n = self.bands.len().max(1);
        let bw = plot.width() / n as f32;
        let top = plot.top() + 6.0;
        let y_at = |t: f32| plot.bottom() - (plot.bottom() - top) * t.clamp(0.0, 1.0);
        let band_at = |x: f32| (((x - plot.left()) / bw).max(0.0) as usize).min(n - 1);

        let id = self
            .id
            .unwrap_or_else(|| Id::new(("multiband", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let near_line = |pos: Pos2, bands: &[MbBand]| {
            let i = band_at(pos.x);
            bands
                .get(i)
                .is_some_and(|b| (pos.y - y_at(b.threshold)).abs() < 14.0)
                .then_some(i)
        };
        let bands = self.bands;
        let drag = ui.drag_area(id, |p| rect.contains(p) && near_line(p, bands).is_some());
        let hover = drag
            .pos
            .filter(|_| drag.hovered)
            .and_then(|p| near_line(p, bands));
        if drag.started {
            *ui.state::<Option<usize>>(id) = drag.origin.map(|p| band_at(p.x));
        }
        let active = if drag.dragging {
            *ui.state::<Option<usize>>(id)
        } else {
            None
        };
        let mut changed = false;
        if let Some(b) = active.and_then(|i| bands.get_mut(i)) {
            b.threshold = (b.threshold - drag.delta.y / (plot.bottom() - top)).clamp(0.0, 1.0);
            changed = drag.delta.y != 0.0;
        }
        if hover.is_some() || active.is_some() {
            ui.set_cursor(MouseCursor::NsResize);
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 4.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        p.clipped(rect.shrink(2.0), |p| {
            for (bi, b) in bands.iter().enumerate() {
                let x0 = plot.left() + bw * bi as f32;
                let m = b.levels.len().max(1);
                let step = bw / m as f32;
                let thr_y = y_at(b.threshold);
                let [body, hot] = b.colors;
                for (k, lv) in b.levels.iter().enumerate() {
                    let bx = x0 + step * k as f32 + 0.75;
                    let bar = Rect::from_min_max(
                        Pos2::new(bx, y_at(*lv)),
                        Pos2::new(bx + step - 1.5, plot.bottom()),
                    );
                    p.rrect_gradient(bar, 0.0, mix(body, hot, 0.15), shade(body, -0.35));
                    if bar.top() < thr_y {
                        let over = Rect::from_min_max(
                            bar.min,
                            Pos2::new(bar.right(), thr_y.min(bar.bottom())),
                        );
                        p.rrect_gradient(over, 0.0, shade(hot, 0.15), mix(hot, body, 0.4));
                    }
                    p.line_segment(
                        [
                            Pos2::new(bar.left(), bar.top() + 0.5),
                            Pos2::new(bar.right(), bar.top() + 0.5),
                        ],
                        Stroke::new(1.0, alpha(shade(hot, 0.35), 0.8)),
                    );
                }
                if glow > 0.0 {
                    let mx = b.levels.iter().copied().fold(0.0, f32::max);
                    let g = Rect::from_min_max(
                        Pos2::new(x0 + 6.0, y_at(mx)),
                        Pos2::new(x0 + bw - 6.0, thr_y.max(y_at(mx)) + 20.0),
                    );
                    p.soft_rect(g, 8.0, alpha(hot, 0.08 * glow), 30.0);
                }
                let hot_line = hover == Some(bi) || active == Some(bi);
                let lc = if hot_line {
                    Color32::WHITE
                } else {
                    alpha(Color32::WHITE, 0.85)
                };
                let lw = if hot_line { 2.0 } else { 1.5 };
                let badge =
                    Rect::from_center_size(Pos2::new(x0 + bw * 0.5, thr_y), Vec2::new(44.0, 26.0));
                p.line_segment(
                    [
                        Pos2::new(x0 + 4.0, thr_y),
                        Pos2::new(badge.left() - 6.0, thr_y),
                    ],
                    Stroke::new(lw, lc),
                );
                p.line_segment(
                    [
                        Pos2::new(badge.right() + 6.0, thr_y),
                        Pos2::new(x0 + bw - 4.0, thr_y),
                    ],
                    Stroke::new(lw, lc),
                );
                theme.skin.pad(
                    p,
                    &PadLook {
                        rect: badge,
                        radius: 4.0,
                        on: false,
                        level: 0.0,
                        accent: hot,
                        kind: PadKind::Chip,
                        state: Interaction {
                            hovered: hot_line,
                            active: active == Some(bi),
                            focused: false,
                            enabled: true,
                        },
                    },
                    pal,
                );
                let text = match &self.badge {
                    Some(f) => f(bi, b.threshold),
                    None => format!("{:.0}", b.threshold * 12.0),
                };
                p.text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    &text,
                    &ty.label().size(14.0).color(pal.text),
                );
                if bi > 0 {
                    p.line_segment(
                        [Pos2::new(x0, plot.top()), Pos2::new(x0, plot.bottom())],
                        Stroke::new(1.0, alpha(pal.screen, 0.9)),
                    );
                }
            }
        });
        Response {
            rect,
            hovered: hover.is_some(),
            dragged: active.is_some(),
            changed,
            clicked: drag.started,
        }
    }
}

/// A coloured span on a [`MacroRing`]: `start` and `end` run from 0 to 1
/// clockwise from twelve o'clock.
#[derive(Clone, Debug, PartialEq)]
pub struct RingSegment {
    pub start: f32,
    pub end: f32,
    pub color: Color32,
}

impl RingSegment {
    pub fn new(start: f32, end: f32, color: Color32) -> Self {
        Self { start, end, color }
    }
}

fn ring_angle(t: f32) -> f32 {
    -0.25 * TAU + t * TAU
}

/// A big centre control inside a ring of coloured spans whose ends drag
/// independently: macro and modulation ranges, crossfade zones,
/// multiband amounts. Drag a span's end to move it; give it a value and
/// the centre cap turns like a knob.
pub struct MacroRing<'a> {
    segments: &'a mut [RingSegment],
    value: Option<Binding<'a>>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for MacroRing<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacroRing")
            .field("segments", &self.segments)
            .finish_non_exhaustive()
    }
}

/// How close, in pixels, the pointer must be to a span's end to take it.
const END_GRAB: f32 = 16.0;

impl<'a> MacroRing<'a> {
    pub fn new(segments: &'a mut [RingSegment]) -> Self {
        Self {
            segments,
            value: None,
            accent: None,
            id: None,
        }
    }

    /// Makes the centre cap a knob for `value`: a parameter or a number of
    /// your own.
    pub fn center_value(mut self, value: impl Into<Binding<'a>>) -> Self {
        self.value = Some(value.into());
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

    /// Handles the mouse and draws it in the largest circle in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let glow = theme.skin.glow();
        let c = rect.center();
        let outer = rect.width().min(rect.height()) * 0.5;
        let track_r = outer - 14.0;
        let cap_r = outer * 0.62;
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("macro_ring", rect.min.x.to_bits(), rect.min.y.to_bits())));

        let pick = |pos: Pos2, segs: &[RingSegment]| {
            let mut best: Option<((usize, bool), f32)> = None;
            for (i, s) in segs.iter().enumerate() {
                for (is_end, t) in [(false, s.start), (true, s.end)] {
                    let d = (c + track_r * crate::paint::angled(ring_angle(t))).distance(pos);
                    if d < END_GRAB && best.is_none_or(|(_, bd)| d < bd) {
                        best = Some(((i, is_end), d));
                    }
                }
            }
            best.map(|b| b.0)
        };
        let segments = &mut *self.segments;
        let on_cap = |p: Pos2| p.distance(c) <= cap_r;
        let drag = ui.drag_area(id, |p| {
            pick(p, segments).is_some() || p.distance(c) <= outer
        });
        let hover = drag
            .pos
            .filter(|_| drag.hovered)
            .and_then(|p| pick(p, segments));
        if drag.started {
            *ui.state::<Option<(usize, bool)>>(id) = drag.origin.and_then(|p| pick(p, segments));
        }
        let active = if drag.dragging {
            *ui.state::<Option<(usize, bool)>>(id)
        } else {
            None
        };
        let mut changed = false;
        if let (Some((i, is_end)), Some(pos)) = (active, drag.pos) {
            let v = pos - c;
            let t = (v.y.atan2(v.x) + 0.25 * TAU).rem_euclid(TAU) / TAU;
            let s = &mut segments[i];
            if is_end {
                s.end = t;
            } else {
                s.start = t;
            }
            changed = drag.delta != Vec2::ZERO;
        } else if drag.dragging
            && drag.origin.is_some_and(on_cap)
            && let Some(value) = self.value.as_mut()
        {
            if drag.started {
                if drag.double_clicked {
                    changed |= value.set_once(ui.host(), value.default_normalized());
                }
            } else if drag.delta.y != 0.0 {
                let fine = if ui.input().shift { 0.1 } else { 1.0 };
                let t =
                    value.snap((value.normalized() - drag.delta.y / 300.0 * fine).clamp(0.0, 1.0));
                changed |= value.set_once(ui.host(), t);
            }
        }
        if hover.is_some() || active.is_some() {
            ui.set_cursor(MouseCursor::Hand);
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect: Rect::from_center_size(c, Vec2::splat(outer * 2.0)),
                radius: outer,
                kind: SurfaceKind::Module,
                tint: None,
            },
            pal,
        );
        let ch_w = 16.0;
        p.arc(
            c,
            track_r,
            0.0,
            TAU,
            Stroke::new(ch_w + 2.0, shade(pal.well, -0.35)),
        );
        p.arc(
            c,
            track_r + 1.0,
            0.0,
            TAU,
            Stroke::new(ch_w - 2.0, mix(pal.well, pal.highlight, 0.15)),
        );
        p.arc(c, track_r, 0.0, TAU, Stroke::new(ch_w - 3.0, pal.well));
        for (i, s) in segments.iter().enumerate() {
            let (a0, a1) = (ring_angle(s.start), ring_angle(s.end));
            let a1 = if a1 < a0 { a1 + TAU } else { a1 };
            let n = (((a1 - a0) * track_r / 3.0) as usize).max(2);
            for k in 0..n {
                let (t0, t1) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
                let col = mix(shade(s.color, -0.45), s.color, t1);
                let (b0, b1) = (a0 + (a1 - a0) * t0, a0 + (a1 - a0) * t1 + 0.004);
                if glow > 0.0 {
                    p.arc(
                        c,
                        track_r,
                        b0,
                        b1,
                        Stroke::new(ch_w + 4.0, alpha(col, 0.07 * glow)),
                    );
                }
                p.arc(c, track_r, b0, b1, Stroke::new(ch_w * 0.55, col));
            }
            for (is_end, t) in [(false, s.start), (true, s.end)] {
                let hp = c + track_r * crate::paint::angled(ring_angle(t));
                let hot = hover == Some((i, is_end)) || active == Some((i, is_end));
                theme.skin.handle(
                    &mut p,
                    &HandleLook {
                        center: hp,
                        radius: if is_end { 6.5 } else { 4.5 },
                        color: if is_end {
                            shade(s.color, 0.2)
                        } else {
                            shade(s.color, -0.35)
                        },
                        selected: hot,
                        state: Interaction {
                            hovered: hot,
                            active: active == Some((i, is_end)),
                            focused: false,
                            enabled: true,
                        },
                    },
                    pal,
                );
            }
        }
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect: Rect::from_center_size(c, Vec2::splat((cap_r + 18.0) * 2.0)),
                radius: cap_r + 18.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        let value = self.value.as_ref().map(Binding::normalized);
        let cap_hovered = drag.pos.is_some_and(on_cap) && drag.hovered;
        theme.skin.knob(
            &mut p,
            &KnobLook {
                center: c,
                radius: cap_r,
                value: value.unwrap_or(0.0),
                origin: 0.0,
                start_angle: 0.375 * TAU,
                sweep: 0.75 * TAU,
                accent: if value.is_some() {
                    self.accent.unwrap_or(pal.accent)
                } else {
                    Color32::TRANSPARENT
                },
                size: KnobSize::Large,
                style: KnobStyle::Default,
                arc: false,
                end_dots: false,
                ticks: 0,
                led_ring: false,
                mod_range: None,
                mod_live: None,
                mod_color: Color32::TRANSPARENT,
                state: Interaction {
                    hovered: cap_hovered,
                    active: drag.dragging && active.is_none(),
                    focused: false,
                    enabled: true,
                },
            },
            pal,
        );
        let mark = Stroke::new(1.0, alpha(pal.text_dim, 0.35));
        p.arc(c, cap_r * 0.72, 0.62 * TAU, 0.7 * TAU, mark);
        p.arc(c, cap_r * 0.72, 0.8 * TAU, 0.88 * TAU, mark);
        Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, drag_to, press, release};
    use crate::theme::Accent;

    #[test]
    fn the_soft_knee_curve() {
        assert_eq!(compressor_gain(-30.0, -20.0, 4.0, 0.0), -30.0);
        assert_eq!(compressor_gain(-10.0, -20.0, 4.0, 0.0), -17.5);
        // Inside the knee it's between the two lines.
        let k = compressor_gain(-20.0, -20.0, 4.0, 6.0);
        assert!(k < -20.0 && k > -20.0 - 6.0);
    }

    #[test]
    fn dragging_sets_the_threshold() {
        let mut b = Bench::new();
        let (mut thr, mut ratio) = (-20.0, 4.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(132.0));
        // The plot is 108 px for 60 dB: x = 12 + 108 * (db + 60) / 60.
        let x = |db: f32| 12.0 + 108.0 * (db + 60.0) / 60.0;
        b.frame(press(x(-20.0), 60.0), |ui| {
            CompressorCurve::values(&mut thr, &mut ratio).show(ui, rect)
        });
        b.frame(drag_to(x(-30.0), 60.0), |ui| {
            CompressorCurve::values(&mut thr, &mut ratio).show(ui, rect)
        });
        b.frame(release(x(-30.0), 60.0), |ui| {
            CompressorCurve::values(&mut thr, &mut ratio).show(ui, rect)
        });
        assert!((thr - (-30.0)).abs() < 0.01, "{thr}");
    }

    #[test]
    fn a_multiband_threshold_drags() {
        let mut b = Bench::new();
        let mut bands = [
            MbBand::new(vec![0.5; 4], 0.5, [Accent::BLUE, Accent::VIOLET]),
            MbBand::new(vec![0.5; 4], 0.5, [Accent::GREEN, Accent::ORANGE]),
        ];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(216.0, 120.0));
        // The plot runs from 16 (6 below its top) to 110: 94 px.
        let y = 110.0 - 94.0 * 0.5;
        b.frame(press(160.0, y), |ui| {
            Multiband::new(&mut bands).show(ui, rect)
        });
        b.frame(drag_to(160.0, y - 47.0), |ui| {
            Multiband::new(&mut bands).show(ui, rect)
        });
        b.frame(release(160.0, y - 47.0), |ui| {
            Multiband::new(&mut bands).show(ui, rect)
        });
        assert!((bands[1].threshold - 1.0).abs() < 1e-3);
        assert_eq!(bands[0].threshold, 0.5);
    }

    #[test]
    fn a_ring_span_end_drags_around() {
        let mut b = Bench::new();
        let mut segs = [RingSegment::new(0.0, 0.25, Accent::BLUE)];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.0));
        // The end at 0.25 is at three o'clock, on the 86 px track.
        b.frame(press(186.0, 100.0), |ui| {
            MacroRing::new(&mut segs).show(ui, rect)
        });
        b.frame(drag_to(100.0, 186.0), |ui| {
            MacroRing::new(&mut segs).show(ui, rect)
        });
        b.frame(release(100.0, 186.0), |ui| {
            MacroRing::new(&mut segs).show(ui, rect)
        });
        assert!((segs[0].end - 0.5).abs() < 1e-3);
        assert_eq!(segs[0].start, 0.0);
    }
}
