//! A linear fader, drawn by the theme's skin.

use crate::drag::{Axis, Place, drag_value};
use crate::skin::{FaderLook, Interaction, Orientation};
use crate::ui::{Id, Response, Ui};
use crate::value::{Binding, Scale};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect};
use std::ops::RangeInclusive;

/// A linear fader for a parameter or a number of your own, filling its
/// rectangle: vertical when it's taller than wide, horizontal otherwise.
///
/// The thumb follows the mouse (Shift for fine control); scroll over it, and
/// double-click or Alt-click to reset. It can show a signal level inside
/// its slot, and a label (or, while dragged, the value) underneath.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, level: &ichos_params::FloatParam, signal: f32) {
/// use ichos_vello::{Fader, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(34.0, 220.0));
/// Fader::new(level).meter(signal).show(ui, rect);
/// # }
/// ```
pub struct Fader<'a> {
    tooltip: Option<String>,
    value: Binding<'a>,
    label: Option<String>,
    meter: Option<f32>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for Fader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fader")
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

impl<'a> Fader<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A fader for a parameter (or any [`Binding`]), without a label.
    pub fn new(value: impl Into<Binding<'a>>) -> Self {
        Self {
            tooltip: None,
            value: value.into(),
            label: None,
            meter: None,
            accent: None,
            id: None,
        }
    }

    /// A fader for a number of your own in `range`.
    pub fn value(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self::new(Binding::value(value, range))
    }

    /// A label underneath (the value replaces it while dragged).
    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    /// Labelled with its parameter's name.
    pub fn named(mut self) -> Self {
        self.label = self.value.param().map(|p| p.name().to_uppercase());
        self
    }

    /// A signal level (0 to 1) shown inside the slot.
    pub fn meter(mut self, level: f32) -> Self {
        self.meter = Some(level);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// For a number of your own: how the range maps onto the travel.
    pub fn scale(mut self, s: Scale) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.scale = s;
        }
        self
    }

    /// For a number of your own: where double-click resets it to.
    pub fn default_value(mut self, v: f32) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.default = Some(v);
        }
        self
    }

    /// For a number of your own: rounds it to multiples of `s`.
    pub fn step(mut self, s: f32) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.step = Some(s);
        }
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws the fader filling `rect`.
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
        let (pal, ty) = (&theme.palette, &theme.typography);
        let vertical = rect.height() > rect.width();
        let label_h = if self.label.is_some() {
            ty.label_size + 8.0
        } else {
            0.0
        };
        let track = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.max.y - label_h));
        let mut look = FaderLook {
            rect: track,
            orientation: if vertical {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            },
            value: 0.0,
            meter: self.meter,
            accent: self.accent.unwrap_or(pal.accent),
            state: Interaction::idle(),
        };
        let (t0, t1) = look.travel();
        let id = self.id.unwrap_or_else(|| match self.value.param() {
            Some(p) => Id::param(p),
            None => Id::new(("fader", rect.min.x as i32, rect.min.y as i32)),
        });
        let axis = if vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let act = drag_value(
            ui,
            &mut self.value,
            id,
            |p| track.contains(p),
            axis,
            (t1 - t0).length(),
            Place::new(track, self.label.as_deref()),
        );
        look.value = self.value.normalized();
        look.state = Interaction {
            hovered: act.hovered,
            active: act.dragged,
            focused: act.focused,
            enabled: true,
        };
        let mut p = ui.painter();
        theme.skin.fader(&mut p, &look, pal);
        let text = if act.dragged {
            Some(self.value.text())
        } else {
            self.label.clone()
        };
        if let Some(text) = text.filter(|t| !t.is_empty() && label_h > 0.0) {
            let color = if act.dragged {
                look.accent
            } else {
                crate::paint::mix(pal.text_dim, pal.text, 0.5)
            };
            p.engraved_text(
                Pos2::new(rect.center().x, rect.bottom()),
                Align2::CENTER_BOTTOM,
                &text,
                &ty.label().color(color),
            );
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.value.param() {
            crate::overlay::param_popup(ui, param, id, rect, None);
        }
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
    /// A [`Fader`] for `param` filling `rect`: vertical if it's taller than
    /// wide.
    pub fn fader(&mut self, param: &dyn ichos_params::Param, rect: Rect) -> Response {
        Fader::new(param).show(self, rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, bipolar, drag_to, press, release};
    use emath::Vec2;
    use ichos_params::Param;

    #[test]
    fn the_thumb_follows_the_mouse() {
        let (param, mut b) = (bipolar("mix"), Bench::new());
        // 218 wide, 20 tall: the thumb travels 200 px (9 px margins).
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(218.0, 20.0));
        b.frame(press(109.0, 10.0), |ui| ui.fader(&param, rect));
        b.frame(drag_to(159.0, 10.0), |ui| ui.fader(&param, rect));
        assert!(
            (param.normalized() - 0.75).abs() < 1e-3,
            "{}",
            param.normalized()
        );
        b.frame(release(159.0, 10.0), |ui| ui.fader(&param, rect));
        assert_eq!(b.host.take().len(), 3);
    }

    #[test]
    fn vertical_faders_go_up() {
        let (param, mut b) = (bipolar("mix"), Bench::new());
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(30.0, 120.0));
        let show = |ui: &mut Ui<'_>| Fader::new(&param).named().meter(0.5).show(ui, rect);
        b.frame(press(15.0, 60.0), show);
        b.frame(drag_to(15.0, -100.0), show);
        assert_eq!(param.normalized(), 1.0);
        b.frame(drag_to(15.0, 300.0), show);
        assert_eq!(param.normalized(), 0.0);
        b.frame(release(15.0, 300.0), show);
        assert_eq!(b.host.take(), ["begin", "set 1.000", "set 0.000", "end"]);
    }
}
