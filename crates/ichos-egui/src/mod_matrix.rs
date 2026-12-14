//! An editor for a [`ModMatrix`].

use egui::Ui;
use ichos_core::modulation::{MAX_ROUTES, ModMatrix, ModRoute, ModSource};
use ichos_params::Param;

/// Edits `matrix`: one row per route (source, *via*, destination, amount
/// and a remove button) and a button to add one. `sources` names the
/// sources to offer, such as [`ModSource::BUILT_IN`] followed by your LFOs
/// and envelopes; `destinations` are the parameters routes can reach.
/// Routes to a destination not in the list show its ID. Returns whether
/// the matrix changed.
pub fn mod_matrix(
    ui: &mut Ui,
    matrix: &ModMatrix,
    sources: &[(ModSource, &str)],
    destinations: &[&dyn Param],
) -> bool {
    let source_name = |s: ModSource| {
        sources
            .iter()
            .find(|(x, _)| *x == s)
            .map_or_else(|| format!("Source {}", s.0), |(_, n)| (*n).to_owned())
    };
    let dest_name = |d: u32| {
        destinations
            .iter()
            .find(|p| p.hash() == d)
            .map_or_else(|| format!("#{d:08x}"), |p| p.name().to_owned())
    };
    let mut changed = false;
    let base = ("ichos-mod-matrix", matrix as *const ModMatrix as usize);
    egui::Grid::new(base)
        .num_columns(5)
        .striped(true)
        .show(ui, |ui| {
            ui.label("Source");
            ui.label("Via");
            ui.label("Destination");
            ui.label("Amount");
            ui.end_row();
            for (slot, route) in matrix.list() {
                let mut r = route;
                let id = (base, slot);
                egui::ComboBox::from_id_salt((id, "source"))
                    .selected_text(source_name(r.source))
                    .show_ui(ui, |ui| {
                        for (s, name) in sources {
                            ui.selectable_value(&mut r.source, *s, *name);
                        }
                    });
                let via = if r.via == ModSource::NONE {
                    "—".to_owned()
                } else {
                    source_name(r.via)
                };
                egui::ComboBox::from_id_salt((id, "via"))
                    .selected_text(via)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut r.via, ModSource::NONE, "—");
                        for (s, name) in sources {
                            ui.selectable_value(&mut r.via, *s, *name);
                        }
                    });
                egui::ComboBox::from_id_salt((id, "dest"))
                    .selected_text(dest_name(r.destination))
                    .show_ui(ui, |ui| {
                        for p in destinations {
                            ui.selectable_value(&mut r.destination, p.hash(), p.name());
                        }
                    });
                let mut percent = r.amount * 100.0;
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Slider::new(&mut percent, -100.0..=100.0)
                                .suffix(" %")
                                .fixed_decimals(0),
                        )
                        .changed()
                    {
                        r.amount = percent / 100.0;
                    }
                    if ui
                        .small_button("✕")
                        .on_hover_text("Remove this route")
                        .clicked()
                    {
                        matrix.set(slot, None);
                        changed = true;
                    }
                });
                ui.end_row();
                if r != route && matrix.get(slot).is_some() {
                    matrix.set(slot, Some(r));
                    changed = true;
                }
            }
        });
    let full = matrix.list().len() >= MAX_ROUTES;
    if let (Some((source, _)), Some(dest)) = (sources.first(), destinations.first()) {
        if ui
            .add_enabled(!full, egui::Button::new("+ Add route"))
            .clicked()
        {
            changed |= matrix
                .add(ModRoute::new(*source, dest.hash(), 0.0))
                .is_some();
        }
    }
    changed
}
