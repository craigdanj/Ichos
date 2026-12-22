//! A tour of Ichos's Vello widgets, a page per group, with a theme picker.
//! Everything responds to the mouse.
//!
//! `cargo run -p ichos-vello --release --example widgets`

mod panel;

use ichos_core::{DirectHost, Editor};
use ichos_vello::VelloEditor;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let started = Instant::now();
    VelloEditor::new(panel::SIZE, panel::State::new(), move |ui, state| {
        panel::draw(ui, state, started.elapsed().as_secs_f32());
    })
    .with_scaling(0.6)
    .run_window("Ichos Vello: widgets", Arc::new(DirectHost))
    .expect("editor window");
}
