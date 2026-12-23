//! A spectrum analyser screen with draggable bell bands.

use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{SurfaceKind, SurfaceLook};
use crate::ui::{Id, Response, Ui};
use crate::value::format_hz;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// A bell-shaped band drawn, and edited, on an [`Analyzer`].
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// Its centre frequency in Hz.
    pub freq: f32,
    /// Its height, 0..=1 of the plot.
    pub gain: f32,
    /// Its width: a standard deviation in octaves.
    pub width: f32,
    /// Its colours, from its low side to its high side.
    pub colors: [Color32; 2],
    pub enabled: bool,
}

impl Band {
    pub fn new(freq: f32, gain: f32, width: f32, colors: [Color32; 2]) -> Self {
        Self {
            freq,
            gain,
            width,
            colors,
            enabled: true,
        }
    }

    /// The bell's height at `f` Hz.
    pub fn height_at(&self, f: f32) -> f32 {
        let oct = (f / self.freq).log2() / self.width.max(0.05);
        self.gain * (-0.5 * oct * oct).exp()
    }
}

/// A spectrum analyser screen: a log-frequency grid, a live spectrum, and
/// bands to drag (by their peaks, for frequency and height) and scroll
/// over (for width).
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, spectrum: &[f32], bands: &mut [ichos_vello::Band]) {
/// use ichos_vello::{Analyzer, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(640.0, 220.0));
/// Analyzer::new().spectrum(spectrum).bands(bands).title("SPECTRA").show(ui, rect);
/// # }
/// ```
pub struct Analyzer<'a> {
    range: (f32, f32),
    grid: Vec<f32>,
    spectrum: Option<&'a [f32]>,
    bands: Option<&'a mut [Band]>,
    title: Option<String>,
    radius: f32,
    id: Option<Id>,
}

impl std::fmt::Debug for Analyzer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Analyzer")
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

impl Default for Analyzer<'_> {
    fn default() -> Self {
        Self::new()
    }
}

/// How close, in pixels, the pointer must be to a band's peak to take it.
const GRAB: f32 = 40.0;

fn label_hz(f: f32) -> String {
    if f >= 1000.0 {
        let k = f / 1000.0;
        if k.fract() == 0.0 {
            format!("{k:.0}k")
        } else {
            format!("{k:.1}k")
        }
    } else {
        format!("{f:.0}")
    }
}

impl<'a> Analyzer<'a> {
    pub fn new() -> Self {
        Self {
            range: (20.0, 20_000.0),
            grid: vec![
                20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0,
            ],
            spectrum: None,
            bands: None,
            title: None,
            radius: 22.0,
            id: None,
        }
    }

    /// The x axis's frequency span (on a log scale).
    pub fn freq_range(mut self, lo: f32, hi: f32) -> Self {
        self.range = (lo.max(1.0), hi.max(lo + 1.0));
        self
    }

    /// The frequencies to draw grid lines and labels at.
    pub fn grid(mut self, freqs: &[f32]) -> Self {
        self.grid = freqs.to_vec();
        self
    }

    /// Magnitudes, 0..=1, spaced evenly in log frequency across the range.
    pub fn spectrum(mut self, mags: &'a [f32]) -> Self {
        self.spectrum = Some(mags);
        self
    }

    pub fn bands(mut self, bands: &'a mut [Band]) -> Self {
        self.bands = Some(bands);
        self
    }

    /// A watermark across the top of the screen.
    pub fn title(mut self, t: impl Into<String>) -> Self {
        self.title = Some(t.into());
        self
    }

    /// The screen's corner radius.
    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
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
        let plot = rect.shrink(2.0);
        let r = (self.radius - 2.0).max(0.0);
        let (lo, hi) = self.range;
        let span = (hi / lo).ln();
        let x_at = |f: f32| plot.left() + plot.width() * ((f / lo).ln() / span);
        let f_at = |x: f32| lo * (span * ((x - plot.left()) / plot.width())).exp();
        let top = plot.top() + plot.height() * 0.12;
        let y_at = |g: f32| plot.bottom() - (plot.bottom() - top) * g;
        let peak_of = |b: &Band| Pos2::new(x_at(b.freq), y_at(b.gain));

        // The mouse.
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("analyzer", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let nearest = |pos: Pos2, bands: &[Band]| {
            bands
                .iter()
                .enumerate()
                .filter(|(_, b)| b.enabled)
                .map(|(i, b)| (i, peak_of(b).distance(pos)))
                .filter(|(_, d)| *d < GRAB)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        };
        let mut bands = self.bands;
        let mut changed = false;
        let mut highlight = None;
        let mut dragged = false;
        let mut hovered = ui.hovers(rect);
        let mut clicked = false;
        if let Some(bands) = bands.as_deref_mut() {
            let hover = ui
                .input()
                .pointer
                .filter(|_| hovered)
                .and_then(|p| nearest(p, bands));
            let drag = ui.drag_area(id, |p| rect.contains(p) && nearest(p, bands).is_some());
            hovered = drag.hovered || hovered;
            clicked = drag.started;
            if drag.started {
                *ui.state::<Option<usize>>(id) = drag.origin.and_then(|p| nearest(p, bands));
            }
            let active = if drag.dragging {
                *ui.state::<Option<usize>>(id)
            } else {
                None
            };
            if let Some(b) = active.and_then(|i| bands.get_mut(i)) {
                let x = (x_at(b.freq) + drag.delta.x).clamp(plot.left(), plot.right());
                b.freq = f_at(x).clamp(lo, hi);
                b.gain = (b.gain - drag.delta.y / (plot.bottom() - top)).clamp(0.0, 1.0);
                changed |= drag.delta != Vec2::ZERO;
                dragged = true;
            }
            if active.is_none()
                && let Some(b) = hover.and_then(|i| bands.get_mut(i))
                && ui.input().scroll != 0.0
            {
                b.width = (b.width * (1.0 + ui.input().scroll * 0.08)).clamp(0.08, 4.0);
                changed = true;
            }
            if hover.is_some() || active.is_some() {
                ui.set_cursor(if active.is_some() {
                    MouseCursor::HandGrabbing
                } else {
                    MouseCursor::Hand
                });
            }
            highlight = active.or(hover);
        }

        // The screen.
        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: r + 2.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        p.clipped_rounded(plot, r, |p| {
            let font = ty.scale().color(alpha(pal.text_dim, 0.8));
            for &f in &self.grid {
                let x = x_at(f);
                p.line_segment(
                    [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                    Stroke::new(1.0, pal.grid),
                );
                p.text(
                    Pos2::new(x + 4.0, plot.top() + 10.0),
                    Align2::LEFT_TOP,
                    &label_hz(f),
                    &font,
                );
            }
            if let Some(t) = &self.title {
                let size = plot.height() * 0.15;
                let pos = Pos2::new(plot.center().x, plot.top() + plot.height() * 0.27);
                let style =
                    ty.heading(size / ty.heading_size)
                        .color(mix(pal.screen, pal.text_dim, 0.4));
                let tr = p.engraved_text(pos, Align2::CENTER_CENTER, t, &style);
                let d = (size * 0.1).max(2.0);
                p.circle_filled(
                    Pos2::new(tr.right() + d * 2.0, tr.center().y - d * 1.4),
                    d,
                    pal.accents[0],
                );
                p.circle_filled(
                    Pos2::new(tr.right() + d * 2.0, tr.center().y + d),
                    d,
                    pal.accents[1],
                );
            }
            let spectrum_points = |mags: &[f32]| -> Vec<Pos2> {
                let n = mags.len().max(2);
                mags.iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let x = plot.left() + plot.width() * i as f32 / (n - 1) as f32;
                        Pos2::new(x, y_at(m.clamp(0.0, 1.0) * 0.98))
                    })
                    .collect()
            };
            if let Some(mags) = self.spectrum {
                let c = mix(pal.screen, pal.text_dim, 0.35);
                p.fill_under(&spectrum_points(mags), plot.bottom(), c, alpha(c, 0.35));
            }
            if let Some(bands) = bands.as_deref() {
                for (i, b) in bands.iter().enumerate().filter(|(_, b)| b.enabled) {
                    let x0 = x_at(b.freq * 2f32.powf(-3.2 * b.width));
                    let x1 = x_at(b.freq * 2f32.powf(3.2 * b.width));
                    let (xa, xb) = (x0.max(plot.left()), x1.min(plot.right()));
                    if xb <= xa {
                        continue;
                    }
                    let n = ((xb - xa) / 2.0) as usize + 2;
                    let pts: Vec<Pos2> = (0..n)
                        .map(|k| {
                            let x = (xa + k as f32 * 2.0).min(xb);
                            Pos2::new(x, y_at(b.height_at(f_at(x))))
                        })
                        .collect();
                    let [c0, c1] = b.colors;
                    let mid = mix(c0, c1, 0.5);
                    // The gradient across the whole bell, cut to what shows.
                    let along = |x: f32| ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
                    let (ta, tb) = (along(xa), along(xb));
                    let stops = [(0.0, c0), (0.5, mid), (1.0, c1)].map(|(t, c)| {
                        (
                            ((t - ta) / (tb - ta).max(1e-6)).clamp(0.0, 1.0),
                            alpha(c, 0.84),
                        )
                    });
                    p.fill_under_stops(&pts, plot.bottom(), &stops, 0.75);
                    p.line(&pts, Stroke::new(3.0, alpha(shade(mid, 0.2), 0.18)));
                    if highlight == Some(i) {
                        let peak = peak_of(b);
                        p.soft_circle(peak, 8.0, alpha(mid, 0.5), 10.0);
                        p.circle_filled(peak, 5.0, shade(mid, 0.4));
                        p.circle_stroke(peak, 7.5, Stroke::new(1.0, alpha(Color32::WHITE, 0.5)));
                        p.text(
                            peak + Vec2::new(0.0, -14.0),
                            Align2::CENTER_BOTTOM,
                            &format_hz(b.freq),
                            &ty.label().color(pal.screen_text()),
                        );
                    }
                }
            }
            if let Some(mags) = self.spectrum {
                p.line(
                    &spectrum_points(mags),
                    Stroke::new(1.0, alpha(Color32::WHITE, 0.07)),
                );
            }
        });
        Response {
            rect,
            hovered,
            dragged,
            changed,
            clicked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, at, drag_to, press, release};

    const RECT: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(400.0, 200.0),
    };

    fn peak(b: &Band) -> Pos2 {
        let plot = RECT.shrink(2.0);
        let span = (20_000.0f32 / 20.0).ln();
        let top = plot.top() + plot.height() * 0.12;
        Pos2::new(
            plot.left() + plot.width() * ((b.freq / 20.0).ln() / span),
            plot.bottom() - (plot.bottom() - top) * b.gain,
        )
    }

    #[test]
    fn a_band_drags_by_its_peak_and_scrolls_wider() {
        let mut b = Bench::new();
        let mut bands = [Band::new(1000.0, 0.5, 0.5, [Accent::BLUE, Accent::VIOLET])];
        let start = peak(&bands[0]);
        b.frame(press(start.x, start.y), |ui| {
            Analyzer::new().bands(&mut bands).show(ui, RECT)
        });
        b.frame(drag_to(start.x + 20.0, start.y - 10.0), |ui| {
            Analyzer::new().bands(&mut bands).show(ui, RECT)
        });
        b.frame(release(start.x + 20.0, start.y - 10.0), |ui| {
            Analyzer::new().bands(&mut bands).show(ui, RECT)
        });
        assert!(bands[0].freq > 1000.0 && bands[0].gain > 0.5);
        let now = peak(&bands[0]);
        let wheel = Input {
            scroll: 1.0,
            ..at(now.x, now.y)
        };
        b.frame(wheel, |ui| Analyzer::new().bands(&mut bands).show(ui, RECT));
        assert!(bands[0].width > 0.5);
    }

    #[test]
    fn far_from_a_peak_nothing_moves() {
        let mut b = Bench::new();
        let mut bands = [Band::new(1000.0, 0.5, 0.5, [Accent::BLUE, Accent::VIOLET])];
        b.frame(press(10.0, 190.0), |ui| {
            Analyzer::new().bands(&mut bands).show(ui, RECT)
        });
        b.frame(drag_to(60.0, 100.0), |ui| {
            Analyzer::new().bands(&mut bands).show(ui, RECT)
        });
        assert_eq!(bands[0].freq, 1000.0);
    }

    use crate::theme::Accent;
}
