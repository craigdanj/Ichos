//! Manual check: embeds an editor in an existing X11 window.
//! `cargo run -p ichos-egui --example embed_x11 -- <window-id>`

use ichos_core::{DirectHost, ParentWindow};
use ichos_egui::{create_editor, param_slider};
use ichos_params::{FloatParam, FloatRange};
use std::sync::Arc;

fn main() {
    let id = std::env::args().nth(1).expect("pass an X11 window id");
    let id = u64::from_str_radix(id.trim_start_matches("0x"), 16).expect("hex window id");
    let gain = Arc::new(
        FloatParam::new(
            "gain",
            "Gain",
            -6.0,
            FloatRange::Linear {
                min: -60.0,
                max: 6.0,
            },
        )
        .with_unit(" dB"),
    );
    let mut editor = create_editor((320, 120), gain, |ui, gain| {
        ui.heading("Embedded in a host window");
        param_slider(ui, &**gain);
    });
    let window = editor
        .attach(ParentWindow::X11(id), Arc::new(DirectHost), 1.0)
        .expect("attach");
    std::thread::sleep(std::time::Duration::from_secs(4));
    drop(window);
    println!("closed cleanly");
}
