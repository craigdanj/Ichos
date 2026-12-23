//! Buttons: round icon buttons, pill-shaped text buttons and small letter
//! chips, latching or momentary, drawn by the theme's skin.

use crate::access::{self, AccessRole};
use crate::icons::{Icon, paint_icon};
use crate::skin::{ButtonLook, ButtonShape, Interaction, PadKind, PadLook};
use crate::ui::{Id, Response, Ui};
use crate::value::Flag;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// The mouse for a button in `rect`: whether it's hovered, pressed this
/// frame, and held, and whether a latching button's flag changed.
/// The mouse, keyboard and screen reader for a button called `label`:
/// latching with a `flag`, momentary without. Returns its state, whether it
/// was pressed, and whether its flag changed.
fn press(
    ui: &mut Ui<'_>,
    rect: Rect,
    flag: Option<&mut Flag<'_>>,
    label: &str,
) -> (Interaction, bool, bool) {
    let hovered = ui.hovers(rect);
    let mut clicked = ui.pressed_in(rect);
    let held = hovered && ui.input().primary_down;
    let id = match flag.as_ref().and_then(|f| f.param()) {
        Some(p) => Id::param(p),
        None => Id::new(("button", rect.min.x.to_bits(), rect.min.y.to_bits())),
    };
    let mut changed = false;
    match flag {
        Some(f) => {
            changed = clicked && f.toggle(ui.host());
            changed |= access::flag(ui, id, rect, Some(label), AccessRole::Switch, f, clicked);
        }
        None => clicked |= access::button(ui, id, rect, label, clicked),
    }
    if hovered {
        ui.set_cursor(MouseCursor::Hand);
    }
    let state = Interaction {
        hovered,
        active: held,
        focused: ui.shows_focus(id),
        enabled: true,
    };
    (state, clicked, changed)
}

fn response(rect: Rect, state: Interaction, clicked: bool, changed: bool) -> Response {
    Response {
        rect,
        hovered: state.hovered,
        dragged: false,
        changed,
        clicked,
    }
}

/// A round button with an icon: power, solo, phase, mute. Latching for an
/// on/off parameter or a `bool` of your own ([`toggle`](Self::toggle)),
/// or momentary ([`new`](Self::new); check
/// [`Response::clicked`]).
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, bypass: &ichos_params::BoolParam) {
/// use ichos_vello::{Icon, IconButton, Pos2};
/// IconButton::toggle(bypass, Icon::Power).show(ui, Pos2::new(20.0, 20.0));
/// if IconButton::new(Icon::Gear).ghost().show(ui, Pos2::new(60.0, 20.0)).clicked {
///     // open the settings
/// }
/// # }
/// ```
pub struct IconButton<'a> {
    tooltip: Option<String>,
    icon: Icon,
    flag: Option<Flag<'a>>,
    diameter: f32,
    accent: Option<Color32>,
    shape: ButtonShape,
}

impl std::fmt::Debug for IconButton<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconButton")
            .field("icon", &self.icon)
            .field("flag", &self.flag)
            .finish_non_exhaustive()
    }
}

impl<'a> IconButton<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A momentary button.
    pub fn new(icon: Icon) -> Self {
        Self {
            tooltip: None,
            icon,
            flag: None,
            diameter: 30.0,
            accent: None,
            shape: ButtonShape::Round,
        }
    }

    /// A latching button for `flag`: lit while it's on.
    pub fn toggle(flag: impl Into<Flag<'a>>, icon: Icon) -> Self {
        Self {
            flag: Some(flag.into()),
            ..Self::new(icon)
        }
    }

    pub fn diameter(mut self, d: f32) -> Self {
        self.diameter = d;
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// No socket: just the icon, with a hover highlight.
    pub fn ghost(mut self) -> Self {
        self.shape = ButtonShape::Ghost;
        self
    }

    /// Handles the mouse and draws the button with its top left at `at`.
    pub fn show(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, at);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let center = at + Vec2::splat(self.diameter / 2.0);
        self.show_at(ui, center)
    }

    /// As [`show`](Self::show), centred on `center`.
    pub fn show_at(mut self, ui: &mut Ui<'_>, center: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_at_untipped(ui, center);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_at_untipped(mut self, ui: &mut Ui<'_>, center: Pos2) -> Response {
        let rect = Rect::from_center_size(center, Vec2::splat(self.diameter));
        let theme = ui.theme().clone();
        let name = format!("{:?}", self.icon);
        let (state, clicked, changed) = press(ui, rect, self.flag.as_mut(), &name);
        let on = self.flag.as_ref().is_some_and(Flag::is_on);
        let look = ButtonLook {
            rect,
            shape: self.shape,
            on,
            accent: self.accent.unwrap_or(theme.palette.accent),
            state,
        };
        let mut p = ui.painter();
        let color = theme.skin.button(&mut p, &look, &theme.palette);
        let k = if self.shape == ButtonShape::Ghost {
            0.62
        } else {
            0.42
        };
        paint_icon(
            &mut p,
            self.icon,
            Rect::from_center_size(center, Vec2::splat(self.diameter * k)),
            color,
        );
        #[cfg(feature = "egui")]
        if let Some(param) = self.flag.as_ref().and_then(Flag::param) {
            crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
        }
        response(rect, state, clicked, changed)
    }
}

/// A pill-shaped text button ("BYPASS"), latching for an on/off parameter
/// or a `bool` of your own, or momentary.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut solo: bool) {
/// use ichos_vello::{PillButton, Pos2};
/// PillButton::toggle("SOLO", &mut solo).show(ui, Pos2::new(20.0, 20.0));
/// # }
/// ```
pub struct PillButton<'a> {
    tooltip: Option<String>,
    text: String,
    flag: Option<Flag<'a>>,
    size: Option<Vec2>,
    accent: Option<Color32>,
}

impl std::fmt::Debug for PillButton<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PillButton")
            .field("text", &self.text)
            .field("flag", &self.flag)
            .finish_non_exhaustive()
    }
}

impl<'a> PillButton<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A momentary button.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            tooltip: None,
            text: text.into(),
            flag: None,
            size: None,
            accent: None,
        }
    }

    /// A latching button for `flag`.
    pub fn toggle(text: impl Into<String>, flag: impl Into<Flag<'a>>) -> Self {
        Self {
            flag: Some(flag.into()),
            ..Self::new(text)
        }
    }

    /// Its size; by default it fits the text, 30 px tall.
    pub fn size(mut self, s: Vec2) -> Self {
        self.size = Some(s);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// The size it will take.
    pub fn measure(&self, ui: &mut Ui<'_>) -> Vec2 {
        self.size.unwrap_or_else(|| {
            let font = ui.theme().typography.label();
            Vec2::new(ui.text_size(&self.text, &font).x + 34.0, 30.0)
        })
    }

    /// Handles the mouse and draws the button with its top left at `at`.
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
        let (state, clicked, changed) = press(ui, rect, self.flag.as_mut(), &self.text);
        let on = self.flag.as_ref().is_some_and(Flag::is_on);
        let look = ButtonLook {
            rect,
            shape: ButtonShape::Pill,
            on,
            accent: self.accent.unwrap_or(theme.palette.accent),
            state,
        };
        let mut p = ui.painter();
        let color = theme.skin.button(&mut p, &look, &theme.palette);
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            &self.text,
            &theme.typography.label().color(color),
        );
        #[cfg(feature = "egui")]
        if let Some(param) = self.flag.as_ref().and_then(Flag::param) {
            crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
        }
        response(rect, state, clicked, changed)
    }
}

/// A small square latching button with a letter: solo "S", mute "M",
/// arm "R".
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mute: &ichos_params::BoolParam) {
/// use ichos_vello::{Pos2, ToggleChip};
/// ToggleChip::new(mute, "M").show(ui, Pos2::new(20.0, 20.0));
/// # }
/// ```
pub struct ToggleChip<'a> {
    tooltip: Option<String>,
    flag: Flag<'a>,
    text: String,
    accent: Option<Color32>,
    size: Vec2,
}

impl std::fmt::Debug for ToggleChip<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToggleChip")
            .field("text", &self.text)
            .field("flag", &self.flag)
            .finish_non_exhaustive()
    }
}

impl<'a> ToggleChip<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn new(flag: impl Into<Flag<'a>>, text: impl Into<String>) -> Self {
        Self {
            tooltip: None,
            flag: flag.into(),
            text: text.into(),
            accent: None,
            size: Vec2::new(34.0, 26.0),
        }
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    pub fn size(mut self, s: Vec2) -> Self {
        self.size = s;
        self
    }

    /// Handles the mouse and draws the chip with its top left at `at`.
    pub fn show(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, at);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, at: Pos2) -> Response {
        let rect = Rect::from_min_size(at, self.size);
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let (state, clicked, changed) = press(ui, rect, Some(&mut self.flag), &self.text);
        let on = self.flag.is_on();
        let accent = self.accent.unwrap_or(pal.accent);
        let mut p = ui.painter();
        theme.skin.pad(
            &mut p,
            &PadLook {
                rect,
                radius: 3.0,
                on,
                level: 1.0,
                accent,
                kind: PadKind::Chip,
                state,
            },
            pal,
        );
        let c = theme
            .skin
            .tinted_label_color(on, state.hovered, accent, pal);
        let font = theme
            .typography
            .label()
            .size(theme.typography.label_size * 1.2);
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            &self.text,
            &font.color(c),
        );
        #[cfg(feature = "egui")]
        if let Some(param) = self.flag.param() {
            crate::overlay::param_popup(ui, param, crate::ui::Id::param(param), rect, None);
        }
        response(rect, state, clicked, changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, at, press};
    use ichos_params::BoolParam;

    #[test]
    fn a_momentary_button_reports_a_click_and_changes_nothing() {
        let mut b = Bench::new();
        let r = b.frame(press(15.0, 15.0), |ui| {
            IconButton::new(Icon::Gear).show(ui, Pos2::ZERO)
        });
        assert!(r.clicked && !r.changed);
        assert_eq!(r.rect, Rect::from_min_size(Pos2::ZERO, Vec2::splat(30.0)));
        let r = b.frame(at(15.0, 15.0), |ui| {
            IconButton::new(Icon::Gear).show(ui, Pos2::ZERO)
        });
        assert!(r.hovered && !r.clicked);
    }

    #[test]
    fn a_latching_button_flips_its_parameter_in_one_edit() {
        let mut b = Bench::new();
        let power = BoolParam::new("power", "Power", false);
        let r = b.frame(press(15.0, 15.0), |ui| {
            IconButton::toggle(&power, Icon::Power).show(ui, Pos2::ZERO)
        });
        assert!(r.changed && power.value());
        assert_eq!(b.host.take(), ["begin", "set 1.000", "end"]);
    }

    #[test]
    fn a_pill_fits_its_text_and_flips_a_bool() {
        let mut b = Bench::new();
        let mut solo = false;
        let r = b.frame(press(10.0, 10.0), |ui| {
            PillButton::toggle("SOLO", &mut solo).show(ui, Pos2::ZERO)
        });
        assert!(solo && r.changed);
        assert!(r.rect.width() > 34.0 && r.rect.height() == 30.0);
        assert!(b.host.take().is_empty());
    }

    #[test]
    fn a_chip_flips_and_a_miss_does_nothing() {
        let mut b = Bench::new();
        let mut mute = false;
        b.frame(press(50.0, 10.0), |ui| {
            ToggleChip::new(&mut mute, "M").show(ui, Pos2::ZERO)
        });
        assert!(!mute);
        b.frame(press(10.0, 10.0), |ui| {
            ToggleChip::new(&mut mute, "M").show(ui, Pos2::ZERO)
        });
        assert!(mute);
    }
}
