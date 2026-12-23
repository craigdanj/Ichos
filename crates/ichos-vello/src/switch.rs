//! An on/off switch, drawn by the theme's skin.

use crate::skin::{Interaction, SwitchLook};
use crate::ui::{Response, Ui};
use crate::value::Flag;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// The gap between a switch and its label.
const GAP: f32 = 8.0;

/// A slide switch for an on/off parameter (a
/// [`BoolParam`](ichos_params::BoolParam)) or a `bool` of your own, with a
/// label beside it: a parameter's name by default. A click on the switch or
/// its label flips it, as one complete edit.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, bypass: &ichos_params::BoolParam, mut solo: bool) {
/// use ichos_vello::{Pos2, Switch};
/// ui.switch(bypass, Pos2::new(20.0, 20.0));
/// Switch::new(&mut solo).label("SOLO").show(ui, Pos2::new(20.0, 60.0));
/// # }
/// ```
pub struct Switch<'a> {
    tooltip: Option<String>,
    flag: Flag<'a>,
    label: Option<String>,
    size: Vec2,
    accent: Option<Color32>,
}

impl std::fmt::Debug for Switch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Switch")
            .field("flag", &self.flag)
            .finish_non_exhaustive()
    }
}

impl<'a> Switch<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn new(flag: impl Into<Flag<'a>>) -> Self {
        let flag = flag.into();
        let label = flag.param().map(|p| p.name().to_owned());
        Self {
            tooltip: None,
            flag,
            label,
            size: Vec2::new(40.0, 22.0),
            accent: None,
        }
    }

    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    pub fn no_label(mut self) -> Self {
        self.label = None;
        self
    }

    /// The switch's size; make it taller than wide for one that slides up.
    pub fn size(mut self, s: Vec2) -> Self {
        self.size = s;
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Handles the mouse and draws the switch with its top left at `at`.
    pub fn show(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, at);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let switch = Rect::from_min_size(at, self.size);
        let label_style = ty.label();
        let mut rect = switch;
        if let Some(label) = &self.label {
            let size = ui.text_size(label, &label_style);
            rect = rect.union(Rect::from_min_size(
                Pos2::new(switch.right() + GAP, switch.center().y - size.y / 2.0),
                size,
            ));
        }
        let hovered = ui.hovers(rect);
        let clicked = ui.pressed_in(rect);
        let mut changed = clicked && self.flag.toggle(ui.host());
        let id = match self.flag.param() {
            Some(p) => crate::ui::Id::param(p),
            None => crate::ui::Id::new(("switch", at.x.to_bits(), at.y.to_bits())),
        };
        changed |= crate::access::flag(
            ui,
            id,
            rect,
            self.label.as_deref(),
            crate::access::AccessRole::Switch,
            &mut self.flag,
            clicked,
        );
        let focused = ui.shows_focus(id);
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }
        let on = self.flag.is_on();
        let accent = self.accent.unwrap_or(pal.accent);
        let look = SwitchLook {
            rect: switch,
            on,
            t: if on { 1.0 } else { 0.0 },
            accent,
            state: Interaction {
                hovered,
                active: false,
                focused,
                enabled: true,
            },
        };
        let mut p = ui.painter();
        theme.skin.switch(&mut p, &look, pal);
        if let Some(label) = &self.label {
            let color = theme.skin.label_color(on, hovered, accent, pal);
            p.text(
                Pos2::new(switch.right() + GAP, switch.center().y),
                Align2::LEFT_CENTER,
                label,
                &label_style.color(color),
            );
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.flag.param() {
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
    /// A [`Switch`] for `param` with its top left at `at`, labelled with
    /// its name.
    pub fn switch(&mut self, param: &dyn ichos_params::Param, at: Pos2) -> Response {
        Switch::new(param).show(self, at)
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
        let r = b.frame(press(10.0, 10.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert!(r.clicked && r.changed);
        assert!(param.value());
        b.frame(release(10.0, 10.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert_eq!(b.host.take(), ["begin", "set 1.000", "end"]);
        b.frame(press(10.0, 10.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert!(!param.value());
        assert_eq!(b.host.take(), ["begin", "set 0.000", "end"]);
    }

    #[test]
    fn its_label_is_clickable_and_elsewhere_isnt() {
        let mut b = Bench::new();
        let param = BoolParam::new("ping_pong", "Ping-pong", false);
        // On the label, right of the 40 px switch.
        let r = b.frame(press(60.0, 11.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert!(r.changed && r.rect.width() > 40.0 + GAP);
        // Below it.
        b.frame(press(10.0, 40.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert!(param.value());
        // Hovering changes nothing.
        b.frame(at(10.0, 10.0), |ui| ui.switch(&param, Pos2::ZERO));
        assert_eq!(b.host.take(), ["begin", "set 1.000", "end"]);
    }

    #[test]
    fn a_bool_of_your_own_flips_without_the_host() {
        let mut b = Bench::new();
        let mut solo = false;
        b.frame(press(10.0, 10.0), |ui| {
            Switch::new(&mut solo).show(ui, Pos2::ZERO)
        });
        assert!(solo);
        assert!(b.host.take().is_empty());
    }
}
