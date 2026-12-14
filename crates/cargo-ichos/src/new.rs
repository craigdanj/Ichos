//! `cargo ichos new`: a plugin project that builds as a standalone app,
//! CLAP, VST3 and LV2 from the start.

use crate::Result;
use std::path::Path;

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

pub(crate) fn create(name: &str, instrument: bool, ichos_path: Option<&Path>) -> Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("use letters, digits, - and _ in the name".into());
    }
    let dir = Path::new(name);
    if dir.exists() {
        return Err(format!("{name} already exists"));
    }
    let ty = pascal(name);
    let display = ty.clone();
    let crate_name = name.replace('-', "_");
    let dependency = match ichos_path {
        Some(p) => format!(
            "ichos = {{ path = {:?}, features = [\"clap\", \"vst3\", \"lv2\"] }}",
            std::fs::canonicalize(p)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .join("crates/ichos")
        ),
        None => {
            "ichos = { version = \"0.2\", features = [\"clap\", \"vst3\", \"lv2\"] }".to_string()
        }
    };
    let (kind, au_type) = if instrument {
        ("instrument", "aumu")
    } else {
        ("effect", "aufx")
    };
    let subtype: String = crate_name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .chain("xxxx".chars())
        .take(4)
        .collect();

    let cargo_toml = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
{dependency}

[package.metadata.ichos]
name = "{display}"
id = "com.example.{crate_name}"
vendor = "Example"
# Audio Unit codes (four ASCII characters each), used by `cargo ichos bundle --format au` on macOS.
au-type = "{au_type}"
au-subtype = "{subtype}"
au-manufacturer = "Exmp"
"#
    );

    let process = if instrument {
        r#"        // A simple sine voice: replace with your synth.
        let gain = ichos::dsp::db_to_gain(self.params.gain.value());
        let mut events = context.events.iter().peekable();
        for (i, sample) in buffer.channel_mut(0).iter_mut().enumerate() {
            while let Some(e) = events.next_if(|e| e.time as usize <= i) {
                match e.kind {
                    EventKind::NoteOn { key, .. } => {
                        self.note = Some(key);
                        self.osc.set_frequency(ichos::dsp::note_to_hz(key as f32), self.sample_rate);
                    }
                    EventKind::NoteOff { key, .. } if self.note == Some(key) => self.note = None,
                    _ => {}
                }
            }
            let target = if self.note.is_some() { gain } else { 0.0 };
            self.level.set_target(target);
            *sample = self.osc.next_sample() * self.level.next_sample();
        }
        buffer.copy_to_all(0);
        ProcessStatus::Normal"#
    } else {
        r#"        self.level.set_target(ichos::dsp::db_to_gain(self.params.gain.value()));
        for i in 0..buffer.frames() {
            let g = self.level.next_sample();
            for c in buffer.channels_mut() {
                c[i] *= g;
            }
        }
        ProcessStatus::Normal"#
    };
    let fields = if instrument {
        "    osc: ichos::dsp::Oscillator,\n    note: Option<u8>,\n    sample_rate: f64,\n"
    } else {
        ""
    };
    let field_init = if instrument {
        "            osc: ichos::dsp::Oscillator::new(ichos::dsp::Waveform::Saw),\n            note: None,\n            sample_rate: 48_000.0,\n"
    } else {
        ""
    };
    let prepare_extra = if instrument {
        "        self.sample_rate = config.sample_rate;\n"
    } else {
        ""
    };
    let lib_rs = format!(
        r#"use ichos::prelude::*;

#[derive(Params)]
pub struct {ty}Params {{
    pub gain: FloatParam,
}}

pub struct {ty} {{
    params: Arc<{ty}Params>,
    level: ichos::dsp::Smoother,
{fields}}}

impl Default for {ty} {{
    fn default() -> Self {{
        let gain = FloatParam::new("gain", "Gain", -6.0, FloatRange::Linear {{ min: -60.0, max: 6.0 }}).with_unit(" dB");
        Self {{
            params: Arc::new({ty}Params {{ gain }}),
            level: ichos::dsp::Smoother::new(10.0),
{field_init}        }}
    }}
}}

impl Plugin for {ty} {{
    const INFO: PluginInfo = PluginInfo {{
        name: "{display}",
        vendor: "Example",
        id: "com.example.{crate_name}",
        version: env!("CARGO_PKG_VERSION"),
        ..PluginInfo::{kind}()
    }};
    type Params = {ty}Params;

    fn params(&self) -> Arc<{ty}Params> {{
        self.params.clone()
    }}

    fn prepare(&mut self, config: &ProcessConfig) -> bool {{
        self.level.set_sample_rate(config.sample_rate);
{prepare_extra}        true
    }}

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {{
        let _ = &context;
{process}
    }}

    fn editor(&mut self) -> Option<Box<dyn Editor>> {{
        Some(ichos::gui::create_editor((360, 140), self.params.clone(), |ui, params| {{
            ui.heading("{display}");
            ichos::gui::generic_ui(ui, &**params);
        }}))
    }}
}}

ichos::clap::export_clap!({ty});
ichos::vst3::export_vst3!({ty});
ichos::lv2::export_lv2!({ty});
"#
    );
    let main_rs = format!(
        "fn main() {{\n    if let Err(e) = ichos::standalone::run::<{crate_name}::{ty}>() {{\n        eprintln!(\"error: {{e}}\");\n        std::process::exit(1);\n    }}\n}}\n"
    );

    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Cargo.toml"), cargo_toml).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/lib.rs"), lib_rs).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), main_rs).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(".gitignore"), "/target\n").map_err(|e| e.to_string())?;
    println!(
        "created {name}: `cargo run` for the standalone app, `cargo ichos bundle {name}` for plugins"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert_eq!(super::pascal("my-cool_synth"), "MyCoolSynth");
    }
}
