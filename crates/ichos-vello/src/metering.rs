//! Metering: a stereo level meter with a gain fader, an analogue VU meter,
//! a correlation meter, a goniometer and a tuner.

use crate::drag::{Axis, Place, drag_value};
use crate::paint::{Stroke, alpha, mix, shade};
use crate::rail::LabelSide;
use crate::skin::{
    DisplayLook, Interaction, MeterLook, Orientation, PadKind, PadLook, SurfaceKind, SurfaceLook,
    VuLook,
};
use crate::theme::Accent;
use crate::ui::{Id, Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::FRAC_1_SQRT_2;
use std::ops::RangeInclusive;

/// A stereo level meter with a gain fader running between its bars, a dB
/// scale and a value tag: the "in / out" columns of a channel. The gain is
/// a parameter or a number of your own in dB; drag the tag (or anywhere on
/// it) up and down, double-click to reset.
///
/// The meters and scale span `range` dB. A number of your own uses the same
/// range; a parameter sits at its normalised position, so give it the same
/// range for its tag to line up with the scale.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut gain: f32, levels: [f32; 2]) {
/// use ichos_vello::{Binding, LevelFader, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(90.0, 340.0));
/// LevelFader::new(Binding::value(&mut gain, -56.0..=0.0), -56.0..=0.0)
///     .levels(levels[0], levels[1])
///     .label("IN")
///     .show(ui, rect);
/// # }
/// ```
pub struct LevelFader<'a> {
    gain: Binding<'a>,
    range: RangeInclusive<f32>,
    levels_db: [f32; 2],
    scale_side: LabelSide,
    label: Option<String>,
    marks: Vec<f32>,
    stops: Option<[(f32, Color32); 3]>,
}

impl std::fmt::Debug for LevelFader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LevelFader")
            .field("gain", &self.gain)
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

impl<'a> LevelFader<'a> {
    /// `gain` in dB, on a scale of `range` dB (`-56.0..=0.0`, say).
    pub fn new(gain: impl Into<Binding<'a>>, range: RangeInclusive<f32>) -> Self {
        let (lo, hi) = (*range.start(), *range.end());
        let step = if hi - lo > 40.0 { 8.0 } else { 6.0 };
        let marks = (0..)
            .map(|i| hi - step * i as f32)
            .take_while(|m| *m >= lo - 0.01)
            .collect();
        let mut gain = gain.into();
        if let Some(r) = gain.range_mut()
            && r.default.is_none()
        {
            r.default = Some(0.0f32.clamp(lo, hi));
        }
        Self {
            gain,
            range,
            levels_db: [lo, lo],
            scale_side: LabelSide::Right,
            label: None,
            marks,
            stops: None,
        }
    }

    /// The left and right levels now, in dB.
    pub fn levels(mut self, l: f32, r: f32) -> Self {
        self.levels_db = [l, r];
        self
    }

    /// Which side of the bars the scale goes.
    pub fn scale_side(mut self, side: LabelSide) -> Self {
        self.scale_side = side;
        self
    }

    /// A caption under it.
    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    /// The dB values to print on the scale.
    pub fn marks(mut self, m: &[f32]) -> Self {
        self.marks = m.to_vec();
        self
    }

    /// The meters' gradient, bottom to top.
    pub fn colors(mut self, stops: [(f32, Color32); 3]) -> Self {
        self.stops = Some(stops);
        self
    }

    /// The width it wants.
    pub const WIDTH: f32 = 16.0 * 2.0 + 14.0 + 40.0 + 16.0;

    /// Handles the mouse and draws it in `rect` (best [`WIDTH`](Self::WIDTH)
    /// wide).
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let (bar_w, gap, scale_w) = (16.0, 14.0, 40.0);
        let label_h = if self.label.is_some() {
            ty.label_size * 1.4 + 14.0
        } else {
            0.0
        };
        let scale_left = self.scale_side == LabelSide::Left;
        let bars_left = if scale_left {
            rect.left() + scale_w
        } else {
            rect.left() + 8.0
        };
        let col = Rect::from_min_size(
            Pos2::new(bars_left, rect.top() + 10.0),
            Vec2::new(
                bar_w * 2.0 + gap,
                (rect.height() - label_h - 20.0).max(20.0),
            ),
        );
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let norm = |db: f32| ((db - lo) / (hi - lo)).clamp(0.0, 1.0);
        let y_at = |t: f32| col.bottom() - col.height() * t;

        let id = match self.gain.param() {
            Some(p) => Id::param(p),
            None => Id::new(("level_fader", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        let hit = Rect::from_min_max(
            col.min - Vec2::new(10.0, 14.0),
            col.max + Vec2::new(10.0, 14.0),
        );
        let act = drag_value(
            ui,
            &mut self.gain,
            id,
            |p| hit.contains(p),
            Axis::Vertical,
            col.height(),
            Place::new(col, self.label.as_deref()),
        );
        let t = self.gain.normalized();
        let text = match self.gain.param() {
            Some(_) => crate::value_text(self.gain.param().expect("a parameter")),
            None => {
                let g = lo + (hi - lo) * t;
                if g.abs() < 0.05 {
                    "0 dB".to_owned()
                } else {
                    format!("{g:.1} dB")
                }
            }
        };

        let mut p = ui.painter();
        let stops = self
            .stops
            .or_else(|| theme.skin.meter_stops(pal))
            .unwrap_or([
                (0.0, shade(pal.accent, -0.2)),
                (0.8, pal.accent),
                (1.0, shade(pal.accent, 0.3)),
            ]);
        for (i, db) in self.levels_db.iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(col.left() + i as f32 * (bar_w + gap), col.top()),
                Vec2::new(bar_w, col.height()),
            );
            theme.skin.meter(
                &mut p,
                &MeterLook {
                    rect: r,
                    orientation: Orientation::Vertical,
                    level: norm(*db),
                    peak: None,
                    stops,
                    segments: Some((col.height() / 3.5) as u16),
                    inverted: false,
                },
                pal,
            );
        }
        // The fader's rod, between the bars.
        let rod_x = col.left() + bar_w + gap * 0.5;
        let (rod_top, rod_bottom) = (col.top() - 6.0, col.bottom() + 6.0);
        p.line_segment(
            [Pos2::new(rod_x, rod_top), Pos2::new(rod_x, rod_bottom)],
            Stroke::new(4.0, shade(pal.well, -0.3)),
        );
        p.line_segment(
            [
                Pos2::new(rod_x + 0.5, rod_top),
                Pos2::new(rod_x + 0.5, rod_bottom),
            ],
            Stroke::new(1.0, alpha(pal.highlight, 0.5)),
        );
        let scale_font =
            ty.label()
                .size(ty.label_size * 1.1)
                .color(mix(pal.text_dim, pal.text, 0.5));
        for m in &self.marks {
            let y = y_at(norm(*m));
            let txt = if *m > 0.0 {
                format!("+{m:.0}")
            } else {
                format!("{:.0}", m.abs())
            };
            if scale_left {
                p.text(
                    Pos2::new(col.left() - 8.0, y),
                    Align2::RIGHT_CENTER,
                    &format!("{txt} -"),
                    &scale_font,
                );
            } else {
                p.text(
                    Pos2::new(col.right() + 10.0, y),
                    Align2::LEFT_CENTER,
                    &format!("- {txt}"),
                    &scale_font,
                );
            }
        }
        // The value tag, which is the fader's thumb.
        let tag = Rect::from_center_size(
            Pos2::new(rod_x, y_at(t)),
            Vec2::new(bar_w * 2.0 + gap + 18.0, 26.0),
        );
        theme.skin.pad(
            &mut p,
            &PadLook {
                rect: tag,
                radius: 4.0,
                on: false,
                level: 0.0,
                accent: pal.accent,
                kind: PadKind::Chip,
                state: Interaction {
                    hovered: act.hovered,
                    active: act.dragged,
                    focused: false,
                    enabled: true,
                },
            },
            pal,
        );
        p.text(
            tag.center(),
            Align2::CENTER_CENTER,
            &text,
            &ty.label().size(ty.label_size * 1.2).color(pal.text),
        );
        if let Some(l) = &self.label {
            p.engraved_text(
                Pos2::new(col.center().x, rect.bottom()),
                Align2::CENTER_BOTTOM,
                l,
                &ty.label().size(ty.label_size * 1.6).color(pal.text),
            );
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.gain.param() {
            crate::overlay::param_popup(ui, param, id, hit, None);
        }
        Response {
            rect,
            hovered: act.hovered,
            dragged: act.dragged,
            changed: act.changed,
            clicked: act.clicked,
        }
    }
}

/// Classic VU ballistics: about 300 ms to settle. Feed it the level in dB
/// each frame, with the time since the last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VuBallistics {
    pub value_db: f32,
}

impl Default for VuBallistics {
    fn default() -> Self {
        Self { value_db: -60.0 }
    }
}

impl VuBallistics {
    /// Moves towards `input_db` over `dt` seconds; returns where it is.
    pub fn update(&mut self, input_db: f32, dt: f32) -> f32 {
        let a = 1.0 - (-dt / 0.065).exp();
        let cur = 10f32.powf(self.value_db / 20.0);
        let target = 10f32.powf(input_db / 20.0);
        self.value_db = 20.0 * (cur + (target - cur) * a).max(1e-6).log10();
        self.value_db
    }
}

/// An analogue VU meter: a needle on a backlit face, and a peak lamp.
#[derive(Debug, Clone)]
pub struct VuMeter {
    db: f32,
    peak: bool,
    tint: Option<Color32>,
    label: String,
}

/// Where `db` VU sits along the scale.
fn vu_position(db: f32) -> f32 {
    let lin = |d: f32| 10f32.powf(d / 20.0);
    ((lin(db.clamp(-22.0, 3.5)) - lin(-20.0)) / (lin(3.0) - lin(-20.0))).clamp(-0.03, 1.03)
}

impl VuMeter {
    /// `db` in VU (0 VU is the reference level). [`VuBallistics`] moves it
    /// as a real needle moves.
    pub fn new(db: f32) -> Self {
        Self {
            db,
            peak: false,
            tint: None,
            label: "VU".into(),
        }
    }

    /// Lights the peak lamp.
    pub fn peak(mut self, on: bool) -> Self {
        self.peak = on;
        self
    }

    /// The backlight's colour: warm amber by default.
    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = l.into();
        self
    }

    /// Draws it in `rect` (about 220 × 130 suits it).
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let marks: Vec<(f32, &str)> = [
            (-20.0, "20"),
            (-10.0, "10"),
            (-7.0, "7"),
            (-5.0, "5"),
            (-3.0, "3"),
            (-2.0, ""),
            (-1.0, ""),
            (0.0, "0"),
            (1.0, ""),
            (2.0, ""),
            (3.0, "+3"),
        ]
        .iter()
        .map(|(db, l)| (vu_position(*db), *l))
        .collect();
        let look = VuLook {
            rect,
            needle: vu_position(self.db),
            zero: vu_position(0.0),
            marks: &marks,
            label: &self.label,
            tint: self.tint.unwrap_or(Color32::from_rgb(255, 196, 120)),
            peak: self.peak,
            scale_font: theme.typography.scale(),
            label_font: theme.typography.heading(0.8),
        };
        theme
            .skin
            .vu_meter(&mut ui.painter(), &look, &theme.palette);
    }
}

/// A stereo phase-correlation meter, from -1 (out of phase) to +1 (mono).
#[derive(Debug, Clone, Copy)]
pub struct CorrelationMeter {
    value: f32,
}

impl CorrelationMeter {
    pub fn new(value: f32) -> Self {
        Self { value }
    }

    /// Draws it across `rect` (40 px tall suits it).
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let mut p = ui.painter();
        let bar = Rect::from_min_size(
            rect.min + Vec2::new(0.0, 4.0),
            Vec2::new(rect.width(), 16.0),
        );
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect: bar,
                radius: 8.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        let x_at =
            |v: f32| bar.left() + 8.0 + (bar.width() - 16.0) * (v.clamp(-1.0, 1.0) + 1.0) * 0.5;
        let (cx, y) = (x_at(0.0), bar.center().y);
        let v = self.value.clamp(-1.0, 1.0);
        let c = if v >= 0.0 { Accent::GREEN } else { Accent::RED };
        p.glow_line(
            Pos2::new(cx, y),
            Pos2::new(x_at(v), y),
            4.0,
            c,
            theme.skin.glow(),
        );
        p.line_segment(
            [
                Pos2::new(cx, bar.top() + 3.0),
                Pos2::new(cx, bar.bottom() - 3.0),
            ],
            Stroke::new(1.0, pal.text_dim),
        );
        let font = theme.typography.scale().color(pal.text_dim);
        for (v, l) in [(-1.0, "-1"), (0.0, "0"), (1.0, "+1")] {
            p.text(
                Pos2::new(x_at(v), rect.bottom()),
                Align2::CENTER_BOTTOM,
                l,
                &font,
            );
        }
    }
}

/// A stereo vectorscope (goniometer): recent (left, right) sample pairs,
/// mid up and side across.
#[derive(Debug, Clone, Copy)]
pub struct Goniometer<'a> {
    samples: &'a [(f32, f32)],
    tint: Option<Color32>,
}

impl<'a> Goniometer<'a> {
    pub fn new(samples: &'a [(f32, f32)]) -> Self {
        Self {
            samples,
            tint: None,
        }
    }

    /// The trace's colour: green by default.
    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    /// Draws it in the largest square that fits in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let tint = self.tint.unwrap_or(Accent::GREEN);
        let size = rect.width().min(rect.height());
        let rect = Rect::from_center_size(rect.center(), Vec2::splat(size));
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
        let c = rect.center();
        let r = size * 0.42;
        let grid = Stroke::new(1.0, pal.grid);
        let d = r * FRAC_1_SQRT_2;
        for [a, b] in [
            [c - Vec2::new(0.0, r), c + Vec2::new(0.0, r)],
            [c - Vec2::new(r, 0.0), c + Vec2::new(r, 0.0)],
            [c + Vec2::new(-d, -d), c + Vec2::new(d, d)],
            [c + Vec2::new(d, -d), c + Vec2::new(-d, d)],
        ] {
            p.line_segment([a, b], grid);
        }
        p.closed_line(
            &[
                c - Vec2::new(0.0, r),
                c + Vec2::new(r, 0.0),
                c + Vec2::new(0.0, r),
                c - Vec2::new(r, 0.0),
            ],
            Stroke::new(1.0, alpha(pal.text_dim, 0.4)),
        );
        let font = theme.typography.scale().color(pal.text_dim);
        p.text(
            c + Vec2::new(-d - 4.0, -d - 4.0),
            Align2::RIGHT_BOTTOM,
            "L",
            &font,
        );
        p.text(
            c + Vec2::new(d + 4.0, -d - 4.0),
            Align2::LEFT_BOTTOM,
            "R",
            &font,
        );
        p.text(
            c - Vec2::new(0.0, r + 2.0),
            Align2::CENTER_BOTTOM,
            "M",
            &font,
        );
        p.text(c + Vec2::new(r + 4.0, 0.0), Align2::LEFT_CENTER, "S", &font);
        let glow = theme.skin.glow();
        p.clipped(rect.shrink(4.0), |p| {
            for (l, rr) in self.samples {
                let m = (l + rr) * FRAC_1_SQRT_2;
                let s = (rr - l) * FRAC_1_SQRT_2;
                let pt = c + Vec2::new(s, -m) * r;
                if glow > 0.0 {
                    p.circle_filled(pt, 2.5, alpha(tint, 0.06 * glow));
                }
                p.circle_filled(pt, 1.0, alpha(shade(tint, 0.3), 0.55));
            }
        });
    }
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
];

/// A MIDI note's name and octave: 60 is "C4".
pub fn note_name(midi: i32) -> String {
    format!(
        "{}{}",
        NOTE_NAMES[midi.rem_euclid(12) as usize].replace('♯', "#"),
        midi.div_euclid(12) - 1
    )
}

/// A chromatic tuner's readout: the note's name and a ±50 cent strip,
/// green when in tune.
#[derive(Debug, Clone, Copy)]
pub struct Tuner {
    freq: Option<f32>,
    a4: f32,
}

impl Tuner {
    /// The detected frequency in Hz, or `None` without a signal.
    pub fn new(freq: Option<f32>) -> Self {
        Self { freq, a4: 440.0 }
    }

    /// The reference pitch of A4 (440 Hz by default).
    pub fn reference(mut self, a4: f32) -> Self {
        self.a4 = a4;
        self
    }

    /// The note and how far off it is in cents, if there's a signal.
    pub fn reading(&self) -> Option<(&'static str, f32)> {
        let f = self.freq.filter(|f| *f > 10.0)?;
        let m = 69.0 + 12.0 * (f / self.a4).log2();
        let n = m.round();
        Some((
            NOTE_NAMES[(n as i32).rem_euclid(12) as usize],
            (m - n) * 100.0,
        ))
    }

    /// Draws it in `rect` (about 300 × 120 suits it).
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let reading = self.reading();
        let cents = reading.map(|r| r.1);
        let in_tune = cents.is_some_and(|c| c.abs() < 3.0);
        let tint = if in_tune {
            Accent::GREEN
        } else if cents.is_some() {
            Accent::ORANGE
        } else {
            pal.text_dim
        };
        let mut p = ui.painter();
        theme.skin.display(
            &mut p,
            &DisplayLook {
                rect,
                radius: 12.0,
                tint,
                lit: cents.is_some(),
                state: Interaction::idle(),
            },
            pal,
        );
        let lit = mix(tint, Color32::WHITE, 0.3);
        p.text(
            Pos2::new(rect.center().x, rect.top() + rect.height() * 0.36),
            Align2::CENTER_CENTER,
            reading.map_or("–", |r| r.0),
            &ty.value(rect.height() * 0.4).color(lit),
        );
        let strip = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.bottom() - 28.0),
            Vec2::new(rect.width() - 40.0, 14.0),
        );
        let n = 21;
        for i in 0..n {
            let t = i as f32 / (n - 1) as f32;
            let x = strip.left() + strip.width() * t;
            let at = (t - 0.5) * 100.0;
            let on = cents.is_some_and(|c| (c - at).abs() <= 2.5 || (at.abs() < 0.1 && in_tune));
            let h = if i == n / 2 {
                strip.height()
            } else {
                strip.height() * 0.6
            };
            if on {
                p.soft_circle(Pos2::new(x, strip.center().y), 6.0, alpha(tint, 0.35), 8.0);
            }
            p.line_segment(
                [
                    Pos2::new(x, strip.center().y - h * 0.5),
                    Pos2::new(x, strip.center().y + h * 0.5),
                ],
                Stroke::new(
                    if on { 3.0 } else { 1.5 },
                    if on { lit } else { alpha(pal.text_dim, 0.35) },
                ),
            );
        }
        let font = ty.scale();
        if let Some(c) = cents {
            p.text(
                Pos2::new(rect.right() - 14.0, rect.top() + 12.0),
                Align2::RIGHT_TOP,
                &format!("{c:+.0} ct"),
                &font.color(lit),
            );
        }
        if let Some(f) = self.freq {
            p.text(
                Pos2::new(rect.left() + 14.0, rect.top() + 12.0),
                Align2::LEFT_TOP,
                &format!("{f:.1} Hz"),
                &font.color(alpha(lit, 0.7)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn note_names_and_tuner_readings() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(69), "A4");
        assert_eq!(note_name(61), "C#4");
        let (note, cents) = Tuner::new(Some(440.0)).reading().unwrap();
        assert_eq!(note, "A");
        assert!(cents.abs() < 1e-3);
        let (_, cents) = Tuner::new(Some(445.0)).reading().unwrap();
        assert!((cents - 19.56).abs() < 0.1);
        assert!(Tuner::new(None).reading().is_none());
    }

    #[test]
    fn ballistics_settle_in_about_300_ms() {
        let mut vu = VuBallistics::default();
        for _ in 0..30 {
            vu.update(0.0, 0.01);
        }
        assert!(vu.value_db > -0.1 && vu.value_db <= 0.0);
    }

    #[test]
    fn the_fader_drags_its_gain_and_resets_to_zero() {
        let mut b = Bench::new();
        let mut gain = -24.0;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(LevelFader::WIDTH, 200.0));
        let draw = |ui: &mut Ui<'_>, g: &mut f32| {
            LevelFader::new(Binding::value(g, -48.0..=0.0), -48.0..=0.0).show(ui, rect)
        };
        // The column runs from 10 to 190: 180 px for 48 dB.
        b.frame(press(30.0, 100.0), |ui| draw(ui, &mut gain));
        b.frame(drag_to(30.0, 70.0), |ui| draw(ui, &mut gain));
        b.frame(release(30.0, 70.0), |ui| draw(ui, &mut gain));
        assert!((gain - (-16.0)).abs() < 0.01, "{gain}");
        let double = crate::input::Input {
            double_clicked: true,
            ..press(30.0, 100.0)
        };
        b.frame(double, |ui| draw(ui, &mut gain));
        assert_eq!(gain, 0.0);
    }
}
