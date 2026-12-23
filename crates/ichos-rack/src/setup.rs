//! Setups: the chain, each plugin's state and the tempo, saved as JSON.

use crate::{Engine, Rack};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ichos_host::{PluginDescription, PluginFormat};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file format's version. Newer files are refused rather than misread.
pub const VERSION: u32 = 1;

/// A saved rack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub version: u32,
    pub tempo: f64,
    pub slots: Vec<SavedSlot>,
}

/// One saved plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSlot {
    /// `clap`, `vst3`, `lv2` or `au`.
    pub format: String,
    pub path: PathBuf,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub instrument: bool,
    #[serde(default)]
    pub sandboxed: bool,
    #[serde(default)]
    pub bypassed: bool,
    /// The plugin's own state, base64. Absent if it couldn't be saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// What loading a setup did.
#[derive(Debug, Default)]
pub struct LoadReport {
    pub loaded: usize,
    /// Plugins that weren't loaded or restored, and why.
    pub problems: Vec<String>,
}

fn format_code(f: PluginFormat) -> &'static str {
    match f {
        PluginFormat::Clap => "clap",
        PluginFormat::Vst3 => "vst3",
        PluginFormat::Lv2 => "lv2",
        PluginFormat::Au => "au",
        _ => "unknown",
    }
}

fn parse_format(s: &str) -> Option<PluginFormat> {
    Some(match s {
        "clap" => PluginFormat::Clap,
        "vst3" => PluginFormat::Vst3,
        "lv2" => PluginFormat::Lv2,
        "au" => PluginFormat::Au,
        _ => return None,
    })
}

impl Setup {
    /// The rack as it is now. Plugins whose state can't be saved are kept
    /// without it, and named in the second value.
    pub fn capture(rack: &Rack, engine: &Engine) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let mut core = engine.lock();
        let tempo = core.transport.tempo.unwrap_or(120.0);
        let slots = (0..rack.slots.len())
            .map(|i| {
                let s = &rack.slots[i];
                let d = &s.description;
                let state = match rack.plugin(&mut core, i).map(|p| p.save_state()) {
                    // a plugin without state gives nothing to restore
                    Some(Ok(bytes)) if bytes.is_empty() => None,
                    Some(Ok(bytes)) => Some(STANDARD.encode(bytes)),
                    Some(Err(e)) => {
                        problems.push(format!("{}: state not saved: {e}", d.name));
                        None
                    }
                    None => None,
                };
                SavedSlot {
                    format: format_code(d.format).to_owned(),
                    path: d.path.clone(),
                    id: d.id.clone(),
                    name: d.name.clone(),
                    vendor: d.vendor.clone(),
                    instrument: d.instrument,
                    sandboxed: s.sandboxed,
                    bypassed: s.bypassed,
                    state,
                }
            })
            .collect();
        (
            Self {
                version: VERSION,
                tempo,
                slots,
            },
            problems,
        )
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a setup always serializes")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let setup: Self =
            serde_json::from_str(text).map_err(|e| format!("not a rack setup: {e}"))?;
        if setup.version > VERSION {
            return Err(format!(
                "this setup is from a newer ichos-rack (version {}; this one reads up to {VERSION})",
                setup.version
            ));
        }
        Ok(setup)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_json())
            .map_err(|e| format!("couldn't write {}: {e}", path.display()))
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
        Self::from_json(&text)
    }

    /// Empties the rack and loads this setup into it. Plugins that can't
    /// be found or loaded are left out and reported; the rest still load.
    pub fn apply(&self, rack: &mut Rack, engine: &Engine) -> LoadReport {
        let mut report = LoadReport::default();
        while !rack.slots.is_empty() {
            rack.remove(engine, rack.slots.len() - 1);
        }
        engine.lock().transport.tempo = Some(self.tempo);
        for saved in &self.slots {
            let Some(format) = parse_format(&saved.format) else {
                report
                    .problems
                    .push(format!("{}: unknown format {:?}", saved.name, saved.format));
                continue;
            };
            let description = PluginDescription {
                format,
                path: saved.path.clone(),
                id: saved.id.clone(),
                name: saved.name.clone(),
                vendor: saved.vendor.clone(),
                version: String::new(),
                instrument: saved.instrument,
            };
            let i = match rack.add(engine, &description, saved.sandboxed) {
                Ok(i) => i,
                Err(e) => {
                    report
                        .problems
                        .push(format!("{}: not loaded: {e}", saved.name));
                    continue;
                }
            };
            report.loaded += 1;
            if let Some(state) = &saved.state {
                let restored =
                    STANDARD
                        .decode(state)
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| match rack.plugin(&mut engine.lock(), i) {
                            Some(p) => p.load_state(&bytes).map_err(|e| e.to_string()),
                            None => Ok(()),
                        });
                if let Err(e) = restored {
                    report
                        .problems
                        .push(format!("{}: state not restored: {e}", saved.name));
                }
            }
            if saved.bypassed {
                rack.set_bypass(engine, i, true);
            }
        }
        rack.read_values(engine);
        report
    }
}
