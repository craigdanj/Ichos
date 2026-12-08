//! The bytes wrappers hand to hosts as a plugin's saved state.
//!
//! Without a [`PluginState`] this is the parameter text from
//! [`ichos_params::save_state`] (`ichos-state 1`), as in Ichos 0.2. With one,
//! it's a small container: `ICHS`, a version (`u32` LE, 2), then the
//! parameter text and the plugin's bytes, each prefixed by a `u32` LE length.

use super::ParamTable;
use crate::PluginState;

const MAGIC: &[u8; 4] = b"ICHS";
const VERSION: u32 = 2;

/// Saves parameters plus the plugin's own state, if it has any.
pub fn save_state(table: &ParamTable, custom: Option<&dyn PluginState>) -> Vec<u8> {
    let text = ichos_params::save_state(table.params());
    let Some(custom) = custom else {
        return text.into_bytes();
    };
    let extra = custom.save();
    let mut out = Vec::with_capacity(16 + text.len() + extra.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    for part in [text.as_bytes(), &extra] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// Restores what [`save_state`] wrote (or plain 0.2 parameter text).
/// Parameters are restored first, then the plugin's own state.
pub fn load_state(table: &ParamTable, custom: Option<&dyn PluginState>, data: &[u8]) -> bool {
    let (text, extra) = match split(data) {
        Some(parts) => parts,
        None if data.starts_with(MAGIC) => return false,
        None => (data, None),
    };
    let Ok(text) = std::str::from_utf8(text) else {
        return false;
    };
    if ichos_params::load_state(table.params(), text).is_err() {
        return false;
    }
    match (custom, extra) {
        (Some(custom), Some(extra)) => custom.load(extra),
        _ => true,
    }
}

/// `(parameter text, plugin bytes)` of a container.
fn split(data: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let rest = data.strip_prefix(MAGIC)?;
    let (version, mut rest) = take_u32(rest)?;
    if version != VERSION {
        return None;
    }
    let mut part = || {
        let (len, r) = take_u32(rest)?;
        let len = len as usize;
        if r.len() < len {
            return None;
        }
        let (p, r) = r.split_at(len);
        rest = r;
        Some(p)
    };
    let text = part()?;
    let extra = part()?;
    Some((text, Some(extra)))
}

fn take_u32(b: &[u8]) -> Option<(u32, &[u8])> {
    let (n, rest) = b.split_first_chunk::<4>()?;
    Some((u32::from_le_bytes(*n), rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_params::{FloatParam, FloatRange, Param, Params};
    use std::sync::{Arc, Mutex};

    struct P1 {
        gain: FloatParam,
    }
    impl Params for P1 {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.gain]
        }
    }

    #[derive(Default)]
    struct Notes(Mutex<Vec<u8>>);
    impl PluginState for Notes {
        fn save(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone()
        }
        fn load(&self, data: &[u8]) -> bool {
            *self.0.lock().unwrap() = data.to_vec();
            true
        }
    }

    fn table() -> (ParamTable, Arc<P1>) {
        let p = Arc::new(P1 {
            gain: FloatParam::new(
                "gain",
                "Gain",
                0.5,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
        });
        let (t, _) = ParamTable::for_plugin(p.clone());
        (t, p)
    }

    #[test]
    fn round_trips_with_and_without_custom_state() {
        let (t, p) = table();
        p.gain.set_plain(0.25);
        let plain = save_state(&t, None);
        assert!(plain.starts_with(b"ichos-state 1"));

        let notes = Notes(Mutex::new(b"hello".to_vec()));
        let packed = save_state(&t, Some(&notes));
        assert!(packed.starts_with(b"ICHS"));

        p.gain.set_plain(0.9);
        let restored = Notes::default();
        assert!(load_state(&t, Some(&restored), &packed));
        assert_eq!(p.gain.plain(), 0.25);
        assert_eq!(*restored.0.lock().unwrap(), b"hello");

        // 0.2 projects load into plugins that now have custom state
        p.gain.set_plain(0.9);
        assert!(load_state(&t, Some(&restored), &plain));
        assert_eq!(p.gain.plain(), 0.25);

        // truncated containers are rejected
        assert!(!load_state(
            &t,
            Some(&restored),
            &packed[..packed.len() - 2]
        ));
    }
}
