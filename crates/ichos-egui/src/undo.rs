//! Undo and redo controls. Every editor made with this crate records its
//! parameter edits (see [`ichos_core::undo`]); these let the user step through them.

use crate::current_undo_host;
use egui::{Key, KeyboardShortcut, Modifiers, Ui};
use ichos_core::UndoHost;
use ichos_params::Params;
use std::sync::Arc;

const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const REDO_Y: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);

/// The current editor's undo history and host, for custom undo controls.
/// `None` outside an Ichos editor.
pub fn undo_host(ctx: &egui::Context) -> Option<Arc<UndoHost>> {
    current_undo_host(ctx)
}

/// Handles ⌘Z / Ctrl+Z (undo) and ⇧⌘Z, Ctrl+Shift+Z or Ctrl+Y (redo), unless a
/// text field has the keyboard (it has its own undo).
pub fn undo_shortcuts(ctx: &egui::Context, params: &dyn Params) {
    let Some(host) = current_undo_host(ctx) else {
        return;
    };
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    // the redo shortcuts first: ⇧⌘Z would also match a plain ⌘Z check
    let (redo, undo) = ctx.input_mut(|i| {
        let redo = i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_Y);
        (redo, !redo && i.consume_shortcut(&UNDO))
    });
    if redo {
        host.redo(params);
    } else if undo {
        host.undo(params);
    }
}

/// Undo and redo buttons (with what they'll change on hover), plus the
/// keyboard shortcuts of [`undo_shortcuts`].
pub fn undo_buttons(ui: &mut Ui, params: &dyn Params) {
    undo_shortcuts(ui.ctx(), params);
    let Some(host) = current_undo_host(ui.ctx()) else {
        return;
    };
    let history = host.history();
    ui.horizontal(|ui| {
        let undo = ui
            .add_enabled(history.can_undo(), egui::Button::new("Undo").small())
            .on_hover_text(
                history
                    .undo_label()
                    .map_or("Nothing to undo".into(), |l| format!("Undo {l}")),
            )
            .on_disabled_hover_text("Nothing to undo");
        if undo.clicked() {
            host.undo(params);
        }
        let redo = ui
            .add_enabled(history.can_redo(), egui::Button::new("Redo").small())
            .on_hover_text(
                history
                    .redo_label()
                    .map_or("Nothing to redo".into(), |l| format!("Redo {l}")),
            )
            .on_disabled_hover_text("Nothing to redo");
        if redo.clicked() {
            host.redo(params);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{DirectHost, GuiHost, UndoHistory};
    use ichos_params::{FloatParam, FloatRange, Param};

    struct P(FloatParam);
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.0]
        }
    }

    fn press(
        ctx: &egui::Context,
        host: &Arc<UndoHost>,
        params: &P,
        modifiers: Modifiers,
        key: Key,
    ) {
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        let mut output = ctx.run_ui(input, |ui| {
            crate::set_host(ui.ctx(), host.clone());
            undo_shortcuts(ui.ctx(), params);
        });
        output.textures_delta.clear(); // headless: nothing uploads them
    }

    #[test]
    fn shortcuts_undo_and_redo() {
        let p = P(FloatParam::new(
            "a",
            "A",
            0.0,
            FloatRange::Linear { min: 0.0, max: 1.0 },
        ));
        let host = Arc::new(UndoHost::new(
            Arc::new(DirectHost),
            Arc::new(UndoHistory::new()),
        ));
        host.begin_edit(&p.0);
        host.set_param(&p.0, 0.5);
        host.end_edit(&p.0);
        let ctx = egui::Context::default();
        press(&ctx, &host, &p, Modifiers::COMMAND, Key::Z);
        assert_eq!(p.0.value(), 0.0);
        press(
            &ctx,
            &host,
            &p,
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::Z,
        );
        assert_eq!(p.0.value(), 0.5);
        press(&ctx, &host, &p, Modifiers::COMMAND, Key::Z);
        press(&ctx, &host, &p, Modifiers::COMMAND, Key::Y);
        assert_eq!(p.0.value(), 0.5);
    }
}
