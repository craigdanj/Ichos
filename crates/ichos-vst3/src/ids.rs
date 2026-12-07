use ichos_core::wrapper::ParamTable;

/// First ID of the hidden MIDI-controller parameters.
pub(crate) const MIDI_BASE: u32 = 0x7F00_0000;
/// 128 CCs + channel pressure + pitch bend, per channel.
pub(crate) const MIDI_PER_CHANNEL: u32 = 130;
pub(crate) const MIDI_COUNT: u32 = 16 * MIDI_PER_CHANNEL;

/// Maps between Ichos parameter hashes and VST3 parameter IDs.
///
/// VST3 reserves IDs with the top bit set for hosts, so each hash is masked
/// to 31 bits, then nudged up if it lands on another parameter or in the
/// hidden MIDI range. The result only depends on the parameter list, so it's
/// stable across sessions.
#[derive(Debug)]
pub(crate) struct IdMap {
    /// VST3 ID for each table index.
    by_index: Vec<u32>,
    /// `(vst_id, table index)` sorted by ID.
    by_id: Vec<(u32, usize)>,
    midi: bool,
}

impl IdMap {
    pub fn new(table: &ParamTable, midi: bool) -> Self {
        let mut by_index = Vec::with_capacity(table.len());
        let mut used = std::collections::BTreeSet::new();
        for p in table.iter() {
            let mut id = p.hash() & 0x7FFF_FFFF;
            while used.contains(&id) || (MIDI_BASE..MIDI_BASE + MIDI_COUNT).contains(&id) {
                id = (id + 1) & 0x7FFF_FFFF;
            }
            used.insert(id);
            by_index.push(id);
        }
        let mut by_id: Vec<(u32, usize)> = by_index
            .iter()
            .copied()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        by_id.sort_unstable();
        Self {
            by_index,
            by_id,
            midi,
        }
    }

    /// Visible parameters plus, for MIDI plugins, the hidden controller ones.
    pub fn count(&self) -> usize {
        self.by_index.len() + if self.midi { MIDI_COUNT as usize } else { 0 }
    }

    pub fn id_of(&self, index: usize) -> Option<u32> {
        self.by_index.get(index).copied()
    }

    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.by_id
            .binary_search_by_key(&id, |e| e.0)
            .ok()
            .map(|i| self.by_id[i].1)
    }

    /// `(channel, controller)` for a hidden MIDI parameter; controller 128 is
    /// channel pressure and 129 pitch bend.
    pub fn midi_of(&self, id: u32) -> Option<(u8, u8)> {
        if !self.midi || !(MIDI_BASE..MIDI_BASE + MIDI_COUNT).contains(&id) {
            return None;
        }
        let n = id - MIDI_BASE;
        Some(((n / MIDI_PER_CHANNEL) as u8, (n % MIDI_PER_CHANNEL) as u8))
    }

    pub fn midi_id(&self, channel: u8, controller: u8) -> Option<u32> {
        (self.midi && channel < 16 && (controller as u32) < MIDI_PER_CHANNEL)
            .then(|| MIDI_BASE + channel as u32 * MIDI_PER_CHANNEL + controller as u32)
    }

    /// The VST3 ID of the `n`th hidden MIDI parameter.
    pub fn hidden_id(&self, n: usize) -> u32 {
        MIDI_BASE + n as u32
    }

    pub fn visible(&self) -> usize {
        self.by_index.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_params::{FloatParam, FloatRange, Param, Params};
    use std::sync::Arc;

    struct P(Vec<FloatParam>);
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            self.0.iter().map(|p| p as &dyn Param).collect()
        }
    }

    #[test]
    fn ids_are_31_bit_unique_and_reversible() {
        let ids = ["a", "b", "cutoff", "res"];
        let params = P(ids
            .iter()
            .map(|id| FloatParam::new(id, id, 0.0, FloatRange::Linear { min: 0.0, max: 1.0 }))
            .collect());
        let (table, _) = ParamTable::for_plugin(Arc::new(params));
        let map = IdMap::new(&table, true);
        assert_eq!(map.count(), 5 + 2080);
        for i in 0..map.visible() {
            let id = map.id_of(i).unwrap();
            assert!(id < 0x8000_0000);
            assert_eq!(map.index_of(id), Some(i));
            assert_eq!(map.midi_of(id), None);
        }
        let cc = map.midi_id(3, 129).unwrap();
        assert_eq!(map.midi_of(cc), Some((3, 129)));
        assert_eq!(map.midi_id(16, 0), None);
    }
}
