//! Editors drawn on a screen: a parametric EQ, an ADSR envelope, an XY pad
//! and an LFO display.

use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{HandleLook, Interaction, SurfaceKind, SurfaceLook};
use crate::ui::{Id, PointerDrag, Response, Ui};
use crate::value::{Binding, format_hz};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::f32::consts::TAU;

/// The handle nearest `pos` within `radius`, if any.
pub(crate) fn nearest(handles: &[Pos2], pos: Pos2, radius: f32) -> Option<usize> {
    handles
        .iter()
        .enumerate()
        .map(|(i, h)| (i, h.distance(pos)))
        .filter(|(_, d)| *d < radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Starts a drag of the handle nearest its press, and returns the handle
/// being dragged, remembered by `id` for the drag.
pub(crate) fn drag_handle(
    ui: &mut Ui<'_>,
    id: Id,
    drag: &PointerDrag,
    handles: &[Pos2],
    radius: f32,
) -> Option<usize> {
    if drag.started {
        *ui.state::<Option<usize>>(id) = drag.origin.and_then(|p| nearest(handles, p, radius));
    }
    if drag.dragging {
        *ui.state::<Option<usize>>(id)
    } else {
        None
    }
}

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

fn default_id(kind: &str, rect: Rect) -> Id {
    Id::new((kind, rect.min.x.to_bits(), rect.min.y.to_bits()))
}

fn handle_state(hovered: bool, active: bool, enabled: bool) -> Interaction {
    Interaction {
        hovered,
        active,
        focused: false,
        enabled,
    }
}

/// The kind of filter an [`EqBand`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    Bell,
    LowShelf,
    HighShelf,
    /// A 12 dB/octave high-pass.
    LowCut,
    /// A 12 dB/octave low-pass.
    HighCut,
    Notch,
}

impl FilterKind {
    /// Whether it has a gain to drag up and down.
    pub fn has_gain(self) -> bool {
        matches!(
            self,
            FilterKind::Bell | FilterKind::LowShelf | FilterKind::HighShelf
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            FilterKind::Bell => "Bell",
            FilterKind::LowShelf => "Low shelf",
            FilterKind::HighShelf => "High shelf",
            FilterKind::LowCut => "Low cut",
            FilterKind::HighCut => "High cut",
            FilterKind::Notch => "Notch",
        }
    }
}

/// One band of an [`EqEditor`].
#[derive(Clone, Debug, PartialEq)]
pub struct EqBand {
    pub kind: FilterKind,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    pub enabled: bool,
    pub color: Color32,
}

impl EqBand {
    pub fn new(kind: FilterKind, freq: f32, gain_db: f32, q: f32, color: Color32) -> Self {
        Self {
            kind,
            freq,
            gain_db,
            q,
            enabled: true,
            color,
        }
    }

    /// Its biquad's coefficients, `(b, a)`, from the RBJ cookbook.
    pub fn coefficients(&self, sample_rate: f32) -> ([f32; 3], [f32; 3]) {
        let f0 = self.freq.clamp(10.0, sample_rate * 0.49);
        let w0 = TAU * f0 / sample_rate;
        let (cw, sw) = (w0.cos(), w0.sin());
        let al = sw / (2.0 * self.q.max(0.05));
        let a = 10f32.powf(self.gain_db / 40.0);
        let sa = 2.0 * a.sqrt() * al;
        match self.kind {
            FilterKind::Bell => (
                [1.0 + al * a, -2.0 * cw, 1.0 - al * a],
                [1.0 + al / a, -2.0 * cw, 1.0 - al / a],
            ),
            FilterKind::LowShelf => (
                [
                    a * ((a + 1.0) - (a - 1.0) * cw + sa),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                    a * ((a + 1.0) - (a - 1.0) * cw - sa),
                ],
                [
                    (a + 1.0) + (a - 1.0) * cw + sa,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                    (a + 1.0) + (a - 1.0) * cw - sa,
                ],
            ),
            FilterKind::HighShelf => (
                [
                    a * ((a + 1.0) + (a - 1.0) * cw + sa),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                    a * ((a + 1.0) + (a - 1.0) * cw - sa),
                ],
                [
                    (a + 1.0) - (a - 1.0) * cw + sa,
                    2.0 * ((a - 1.0) - (a + 1.0) * cw),
                    (a + 1.0) - (a - 1.0) * cw - sa,
                ],
            ),
            FilterKind::LowCut => (
                [(1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0],
                [1.0 + al, -2.0 * cw, 1.0 - al],
            ),
            FilterKind::HighCut => (
                [(1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0],
                [1.0 + al, -2.0 * cw, 1.0 - al],
            ),
            FilterKind::Notch => ([1.0, -2.0 * cw, 1.0], [1.0 + al, -2.0 * cw, 1.0 - al]),
        }
    }

    /// Its magnitude response at `freq`, in dB.
    pub fn response_db(&self, freq: f32, sample_rate: f32) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let (b, a) = self.coefficients(sample_rate);
        let w = TAU * freq / sample_rate;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = b[0] + b[1] * c1 + b[2] * c2;
        let ni = -(b[1] * s1 + b[2] * s2);
        let dr = a[0] + a[1] * c1 + a[2] * c2;
        let di = -(a[1] * s1 + a[2] * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di))
            .max(1e-12)
            .log10()
    }
}

/// A parametric EQ: drag a band's node for its frequency and gain, scroll
/// over it for its Q, double-click it to switch it off and on.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, bands: &mut [ichos_vello::EqBand]) {
/// use ichos_vello::{EqEditor, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(640.0, 260.0));
/// EqEditor::new(bands).db_range(18.0).show(ui, rect);
/// # }
/// ```
pub struct EqEditor<'a> {
    bands: &'a mut [EqBand],
    range: (f32, f32),
    db: f32,
    sample_rate: f32,
    spectrum: Option<&'a [f32]>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for EqEditor<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EqEditor")
            .field("bands", &self.bands)
            .finish_non_exhaustive()
    }
}

impl<'a> EqEditor<'a> {
    pub fn new(bands: &'a mut [EqBand]) -> Self {
        Self {
            bands,
            range: (20.0, 20_000.0),
            db: 18.0,
            sample_rate: 48_000.0,
            spectrum: None,
            accent: None,
            id: None,
        }
    }

    /// The ± dB the vertical axis shows.
    pub fn db_range(mut self, db: f32) -> Self {
        self.db = db.max(3.0);
        self
    }

    /// The sample rate the curves are worked out at.
    pub fn sample_rate(mut self, sr: f32) -> Self {
        self.sample_rate = sr;
        self
    }

    /// A spectrum behind the curves: magnitudes 0..=1, spaced evenly in log
    /// frequency.
    pub fn spectrum(mut self, s: &'a [f32]) -> Self {
        self.spectrum = Some(s);
        self
    }

    /// The summed curve's colour.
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
        let plot = rect.shrink2(Vec2::new(14.0, 16.0));
        let (lo, hi) = self.range;
        let span = (hi / lo).ln();
        let max_db = self.db;
        let x_at = |f: f32| plot.left() + plot.width() * (f / lo).ln() / span;
        let f_at = |x: f32| lo * (span * ((x - plot.left()) / plot.width()).clamp(0.0, 1.0)).exp();
        let y_at = |db: f32| plot.center().y - plot.height() * 0.5 * (db / max_db);
        let db_at = |y: f32| -(y - plot.center().y) / (plot.height() * 0.5) * max_db;
        let node = |b: &EqBand| {
            Pos2::new(
                x_at(b.freq),
                y_at(if b.kind.has_gain() { b.gain_db } else { 0.0 }),
            )
        };

        let id = self.id.unwrap_or_else(|| default_id("eq", rect));
        let bands = self.bands;
        let handles: Vec<Pos2> = bands.iter().map(node).collect();
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let hovered = drag
            .pos
            .filter(|_| drag.hovered || drag.dragging)
            .and_then(|p| nearest(&handles, p, 14.0));
        let mut selected = *ui.state::<Option<usize>>(id.with("selected"));
        let mut changed = false;
        if drag.started {
            selected = drag.origin.and_then(|p| nearest(&handles, p, 14.0));
            if drag.double_clicked
                && let Some(b) = selected.and_then(|i| bands.get_mut(i))
            {
                b.enabled = !b.enabled;
                changed = true;
            }
        }
        let active = drag_handle(ui, id.with("drag"), &drag, &handles, 14.0);
        if let (Some(b), Some(pos)) = (active.and_then(|i| bands.get_mut(i)), drag.pos)
            && !drag.started
        {
            b.freq = f_at(pos.x).clamp(lo, hi);
            if b.kind.has_gain() {
                b.gain_db = db_at(pos.y).clamp(-max_db, max_db);
            }
            changed = true;
        }
        if drag.hovered
            && ui.input().scroll != 0.0
            && let Some(b) = hovered.or(selected).and_then(|i| bands.get_mut(i))
        {
            b.q = (b.q * (1.0 + ui.input().scroll * 0.1)).clamp(0.1, 18.0);
            changed = true;
        }
        *ui.state::<Option<usize>>(id.with("selected")) = selected;
        if hovered.is_some() || active.is_some() {
            ui.set_cursor(if active.is_some() {
                MouseCursor::HandGrabbing
            } else {
                MouseCursor::Hand
            });
        }

        screen(ui, rect, 14.0);
        let glow = theme.skin.glow();
        let mut p = ui.painter();
        p.clipped(rect.shrink(2.0), |p| {
            let font = ty.scale();
            // Labels that would run into the one before are left out.
            let mut last_right = f32::MIN;
            for f in [
                20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0,
            ] {
                let x = x_at(f);
                p.line_segment(
                    [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                    Stroke::new(1.0, pal.grid),
                );
                let label = if f >= 1000.0 {
                    format!("{}k", f / 1000.0)
                } else {
                    format!("{f}")
                };
                let w = p.text_size(&label, &font).x;
                // The last label sits inside its line, so it isn't clipped.
                let left = if f >= 20_000.0 { x - 3.0 - w } else { x + 3.0 };
                if left < last_right + 4.0 {
                    continue;
                }
                last_right = left + w;
                p.text(
                    Pos2::new(left, plot.bottom() + 2.0),
                    Align2::LEFT_TOP,
                    &label,
                    &font.color(alpha(pal.text_dim, 0.8)),
                );
            }
            let step = if max_db > 12.0 { 6.0 } else { 3.0 };
            let mut d = -max_db;
            while d <= max_db + 0.01 {
                let y = y_at(d);
                let line = if d.abs() < 0.01 {
                    alpha(pal.text_dim, 0.35)
                } else {
                    pal.grid
                };
                p.line_segment(
                    [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                    Stroke::new(1.0, line),
                );
                if d.abs() > 0.01 {
                    p.text(
                        Pos2::new(plot.left() + 2.0, y - 1.0),
                        Align2::LEFT_BOTTOM,
                        &format!("{d:+.0}"),
                        &font.color(alpha(pal.text_dim, 0.7)),
                    );
                }
                d += step;
            }
            if let Some(sp) = self.spectrum {
                let n = sp.len().max(2);
                let pts: Vec<Pos2> = sp
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        Pos2::new(
                            plot.left() + plot.width() * i as f32 / (n - 1) as f32,
                            plot.bottom() - plot.height() * 0.85 * m.clamp(0.0, 1.0),
                        )
                    })
                    .collect();
                p.fill_under(
                    &pts,
                    plot.bottom(),
                    alpha(pal.text_dim, 0.18),
                    alpha(pal.text_dim, 0.02),
                );
            }
            let xs: Vec<f32> = (0..=(plot.width() / 2.0) as usize)
                .map(|i| plot.left() + i as f32 * 2.0)
                .collect();
            let zero = y_at(0.0);
            let sr = self.sample_rate;
            for b in bands.iter().filter(|b| b.enabled) {
                let pts: Vec<Pos2> = xs
                    .iter()
                    .map(|x| {
                        Pos2::new(
                            *x,
                            y_at(
                                b.response_db(f_at(*x), sr)
                                    .clamp(-max_db * 1.2, max_db * 1.2),
                            ),
                        )
                    })
                    .collect();
                p.fill_under(&pts, zero, alpha(b.color, 0.22), alpha(b.color, 0.04));
                p.line(&pts, Stroke::new(1.0, alpha(b.color, 0.45)));
            }
            let total: Vec<Pos2> = xs
                .iter()
                .map(|x| {
                    let f = f_at(*x);
                    let db: f32 = bands.iter().map(|b| b.response_db(f, sr)).sum();
                    Pos2::new(*x, y_at(db.clamp(-max_db * 1.3, max_db * 1.3)))
                })
                .collect();
            let accent = self.accent.unwrap_or_else(|| theme.skin.screen_curve(pal));
            p.glow_curve(&total, 2.0, accent, glow);
            for (i, (b, h)) in bands.iter().zip(&handles).enumerate() {
                let color = if b.enabled {
                    b.color
                } else {
                    mix(b.color, pal.text_dim, 0.8)
                };
                theme.skin.handle(
                    p,
                    &HandleLook {
                        center: *h,
                        radius: 8.0,
                        color,
                        selected: selected == Some(i),
                        state: handle_state(hovered == Some(i), active == Some(i), b.enabled),
                    },
                    pal,
                );
                p.text(
                    *h,
                    Align2::CENTER_CENTER,
                    &(i + 1).to_string(),
                    &ty.label()
                        .size(9.0)
                        .color(if b.enabled { pal.text } else { pal.text_dim }),
                );
            }
            if let Some(b) = hovered.or(selected).and_then(|i| bands.get(i)) {
                let mut s = format!("{}  {}", b.kind.name(), format_hz(b.freq));
                if b.kind.has_gain() {
                    s += &format!("  {:+.1} dB", b.gain_db);
                }
                s += &format!("  Q {:.2}", b.q);
                if !b.enabled {
                    s += "  (off)";
                }
                p.text(
                    plot.right_top() + Vec2::new(-4.0, 2.0),
                    Align2::RIGHT_TOP,
                    &s,
                    &ty.label().color(b.color),
                );
            }
        });
        Response {
            rect,
            hovered: drag.hovered,
            dragged: active.is_some(),
            changed,
            clicked: drag.started,
        }
    }
}

/// An ADSR envelope: attack, decay and release in seconds, sustain 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adsr {
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Default for Adsr {
    fn default() -> Self {
        Self {
            attack: 0.02,
            decay: 0.3,
            sustain: 0.6,
            release: 0.5,
        }
    }
}

fn format_time(s: f32) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.2} s")
    }
}

/// An ADSR envelope to drag: its attack peak, the decay's end, the
/// sustain level and the release's end.
pub struct EnvelopeEditor<'a> {
    env: &'a mut Adsr,
    max_time: f32,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for EnvelopeEditor<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvelopeEditor")
            .field("env", &self.env)
            .finish_non_exhaustive()
    }
}

impl<'a> EnvelopeEditor<'a> {
    pub fn new(env: &'a mut Adsr) -> Self {
        Self {
            env,
            max_time: 2.0,
            accent: None,
            id: None,
        }
    }

    /// The longest each of attack, decay and release can be (2 s by
    /// default).
    pub fn max_time(mut self, s: f32) -> Self {
        self.max_time = s.max(0.01);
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
        let plot = rect
            .shrink2(Vec2::new(14.0, 18.0))
            .translate(Vec2::new(0.0, 4.0));
        let seg = plot.width() / 3.6;
        let mt = self.max_time;
        // Time runs on a square-root scale so short times get room.
        let width_of = |t: f32| seg * (t / mt).clamp(0.0, 1.0).sqrt();
        let time_of = |w: f32| mt * (w / seg).clamp(0.0, 1.0).powi(2);
        let points = |e: &Adsr| {
            let ax = plot.left() + width_of(e.attack);
            let dx = ax + width_of(e.decay);
            let sx = dx + seg * 0.6;
            let rx = sx + width_of(e.release);
            let sy = plot.bottom() - plot.height() * e.sustain;
            [
                Pos2::new(ax, plot.top()),
                Pos2::new(dx, sy),
                Pos2::new(sx, sy),
                Pos2::new(rx, plot.bottom()),
            ]
        };
        let id = self.id.unwrap_or_else(|| default_id("envelope", rect));
        let handles = points(self.env);
        let drag = ui.drag_area(id, |p| nearest(&handles, p, 12.0).is_some());
        let hovered = drag
            .pos
            .filter(|_| drag.hovered)
            .and_then(|p| nearest(&handles, p, 12.0));
        let active = drag_handle(ui, id.with("drag"), &drag, &handles, 12.0);
        let mut changed = false;
        if let (Some(i), Some(pos)) = (active, drag.pos) {
            let env = &mut *self.env;
            let before = *env;
            let sustain = ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0);
            let [a, _, s, _] = handles;
            match i {
                0 => env.attack = time_of(pos.x - plot.left()).max(0.001),
                1 => {
                    env.decay = time_of(pos.x - a.x).max(0.001);
                    env.sustain = sustain;
                }
                2 => env.sustain = sustain,
                _ => env.release = time_of(pos.x - s.x).max(0.001),
            }
            changed = *env != before;
        }
        if hovered.is_some() || active.is_some() {
            ui.set_cursor(MouseCursor::Hand);
        }

        screen(ui, rect, 12.0);
        let e = *self.env;
        let [a, d, s, r] = points(&e);
        let n = 24;
        let mut pts = Vec::with_capacity(3 * n + 2);
        for k in 0..=n {
            let t = k as f32 / n as f32;
            pts.push(Pos2::new(
                plot.left() + (a.x - plot.left()) * t,
                plot.bottom() - plot.height() * (1.0 - (1.0 - t).powi(2)),
            ));
        }
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let v = e.sustain + (1.0 - e.sustain) * (1.0 - t).powi(3);
            pts.push(Pos2::new(
                a.x + (d.x - a.x) * t,
                plot.bottom() - plot.height() * v,
            ));
        }
        pts.push(s);
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let v = e.sustain * (1.0 - t).powi(3);
            pts.push(Pos2::new(
                s.x + (r.x - s.x) * t,
                plot.bottom() - plot.height() * v,
            ));
        }
        let mut p = ui.painter();
        for x in [a.x, d.x, s.x] {
            p.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                Stroke::new(1.0, pal.grid),
            );
        }
        p.line_segment(
            [plot.left_bottom(), plot.right_bottom()],
            Stroke::new(1.0, pal.grid),
        );
        let light = mix(accent, Color32::WHITE, 0.2);
        p.fill_under_stops(
            &pts,
            plot.bottom(),
            &[(0.0, alpha(accent, 0.35)), (1.0, alpha(light, 0.35))],
            0.05,
        );
        p.glow_curve(&pts, 2.0, shade(accent, 0.2), theme.skin.glow());
        for (i, h) in [a, d, s, r].iter().enumerate() {
            theme.skin.handle(
                &mut p,
                &HandleLook {
                    center: *h,
                    radius: 6.0,
                    color: accent,
                    selected: false,
                    state: handle_state(hovered == Some(i), active == Some(i), true),
                },
                pal,
            );
        }
        // The readout, spread across the top and shrunk to fit.
        let fields = [
            ("A", format_time(e.attack)),
            ("D", format_time(e.decay)),
            ("S", format!("{:.0}%", e.sustain * 100.0)),
            ("R", format_time(e.release)),
        ];
        let mut font = ty.scale();
        let room = rect.width() - 20.0;
        let mut widths = [0.0; 4];
        for _ in 0..2 {
            for (w, (k, v)) in widths.iter_mut().zip(&fields) {
                *w = p.text_size(k, &font).x + 4.0 + p.text_size(v, &font).x;
            }
            let need = widths.iter().sum::<f32>() + 18.0;
            if need <= room {
                break;
            }
            font = font.size(font.size * (room / need).max(0.6));
        }
        let gap = ((room - widths.iter().sum::<f32>()) / 3.0).max(4.0);
        let (y, mut x) = (rect.top() + 4.0, rect.left() + 10.0);
        for ((k, v), w) in fields.iter().zip(widths) {
            let kr = p.text(Pos2::new(x, y), Align2::LEFT_TOP, k, &font.color(accent));
            p.text(
                Pos2::new(kr.right() + 4.0, y),
                Align2::LEFT_TOP,
                v,
                &font.color(pal.text_dim),
            );
            x += w + gap;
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

/// A two-dimensional controller: press or drag anywhere on it. Each axis is
/// a parameter or a number of your own.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, x: &ichos_params::FloatParam, y: &ichos_params::FloatParam) {
/// use ichos_vello::{Pos2, Rect, Vec2, XyPad};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::splat(200.0));
/// XyPad::new(x, y).labels("CUTOFF", "RES").show(ui, rect);
/// # }
/// ```
pub struct XyPad<'a> {
    x: Binding<'a>,
    y: Binding<'a>,
    labels: Option<(String, String)>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for XyPad<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XyPad")
            .field("x", &self.x)
            .field("y", &self.y)
            .finish_non_exhaustive()
    }
}

impl<'a> XyPad<'a> {
    pub fn new(x: impl Into<Binding<'a>>, y: impl Into<Binding<'a>>) -> Self {
        Self {
            x: x.into(),
            y: y.into(),
            labels: None,
            accent: None,
            id: None,
        }
    }

    /// Two numbers of your own, each 0..=1.
    pub fn values(x: &'a mut f32, y: &'a mut f32) -> Self {
        Self::new(Binding::value(x, 0.0..=1.0), Binding::value(y, 0.0..=1.0))
    }

    /// The axes' captions.
    pub fn labels(mut self, x: impl Into<String>, y: impl Into<String>) -> Self {
        self.labels = Some((x.into(), y.into()));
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
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let accent = self.accent.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let plot = rect.shrink(14.0);
        let id = self.id.unwrap_or_else(|| match self.x.param() {
            Some(p) => Id::param(p).with("xy"),
            None => default_id("xy", rect),
        });
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut changed = false;
        if drag.started {
            self.x.begin(ui.host());
            self.y.begin(ui.host());
        }
        if drag.dragging
            && let Some(pos) = drag.pos
        {
            let tx = self
                .x
                .snap(((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0));
            let ty = self
                .y
                .snap(((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0));
            changed |= self.x.set(ui.host(), tx);
            changed |= self.y.set(ui.host(), ty);
        }
        if drag.stopped {
            self.x.end(ui.host());
            self.y.end(ui.host());
        }
        if drag.hovered || drag.dragging {
            ui.set_cursor(MouseCursor::Crosshair);
        }
        let (vx, vy) = (self.x.normalized(), self.y.normalized());

        screen(ui, rect, 14.0);
        let mut p = ui.painter();
        for i in 1..4 {
            let t = i as f32 / 4.0;
            let x = plot.left() + plot.width() * t;
            let y = plot.top() + plot.height() * t;
            p.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                Stroke::new(1.0, pal.grid),
            );
            p.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                Stroke::new(1.0, pal.grid),
            );
        }
        let c = Pos2::new(
            plot.left() + plot.width() * vx,
            plot.bottom() - plot.height() * vy,
        );
        let cross = Stroke::new(1.0, alpha(accent, 0.5));
        p.line_segment(
            [Pos2::new(c.x, plot.top()), Pos2::new(c.x, plot.bottom())],
            cross,
        );
        p.line_segment(
            [Pos2::new(plot.left(), c.y), Pos2::new(plot.right(), c.y)],
            cross,
        );
        let glow = theme.skin.glow();
        if glow > 0.0 {
            p.soft_circle(c, 30.0, alpha(accent, 0.12 * glow), 40.0);
        }
        theme.skin.handle(
            &mut p,
            &HandleLook {
                center: c,
                radius: 9.0,
                color: accent,
                selected: drag.dragging,
                state: handle_state(drag.hovered, drag.dragging, true),
            },
            pal,
        );
        if let Some((lx, ly)) = &self.labels {
            let font = ty.scale().color(pal.text_dim);
            p.text(
                Pos2::new(plot.right(), plot.bottom() + 2.0),
                Align2::RIGHT_TOP,
                &format!("{lx} {}", self.x.text()),
                &font,
            );
            p.text(
                Pos2::new(plot.left(), plot.top() - 2.0),
                Align2::LEFT_BOTTOM,
                &format!("{ly} {}", self.y.text()),
                &font,
            );
        }
        Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

/// An LFO's waveform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    Sine,
    Triangle,
    Saw,
    Ramp,
    Square,
    SampleHold,
}

impl LfoShape {
    pub const ALL: [LfoShape; 6] = [
        LfoShape::Sine,
        LfoShape::Triangle,
        LfoShape::Saw,
        LfoShape::Ramp,
        LfoShape::Square,
        LfoShape::SampleHold,
    ];

    /// Its output, -1..=1, at `phase` in cycles (the fractional part
    /// counts).
    pub fn eval(self, phase: f32) -> f32 {
        let t = phase.rem_euclid(1.0);
        match self {
            LfoShape::Sine => (t * TAU).sin(),
            LfoShape::Triangle => {
                if t < 0.25 {
                    4.0 * t
                } else if t < 0.75 {
                    2.0 - 4.0 * t
                } else {
                    4.0 * t - 4.0
                }
            }
            LfoShape::Saw => 1.0 - 2.0 * t,
            LfoShape::Ramp => 2.0 * t - 1.0,
            LfoShape::Square => {
                if t < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::SampleHold => {
                let k = (phase * 8.0).floor();
                ((k * 12.9898).sin() * 43758.547).rem_euclid(1.0) * 2.0 - 1.0
            }
        }
    }
}

/// A live LFO display: its waveform, with a dot riding at its phase.
#[derive(Debug, Clone, Copy)]
pub struct LfoDisplay {
    shape: LfoShape,
    phase: f32,
    amount: f32,
    cycles: f32,
    accent: Option<Color32>,
}

impl LfoDisplay {
    pub fn new(shape: LfoShape, phase: f32) -> Self {
        Self {
            shape,
            phase,
            amount: 1.0,
            cycles: 2.0,
            accent: None,
        }
    }

    /// Its depth, 0..=1, scaling the drawn amplitude.
    pub fn amount(mut self, a: f32) -> Self {
        self.amount = a;
        self
    }

    /// How many cycles show (2 by default).
    pub fn cycles(mut self, c: f32) -> Self {
        self.cycles = c.max(0.25);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Draws it in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let accent = self.accent.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let glow = theme.skin.glow();
        screen(ui, rect, 12.0);
        let mut p = ui.painter();
        let plot = rect.shrink2(Vec2::new(12.0, 14.0));
        let cy = plot.center().y;
        let amp = plot.height() * 0.5 * self.amount.clamp(0.0, 1.0);
        p.line_segment(
            [Pos2::new(plot.left(), cy), Pos2::new(plot.right(), cy)],
            Stroke::new(1.0, pal.grid),
        );
        let n = (plot.width() / 1.5) as usize;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                Pos2::new(
                    plot.left() + plot.width() * t,
                    cy - amp * self.shape.eval(t * self.cycles),
                )
            })
            .collect();
        p.fill_under(&pts, cy, alpha(accent, 0.25), alpha(accent, 0.02));
        p.glow_curve(&pts, 2.0, shade(accent, 0.2), glow);
        let ph = self.phase.rem_euclid(1.0);
        let x = plot.left() + plot.width() * ph / self.cycles;
        let dot = Pos2::new(x, cy - amp * self.shape.eval(ph));
        p.line_segment(
            [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
            Stroke::new(1.0, alpha(accent, 0.35)),
        );
        p.soft_circle(dot, 6.0, alpha(accent, 0.5 * glow), 10.0);
        p.circle_filled(dot, 4.0, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, drag_to, press, release};
    use crate::theme::Accent;

    #[test]
    fn a_bells_peak_is_its_gain() {
        let b = EqBand::new(FilterKind::Bell, 1000.0, 6.0, 1.0, Accent::BLUE);
        assert!((b.response_db(1000.0, 48_000.0) - 6.0).abs() < 0.01);
        assert!(b.response_db(50.0, 48_000.0).abs() < 0.2);
        let cut = EqBand::new(FilterKind::LowCut, 1000.0, 0.0, 0.707, Accent::BLUE);
        assert!(cut.response_db(100.0, 48_000.0) < -30.0);
    }

    #[test]
    fn an_eq_node_drags_and_double_click_bypasses_it() {
        let mut b = Bench::new();
        let mut bands = [EqBand::new(
            FilterKind::Bell,
            1000.0,
            0.0,
            1.0,
            Accent::BLUE,
        )];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0));
        let plot = rect.shrink2(Vec2::new(14.0, 16.0));
        let x = plot.left() + plot.width() * (1000.0f32 / 20.0).ln() / 1000f32.ln();
        let y = plot.center().y;
        b.frame(press(x, y), |ui| EqEditor::new(&mut bands).show(ui, rect));
        b.frame(drag_to(x, y - plot.height() / 4.0), |ui| {
            EqEditor::new(&mut bands).show(ui, rect)
        });
        b.frame(release(x, y - plot.height() / 4.0), |ui| {
            EqEditor::new(&mut bands).show(ui, rect)
        });
        assert!(
            (bands[0].gain_db - 9.0).abs() < 0.01,
            "{}",
            bands[0].gain_db
        );
        let y = y - plot.height() / 4.0;
        let double = Input {
            double_clicked: true,
            ..press(x, y)
        };
        b.frame(double, |ui| EqEditor::new(&mut bands).show(ui, rect));
        assert!(!bands[0].enabled);
    }

    #[test]
    fn an_xy_pad_sets_both_parameters_in_one_gesture() {
        let mut b = Bench::new();
        let x = crate::testing::bipolar("x");
        let y = crate::testing::bipolar("y");
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(128.0));
        b.frame(press(14.0, 114.0), |ui| XyPad::new(&x, &y).show(ui, rect));
        b.frame(release(114.0, 14.0), |ui| XyPad::new(&x, &y).show(ui, rect));
        assert_eq!(
            b.host.take(),
            [
                "begin",
                "begin",
                "set 0.000",
                "set 0.000",
                "set 1.000",
                "set 1.000",
                "end",
                "end"
            ]
        );
    }

    #[test]
    fn the_sustain_handle_drags_the_level() {
        let mut b = Bench::new();
        let mut env = Adsr::default();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(388.0, 160.0));
        let plot = rect
            .shrink2(Vec2::new(14.0, 18.0))
            .translate(Vec2::new(0.0, 4.0));
        let seg = plot.width() / 3.6;
        let w = |t: f32| seg * (t / 2.0).sqrt();
        let sx = plot.left() + w(env.attack) + w(env.decay) + seg * 0.6;
        let sy = plot.bottom() - plot.height() * env.sustain;
        b.frame(press(sx, sy), |ui| {
            EnvelopeEditor::new(&mut env).show(ui, rect)
        });
        b.frame(drag_to(sx, plot.top()), |ui| {
            EnvelopeEditor::new(&mut env).show(ui, rect)
        });
        assert_eq!(env.sustain, 1.0);
    }

    #[test]
    fn lfo_shapes() {
        assert!(LfoShape::Sine.eval(0.25) > 0.999);
        assert_eq!(LfoShape::Square.eval(0.75), -1.0);
        assert_eq!(LfoShape::Triangle.eval(0.5), 0.0);
        let s = LfoShape::SampleHold.eval(0.3);
        assert!((-1.0..=1.0).contains(&s));
    }
}
