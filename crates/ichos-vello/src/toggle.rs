//! An on/off switch bound to a parameter.

use crate::drag::set_once;
use crate::knob::lighten;
use crate::text::{Align, TextStyle};
use crate::ui::{Response, Ui};
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use vello::kurbo::{Affine, Circle, Point, Rect, RoundedRect};
use vello::peniko::{Color, Fill};

/// The switch's size in logical pixels.
const WIDTH: f64 = 32.0;
const HEIGHT: f64 = 18.0;
/// The space between the switch and its label.
const GAP: f64 = 8.0;

/// The colours of a [`Toggle`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToggleStyle {
    /// The switch's background when on.
    pub on: Color,
    /// The switch's background when off.
    pub off: Color,
    /// The sliding thumb.
    pub thumb: Color,
    /// The label beside it.
    pub label: TextStyle,
}

impl Default for ToggleStyle {
    fn default() -> Self {
        Self {
            on: Color::from_rgb8(0xf0, 0x8a, 0x2c),
            off: Color::from_rgb8(0x17, 0x19, 0x1d),
            thumb: Color::from_rgb8(0xec, 0xec, 0xec),
            label: TextStyle::default(),
        }
    }
}

/// A switch for an on/off parameter, such as a
/// [`BoolParam`](ichos_params::BoolParam), with the parameter's name beside
/// it. A click on the switch or its name flips it, as one complete edit.
/// Other parameters count as on above halfway, and flip between 0 and 1.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, bypass: &ichos_params::BoolParam) {
/// ui.toggle(bypass, (20.0, 20.0));
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Toggle<'p> {
    param: &'p dyn Param,
    style: ToggleStyle,
    label: bool,
}

impl std::fmt::Debug for Toggle<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toggle")
            .field("param", &self.param.id())
            .finish_non_exhaustive()
    }
}

impl<'p> Toggle<'p> {
    /// A switch for `param`, labelled with its name.
    pub fn new(param: &'p dyn Param) -> Self {
        Self {
            param,
            style: ToggleStyle::default(),
            label: true,
        }
    }

    /// How it looks.
    pub fn style(mut self, style: ToggleStyle) -> Self {
        self.style = style;
        self
    }

    /// Leaves out the label: just the switch.
    pub fn without_label(mut self) -> Self {
        self.label = false;
        self
    }

    /// Handles the mouse and draws the switch with its top left at `at` and
    /// its label to the right.
    pub fn show(self, ui: &mut Ui<'_>, at: impl Into<Point>) -> Response {
        let at = at.into();
        let param = self.param;
        let style = &self.style;
        let switch = Rect::from_origin_size(at, (WIDTH, HEIGHT));
        let mut rect = switch;
        if self.label {
            let size = ui.text_size(param.name(), &style.label);
            rect = rect.union(Rect::from_origin_size(
                (switch.x1 + GAP, switch.center().y - size.height / 2.0),
                size,
            ));
        }

        let (_, input, memory, host) = ui.parts();
        let hovered = input.pointer.is_some_and(|p| rect.contains(p));
        let free = memory.drag.is_none();
        let clicked = free && input.pressed.is_some_and(|p| rect.contains(p));
        let on = param.normalized() >= 0.5;
        let changed = clicked && set_once(host, param, if on { 0.0 } else { 1.0 });
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }

        let on = param.normalized() >= 0.5;
        let mut back = if on { style.on } else { style.off };
        if hovered {
            back = lighten(back, 0.12);
        }
        let r = HEIGHT / 2.0;
        let scene = ui.scene();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            back,
            None,
            &RoundedRect::from_rect(switch, r),
        );
        let x = if on { switch.x1 - r } else { switch.x0 + r };
        let thumb = Circle::new((x, switch.center().y), r - 2.5);
        scene.fill(Fill::NonZero, Affine::IDENTITY, style.thumb, None, &thumb);
        if self.label {
            let label_area = Rect::new(switch.x1 + GAP, switch.y0, rect.x1, switch.y1);
            ui.text_in(param.name(), label_area, Align::Left, &style.label);
        }

        #[cfg(feature = "egui")]
        crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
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
    /// A [`Toggle`] for `param` with its top left at `at`, labelled with the
    /// parameter's name, in the default style.
    pub fn toggle(&mut self, param: &dyn Param, at: impl Into<Point>) -> Response {
        Toggle::new(param).show(self, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, at, press, release};
    use ichos_params::BoolParam;

    #[test]
    fn a_click_flips_it_in_one_edit() {
        let mut b = Bench::new();
        let param = BoolParam::new("sync", "Sync", false);
        let r = b.frame(press(10.0, 10.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert!(r.clicked && r.changed);
        assert!(param.value());
        b.frame(release(10.0, 10.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert_eq!(b.host.take(), ["begin", "set 1.000", "end"]);
        b.frame(press(10.0, 10.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert!(!param.value());
        assert_eq!(b.host.take(), ["begin", "set 0.000", "end"]);
    }

    #[test]
    fn its_label_is_clickable_and_elsewhere_isnt() {
        let mut b = Bench::new();
        let param = BoolParam::new("ping_pong", "Ping-pong", false);
        // On the label, right of the 32 px switch.
        let r = b.frame(press(50.0, 9.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert!(r.changed && r.rect.width() > WIDTH + GAP);
        // Below it.
        b.frame(press(10.0, 40.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert!(param.value());
        // Hovering changes nothing.
        b.frame(at(10.0, 10.0), |ui| ui.toggle(&param, (0.0, 0.0)));
        assert_eq!(b.host.take(), ["begin", "set 1.000", "end"]);
    }
}
