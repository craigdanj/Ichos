//! Presets chosen in a DAW's own preset browser rather than the plugin's editor.

use super::ParamTable;
use crate::preset::{PRESET_EXTENSION, PresetEntry, PresetError, PresetLibrary};
use crate::{Plugin, PluginState, Preset};
use std::path::Path;

/// Largest preset file read, so a stray file can't exhaust memory.
const MAX_PRESET: u64 = 16 * 1024 * 1024;

/// `P`'s factory presets followed by the user's saved ones, in the order
/// [`PresetLibrary::entries`] gives them. Main thread.
pub fn host_presets<P: Plugin>() -> Vec<PresetEntry> {
    PresetLibrary::new(&P::INFO, P::factory_presets())
        .entries()
        .to_vec()
}

/// Reads a `.ichospreset` file.
pub fn read_preset_file(path: &Path) -> Result<Preset, PresetError> {
    if path.extension().and_then(|e| e.to_str()) != Some(PRESET_EXTENSION) {
        return Err(PresetError::UnknownFormat);
    }
    if std::fs::metadata(path)?.len() > MAX_PRESET {
        return Err(PresetError::UnknownFormat);
    }
    Preset::parse(&std::fs::read_to_string(path)?)
}

/// Applies a preset the host asked for: every parameter except bypass (the
/// ones it doesn't mention go to their defaults), then the plugin's own
/// state. Nothing changes if the preset is malformed. The wrapper then tells
/// the host the values changed. Main thread.
pub fn apply_preset(
    table: &ParamTable,
    custom: Option<&dyn PluginState>,
    preset: &Preset,
) -> Result<(), PresetError> {
    let values = preset.values(table.params())?;
    for (p, value) in table.params().list().into_iter().zip(values) {
        if !table.is_bypass(p.hash()) {
            p.set_normalized(value);
        }
    }
    match (custom, &preset.state) {
        (Some(custom), Some(bytes)) if !custom.load(bytes) => Err(PresetError::StateRejected),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BYPASS_ID;
    use ichos_params::{FloatParam, FloatRange, Param, Params};
    use std::sync::Arc;

    struct P2 {
        a: FloatParam,
        b: FloatParam,
    }
    impl Params for P2 {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.a, &self.b]
        }
    }

    #[test]
    fn applies_everything_but_bypass() {
        let range = FloatRange::Linear {
            min: 0.0,
            max: 10.0,
        };
        let p = Arc::new(P2 {
            a: FloatParam::new("a", "A", 1.0, range),
            b: FloatParam::new("b", "B", 2.0, range),
        });
        let (table, _) = ParamTable::for_plugin(p.clone());
        let bypass = table.params().find(BYPASS_ID).unwrap();
        bypass.set_normalized(1.0);
        p.b.set_plain(7.0);
        let preset = Preset::parse("ichos-preset 1\nname = X\nichos-state 1\na = 4\n").unwrap();
        apply_preset(&table, None, &preset).unwrap();
        assert_eq!(p.a.plain(), 4.0);
        assert_eq!(p.b.plain(), 2.0, "unmentioned: default");
        assert_eq!(
            bypass.normalized(),
            1.0,
            "bypass is the host's, not the preset's"
        );

        let bad = Preset {
            params: "nonsense".into(),
            ..Preset::default()
        };
        assert!(apply_preset(&table, None, &bad).is_err());
        assert_eq!(p.a.plain(), 4.0);
    }

    #[test]
    fn reads_only_preset_files() {
        let dir = std::env::temp_dir().join(format!("ichos-host-presets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("x.ichospreset");
        std::fs::write(&good, "ichos-preset 1\nname = X\nichos-state 1\n").unwrap();
        assert_eq!(read_preset_file(&good).unwrap().name, "X");
        let other = dir.join("x.txt");
        std::fs::write(&other, "ichos-preset 1\nname = X\nichos-state 1\n").unwrap();
        assert!(read_preset_file(&other).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
