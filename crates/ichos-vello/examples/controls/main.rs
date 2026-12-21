//! Every control Ichos's Vello editors have, on one panel, in the
//! skeuomorphic skin. Everything responds to the mouse.
//!
//! `cargo run -p ichos-vello --release --example controls`

mod panel;

use ichos_core::{DirectHost, Editor};
use ichos_vello::{Theme, VelloEditor};
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let started = Instant::now();
    VelloEditor::new((1120, 760), panel::controls(), move |ui, controls| {
        panel::draw(ui, controls, started.elapsed().as_secs_f32());
    })
    .with_theme(Theme::skeuomorphic())
    .with_resizing((1000, 700))
    .run_window(
        "Ichos Vello: every control (skeuomorphic)",
        Arc::new(DirectHost),
    )
    .expect("editor window");
}
