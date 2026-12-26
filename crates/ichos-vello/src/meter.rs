//! Level meters, drawn by the theme's skin.

use crate::skin::{LedLook, MeterLook, Orientation};
use crate::theme::Accent;
use crate::ui::{Response, Ui};
use ecolor::Color32;
use emath::{Pos2, Rect};
use ichos_dsp::monitor::MeterReading;
use ichos_wgpu_baseview::baseview::MouseCursor;

/// A meter's colours when neither it nor the skin has any.
const STOPS: [(f32, Color32); 3] = [
    (0.0, Accent::GREEN),
    (0.75, Color32::from_rgb(240, 210, 80)),
    (1.0, Accent::RED),
];

/// One level bar: feed it a level from 0 to 1, or decibels with
/// [`Meter::db`]. Vertical when its rectangle is taller than wide.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, rms_db: f32, gr_db: f32) {
/// use ichos_vello::{Meter, Pos2, Rect, Vec2};
/// let bar = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(10.0, 160.0));
/// Meter::db(rms_db, -60.0).segments(24).show(ui, bar);
/// Meter::gain_reduction(gr_db, 24.0).show(ui, bar.translate(Vec2::new(20.0, 0.0)));
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meter {
    level: f32,
    peak: Option<f32>,
    /// The skin's colours, or [`STOPS`], when `None`.
    stops: Option<[(f32, Color32); 3]>,
    segments: Option<u16>,
    inverted: bool,
}

impl Meter {
    fn stops_in(&self, theme: &crate::Theme) -> [(f32, Color32); 3] {
        self.stops
            .or_else(|| theme.skin.meter_stops(&theme.palette))
            .unwrap_or(STOPS)
    }

    /// A meter showing `level`, 0 to 1.
    pub fn new(level: f32) -> Self {
        Self {
            level,
            peak: None,
            stops: None,
            segments: None,
            inverted: false,
        }
    }

    /// A meter showing `db` decibels: `floor` at the bottom, 0 dB at the top.
    pub fn db(db: f32, floor: f32) -> Self {
        Self::new(db_to_level(db, floor))
    }

    /// A peak-hold line at `level`, 0 to 1.
    pub fn peak(mut self, level: f32) -> Self {
        self.peak = Some(level);
        self
    }

    /// The colours along the bar: three (position, colour) stops.
    pub fn colors(mut self, stops: [(f32, Color32); 3]) -> Self {
        self.stops = Some(stops);
        self
    }

    /// Fills from the top (or right): for gain reduction.
    pub fn inverted(mut self) -> Self {
        self.inverted = true;
        self
    }

    /// A gain-reduction meter: amber, filling down. `gr_db` is the
    /// reduction in dB (positive), `max_db` the most it shows.
    pub fn gain_reduction(gr_db: f32, max_db: f32) -> Self {
        let c = Accent::ORANGE;
        Self::new((gr_db / max_db).clamp(0.0, 1.0))
            .inverted()
            .colors([
                (0.0, c),
                (0.6, crate::paint::mix(c, Accent::RED, 0.3)),
                (1.0, Accent::RED),
            ])
    }

    /// Split into `n` LED segments.
    pub fn segments(mut self, n: u16) -> Self {
        self.segments = Some(n);
        self
    }

    /// Draws it filling `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        theme.skin.meter(
            &mut ui.painter(),
            &MeterLook {
                rect,
                orientation: if rect.height() >= rect.width() {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                },
                level: self.level,
                peak: self.peak,
                stops: self.stops_in(&theme),
                segments: self.segments,
                inverted: self.inverted,
            },
            &theme.palette,
        );
        Response {
            hovered: ui.hovers(rect),
            ..Response::new(rect)
        }
    }
}

/// `db` on a meter whose bottom is `floor` dB and top 0 dB.
pub fn db_to_level(db: f32, floor: f32) -> f32 {
    if db.is_finite() {
        ((db - floor) / -floor).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Level meters for the [`MeterReading`]s of a
/// [`MeterBallistics`](ichos_dsp::monitor::MeterBallistics), the same
/// readings the egui `level_meter` draws, so a plugin's audio side is the
/// same for both editors: one bar per channel showing the peak with its
/// hold line, and a clip light above each. The response is clicked when
/// the meter is, the usual moment to call `reset_clip`.
///
/// ```no_run
/// # use ichos_dsp::monitor::MeterBallistics;
/// # fn draw(ui: &mut ichos_vello::Ui, ballistics: &mut MeterBallistics) {
/// use ichos_vello::{Pos2, Rect};
/// let rect = Rect::from_min_max(Pos2::new(300.0, 20.0), Pos2::new(324.0, 160.0));
/// if ui.meter(ballistics.readings(), rect).clicked {
///     ballistics.reset_clip();
/// }
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelMeter {
    /// The bottom of the scale, in dB; the top is 0 dB.
    pub floor_db: f32,
    /// LED segments per bar, or a smooth bar.
    pub segments: Option<u16>,
    /// The space between channels.
    pub gap: f32,
}

impl Default for LevelMeter {
    fn default() -> Self {
        Self {
            floor_db: -60.0,
            segments: None,
            gap: 4.0,
        }
    }
}

impl LevelMeter {
    /// Draws `readings` as bars side by side filling `rect`, and reports
    /// clicks on it.
    pub fn show(self, ui: &mut Ui<'_>, readings: &[MeterReading], rect: Rect) -> Response {
        let hovered = ui.hovers(rect);
        let clicked = ui.pressed_in(rect);
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }
        let n = readings.len().max(1) as f32;
        let bar = ((rect.width() - (n - 1.0) * self.gap) / n).max(2.0);
        let light = (bar * 0.5).min(4.0);
        let theme = ui.theme().clone();
        let mut p = ui.painter();
        for (i, r) in readings.iter().enumerate() {
            let x = rect.left() + i as f32 * (bar + self.gap);
            let column = Rect::from_min_max(
                Pos2::new(x, rect.top() + light * 2.0 + 4.0),
                Pos2::new(x + bar, rect.bottom()),
            );
            let level = |db| db_to_level(db, self.floor_db);
            let mut meter = Meter::new(level(r.peak_db));
            if r.hold_db > self.floor_db {
                meter = meter.peak(level(r.hold_db));
            }
            theme.skin.meter(
                &mut p,
                &MeterLook {
                    rect: column,
                    orientation: Orientation::Vertical,
                    level: meter.level,
                    peak: meter.peak,
                    stops: meter.stops_in(&theme),
                    segments: self.segments,
                    inverted: false,
                },
                &theme.palette,
            );
            theme.skin.led(
                &mut p,
                &LedLook {
                    center: Pos2::new(x + bar / 2.0, rect.top() + light),
                    radius: light,
                    color: Accent::RED,
                    level: if r.clipped { 1.0 } else { 0.0 },
                },
                &theme.palette,
            );
        }
        Response {
            hovered,
            clicked,
            ..Response::new(rect)
        }
    }
}

impl Ui<'_> {
    /// A [`LevelMeter`] showing `readings` in `rect`.
    pub fn meter(&mut self, readings: &[MeterReading], rect: Rect) -> Response {
        LevelMeter::default().show(self, readings, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, at, press};

    #[test]
    fn it_reports_clicks_and_changes_nothing() {
        let mut b = Bench::new();
        let readings = [MeterReading::default(), MeterReading::default()];
        let rect = Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(30.0, 110.0));
        let r = b.frame(press(20.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(r.clicked && r.hovered && !r.changed);
        let r = b.frame(at(20.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(!r.clicked);
        let r = b.frame(press(50.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(!r.clicked && !r.hovered);
        assert!(b.host.take().is_empty());
    }

    #[test]
    fn decibels_map_onto_the_bar() {
        assert_eq!(db_to_level(0.0, -60.0), 1.0);
        assert_eq!(db_to_level(-30.0, -60.0), 0.5);
        assert_eq!(db_to_level(f32::NEG_INFINITY, -60.0), 0.0);
    }
}
