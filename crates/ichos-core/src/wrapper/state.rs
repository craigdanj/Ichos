//! The bytes wrappers hand to hosts as a plugin's saved state.
//!
//! With nothing but parameters this is the parameter text from
//! [`ichos_params::save_state`] (`ichos-state 1`), as in Ichos 0.2. Otherwise
//! it's a small container: `ICHS`, a version (`u32` LE), then parts each
//! prefixed by a `u32` LE length:
//!
//! * version 2: the parameter text, the plugin's [`PluginState`] bytes;
//! * version 3: flags (`u32` LE; bit 0: there are plugin bytes), the
//!   parameter text, the plugin bytes (empty without bit 0), and the MIDI
//!   controller links as [`MidiMap::to_text`](crate::MidiMap::to_text).
//!
//! The oldest format that holds everything is written, so projects stay
//! readable by older versions where possible.

use super::ParamTable;
use crate::{MpeMode, PluginState};

const MAGIC: &[u8; 4] = b"ICHS";
const HAS_EXTRA: u32 = 1;

/// Saves parameters, the plugin's own state, if it has any, and MIDI links.
pub fn save_state(table: &ParamTable, custom: Option<&dyn PluginState>) -> Vec<u8> {
    let text = ichos_params::save_state(table.params());
    let midi = table.midi_map();
    let midi = (!midi.mappings().is_empty() || midi.mpe() != MpeMode::Auto)
        .then(|| midi.to_text(|h| table.by_hash(h).map(|p| p.id().to_string())));
    let extra = custom.map(|c| c.save());
    let mut out = Vec::new();
    let part = |out: &mut Vec<u8>, p: &[u8]| {
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(p);
    };
    match (extra, midi) {
        (None, None) => return text.into_bytes(),
        (Some(extra), None) => {
            out.extend_from_slice(MAGIC);
            out.extend_from_slice(&2u32.to_le_bytes());
            part(&mut out, text.as_bytes());
            part(&mut out, &extra);
        }
        (extra, Some(midi)) => {
            out.extend_from_slice(MAGIC);
            out.extend_from_slice(&3u32.to_le_bytes());
            let flags = if extra.is_some() { HAS_EXTRA } else { 0 };
            out.extend_from_slice(&flags.to_le_bytes());
            part(&mut out, text.as_bytes());
            part(&mut out, extra.as_deref().unwrap_or_default());
            part(&mut out, midi.as_bytes());
        }
    }
    out
}

/// Restores what [`save_state`] wrote (or plain 0.2 parameter text).
/// Parameters are restored first, then the MIDI links (cleared if the state
/// has none), then the plugin's own state.
pub fn load_state(table: &ParamTable, custom: Option<&dyn PluginState>, data: &[u8]) -> bool {
    let parts = match split(data) {
        Some(parts) => parts,
        None if data.starts_with(MAGIC) => return false,
        None => Parts {
            text: data,
            extra: None,
            midi: None,
        },
    };
    let Ok(text) = std::str::from_utf8(parts.text) else {
        return false;
    };
    if ichos_params::load_state(table.params(), text).is_err() {
        return false;
    }
    let midi = table.midi_map();
    match parts.midi.map(std::str::from_utf8) {
        Some(Ok(t)) => {
            midi.load_text(t, |id| table.params().find(id).map(|p| p.hash()));
        }
        Some(Err(_)) => {}
        None => {
            midi.clear();
            midi.set_mpe(MpeMode::Auto);
        }
    }
    match (custom, parts.extra) {
        (Some(custom), Some(extra)) => custom.load(extra),
        _ => true,
    }
}

struct Parts<'a> {
    text: &'a [u8],
    extra: Option<&'a [u8]>,
    midi: Option<&'a [u8]>,
}

/// The parts of a container.
fn split(data: &[u8]) -> Option<Parts<'_>> {
    let rest = data.strip_prefix(MAGIC)?;
    let (version, rest) = take_u32(rest)?;
    let (flags, mut rest) = match version {
        2 => (HAS_EXTRA, rest),
        3 => take_u32(rest)?,
        _ => return None,
    };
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
    let midi = if version >= 3 { Some(part()?) } else { None };
    Some(Parts {
        text,
        extra: (flags & HAS_EXTRA != 0).then_some(extra),
        midi,
    })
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

    #[test]
    fn midi_links_are_saved_and_cleared_on_load() {
        use crate::CcMapping;
        let (t, p) = table();
        let gain = p.gain.hash();
        t.midi_map().map(CcMapping::new(2, 74, gain));
        for custom in [None, Some(Notes(Mutex::new(b"x".to_vec())))] {
            let custom = custom.as_ref().map(|c| c as &dyn PluginState);
            let saved = save_state(&t, custom);
            assert_eq!(&saved[4..8], &3u32.to_le_bytes());
            t.midi_map().clear();
            assert!(load_state(&t, custom, &saved));
            assert_eq!(t.midi_map().mappings(), [CcMapping::new(2, 74, gain)]);
        }
        t.midi_map().clear();
        t.midi_map().set_mpe(MpeMode::On);
        let saved = save_state(&t, None);
        t.midi_map().set_mpe(MpeMode::Off);
        assert!(load_state(&t, None, &saved));
        assert_eq!(t.midi_map().mpe(), MpeMode::On);
        // a project saved without links clears the current ones
        let (other, _) = table();
        assert!(load_state(&t, None, &save_state(&other, None)));
        assert!(t.midi_map().mappings().is_empty());
        assert_eq!(t.midi_map().mpe(), MpeMode::Auto);
    }
}
