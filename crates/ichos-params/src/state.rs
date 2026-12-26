//! Saving and loading parameter values as plain text.
//!
//! The format is one `id = value` line per parameter after a version header.
//! Values are stored in plain units, so changing a parameter's range in a later
//! release doesn't change what a saved preset sounds like. Unknown IDs are
//! ignored and missing ones keep their current value, so presets survive
//! parameters being added or removed. A parameter whose ID or units changed says
//! so with [`renamed_from`](crate::FloatParam::renamed_from) and
//! [`rescaled_in`](crate::FloatParam::rescaled_in); an `@version` line says
//! which [`version`](Params::version) of the parameters saved the text.
//!
//! ```text
//! ichos-state 1
//! cutoff = 1200
//! wave = 2
//! ```

use crate::{Param, Params};
use std::fmt::Write;

const HEADER: &str = "ichos-state 1";
/// Not a valid parameter ID. Only written after version 1; a plugin from
/// before skips it like any ID it doesn't know.
const VERSION: &str = "@version";

/// Why a state blob couldn't be loaded. Nothing is changed when this is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StateError {
    /// The first line isn't a supported header.
    UnknownFormat,
    /// A line isn't `id = number`.
    BadLine(usize),
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownFormat => write!(f, "not an Ichos state (missing '{HEADER}' header)"),
            Self::BadLine(n) => write!(f, "line {n} isn't 'id = number'"),
        }
    }
}

impl std::error::Error for StateError {}

/// Serializes every parameter's current plain value.
pub fn save_state(params: &dyn Params) -> String {
    let mut out = String::from(HEADER);
    out.push('\n');
    if params.version() > 1 {
        let _ = writeln!(out, "{VERSION} = {}", params.version());
    }
    for p in params.list() {
        let _ = writeln!(out, "{} = {}", p.id(), p.plain());
    }
    out
}

/// Applies a saved state. The whole text is checked before anything is applied.
pub fn load_state(params: &dyn Params, text: &str) -> Result<(), StateError> {
    let values = saved_values(params, text)?;
    for (p, value) in params.list().iter().zip(values) {
        if let Some(value) = value {
            p.set_plain(value);
        }
    }
    Ok(())
}

/// Reads a saved state without applying it: a plain value for each parameter
/// in [`Params::list`] order, in today's units, or `None` for one the state
/// doesn't mention.
pub fn saved_values(params: &dyn Params, text: &str) -> Result<Vec<Option<f32>>, StateError> {
    let (version, saved) = read(text)?;
    let value = |p: &&dyn Param| {
        let of = |id: &str| saved.iter().rev().find(|s| s.0 == id).map(|s| s.1);
        // the newest name it was saved under
        let old = || p.old_ids().iter().rev().find_map(|id| of(id));
        of(p.id()).or_else(old).map(|v| p.upgrade(version, v))
    };
    Ok(params.list().iter().map(value).collect())
}

/// Reads a saved state into `(id, plain value)` pairs, just as they were saved:
/// [`saved_values`] brings them up to date.
pub fn parse_state(text: &str) -> Result<Vec<(&str, f32)>, StateError> {
    read(text).map(|(_, values)| values)
}

type Saved<'a> = (u32, Vec<(&'a str, f32)>);

/// The version that saved the text, and its values.
fn read(text: &str) -> Result<Saved<'_>, StateError> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(HEADER) {
        return Err(StateError::UnknownFormat);
    }
    let mut values = Vec::new();
    let mut version = 1;
    for (i, line) in lines.enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (id, value) = line.split_once('=').ok_or(StateError::BadLine(i + 2))?;
        let value: f32 = value
            .trim()
            .parse()
            .map_err(|_| StateError::BadLine(i + 2))?;
        if !value.is_finite() {
            return Err(StateError::BadLine(i + 2));
        }
        match id.trim() {
            VERSION => version = value as u32,
            id => values.push((id, value)),
        }
    }
    Ok((version, values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FloatParam, FloatRange, IntParam, Param};

    struct P {
        f: FloatParam,
        i: IntParam,
    }
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.f, &self.i]
        }
    }
    fn make() -> P {
        P {
            f: FloatParam::new(
                "cutoff",
                "Cutoff",
                1000.0,
                FloatRange::Linear {
                    min: 20.0,
                    max: 20_000.0,
                },
            ),
            i: IntParam::new("voices", "Voices", 8, 1..=16),
        }
    }

    #[test]
    fn round_trip() {
        let a = make();
        a.f.set_plain(1234.5);
        a.i.set_plain(3.0);
        let text = save_state(&a);
        let b = make();
        load_state(&b, &text).unwrap();
        assert_eq!(b.f.value(), 1234.5);
        assert_eq!(b.i.value(), 3);
    }

    #[test]
    fn older_versions_are_brought_up_to_date() {
        struct New {
            f: FloatParam,
            mix: FloatParam,
        }
        impl Params for New {
            fn list(&self) -> Vec<&dyn Param> {
                vec![&self.f, &self.mix]
            }
            fn version(&self) -> u32 {
                2
            }
        }
        let linear = |max| FloatRange::Linear { min: 0.0, max };
        let new = || New {
            f: FloatParam::new("tone", "Tone", 1000.0, linear(20_000.0))
                .renamed_from(&["cutoff", "freq"]),
            mix: FloatParam::new("mix", "Mix", 50.0, linear(100.0)).rescaled_in(
                2,
                linear(1.0),
                |v| v * 100.0,
                |v| v / 100.0,
            ),
        };
        let p = new();
        load_state(&p, "ichos-state 1\ncutoff = 300\nmix = 0.25\n").unwrap();
        assert_eq!((p.f.value(), p.mix.value()), (300.0, 25.0));

        // what it saves itself isn't converted again
        let text = save_state(&p);
        assert_eq!(text, "ichos-state 1\n@version = 2\ntone = 300\nmix = 25\n");
        let back = new();
        load_state(&back, &text).unwrap();
        assert_eq!((back.f.value(), back.mix.value()), (300.0, 25.0));

        // the newest name counts if there are several
        load_state(&p, "ichos-state 1\nfreq = 500\ncutoff = 400\n").unwrap();
        assert_eq!(p.f.value(), 500.0);
        assert_eq!(p.mix.value(), 25.0, "not mentioned, not touched");
    }

    #[test]
    fn tolerant_of_unknown_ids_but_atomic_on_errors() {
        let p = make();
        load_state(&p, "ichos-state 1\nremoved = 4\nvoices = 2\n").unwrap();
        assert_eq!(p.i.value(), 2);

        assert_eq!(load_state(&p, "voices = 5"), Err(StateError::UnknownFormat));
        assert_eq!(
            load_state(&p, "ichos-state 1\nvoices = 5\ncutoff = loud"),
            Err(StateError::BadLine(3))
        );
        assert_eq!(p.i.value(), 2, "a failed load must not change anything");
    }
}
