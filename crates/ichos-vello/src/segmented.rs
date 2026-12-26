//! A row of segments choosing one of several options, drawn by the
//! theme's skin.

use crate::skin::{Interaction, SegmentedLook};
use crate::ui::{Response, Ui};
use crate::value::Choice;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// A segmented switch ("THICK | PUNCH") for a stepped parameter (an
/// `EnumParam` or `IntParam`, a segment per value, labelled as the
/// parameter shows each) or an index of your own into a list of options.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, wave: &ichos_params::IntParam, mut mode: usize) {
/// use ichos_vello::{Choice, Pos2, Rect, Segmented, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(240.0, 30.0));
/// ui.segmented(wave, rect);
/// Segmented::new(Choice::index(&mut mode, &["THICK", "PUNCH"])).show(ui, rect.translate(Vec2::new(0.0, 40.0)));
/// # }
/// ```
pub struct Segmented<'a> {
    tooltip: Option<String>,
    choice: Choice<'a>,
    accent: Option<Color32>,
}

impl std::fmt::Debug for Segmented<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segmented")
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

impl<'a> Segmented<'a> {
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
            accent: None,
        }
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Handles the mouse and draws the segments across `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, rect);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let n = self.choice.len().max(1);
        let inner = rect.shrink2(Vec2::new(3.0, 0.0));
        let width = inner.width() / n as f32;
        let segment = |i: usize| {
            Rect::from_min_size(
                Pos2::new(inner.left() + width * i as f32, rect.top()),
                Vec2::new(width, rect.height()),
            )
        };
        let index_at = |p: Pos2| (((p.x - inner.left()) / width).max(0.0) as usize).min(n - 1);
        let hovered = ui.hovers(rect);
        let hovered_at = hovered.then(|| ui.input().pointer.map(index_at)).flatten();
        let clicked = ui.pressed_in(rect);
        let mut changed = false;
        if clicked && let Some(p) = ui.input().pressed {
            changed = self.choice.select(ui.host(), index_at(p));
        }
        let id = match self.choice.param() {
            Some(p) => crate::ui::Id::param(p),
            None => crate::ui::Id::new(("segmented", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        changed |= crate::access::choice(ui, id, rect, None, &mut self.choice, clicked);
        let focused = ui.shows_focus(id);
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }
        let selected = self.choice.selected().min(n - 1);
        let accent = self.accent.unwrap_or(pal.accent);
        let font = theme
            .typography
            .label()
            .size(theme.typography.label_size * 1.1);
        let labels: Vec<String> = (0..n).map(|i| self.choice.label(i)).collect();
        let mut p = ui.painter();
        theme.skin.segmented(
            &mut p,
            &SegmentedLook {
                rect,
                selected: segment(selected),
                segments: n,
                accent,
                state: Interaction {
                    hovered,
                    active: false,
                    focused,
                    enabled: true,
                },
            },
            pal,
        );
        for (i, label) in labels.iter().enumerate() {
            let c =
                theme
                    .skin
                    .segment_label_color(i == selected, hovered_at == Some(i), accent, pal);
            p.text(
                segment(i).center(),
                Align2::CENTER_CENTER,
                label,
                &font.color(c),
            );
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.choice.param() {
            crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
        }
        Response {
            rect,
            hovered,
            dragged: false,
            changed,
            clicked,
        }
    }
}

impl Ui<'_> {
    /// A [`Segmented`] switch for `param` across `rect`.
    pub fn segmented(&mut self, param: &dyn ichos_params::Param, rect: Rect) -> Response {
        Segmented::new(param).show(self, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, press};
    use ichos_params::IntParam;

    #[test]
    fn a_click_selects_that_value() {
        let mut b = Bench::new();
        let param = IntParam::new("mode", "Mode", 1, 1..=4);
        // Four segments of 50 px, inside 3 px ends.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(206.0, 24.0));
        let r = b.frame(press(133.0, 12.0), |ui| ui.segmented(&param, rect));
        assert!(r.changed && r.clicked);
        assert_eq!(param.value(), 3);
        // The selected one again: nothing to send.
        b.frame(press(152.0, 12.0), |ui| ui.segmented(&param, rect));
        b.frame(press(4.0, 12.0), |ui| ui.segmented(&param, rect));
        assert_eq!(param.value(), 1);
        assert_eq!(
            b.host.take(),
            ["begin", "set 0.667", "end", "begin", "set 0.000", "end"]
        );
    }

    #[test]
    fn an_index_of_your_own() {
        let mut b = Bench::new();
        let mut mode = 0;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(206.0, 24.0));
        b.frame(press(180.0, 12.0), |ui| {
            Segmented::new(Choice::index(&mut mode, &["A", "B"])).show(ui, rect)
        });
        assert_eq!(mode, 1);
    }
}
