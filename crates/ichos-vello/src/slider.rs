//! A horizontal or vertical slider bound to a parameter.

use crate::drag::{Axis, drag_value};
use crate::knob::lighten;
use crate::ui::{Id, Response, Ui};
use ichos_params::Param;
use vello::kurbo::{Affine, Circle, Point, Rect, RoundedRect, Stroke};
use vello::peniko::{Color, Fill};

/// The colours and proportions of a [`Slider`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderStyle {
    /// The groove the handle runs in.
    pub track: Color,
    /// The groove from the start to the handle.
    pub fill: Color,
    /// The handle.
    pub handle: Color,
    /// The line around the handle.
    pub outline: Color,
    /// The groove's thickness in logical pixels.
    pub thickness: f64,
}

impl Default for SliderStyle {
    fn default() -> Self {
        Self {
            track: Color::from_rgb8(0x2b, 0x2f, 0x36),
            fill: Color::from_rgb8(0xf0, 0x8a, 0x2c),
            handle: Color::from_rgb8(0xd8, 0xdb, 0xe0),
            outline: Color::from_rgb8(0x12, 0x13, 0x16),
            thickness: 4.0,
        }
    }
}

/// A slider controlling a parameter: horizontal, or vertical with
/// [`vertical`](Self::vertical).
///
/// It behaves like a [`Knob`](crate::Knob): drag the handle (or anywhere on
/// the slider) to move it, by as far as the mouse moves, with Shift for
/// fine control; scroll over it; double-click or Alt-click to reset. A drag
/// is one automation gesture and one undo step.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mix: &ichos_params::FloatParam) {
/// use ichos_vello::{Slider, kurbo::Rect};
/// ui.slider(mix, Rect::new(20.0, 20.0, 220.0, 40.0));
/// Slider::new(mix).vertical().show(ui, Rect::new(240.0, 20.0, 260.0, 160.0));
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Slider<'p> {
    param: &'p dyn Param,
    axis: Axis,
    style: SliderStyle,
    id: Option<Id>,
}

impl std::fmt::Debug for Slider<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slider")
            .field("param", &self.param.id())
            .field("axis", &self.axis)
            .finish_non_exhaustive()
    }
}

impl<'p> Slider<'p> {
    /// A horizontal slider for `param`.
    pub fn new(param: &'p dyn Param) -> Self {
        Self {
            param,
            axis: Axis::Horizontal,
            style: SliderStyle::default(),
            id: None,
        }
    }

    /// Makes it vertical: up turns the value up.
    pub fn vertical(mut self) -> Self {
        self.axis = Axis::Vertical;
        self
    }

    /// How it looks.
    pub fn style(mut self, style: SliderStyle) -> Self {
        self.style = style;
        self
    }

    /// Its id, needed only for a second widget on the same parameter.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws the slider filling `rect`. The handle's
    /// diameter is the rectangle's thickness (its height, horizontally).
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let param = self.param;
        let id = self.id.unwrap_or_else(|| Id::param(param));
        let (length, across) = match self.axis {
            Axis::Horizontal => (rect.width(), rect.height()),
            Axis::Vertical => (rect.height(), rect.width()),
        };
        let handle_radius = (across / 2.0).min(length / 2.0).max(2.0);
        // The handle's centre travels this far, so a drag keeps it under the
        // mouse.
        let travel = (length - 2.0 * handle_radius).max(1.0);
        let act = drag_value(
            ui,
            param,
            id,
            |p| rect.contains(p),
            self.axis,
            travel as f32,
        );

        let value = param.normalized() as f64;
        let c = rect.center();
        let (start, at) = match self.axis {
            Axis::Horizontal => {
                let x0 = rect.x0 + handle_radius;
                (Point::new(x0, c.y), Point::new(x0 + travel * value, c.y))
            }
            Axis::Vertical => {
                let y0 = rect.y1 - handle_radius;
                (Point::new(c.x, y0), Point::new(c.x, y0 - travel * value))
            }
        };
        let end = match self.axis {
            Axis::Horizontal => Point::new(start.x + travel, c.y),
            Axis::Vertical => Point::new(c.x, start.y - travel),
        };
        let style = &self.style;
        let half = style.thickness / 2.0;
        let groove = |a: Point, b: Point| {
            RoundedRect::from_rect(Rect::from_points(a, b).inflate(half, half), half)
        };
        let lit = act.hovered || act.dragged;
        let scene = ui.scene();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            style.track,
            None,
            &groove(start, end),
        );
        let fill = if lit {
            lighten(style.fill, 0.15)
        } else {
            style.fill
        };
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            fill,
            None,
            &groove(start, at),
        );
        let handle = Circle::new(at, handle_radius - 1.0);
        let face = if lit {
            lighten(style.handle, 0.3)
        } else {
            style.handle
        };
        scene.fill(Fill::NonZero, Affine::IDENTITY, face, None, &handle);
        scene.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            style.outline,
            None,
            &handle,
        );

        #[cfg(feature = "egui")]
        crate::overlay::param_popup(ui, param, id, rect, None);
        Response {
            rect,
            hovered: act.hovered,
            dragged: act.dragged,
            changed: act.changed,
            clicked: act.clicked,
        }
    }
}

impl Ui<'_> {
    /// A horizontal [`Slider`] for `param` filling `rect`, in the default
    /// style.
    pub fn slider(&mut self, param: &dyn Param, rect: Rect) -> Response {
        Slider::new(param).show(self, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, bipolar, drag_to, press, release};

    #[test]
    fn the_handle_follows_the_mouse() {
        let (param, mut b) = (bipolar("mix"), Bench::new());
        // 220 wide, 20 tall: the handle's centre travels 200 px.
        let rect = Rect::new(0.0, 0.0, 220.0, 20.0);
        b.frame(press(110.0, 10.0), |ui| ui.slider(&param, rect));
        b.frame(drag_to(160.0, 10.0), |ui| ui.slider(&param, rect));
        assert!((param.normalized() - 0.75).abs() < 1e-5);
        b.frame(release(160.0, 10.0), |ui| ui.slider(&param, rect));
        assert_eq!(b.host.take(), ["begin", "set 0.750", "end"]);
    }

    #[test]
    fn vertical_sliders_go_up() {
        let (param, mut b) = (bipolar("mix"), Bench::new());
        let rect = Rect::new(0.0, 0.0, 20.0, 120.0);
        let show = |ui: &mut Ui<'_>| Slider::new(&param).vertical().show(ui, rect);
        b.frame(press(10.0, 60.0), show);
        b.frame(drag_to(10.0, 10.0), show);
        assert_eq!(param.normalized(), 1.0);
        b.frame(drag_to(10.0, 200.0), show);
        assert_eq!(param.normalized(), 0.0);
        b.frame(release(10.0, 200.0), show);
        assert_eq!(b.host.take(), ["begin", "set 1.000", "set 0.000", "end"]);
    }
}
