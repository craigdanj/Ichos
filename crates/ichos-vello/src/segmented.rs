//! A row of buttons, one per value of a stepped parameter.

use crate::drag::set_once;
use crate::knob::lighten;
use crate::text::{Align, TextStyle};
use crate::ui::{Response, Ui};
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use vello::kurbo::{Affine, Line, Rect, RoundedRect, Stroke};
use vello::peniko::{Color, Fill};

/// More values than this, and the parameter is better as a knob.
const MAX_SEGMENTS: usize = 32;

/// The colours of a [`Segmented`] control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SegmentedStyle {
    /// Behind the unselected values.
    pub background: Color,
    /// Behind the selected value.
    pub selected: Color,
    /// The lines between values.
    pub divider: Color,
    /// An unselected value's text.
    pub text: TextStyle,
    /// The selected value's text.
    pub selected_text: TextStyle,
    /// How round the outer corners are.
    pub corner_radius: f64,
}

impl Default for SegmentedStyle {
    fn default() -> Self {
        let text = TextStyle {
            size: 11.0,
            weight: 500.0,
            color: Color::from_rgb8(0xb4, 0xb9, 0xc1),
            ..TextStyle::default()
        };
        Self {
            background: Color::from_rgb8(0x2b, 0x2f, 0x36),
            selected: Color::from_rgb8(0xf0, 0x8a, 0x2c),
            divider: Color::from_rgb8(0x1b, 0x1d, 0x22),
            text,
            selected_text: TextStyle {
                weight: 650.0,
                color: Color::from_rgb8(0x16, 0x17, 0x1a),
                ..text
            },
            corner_radius: 5.0,
        }
    }
}

/// A row of buttons choosing a value of a stepped parameter, such as an
/// [`EnumParam`](ichos_params::EnumParam): one button per value, each
/// labelled as the parameter displays it. A click selects a value as one
/// complete edit.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, wave: &ichos_params::IntParam) {
/// ui.segmented(wave, ichos_vello::kurbo::Rect::new(20.0, 20.0, 260.0, 44.0));
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Segmented<'p> {
    param: &'p dyn Param,
    style: SegmentedStyle,
}

impl std::fmt::Debug for Segmented<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segmented")
            .field("param", &self.param.id())
            .finish_non_exhaustive()
    }
}

impl<'p> Segmented<'p> {
    /// Buttons for `param`'s values. A continuous parameter gets two: its
    /// minimum and maximum.
    pub fn new(param: &'p dyn Param) -> Self {
        Self {
            param,
            style: SegmentedStyle::default(),
        }
    }

    /// How it looks.
    pub fn style(mut self, style: SegmentedStyle) -> Self {
        self.style = style;
        self
    }

    /// Handles the mouse and draws the buttons, equally wide, filling `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let param = self.param;
        let style = &self.style;
        let count = param
            .step_count()
            .map_or(2, |n| n as usize + 1)
            .clamp(2, MAX_SEGMENTS);
        let last = (count - 1) as f32;
        let value_of = |i: usize| i as f32 / last;
        let width = rect.width() / count as f64;
        let segment = |i: usize| {
            Rect::new(
                rect.x0 + width * i as f64,
                rect.y0,
                rect.x0 + width * (i + 1) as f64,
                rect.y1,
            )
        };
        let index_at = |x: f64| (((x - rect.x0) / width) as usize).min(count - 1);

        let (_, input, memory, host) = ui.parts();
        let hovered = input
            .pointer
            .filter(|&p| rect.contains(p))
            .map(|p| index_at(p.x));
        let pressed = input
            .pressed
            .filter(|&p| memory.drag.is_none() && rect.contains(p))
            .map(|p| index_at(p.x));
        let changed = pressed.is_some_and(|i| set_once(host, param, value_of(i)));
        if hovered.is_some() {
            ui.set_cursor(MouseCursor::Hand);
        }

        let selected = (param.normalized() * last).round() as usize;
        let outer = RoundedRect::from_rect(rect, style.corner_radius);
        let scene = ui.scene();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            style.background,
            None,
            &outer,
        );
        // Highlights are clipped to the rounded outline, so the end buttons
        // keep its corners.
        scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &outer);
        if let Some(i) = hovered.filter(|&i| i != selected) {
            let lit = lighten(style.background, 0.08);
            scene.fill(Fill::NonZero, Affine::IDENTITY, lit, None, &segment(i));
        }
        let mut fill = style.selected;
        if hovered == Some(selected) {
            fill = lighten(fill, 0.12);
        }
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            fill,
            None,
            &segment(selected),
        );
        scene.pop_layer();
        for i in 1..count {
            if i == selected || i == selected + 1 {
                continue;
            }
            let x = segment(i).x0;
            let divider = Line::new((x, rect.y0 + 4.0), (x, rect.y1 - 4.0));
            scene.stroke(
                &Stroke::new(1.0),
                Affine::IDENTITY,
                style.divider,
                None,
                &divider,
            );
        }
        for i in 0..count {
            let text = param.format_normalized(value_of(i));
            let text_style = if i == selected {
                &style.selected_text
            } else {
                &style.text
            };
            ui.text_in(&text, segment(i), Align::Center, text_style);
        }

        #[cfg(feature = "egui")]
        crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
        Response {
            rect,
            hovered: hovered.is_some(),
            dragged: false,
            changed,
            clicked: pressed.is_some(),
        }
    }
}

impl Ui<'_> {
    /// A [`Segmented`] control for `param` filling `rect`, in the default
    /// style.
    pub fn segmented(&mut self, param: &dyn Param, rect: Rect) -> Response {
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
        // Four buttons of 50 px.
        let rect = Rect::new(0.0, 0.0, 200.0, 24.0);
        let r = b.frame(press(130.0, 12.0), |ui| ui.segmented(&param, rect));
        assert!(r.changed && r.clicked);
        assert_eq!(param.value(), 3);
        // The selected one again: nothing to send.
        b.frame(press(149.0, 12.0), |ui| ui.segmented(&param, rect));
        b.frame(press(1.0, 12.0), |ui| ui.segmented(&param, rect));
        assert_eq!(param.value(), 1);
        assert_eq!(
            b.host.take(),
            ["begin", "set 0.667", "end", "begin", "set 0.000", "end"]
        );
    }
}
