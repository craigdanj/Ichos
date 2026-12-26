//! A tour of Ichos's Vello widgets, a page per group, with a theme picker.
//! Everything responds to the mouse.
//!
//! `cargo run -p ichos-vello --release --example widgets`
//!
//! `-- --theme N` opens on theme N of the picker (0–6: 4 is sci-fi, 5
//! Field Radio, 6 frost).
//! `-- --snapshot <folder> [--theme N]` draws each page without a window
//! (theme N of the picker) to `<folder>/<theme>-<page>.png` instead.

mod panel;

use ichos_core::{DirectHost, Editor};
use ichos_vello::VelloEditor;
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    if let Some(dir) = flag("--snapshot") {
        let theme = flag("--theme").and_then(|t| t.parse().ok()).unwrap_or(4);
        snapshot(std::path::Path::new(&dir), theme);
        return;
    }
    let mut state = panel::State::new();
    if let Some(theme) = flag("--theme").and_then(|t| t.parse().ok()) {
        state.theme = theme;
    }
    let started = Instant::now();
    VelloEditor::new(panel::SIZE, state, move |ui, state| {
        panel::draw(ui, state, started.elapsed().as_secs_f32());
    })
    .with_scaling(0.6)
    .run_window("Ichos Vello: widgets", Arc::new(DirectHost))
    .expect("editor window");
}

/// Draws each page in theme `theme` to `dir`, a second into its animation.
fn snapshot(dir: &std::path::Path, theme: usize) {
    std::fs::create_dir_all(dir).expect("snapshot folder");
    let name = panel::THEMES[theme.min(panel::THEMES.len() - 1)].to_lowercase();
    for (i, page) in panel::PAGES.iter().enumerate() {
        let mut state = panel::State::new();
        (state.page, state.theme) = (i, theme);
        let shot =
            ichos_vello::offscreen::render(panel::SIZE, 2.0, ichos_vello::Theme::default(), |ui| {
                panel::draw(ui, &mut state, 1.0)
            })
            .expect("a GPU to draw with");
        let path = dir.join(format!("{name}-{}.png", page.to_lowercase()));
        shot.save_png(&path).expect("snapshot written");
        println!("{}", path.display());
    }
}
