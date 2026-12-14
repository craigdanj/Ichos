//! A CPU meter for the editor, fed by the wrapper's
//! [`ProcessLoad`](ichos_core::ProcessLoad).

use egui::{Color32, Rect, Response, Sense, Stroke, Ui, Vec2, pos2};
use ichos_core::cpu::{LoadStats, Profile};
use std::time::Duration;

/// How often an open meter redraws.
const REFRESH: Duration = Duration::from_millis(150);

/// A small CPU meter: a bar for the recent load with a tick at the recent
/// peak, and the percentage. Hover for the details (average, the longest
/// block, overruns, real-time violations); click to start counting again.
///
/// It reads the load the wrapper records for this plugin (each format and
/// the standalone app time every block) through the editor's
/// [`GuiHost`](ichos_core::GuiHost); with no host to read from it shows
/// "CPU –".
pub fn cpu_meter(ui: &mut Ui) -> Response {
    let host = crate::gui_host(ui.ctx());
    match host.process_load() {
        Some(load) => {
            ui.ctx().request_repaint_after(REFRESH);
            let response = load_bar(ui, &load.stats());
            if response.clicked() {
                load.reset();
            }
            response
        }
        None => ui
            .weak("CPU –")
            .on_hover_text("No CPU figures: the host doesn't time this editor's plugin"),
    }
}

/// Draws `stats` as [`cpu_meter`] does, from any
/// [`ProcessLoad`](ichos_core::ProcessLoad).
pub fn load_bar(ui: &mut Ui, stats: &LoadStats) -> Response {
    let height = ui.spacing().interact_size.y * 0.6;
    let width = 64.0;
    let response = ui
        .horizontal(|ui| {
            let (rect, bar) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
            let x = |load: f32| rect.left() + rect.width() * load.clamp(0.0, 1.0);
            let fill = Rect::from_min_max(rect.min, pos2(x(stats.recent), rect.bottom()));
            painter.rect_filled(fill, 2.0, load_colour(stats.recent));
            if stats.peak > 0.0 {
                let px = x(stats.peak);
                painter.line_segment(
                    [pos2(px, rect.top()), pos2(px, rect.bottom())],
                    Stroke::new(1.5, load_colour(stats.peak)),
                );
            }
            let label = ui.monospace(format!("{:>5.1}%", stats.recent * 100.0));
            let overruns = (stats.overruns > 0).then(|| {
                ui.colored_label(
                    Color32::from_rgb(230, 60, 40),
                    format!("{} over", stats.overruns),
                )
            });
            let mut r = bar.union(label);
            if let Some(o) = overruns {
                r = r.union(o);
            }
            r
        })
        .inner;
    response.on_hover_text(details(stats))
}

fn details(s: &LoadStats) -> String {
    let violations = ichos_core::audio_thread::total_violations();
    let mut text = format!(
        "Time spent processing, as a share of the time each block lasts.\n\n\
         Now {:.1} %, peak {:.1} %\n\
         Average {:.1} % over {:.1} s of audio\n\
         Busiest block {:.1} % ({:.2} ms)\n\
         Overruns (blocks that took longer than they last): {}",
        s.recent * 100.0,
        s.peak * 100.0,
        s.average * 100.0,
        s.audio.as_secs_f64(),
        s.max * 100.0,
        s.longest_block.as_secs_f64() * 1e3,
        s.overruns,
    );
    if violations > 0 {
        text.push_str(&format!(
            "\nReal-time violations (allocations or locks in process): {violations}"
        ));
    }
    if cfg!(debug_assertions) {
        text.push_str("\n\nA debug build: expect release builds to be several times faster.");
    }
    text.push_str("\n\nClick to start counting again.");
    text
}

/// Green up to half the time, amber to 80 %, red beyond.
fn load_colour(load: f32) -> Color32 {
    if load < 0.5 {
        Color32::from_rgb(70, 190, 90)
    } else if load < 0.8 {
        Color32::from_rgb(230, 170, 40)
    } else {
        Color32::from_rgb(230, 60, 40)
    }
}

/// A table of a [`Profile`]'s sections: time per call and share of all the
/// sections' time, with a bar for the share. Click "Reset" to start again.
pub fn profile_view(ui: &mut Ui, profile: &Profile) {
    ui.ctx().request_repaint_after(REFRESH);
    egui::Grid::new(("ichos-profile", profile as *const Profile as usize))
        .num_columns(3)
        .striped(true)
        .show(ui, |ui| {
            for s in profile.stats() {
                ui.label(s.name);
                ui.monospace(format!("{:>8.1} µs", s.mean.as_secs_f64() * 1e6));
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(80.0, ui.spacing().interact_size.y * 0.5),
                    Sense::hover(),
                );
                ui.painter()
                    .rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
                let fill = Rect::from_min_max(
                    rect.min,
                    pos2(rect.left() + rect.width() * s.share, rect.bottom()),
                );
                ui.painter()
                    .rect_filled(fill, 2.0, ui.visuals().selection.bg_fill);
                ui.end_row();
            }
        });
    if ui.small_button("Reset").clicked() {
        profile.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{ProcessLoad, QueuedHost, UndoHistory, UndoHost};
    use std::sync::Arc;

    fn texts(out: &egui::FullOutput) -> Vec<String> {
        fn flatten(s: &egui::Shape) -> Vec<String> {
            match s {
                egui::Shape::Text(t) => vec![t.galley.text().to_string()],
                egui::Shape::Vec(v) => v.iter().flat_map(flatten).collect(),
                _ => Vec::new(),
            }
        }
        out.shapes.iter().flat_map(|c| flatten(&c.shape)).collect()
    }

    #[test]
    fn the_meter_shows_the_wrappers_load_and_resets_on_click() {
        let load = Arc::new(ProcessLoad::new());
        // 30 s of 512-frame blocks at a steady 12.5 %, then one overrun
        let block = Duration::from_secs_f64(512.0 / 48_000.0);
        for _ in 0..2800 {
            load.record(block / 8, 512, 48_000.0);
        }
        load.record(block * 3 / 2, 512, 48_000.0);
        let queued: Arc<dyn ichos_core::GuiHost> =
            Arc::new(QueuedHost::new(|| {}).with_process_load(load.clone()));
        // through the undo host every editor draws with
        let host = Arc::new(UndoHost::new(queued, Arc::new(UndoHistory::new())));
        let ctx = egui::Context::default();
        let rect = std::cell::Cell::new(Rect::NOTHING);
        let frame = |events: Vec<egui::Event>, with_host: bool| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if with_host {
                    crate::set_host(ui.ctx(), host.clone());
                }
                rect.set(cpu_meter(ui).rect);
            });
            out.textures_delta.clear();
            out
        };
        let shown = texts(&frame(Vec::new(), true));
        // 12.5 %, pulled up by the overrun: 1.375 × (1 − e^(−10.7 ms / 0.3 s))
        assert!(shown.iter().any(|t| t == " 17.3%"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "1 over"), "{shown:?}");
        // a click starts counting again
        let at = rect.get().left_center() + Vec2::new(5.0, 0.0);
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(at)], true);
        frame(vec![click(true)], true);
        frame(vec![click(false)], true);
        assert_eq!(load.stats().blocks, 0);
        let shown = texts(&frame(Vec::new(), true));
        assert!(shown.iter().any(|t| t.trim() == "0.0%"), "{shown:?}");
        // with no Ichos host there's nothing to show
        let ctx2 = egui::Context::default();
        let mut out = ctx2.run_ui(egui::RawInput::default(), |ui| {
            cpu_meter(ui);
        });
        out.textures_delta.clear();
        assert!(texts(&out).iter().any(|t| t == "CPU –"));
    }
}
