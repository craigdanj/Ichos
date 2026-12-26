//! `cargo ichos new`: a plugin project that builds as a standalone app,
//! CLAP, VST3 and LV2 from the start, with tests, presets and CI.
//!
//! The templates are in `templates/`, as files with `__PLACEHOLDERS__`:
//! `common/` for every project, `plugins/<template>/` for the plugin, and
//! `gui/<egui|vello>/<template>.rs` for its editor, which becomes
//! `src/editor.rs`.

use crate::Result;
use std::path::Path;

/// What kind of plugin to start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Template {
    /// A polyphonic synth: oscillator, filter and envelope per voice.
    Synth,
    /// A stereo effect: a tone filter with smoothed gain and a dry/wet mix.
    Effect,
    /// A saturator, oversampled 4× so its harmonics don't alias.
    Distortion,
    /// A MIDI effect: a tempo-synced arpeggiator.
    MidiEffect,
}

/// What the editor is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gui {
    /// egui, drawn with OpenGL: sliders, works everywhere.
    Egui,
    /// Vello vector graphics on the GPU, through wgpu, falling back to egui
    /// where that can't run.
    Vello,
}

impl Gui {
    pub(crate) fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "egui" => Self::Egui,
            "vello" => Self::Vello,
            other => return Err(format!("no GUI {other:?}; there are egui and vello")),
        })
    }

    /// The editor of `template`, drawn with this.
    fn editor(self, template: Template) -> &'static str {
        macro_rules! editors {
            ($($t:ident => $file:literal),*) => {
                match (self, template) {
                    $(
                        (Self::Egui, Template::$t) => include_str!(concat!("../templates/gui/egui/", $file)),
                        (Self::Vello, Template::$t) => include_str!(concat!("../templates/gui/vello/", $file)),
                    )*
                }
            };
        }
        editors!(Synth => "synth.rs", Effect => "effect.rs", Distortion => "distortion.rs", MidiEffect => "midi-effect.rs")
    }

    /// The README's line about `src/editor.rs`.
    fn readme(self) -> &'static str {
        match self {
            Self::Egui => "the editor, drawn with egui: a slider per parameter.",
            Self::Vello => {
                "the editor, drawn with Vello on the GPU: knobs and switches you can restyle or replace. \
Where the GPU can't be used, or with `ICHOS_GUI=egui` set, its egui fallback opens instead."
            }
        }
    }
}

impl Template {
    pub(crate) const NAMES: &'static str = "synth, effect, distortion, midi-effect";

    pub(crate) fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "synth" | "instrument" => Self::Synth,
            "effect" => Self::Effect,
            "distortion" => Self::Distortion,
            "midi-effect" | "arpeggiator" => Self::MidiEffect,
            other => return Err(format!("no template {other:?}; there are {}", Self::NAMES)),
        })
    }

    fn files(self) -> &'static [(&'static str, &'static str)] {
        macro_rules! files {
            ($dir:literal: $($path:literal),*) => {
                &[$(($path, include_str!(concat!("../templates/plugins/", $dir, "/", $path)))),*]
            };
        }
        match self {
            Self::Synth => {
                files!("synth": "lib.rs", "tests/plugin.rs", "presets/init.ichospreset", "presets/soft-pad.ichospreset")
            }
            Self::Effect => {
                files!("effect": "lib.rs", "tests/plugin.rs", "presets/init.ichospreset", "presets/dark.ichospreset")
            }
            Self::Distortion => {
                files!("distortion": "lib.rs", "tests/plugin.rs", "presets/init.ichospreset", "presets/fuzz.ichospreset")
            }
            Self::MidiEffect => {
                files!("midi-effect": "lib.rs", "tests/plugin.rs", "presets/init.ichospreset", "presets/fast-up-down.ichospreset")
            }
        }
    }

    fn au_type(self) -> &'static str {
        match self {
            Self::Synth => "aumu",
            Self::Effect | Self::Distortion => "aufx",
            Self::MidiEffect => "aumi",
        }
    }

    fn blurb(self) -> &'static str {
        match self {
            Self::Synth => {
                "A polyphonic synth: each voice is an oscillator through a resonant filter, shaped by an envelope."
            }
            Self::Effect => "A stereo effect: a tone filter with smoothed gain and a dry/wet mix.",
            Self::Distortion => {
                "A saturator with drive, tone and mix, run at 4× the host's sample rate so its harmonics don't alias."
            }
            Self::MidiEffect => {
                "A MIDI effect: an arpeggiator that plays the held notes in turn, in time with the host."
            }
        }
    }
}

fn pascal(name: &str) -> String {
    name.split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// Every file of a new project, as (path, contents).
fn render(
    name: &str,
    template: Template,
    gui: Gui,
    dependency: &str,
) -> Result<Vec<(String, String)>> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !name.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return Err("use letters, digits, - and _ in the name, starting with a letter".into());
    }
    let ty = pascal(name);
    let crate_name = name.replace('-', "_");
    let subtype: String = crate_name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .chain("xxxx".chars())
        .take(4)
        .collect();
    let fill = |text: &str| {
        text.replace("__DEPENDENCY__", dependency)
            .replace("__AU_SUBTYPE__", &subtype)
            .replace("__AU_TYPE__", template.au_type())
            .replace("__BLURB__", template.blurb())
            .replace("__EDITOR__", gui.readme())
            .replace("__DISPLAY__", &ty)
            .replace("__CRATE__", &crate_name)
            .replace("__TYPE__", &ty)
            .replace("__NAME__", name)
    };
    let common: [(&str, &str); 6] = [
        ("src/editor.rs", gui.editor(template)),
        ("Cargo.toml", include_str!("../templates/common/Cargo.toml")),
        ("src/main.rs", include_str!("../templates/common/main.rs")),
        ("README.md", include_str!("../templates/common/README.md")),
        (".gitignore", include_str!("../templates/common/gitignore")),
        (
            ".github/workflows/ci.yml",
            include_str!("../templates/common/ci.yml"),
        ),
    ];
    Ok(common
        .iter()
        .copied()
        .chain(
            template
                .files()
                .iter()
                .map(|&(path, text)| (if path == "lib.rs" { "src/lib.rs" } else { path }, text)),
        )
        .map(|(path, text)| (path.to_string(), fill(text)))
        .collect())
}

pub(crate) fn create(
    name: &str,
    template: Template,
    gui: Gui,
    ichos_path: Option<&Path>,
) -> Result<()> {
    let dir = Path::new(name);
    if dir.exists() {
        return Err(format!("{name} already exists"));
    }
    let features = match gui {
        Gui::Egui => "features = [\"clap\", \"vst3\", \"lv2\"]",
        Gui::Vello => "features = [\"clap\", \"vst3\", \"lv2\", \"vello\"]",
    };
    let dependency = match ichos_path {
        Some(p) => format!(
            "ichos = {{ path = {:?}, {features} }}",
            std::fs::canonicalize(p)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .join("crates/ichos")
        ),
        None => format!(
            "ichos = {{ version = \"{}\", {features} }}",
            env!("CARGO_PKG_VERSION")
        ),
    };
    for (path, text) in render(name, template, gui, &dependency)? {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    println!("created {name} from the {template:?} template, with a {gui:?} editor:");
    println!("  cd {name}");
    println!("  cargo run                      # the standalone app");
    println!("  cargo ichos dev                # the same, reopened each time you save");
    println!("  cargo test                     # its tests");
    println!("  cargo ichos bundle {name}  # CLAP, VST3 and LV2 plugins");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(pascal("my-cool_synth"), "MyCoolSynth");
        assert!(render("9lives", Template::Synth, Gui::Egui, "").is_err());
        assert!(render("has space", Template::Synth, Gui::Egui, "").is_err());
        assert!(render("--help", Template::Synth, Gui::Egui, "").is_err());
        assert!(render("_x", Template::Synth, Gui::Egui, "").is_err());
    }

    #[test]
    fn every_placeholder_is_filled() {
        for t in ["synth", "effect", "distortion", "midi-effect"] {
            for gui in [Gui::Egui, Gui::Vello] {
                let template = Template::parse(t).unwrap();
                let files = render("my-plugin", template, gui, "ichos = \"0\"").unwrap();
                assert!(files.iter().any(|(p, _)| p == "src/lib.rs"));
                let editor = files.iter().find(|(p, _)| p == "src/editor.rs").unwrap();
                assert_eq!(editor.1.contains("VelloEditor"), gui == Gui::Vello);
                for (path, text) in files {
                    assert!(
                        !text.contains("__"),
                        "{t} {gui:?}: {path} has an unfilled placeholder"
                    );
                }
            }
        }
    }
}
