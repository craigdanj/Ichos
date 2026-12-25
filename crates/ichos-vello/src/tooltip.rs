//! Tooltips: a line or two of help in a box by the pointer, shown once it
//! has rested on a control for a moment. Widgets ask for one with their
//! `tooltip` builder, anything else with [`Ui::tooltip`]; the frame's own
//! `Ui` draws the last one asked for, over everything, as it finishes.

use crate::paint::alpha;
use crate::ui::Ui;
use emath::{Align2, Pos2, Rect, Vec2};
use std::time::{Duration, Instant};

/// How long the pointer rests before the box shows.
pub(crate) const DELAY: Duration = Duration::from_millis(500);
/// The widest a line runs before it wraps, in logical pixels.
const WRAP: f32 = 300.0;
const LINE_H: f32 = 15.0;
const PAD: Vec2 = Vec2::new(10.0, 6.0);

#[derive(Debug, Default)]
pub(crate) struct TipState {
    /// Asked for this frame: the area and its text.
    pub(crate) request: Option<(Rect, String)>,
    /// What the DAW does with the parameter under the pointer, to say below
    /// the widget's own tooltip.
    pub(crate) marks: Option<(Rect, String)>,
    /// The area the pointer has been resting on, and since when.
    resting: Option<(Rect, Instant)>,
}

#[cfg(all(test, feature = "egui"))]
impl TipState {
    pub(crate) fn is_resting(&self) -> bool {
        self.resting.is_some()
    }
}

/// Splits `text` into lines no wider than `max`, keeping its own breaks.
fn wrap(ui: &mut Ui<'_>, text: &str, style: &crate::TextStyle, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let next = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && ui.text_size(&next, style).x > max {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            } else {
                line = next;
            }
        }
        lines.push(line);
    }
    lines
}

/// Draws the tooltip asked for this frame, if the pointer has rested on
/// its area long enough. Called once a frame, as the frame's `Ui` ends.
pub(crate) fn finish(ui: &mut Ui<'_>) {
    let now = Instant::now();
    let input = ui.input();
    let (pointer, busy) = (input.pointer, input.primary_down || input.pressed.is_some());
    let tip = &mut ui.memory_mut().tip;
    let request = match (tip.request.take(), tip.marks.take()) {
        (Some((rect, text)), Some((_, marks))) if !text.is_empty() => {
            Some((rect, format!("{text}\n{marks}")))
        }
        (request, marks) => marks.or(request),
    };
    #[cfg(feature = "egui")]
    let busy = busy || ui.memory_mut().popup.is_some();
    let Some((rect, text)) = request.filter(|(_, t)| !t.is_empty()) else {
        ui.memory_mut().tip.resting = None;
        return;
    };
    let tip = &mut ui.memory_mut().tip;
    let since = match tip.resting {
        // a click starts the wait again: the box keeps out of the way
        Some((r, t)) if r == rect && !busy => t,
        _ => {
            tip.resting = Some((rect, now));
            now
        }
    };
    let Some(at) = pointer else { return };
    if now - since < DELAY {
        return;
    }
    let theme = ui.theme().clone();
    let pal = &theme.palette;
    let style = theme.typography.label().size(11.0).color(pal.text);
    let lines = wrap(ui, &text, &style, WRAP);
    let w = lines
        .iter()
        .map(|l| ui.text_size(l, &style).x)
        .fold(0.0, f32::max)
        + 2.0 * PAD.x;
    let h = lines.len() as f32 * LINE_H + 2.0 * PAD.y;
    let area = ui.rect().shrink(4.0);
    let mut r = Rect::from_min_size(at + Vec2::new(14.0, 18.0), Vec2::new(w, h));
    if r.right() > area.right() {
        r = r.translate(Vec2::new(area.right() - r.right(), 0.0));
    }
    if r.bottom() > area.bottom() {
        // above the pointer instead
        r = r.translate(Vec2::new(0.0, at.y - 10.0 - r.bottom()));
    }
    r = r.translate(Vec2::new(
        (area.left() - r.left()).max(0.0),
        (area.top() - r.top()).max(0.0),
    ));
    let mut p = ui.painter();
    p.soft_rect(
        r.translate(Vec2::new(0.0, 3.0)),
        6.0,
        alpha(pal.shadow, 0.6),
        10.0,
    );
    p.rect_filled(r, 6.0, pal.well);
    p.rect_stroke(r, 6.0, crate::Stroke::new(1.0, pal.highlight));
    for (i, l) in lines.iter().enumerate() {
        p.text(
            Pos2::new(
                r.left() + PAD.x,
                r.top() + PAD.y + LINE_H * (i as f32 + 0.5),
            ),
            Align2::LEFT_CENTER,
            l,
            &style,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::DELAY;
    use crate::testing::{Bench, at, press};
    use emath::{Pos2, Rect};

    const AREA: Rect = Rect {
        min: Pos2::new(20.0, 20.0),
        max: Pos2::new(120.0, 80.0),
    };

    /// Runs a frame asking for a tooltip over `AREA`; returns how many paths
    /// it drew.
    fn frame(b: &mut Bench, input: crate::Input) -> u32 {
        let mut scene = vello::Scene::new();
        b.frame_sized(input, (400.0, 200.0), &mut scene, |ui| {
            ui.tooltip(AREA, "Some help");
        });
        scene.encoding().n_paths
    }

    #[test]
    fn shows_once_the_pointer_has_rested() {
        let mut b = Bench::new();
        assert_eq!(frame(&mut b, at(50.0, 50.0)), 0, "not straight away");
        std::thread::sleep(DELAY);
        assert!(frame(&mut b, at(52.0, 50.0)) > 0, "after the delay");
        assert_eq!(frame(&mut b, at(300.0, 150.0)), 0, "gone off the area");
    }

    #[test]
    fn a_press_hides_it_and_starts_the_wait_again() {
        let mut b = Bench::new();
        frame(&mut b, at(50.0, 50.0));
        std::thread::sleep(DELAY);
        assert_eq!(frame(&mut b, press(50.0, 50.0)), 0);
        assert_eq!(frame(&mut b, at(50.0, 50.0)), 0);
    }
}
