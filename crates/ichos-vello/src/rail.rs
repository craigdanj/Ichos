//! A rail of stops choosing one of several modes, drawn by the theme's
//! skin.

use crate::skin::RailLook;
use crate::ui::{Id, Response, Ui};
use crate::value::Choice;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::f32::consts::PI;

/// Which side of a [`RailSelector`] its labels go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelSide {
    Left,
    Right,
}

/// Room above the first stop and below the last.
const PAD: f32 = 10.0;
/// How far the rail sits in from the widget's edge.
const INSET: f32 = 10.0;
/// The gap between a stop and its label.
const LABEL_GAP: f32 = 14.0;

/// A vertical rail with a stop per option, optionally bowed into an arc:
/// "MID / SIDE / STEREO", "TAPE / TUBE / TRANSFO". Click a stop or drag
/// along the rail. For a stepped parameter or an index of your own.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mode: &ichos_params::IntParam) {
/// use ichos_vello::{LabelSide, Pos2, RailSelector};
/// RailSelector::new(mode).bend(8.0).labels(LabelSide::Right).show(ui, Pos2::new(20.0, 20.0));
/// # }
/// ```
pub struct RailSelector<'a> {
    tooltip: Option<String>,
    choice: Choice<'a>,
    spacing: f32,
    bend: f32,
    side: LabelSide,
    accent: Option<Color32>,
}

impl std::fmt::Debug for RailSelector<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RailSelector")
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

impl<'a> RailSelector<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn new(choice: impl Into<Choice<'a>>) -> Self {
        Self {
            tooltip: None,
            choice: choice.into(),
            spacing: 34.0,
            bend: 0.0,
            side: LabelSide::Left,
            accent: None,
        }
    }

    /// The distance between stops.
    pub fn spacing(mut self, s: f32) -> Self {
        self.spacing = s;
        self
    }

    /// Bows the rail into an arc towards its labels by this many pixels.
    pub fn bend(mut self, b: f32) -> Self {
        self.bend = b;
        self
    }

    /// Which side the labels go: left by default.
    pub fn labels(mut self, side: LabelSide) -> Self {
        self.side = side;
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// The size it takes.
    pub fn measure(&self, ui: &mut Ui<'_>) -> Vec2 {
        let font = label_font(ui);
        let n = self.choice.len().max(1);
        let label_w = (0..n)
            .map(|i| ui.text_size(&self.choice.label(i), &font).x)
            .fold(0.0, f32::max);
        Vec2::new(
            label_w + 12.0 + self.bend.abs() + 2.0 * INSET,
            (n - 1) as f32 * self.spacing + 2.0 * PAD,
        )
    }

    /// Handles the mouse and draws it with its top left at `at`.
    pub fn show(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, at);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let rect = Rect::from_min_size(at, self.measure(ui));
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let n = self.choice.len().max(1);
        let left = self.side == LabelSide::Left;
        let base_x = if left {
            rect.right() - INSET
        } else {
            rect.left() + INSET
        };
        let dir = if left { -1.0 } else { 1.0 };
        let (spacing, bend) = (self.spacing, self.bend);
        let along = |t: f32| {
            Pos2::new(
                base_x + dir * bend * (PI * t).sin(),
                rect.top() + PAD + t * (n - 1) as f32 * spacing,
            )
        };
        let stops: Vec<Pos2> = (0..n)
            .map(|i| {
                along(if n > 1 {
                    i as f32 / (n - 1) as f32
                } else {
                    0.0
                })
            })
            .collect();
        let path: Vec<Pos2> = (0..=32).map(|i| along(i as f32 / 32.0)).collect();
        let nearest = |y: f32| {
            ((y - rect.top() - PAD) / spacing.max(1.0))
                .round()
                .clamp(0.0, (n - 1) as f32) as usize
        };

        let id = match self.choice.param() {
            Some(p) => Id::param(p),
            None => Id::new(("rail", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut changed = false;
        if drag.dragging
            && let Some(p) = drag.pos
        {
            changed = self.choice.select(ui.host(), nearest(p.y));
        }
        changed |= crate::access::choice(ui, id, rect, None, &mut self.choice, drag.started);
        if drag.hovered || drag.dragging {
            ui.set_cursor(MouseCursor::Hand);
        }
        let hovered = drag
            .hovered
            .then(|| drag.pos.map(|p| nearest(p.y)))
            .flatten();
        let selected = self.choice.selected().min(n - 1);
        let accent = self.accent.unwrap_or(pal.accent);
        let font = label_font(ui);
        let labels: Vec<String> = (0..n).map(|i| self.choice.label(i)).collect();
        let mut p = ui.painter();
        theme.skin.rail(
            &mut p,
            &RailLook {
                path: &path,
                stops: &stops,
                selected,
                hovered,
                accent,
            },
            pal,
        );
        for (i, (label, s)) in labels.iter().zip(&stops).enumerate() {
            let c = theme
                .skin
                .tinted_label_color(i == selected, hovered == Some(i), accent, pal);
            let (pos, anchor) = if left {
                (Pos2::new(s.x - LABEL_GAP, s.y), Align2::RIGHT_CENTER)
            } else {
                (Pos2::new(s.x + LABEL_GAP, s.y), Align2::LEFT_CENTER)
            };
            p.text(pos, anchor, label, &font.color(c));
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.choice.param() {
            crate::overlay::param_popup(ui, param, id, rect, None);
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

fn label_font(ui: &Ui<'_>) -> crate::TextStyle {
    let ty = &ui.theme().typography;
    ty.label().size(ty.label_size * 1.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, drag_to, press, release};
    use ichos_params::IntParam;

    #[test]
    fn a_click_picks_the_nearest_stop_and_a_drag_moves_along() {
        let mut b = Bench::new();
        let param = IntParam::new("mode", "Mode", 0, 0..=2);
        let rect = b.frame(Default::default(), |ui| {
            RailSelector::new(&param).show(ui, Pos2::ZERO).rect
        });
        assert_eq!(rect.height(), 2.0 * 34.0 + 2.0 * PAD);
        let x = rect.right() - INSET;
        // Near the second stop.
        b.frame(press(x, PAD + 30.0), |ui| {
            RailSelector::new(&param).show(ui, Pos2::ZERO)
        });
        assert_eq!(param.value(), 1);
        // Dragged down past the end, it stays on the last.
        b.frame(drag_to(x, 200.0), |ui| {
            RailSelector::new(&param).show(ui, Pos2::ZERO)
        });
        b.frame(release(x, 200.0), |ui| {
            RailSelector::new(&param).show(ui, Pos2::ZERO)
        });
        assert_eq!(param.value(), 2);
        assert_eq!(
            b.host.take(),
            ["begin", "set 0.500", "end", "begin", "set 1.000", "end"]
        );
    }

    #[test]
    fn an_index_of_your_own() {
        let mut b = Bench::new();
        let mut mode = 0;
        b.frame(press(15.0, PAD + 34.0), |ui| {
            RailSelector::new(Choice::index(&mut mode, &["A", "B"]))
                .labels(LabelSide::Right)
                .show(ui, Pos2::ZERO)
        });
        assert_eq!(mode, 1);
    }
}
