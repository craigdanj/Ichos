//! Saving and loading parameter values as plain text.
//!
//! The format is one `id = value` line per parameter after a version header.
//! Values are stored in plain units, so changing a parameter's range in a later
//! release doesn't change what a saved preset sounds like. Unknown IDs are
//! ignored and missing ones keep their current value, so presets survive
//! parameters being added or removed.
//!
//! ```text
//! ichos-state 1
//! cutoff = 1200
//! wave = 2
//! ```

use crate::Params;
use std::fmt::Write;

const HEADER: &str = "ichos-state 1";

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
    for p in params.list() {
        let _ = writeln!(out, "{} = {}", p.id(), p.plain());
    }
    out
}

/// Applies a saved state. The whole text is checked before anything is applied.
pub fn load_state(params: &dyn Params, text: &str) -> Result<(), StateError> {
    for (id, value) in parse_state(text)? {
        if let Some(p) = params.find(id) {
            p.set_plain(value);
        }
    }
    Ok(())
}

/// Reads a saved state into `(id, plain value)` pairs without applying it.
pub fn parse_state(text: &str) -> Result<Vec<(&str, f32)>, StateError> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(HEADER) {
        return Err(StateError::UnknownFormat);
    }
    let mut values = Vec::new();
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
        values.push((id.trim(), value));
    }
    Ok(values)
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
