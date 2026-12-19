//! Level meters drawing the readings from `ichos_dsp::monitor`.

use crate::ui::{Response, Ui};
use ichos_dsp::monitor::MeterReading;
use ichos_wgpu_baseview::baseview::MouseCursor;
use vello::kurbo::{Affine, Line, Rect, RoundedRect, Stroke};
use vello::peniko::{Color, Fill};

/// The colours and scale of a [`Meter`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterStyle {
    /// Behind the bars.
    pub background: Color,
    /// Levels below `warn_db`.
    pub low: Color,
    /// Levels from `warn_db` to 0 dB.
    pub warn: Color,
    /// Levels at or over 0 dB, and the clip light when lit.
    pub over: Color,
    /// The 0 dB line.
    pub zero_line: Color,
    /// The bottom of the scale, in dB.
    pub min_db: f32,
    /// The top of the scale, in dB.
    pub max_db: f32,
    /// Where the bars turn from `low` to `warn`, in dB.
    pub warn_db: f32,
    /// The space between channels' bars, in logical pixels.
    pub gap: f64,
}

impl Default for MeterStyle {
    fn default() -> Self {
        Self {
            background: Color::from_rgb8(0x16, 0x18, 0x1c),
            low: Color::from_rgb8(0x5a, 0xc8, 0x6e),
            warn: Color::from_rgb8(0xeb, 0xbe, 0x3c),
            over: Color::from_rgb8(0xe6, 0x46, 0x3c),
            zero_line: Color::from_rgb8(0x6a, 0x70, 0x7a),
            min_db: -60.0,
            max_db: 6.0,
            warn_db: -6.0,
            gap: 3.0,
        }
    }
}

/// Vertical level meters, one bar per channel: the peak as a dimmer bar, RMS
/// as a brighter one inside it, the peak-hold line, a 0 dB line and a clip
/// light on top. They draw the [`MeterReading`]s of a
/// [`MeterBallistics`](ichos_dsp::monitor::MeterBallistics), the same
/// readings the egui `level_meter` draws, so a plugin's audio side is the
/// same for both editors. The response is clicked when the meter is, which
/// is the usual moment to call `reset_clip`.
///
/// ```no_run
/// # use ichos_dsp::monitor::MeterBallistics;
/// # fn draw(ui: &mut ichos_vello::Ui, ballistics: &mut MeterBallistics) {
/// let rect = ichos_vello::kurbo::Rect::new(300.0, 20.0, 320.0, 160.0);
/// if ui.meter(ballistics.readings(), rect).clicked {
///     ballistics.reset_clip();
/// }
/// # }
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Meter {
    style: MeterStyle,
}

impl Meter {
    /// A meter in the default style.
    pub fn new() -> Self {
        Self::default()
    }

    /// How it looks.
    pub fn style(mut self, style: MeterStyle) -> Self {
        self.style = style;
        self
    }

    /// Draws `readings` as bars side by side filling `rect`, and reports
    /// clicks on it.
    pub fn show(self, ui: &mut Ui<'_>, readings: &[MeterReading], rect: Rect) -> Response {
        let style = &self.style;
        let input = ui.input();
        let hovered = input.pointer.is_some_and(|p| rect.contains(p));
        let clicked = !ui.is_dragging() && input.pressed.is_some_and(|p| rect.contains(p));
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }

        let n = readings.len().max(1) as f64;
        let bar = ((rect.width() - (n - 1.0) * style.gap) / n).max(1.0);
        let light_height = bar.min(6.0);
        let colour = |db: f32| {
            if db >= 0.0 {
                style.over
            } else if db >= style.warn_db {
                style.warn
            } else {
                style.low
            }
        };
        let scene = ui.scene();
        for (i, r) in readings.iter().enumerate() {
            let x = rect.x0 + i as f64 * (bar + style.gap);
            let column = Rect::new(x, rect.y0 + light_height + 2.0, x + bar, rect.y1);
            let y_of = |db: f32| {
                let t = ((db - style.min_db) / (style.max_db - style.min_db)).clamp(0.0, 1.0);
                column.y1 - t as f64 * column.height()
            };
            let fill = |scene: &mut vello::Scene, color: Color, rect: Rect| {
                let shape = RoundedRect::from_rect(rect, 1.0);
                scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &shape);
            };
            fill(scene, style.background, column);
            if r.peak_db > style.min_db {
                let top = Rect::new(x, y_of(r.peak_db), x + bar, column.y1);
                fill(scene, colour(r.peak_db).multiply_alpha(0.55), top);
            }
            if r.rms_db > style.min_db {
                let inset = (bar * 0.2).min(1.5);
                let top = Rect::new(x + inset, y_of(r.rms_db), x + bar - inset, column.y1);
                fill(scene, colour(r.rms_db), top);
            }
            if r.hold_db > style.min_db {
                let y = y_of(r.hold_db);
                let hold = Line::new((x, y), (x + bar, y));
                scene.stroke(
                    &Stroke::new(1.5),
                    Affine::IDENTITY,
                    colour(r.hold_db),
                    None,
                    &hold,
                );
            }
            let light = Rect::new(x, rect.y0, x + bar, rect.y0 + light_height);
            fill(
                scene,
                if r.clipped {
                    style.over
                } else {
                    style.background
                },
                light,
            );
            if style.max_db > 0.0 {
                let y = y_of(0.0);
                let zero = Line::new((x, y), (x + bar, y));
                scene.stroke(
                    &Stroke::new(1.0),
                    Affine::IDENTITY,
                    style.zero_line,
                    None,
                    &zero,
                );
            }
        }

        Response {
            rect,
            hovered,
            dragged: false,
            changed: false,
            clicked,
        }
    }
}

impl Ui<'_> {
    /// A [`Meter`] showing `readings` in `rect`, in the default style.
    pub fn meter(&mut self, readings: &[MeterReading], rect: Rect) -> Response {
        Meter::new().show(self, readings, rect)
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
        let rect = Rect::new(10.0, 10.0, 30.0, 110.0);
        let r = b.frame(press(20.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(r.clicked && r.hovered && !r.changed);
        let r = b.frame(at(20.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(!r.clicked);
        let r = b.frame(press(50.0, 50.0), |ui| ui.meter(&readings, rect));
        assert!(!r.clicked && !r.hovered);
        assert!(b.host.take().is_empty());
    }
}
