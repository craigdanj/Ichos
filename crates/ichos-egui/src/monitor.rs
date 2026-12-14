//! Widgets that draw the audio-to-GUI data from `ichos_dsp::monitor`.

use egui::{Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2};
use ichos_dsp::monitor::{MeterReading, Spectrum};

/// The meter's scale, in dB.
const METER_MIN_DB: f32 = -60.0;
const METER_MAX_DB: f32 = 6.0;

fn meter_y(rect: Rect, db: f32) -> f32 {
    let t = ((db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0);
    rect.bottom() - t * rect.height()
}

fn level_colour(db: f32) -> Color32 {
    if db >= 0.0 {
        Color32::from_rgb(230, 70, 60)
    } else if db >= -6.0 {
        Color32::from_rgb(235, 190, 60)
    } else {
        Color32::from_rgb(90, 200, 110)
    }
}

/// Vertical level meters, one bar per channel, from -60 to +6 dB: the peak as
/// a bar coloured by level, RMS as a brighter inner bar, the peak-hold line, and
/// a clip light at the top. Click it to call `MeterBallistics::reset_clip`.
pub fn level_meter(ui: &mut Ui, readings: &[MeterReading], height: f32) -> Response {
    let bar = 8.0;
    let gap = 3.0;
    let n = readings.len().max(1) as f32;
    let size = Vec2::new(n * bar + (n - 1.0) * gap, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    let dim = ui.visuals().extreme_bg_color;
    for (i, r) in readings.iter().enumerate() {
        let x = rect.left() + i as f32 * (bar + gap);
        let column = Rect::from_min_max(pos2(x, rect.top() + bar), pos2(x + bar, rect.bottom()));
        painter.rect_filled(column, 1.0, dim);
        if r.peak_db > METER_MIN_DB {
            let top = meter_y(column, r.peak_db);
            painter.rect_filled(
                Rect::from_min_max(pos2(x, top), column.max),
                1.0,
                level_colour(r.peak_db).gamma_multiply(0.55),
            );
        }
        if r.rms_db > METER_MIN_DB {
            let top = meter_y(column, r.rms_db);
            painter.rect_filled(
                Rect::from_min_max(pos2(x + 1.5, top), pos2(x + bar - 1.5, column.bottom())),
                1.0,
                level_colour(r.rms_db),
            );
        }
        if r.hold_db > METER_MIN_DB {
            let y = meter_y(column, r.hold_db);
            painter.line_segment(
                [pos2(x, y), pos2(x + bar, y)],
                Stroke::new(1.5, level_colour(r.hold_db)),
            );
        }
        let light = Rect::from_min_size(pos2(x, rect.top()), Vec2::new(bar, bar - 2.0));
        painter.rect_filled(
            light,
            1.0,
            if r.clipped {
                Color32::from_rgb(230, 50, 40)
            } else {
                dim
            },
        );
    }
    // 0 dB mark
    let y = meter_y(
        Rect::from_min_max(pos2(rect.left(), rect.top() + bar), rect.max),
        0.0,
    );
    painter.line_segment(
        [pos2(rect.left(), y), pos2(rect.right(), y)],
        Stroke::new(0.5, ui.visuals().weak_text_color()),
    );
    let hover = readings
        .iter()
        .map(|r| {
            if r.peak_db.is_finite() {
                format!("{:.1} dB", r.peak_db)
            } else {
                "-inf".into()
            }
        })
        .collect::<Vec<_>>()
        .join(" / ");
    response.on_hover_text(format!("Peak {hover} (click to reset the clip lights)"))
}

/// An oscilloscope trace per channel (as from `Scope::window`), in -1..1.
pub fn scope(ui: &mut Ui, window: &[Vec<f32>], size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let mid = rect.center().y;
    painter.line_segment(
        [pos2(rect.left(), mid), pos2(rect.right(), mid)],
        Stroke::new(0.5, ui.visuals().weak_text_color()),
    );
    let colours = [
        Color32::from_rgb(100, 190, 255),
        Color32::from_rgb(255, 160, 90),
    ];
    for (c, samples) in window.iter().enumerate() {
        if samples.len() < 2 {
            continue;
        }
        let dx = rect.width() / (samples.len() - 1) as f32;
        let points: Vec<Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                pos2(
                    rect.left() + i as f32 * dx,
                    mid - s.clamp(-1.0, 1.0) * rect.height() * 0.5,
                )
            })
            .collect();
        painter.add(Shape::line(
            points,
            Stroke::new(1.2, colours[c % colours.len()]),
        ));
    }
    response
}

/// A spectrum on a log-frequency axis (20 Hz to 20 kHz) from -90 to 0 dB,
/// with grid lines at 100 Hz, 1 kHz and 10 kHz.
pub fn spectrum(ui: &mut Ui, analyser: &Spectrum, size: Vec2) -> Response {
    let (min_hz, max_hz, floor) = (20.0f32, 20_000.0f32, -90.0f32);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let x_of = |hz: f32| rect.left() + (hz / min_hz).ln() / (max_hz / min_hz).ln() * rect.width();
    let y_of = |db: f32| rect.top() + (db / floor).clamp(0.0, 1.0) * rect.height();
    let grid = Stroke::new(0.5, ui.visuals().weak_text_color().gamma_multiply(0.5));
    for hz in [100.0, 1000.0, 10_000.0] {
        let x = x_of(hz);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], grid);
    }
    for db in [-30.0, -60.0] {
        let y = y_of(db);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], grid);
    }
    let bands = analyser.bands((rect.width() / 2.0).max(8.0) as usize, min_hz, max_hz);
    let points: Vec<Pos2> = bands
        .iter()
        .map(|&(hz, db)| pos2(x_of(hz), y_of(db)))
        .collect();
    if points.len() > 1 {
        let colour = Color32::from_rgb(120, 200, 255);
        for pair in points.windows(2) {
            // a convex quad per segment fills under the curve
            painter.add(Shape::convex_polygon(
                vec![
                    pair[0],
                    pair[1],
                    pos2(pair[1].x, rect.bottom()),
                    pos2(pair[0].x, rect.bottom()),
                ],
                colour.gamma_multiply(0.15),
                Stroke::NONE,
            ));
        }
        painter.add(Shape::line(points, Stroke::new(1.2, colour)));
    }
    response
}
