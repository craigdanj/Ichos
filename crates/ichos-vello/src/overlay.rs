//! What Vello widgets get from the egui overlay: a parameter's right-click
//! menu (type a value, reset, MIDI learn) and typing a value in.

use crate::paint::{Painter, Stroke};
use crate::ui::{Id, Ui};
use crate::value::Binding;
use emath::{Pos2, Rect, Vec2};
use ichos_core::GuiHost;
use ichos_params::Param;
use std::hash::Hash;

fn set_once(host: &dyn GuiHost, param: &dyn Param, value: f32) {
    Binding::Param(param).set_once(host, value);
}

/// A widget's menu or value entry, open over the scene.
#[derive(Debug)]
pub(crate) struct Popup {
    id: Id,
    at: Pos2,
    width: f32,
    kind: Kind,
    /// Opened this frame: the click that opened it doesn't close it.
    fresh: bool,
}

#[derive(Debug)]
enum Kind {
    Menu,
    /// Typing a value: the text so far, and whether to focus it.
    Entry {
        text: String,
        focus: bool,
    },
}

/// For a parameter widget, after it handled the mouse: a right-click in
/// `rect` opens its menu, a click in `value_rect` (where it shows its value)
/// opens a value entry, and either is shown while open. While MIDI learn
/// waits for a controller for `param`, the widget is outlined. Shows the
/// DAW's marks on `param` too.
pub(crate) fn param_popup(
    ui: &mut Ui<'_>,
    param: &dyn Param,
    id: Id,
    rect: Rect,
    value_rect: Option<Rect>,
) {
    crate::marks::show(ui, param, rect);
    let Some(ctx) = ui.egui_ctx() else {
        return;
    };
    let dragging = ui.is_dragging();
    let learning = ui
        .host()
        .midi_map()
        .is_some_and(|map| map.learning() == Some(param.hash()));
    if learning {
        let accent = ui.theme().palette.accent;
        let mut p: Painter<'_> = ui.painter();
        p.rect_stroke(rect.expand(3.0), 4.0, Stroke::new(2.0, accent));
    }
    let (_, input, memory, host) = ui.parts();

    if let Some(at) = input.secondary_pressed.filter(|&p| rect.contains(p)) {
        memory.popup = Some(Popup {
            id,
            at,
            width: 0.0,
            kind: Kind::Menu,
            fresh: true,
        });
    }
    if let Some(value_rect) = value_rect
        && !dragging
        && input.pressed.is_some_and(|p| value_rect.contains(p))
    {
        memory.popup = Some(entry(param, id, value_rect));
    }
    let Some(popup) = memory.popup.as_mut().filter(|p| p.id == id) else {
        return;
    };

    let area = egui::Area::new(egui::Id::unique(("ichos-vello-popup", id)))
        .order(egui::Order::Foreground)
        .fixed_pos(popup.at)
        .constrain(true);
    let mut close = false;
    let mut type_value = false;
    match &mut popup.kind {
        Kind::Menu => {
            let shown = area.show(ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(150.0);
                    ui.label(egui::RichText::new(param.name()).weak());
                    if ui.button("Type a Value…").clicked() {
                        type_value = true;
                    }
                    if ui.button("Reset to Default").clicked() {
                        set_once(host, param, param.default_normalized());
                        close = true;
                    }
                    if host.midi_map().is_some() {
                        ui.separator();
                        close |= ichos_egui::midi_learn_items(ui, param);
                    }
                });
            });
            let clicked_away =
                ctx.input(|i| i.pointer.any_pressed()) && !shown.response.contains_pointer();
            if !popup.fresh && clicked_away {
                close = true;
            }
        }
        Kind::Entry { text, focus } => {
            let width = popup.width;
            area.show(ctx, |ui| {
                let edit = egui::TextEdit::singleline(text)
                    .desired_width(width)
                    .align(egui::Align2::CENTER_CENTER);
                let response = ui.add(edit);
                if std::mem::take(focus) {
                    response.request_focus();
                    select_all(ui.ctx(), response.id, text);
                }
                // Enter sets the value; Escape or a click elsewhere cancels.
                if response.lost_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && let Some(value) = param.parse(text)
                    {
                        set_once(host, param, value);
                    }
                    close = true;
                }
            });
        }
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    popup.fresh = false;
    if type_value {
        let width = 90.0;
        let field = Rect::from_min_size(popup.at, Vec2::new(width, 20.0));
        *popup = entry(param, id, field);
    } else if close {
        memory.popup = None;
    }
}

/// A value entry over `rect`, holding the parameter's value as it shows it.
fn entry(param: &dyn Param, id: Id, rect: Rect) -> Popup {
    let width = rect.width().max(70.0);
    Popup {
        id,
        at: Pos2::new(rect.center().x - width / 2.0, rect.top() - 2.0),
        width,
        kind: Kind::Entry {
            text: param.format_normalized(param.normalized()),
            focus: true,
        },
        fresh: true,
    }
}

/// Whether egui has the pointer: it's over an egui area (not egui's
/// background, which covers the whole window and is the Vello scene's), or
/// dragging in one.
pub(crate) fn egui_has_pointer(ctx: &egui::Context) -> bool {
    let over_area = ctx
        .pointer_latest_pos()
        .and_then(|p| ctx.layer_id_at(p))
        .is_some_and(|layer| layer.order != egui::Order::Background);
    over_area || ctx.egui_is_using_pointer()
}

/// Selects all of a text field's text, so typing replaces it.
fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        );
        state.cursor.set_char_range(Some(all));
        state.store(ctx, id);
    }
}

impl Ui<'_> {
    /// Shows egui widgets in `rect` of the editor, over the scene: an
    /// [`ichos_egui::PresetBar`], [`ichos_egui::undo_buttons`], or any
    /// other egui UI. `id` tells it apart from other such areas.
    ///
    /// ```no_run
    /// # fn draw(ui: &mut ichos_vello::Ui, params: &dyn ichos_params::Params) {
    /// let bar = ichos_vello::Rect::from_min_max((16.0, 12.0).into(), (300.0, 36.0).into());
    /// ui.egui_in("undo", bar, |ui| ichos_egui::undo_buttons(ui, params));
    /// # }
    /// ```
    pub fn egui_in<R>(
        &mut self,
        id: impl Hash + std::fmt::Debug,
        rect: Rect,
        add: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let width = rect.width();
        egui::Area::new(egui::Id::unique(id))
            .fixed_pos(rect.min + self.egui_offset())
            .show(self.egui(), |ui| {
                ui.set_min_width(width);
                ui.set_max_width(width);
                add(ui)
            })
            .inner
    }
}

#[cfg(test)]
mod tests {
    use crate::Knob;
    use crate::input::Input;
    use crate::testing::{Bench, at, bipolar, press};
    use emath::{Pos2, Rect};
    use ichos_params::Param;

    const CELL: Rect = Rect {
        min: Pos2::new(20.0, 20.0),
        max: Pos2::new(120.0, 180.0),
    };

    #[test]
    fn egui_has_the_pointer_only_over_its_areas() {
        let ctx = egui::Context::default();
        let pass = |at: egui::Pos2| {
            let raw = egui::RawInput {
                events: vec![egui::Event::PointerMoved(at)],
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                ..Default::default()
            };
            ctx.begin_pass(raw);
            let has = super::egui_has_pointer(&ctx);
            egui::Area::new(egui::Id::unique("bar"))
                .fixed_pos(egui::pos2(20.0, 20.0))
                .show(&ctx, |ui| ui.button("Save"));
            ctx.end_pass().textures_delta.clear();
            has
        };
        pass(egui::pos2(0.0, 0.0));
        // The previous pass's areas decide: over the scene, not egui's.
        pass(egui::pos2(200.0, 150.0));
        assert!(!pass(egui::pos2(200.0, 150.0)));
        pass(egui::pos2(30.0, 30.0));
        assert!(pass(egui::pos2(30.0, 30.0)));
    }

    #[test]
    fn a_right_click_opens_the_menu_and_reset_works() {
        let (param, mut b, ctx) = (bipolar("gain"), Bench::new(), egui::Context::default());
        param.set_normalized(0.8);
        let centre = CELL.center();
        let knob = |ui: &mut crate::Ui<'_>| Knob::new(&param).show_labelled(ui, CELL);
        let right_click = Input {
            secondary_pressed: Some(centre),
            ..at(centre.x, centre.y)
        };
        b.frame_with_egui(&ctx, right_click, Vec::new(), knob);
        let (_, shown) = b.frame_with_egui(&ctx, at(0.0, 0.0), Vec::new(), knob);
        assert!(shown.iter().any(|t| t == "Type a Value…"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Reset to Default"), "{shown:?}");
        // The host has no MIDI map: no MIDI entries.
        assert!(!shown.iter().any(|t| t.contains("MIDI")), "{shown:?}");
        assert!(b.host.take().is_empty());

        // Escape closes it.
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        b.frame_with_egui(&ctx, Input::default(), vec![escape], knob);
        let (_, shown) = b.frame_with_egui(&ctx, Input::default(), Vec::new(), knob);
        assert!(!shown.iter().any(|t| t == "Reset to Default"), "{shown:?}");
    }

    #[test]
    fn clicking_the_value_lets_you_type_one() {
        let (param, mut b, ctx) = (bipolar("gain"), Bench::new(), egui::Context::default());
        let knob = |ui: &mut crate::Ui<'_>| Knob::new(&param).show_labelled(ui, CELL);
        // Find where the value is drawn: the bottom of the response.
        let (r, _) = b.frame_with_egui(&ctx, Input::default(), Vec::new(), knob);
        let value = Pos2::new(r.rect.center().x, r.rect.bottom() - 4.0);
        b.frame_with_egui(&ctx, press(value.x, value.y), Vec::new(), knob);
        let (_, shown) = b.frame_with_egui(&ctx, Input::default(), Vec::new(), knob);
        // The field holds the current value.
        assert!(shown.iter().any(|t| t == "0.00"), "{shown:?}");
        let typed = egui::Event::Text("0.5".into());
        b.frame_with_egui(&ctx, Input::default(), vec![typed], knob);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        b.frame_with_egui(&ctx, Input::default(), vec![enter], knob);
        b.frame_with_egui(&ctx, Input::default(), Vec::new(), knob);
        // 0.5 of -1..1 is three quarters of the way.
        assert_eq!(b.host.take(), ["begin", "set 0.750", "end"]);
        let (_, shown) = b.frame_with_egui(&ctx, Input::default(), Vec::new(), knob);
        assert!(
            !shown.iter().any(|t| t == "0.5"),
            "the field closed: {shown:?}"
        );
    }
}
