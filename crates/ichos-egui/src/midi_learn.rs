//! MIDI learn from any parameter widget's right-click menu (see
//! [`ichos_core::midi_map`]).

use crate::gui_host;
use egui::{Response, Stroke, StrokeKind, Ui};
use ichos_core::MpeMode;
use ichos_params::Param;
use std::time::Duration;

/// Adds MIDI learn to a parameter widget: its right-click menu gets "MIDI
/// Learn" (the next controller moved is linked to `param`) and lists the
/// controllers already linked, each with a way to forget it. While waiting
/// for a controller the widget is outlined.
///
/// Small dots in the widget's top corners show when the DAW automates the
/// parameter (left) or has it on a hardware control (right), as the tooltip
/// says; CLAP hosts can tell.
///
/// The built-in widgets ([`param_slider`](crate::param_slider) and friends)
/// already call this; call it for your own. There's no menu where the host has
/// no MIDI input to learn from.
pub fn midi_learn_menu(ui: &Ui, response: &Response, param: &dyn Param) {
    let host = gui_host(ui.ctx());
    crate::marks::show(ui, response, param, &*host);
    let Some(map) = host.midi_map() else {
        return;
    };
    let hash = param.hash();
    let learning = map.learning() == Some(hash);
    if learning {
        let stroke = Stroke::new(2.0, ui.visuals().selection.stroke.color);
        ui.painter()
            .rect_stroke(response.rect.expand(2.0), 3.0, stroke, StrokeKind::Outside);
        // the audio thread completes the learn; look again soon
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    // sliders only sense drags; a right-click needs click sensing too
    let response = response.interact(egui::Sense::click());
    response.context_menu(|ui| {
        if midi_learn_items(ui, param) {
            ui.close();
        }
    });
    if learning {
        response.on_hover_text("Move a MIDI controller to link it (right-click to cancel)");
    }
}

/// The MIDI learn entries of a parameter's menu: "MIDI Learn" (or "Cancel
/// MIDI Learn" while waiting) and "Forget CC…" for each linked controller.
/// For menus built some other way than [`midi_learn_menu`], such as a Vello
/// editor's. Returns whether one was chosen, so the menu should close. Adds
/// nothing where the host has no MIDI input to learn from.
pub fn midi_learn_items(ui: &mut Ui, param: &dyn Param) -> bool {
    let host = gui_host(ui.ctx());
    let Some(map) = host.midi_map() else {
        return false;
    };
    let hash = param.hash();
    let mut chosen = false;
    if map.learning() == Some(hash) {
        if ui.button("Cancel MIDI Learn").clicked() {
            map.cancel_learn();
            chosen = true;
        }
    } else if ui
        .button("MIDI Learn")
        .on_hover_text("Then move a knob or fader on your controller")
        .clicked()
    {
        map.learn(hash);
        chosen = true;
    }
    let links = map.mappings_for(hash);
    if !links.is_empty() {
        ui.separator();
    }
    for link in &links {
        if ui
            .button(format!(
                "Forget CC {} (channel {})",
                link.cc,
                link.channel + 1
            ))
            .clicked()
        {
            map.unmap(link.channel, link.cc);
            chosen = true;
        }
    }
    chosen
}

/// A menu for when to read [MPE](ichos_core::mpe), with a dot while it is
/// being read. Adds nothing where the host has no MIDI input.
pub fn mpe_menu(ui: &mut Ui) {
    let host = gui_host(ui.ctx());
    let Some(map) = host.midi_map() else {
        return;
    };
    let mut mode = map.mpe();
    let title = format!("MPE: {}", mode.name());
    let color = if map.mpe_active() {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().weak_text_color()
    };
    let menu = egui::ComboBox::from_id_salt("ichos-mpe")
        .selected_text(egui::RichText::new(title).color(color))
        .width(90.0)
        .show_ui(ui, |ui| {
            let hints = [
                "Follow the controller",
                "For a controller that isn't recognised",
                "Ordinary MIDI only",
            ];
            for (choice, hint) in MpeMode::ALL.into_iter().zip(hints) {
                ui.selectable_value(&mut mode, choice, choice.name())
                    .on_hover_text(hint);
            }
        });
    menu.response
        .on_hover_text("Expressive controllers: bend, pressure and slide for each finger");
    if mode != map.mpe() {
        map.set_mpe(mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{CcMapping, MidiMap, QueuedHost, UndoHistory, UndoHost};
    use ichos_params::{FloatParam, FloatRange};
    use std::sync::Arc;

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .flat_map(|s| flatten(&s.shape))
            .collect()
    }

    fn flatten(shape: &egui::Shape) -> Vec<String> {
        match shape {
            egui::Shape::Text(t) => vec![t.galley.text().to_string()],
            egui::Shape::Vec(v) => v.iter().flat_map(flatten).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn the_menu_offers_learning_and_lists_links() {
        let p = FloatParam::new(
            "cutoff",
            "Cutoff",
            0.5,
            FloatRange::Linear { min: 0.0, max: 1.0 },
        );
        let map = Arc::new(MidiMap::new());
        map.map(CcMapping::new(0, 74, p.hash()));
        let queued: Arc<dyn ichos_core::GuiHost> =
            Arc::new(QueuedHost::new(|| {}).with_midi_map(map.clone()));
        let host = Arc::new(UndoHost::new(queued, Arc::new(UndoHistory::new())));
        let ctx = egui::Context::default();
        let rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                crate::set_host(ui.ctx(), host.clone());
                rect.set(crate::param_slider(ui, &p).rect);
            });
            out.textures_delta.clear(); // headless: nothing uploads them
            out
        };
        frame(Vec::new());
        let at = rect.get().center();
        let click = |button, pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![click(egui::PointerButton::Secondary, true)]);
        frame(vec![click(egui::PointerButton::Secondary, false)]);
        let shown = texts(&frame(Vec::new()));
        assert!(shown.iter().any(|t| t == "MIDI Learn"), "{shown:?}");
        assert!(
            shown.iter().any(|t| t == "Forget CC 74 (channel 1)"),
            "{shown:?}"
        );

        map.learn(p.hash());
        frame(Vec::new());
        let shown = texts(&frame(Vec::new()));
        assert!(shown.iter().any(|t| t == "Cancel MIDI Learn"), "{shown:?}");
    }
}
