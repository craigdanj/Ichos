//! A valve mastering console in the vintage theme: every control works.
//!
//! `cargo run -p ichos-vello --release --example console`

mod panel;

use ichos_core::{DirectHost, Editor};
use ichos_vello::{Theme, VelloEditor};
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let started = Instant::now();
    VelloEditor::new((1180, 520), panel::params(), move |ui, params| {
        panel::draw(ui, params, started.elapsed().as_secs_f32());
    })
    .with_theme(Theme::vintage())
    .run_window("Valve Mastering Console • MK-II", Arc::new(DirectHost))
    .expect("editor window");
}
