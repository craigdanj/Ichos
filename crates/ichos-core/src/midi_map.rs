//! MIDI learn and CC mapping: hardware controllers moving parameters.
//!
//! A [`MidiMap`] links a MIDI channel and controller number to a parameter,
//! scaled into a range. Every Ichos wrapper owns one per instance (the
//! parameter table's), applies it to incoming control changes before the
//! plugin sees them, and reports the resulting parameter changes to the host
//! so they're recorded like any other automation. The map is saved with the
//! plugin's state, so links come back with the project.
//!
//! Editors reach it through [`GuiHost::midi_map`](crate::GuiHost::midi_map):
//! call [`MidiMap::learn`] with a parameter, and the next controller that
//! moves is linked to it. (`ichos_egui` adds this to every parameter
//! widget's right-click menu.)
//!
//! A mapped controller is consumed: the plugin doesn't also receive it.
//! Learning ignores bank select (CC 0 and 32), the sustain pedal (64) and the
//! channel-mode messages (120–127), which keyboards send on their own;
//! [`MidiMap::map`] can still link 0–119 explicitly.

use crate::{MpeMode, MpeReader};
use ichos_params::ParamHash;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

const CHANNELS: usize = 16;
const CONTROLLERS: usize = 128;
const VALID: u64 = 1 << 63;
/// Range ends are stored in 15 bits each.
const SCALE: f32 = 32767.0;
const TEXT_HEADER: &str = "ichos-midi 1";
/// A comment to versions that don't know it.
const MPE_LINE: &str = "#mpe ";

/// One link from a controller to a parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CcMapping {
    /// MIDI channel, `0..16`.
    pub channel: u8,
    /// Controller number, `0..120`.
    pub cc: u8,
    /// The parameter's [`hash`](ichos_params::Param::hash).
    pub param: ParamHash,
    /// Normalized value at controller value 0. May exceed `max` to invert.
    pub min: f32,
    /// Normalized value at controller value 127.
    pub max: f32,
}

impl CcMapping {
    /// A link over the parameter's whole range.
    pub fn new(channel: u8, cc: u8, param: ParamHash) -> Self {
        Self {
            channel,
            cc,
            param,
            min: 0.0,
            max: 1.0,
        }
    }

    /// The normalized parameter value for a controller value in `0.0..=1.0`.
    pub fn value(&self, cc_value: f32) -> f32 {
        (self.min + (self.max - self.min) * cc_value.clamp(0.0, 1.0)).clamp(0.0, 1.0)
    }

    fn pack(&self) -> u64 {
        let q = |v: f32| (v.clamp(0.0, 1.0) * SCALE).round() as u64;
        VALID | q(self.min) << 47 | q(self.max) << 32 | self.param as u64
    }

    fn unpack(slot: usize, bits: u64) -> Option<Self> {
        (bits & VALID != 0).then_some(Self {
            channel: (slot / CONTROLLERS) as u8,
            cc: (slot % CONTROLLERS) as u8,
            param: bits as u32,
            min: ((bits >> 47) & 0x7FFF) as f32 / SCALE,
            max: ((bits >> 32) & 0x7FFF) as f32 / SCALE,
        })
    }
}

/// Whether [`MidiMap::learn`] will take controller `cc`.
pub fn is_learnable(cc: u8) -> bool {
    !matches!(cc, 0 | 32 | 64) && is_mappable(cc)
}

/// Whether controller `cc` can be mapped at all (120–127 are channel-mode messages).
pub fn is_mappable(cc: u8) -> bool {
    cc < 120
}

/// Controller-to-parameter links for one plugin instance. Lock-free: the
/// audio thread applies it while the editor changes it.
pub struct MidiMap {
    /// One slot per (channel, controller): a packed [`CcMapping`] or 0.
    slots: Box<[AtomicU64]>,
    /// `VALID | hash` while waiting to learn a parameter.
    learning: AtomicU64,
    changes: AtomicU32,
    /// [`MpeMode`] as chosen, and whether the audio thread is reading MPE.
    mpe: AtomicU8,
    mpe_active: AtomicBool,
}

impl std::fmt::Debug for MidiMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MidiMap")
            .field("mappings", &self.mappings())
            .field("learning", &self.learning())
            .finish()
    }
}

impl Default for MidiMap {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiMap {
    pub fn new() -> Self {
        Self {
            slots: (0..CHANNELS * CONTROLLERS)
                .map(|_| AtomicU64::new(0))
                .collect(),
            learning: AtomicU64::new(0),
            changes: AtomicU32::new(0),
            mpe: AtomicU8::new(MpeMode::Auto as u8),
            mpe_active: AtomicBool::new(false),
        }
    }

    fn slot(channel: u8, cc: u8) -> Option<usize> {
        ((channel as usize) < CHANNELS && (cc as usize) < CONTROLLERS)
            .then(|| channel as usize * CONTROLLERS + cc as usize)
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::Release);
    }

    /// Counts every change to the map (including a learn completing), so an
    /// editor can tell when to refresh what it shows.
    pub fn changes(&self) -> u32 {
        self.changes.load(Ordering::Acquire)
    }

    /// Links the next learnable controller that moves to `param`, replacing
    /// whatever that parameter was linked to.
    pub fn learn(&self, param: ParamHash) {
        self.learning.store(VALID | param as u64, Ordering::Release);
        self.changed();
    }

    /// Stops waiting for a controller.
    pub fn cancel_learn(&self) {
        if self.learning.swap(0, Ordering::AcqRel) != 0 {
            self.changed();
        }
    }

    /// The parameter waiting for a controller, if any.
    pub fn learning(&self) -> Option<ParamHash> {
        let bits = self.learning.load(Ordering::Acquire);
        (bits & VALID != 0).then_some(bits as u32)
    }

    /// Adds a link, replacing the one on the same channel and controller.
    /// Returns `false` (and changes nothing) for channels past 15 or
    /// controllers past 119.
    pub fn map(&self, mapping: CcMapping) -> bool {
        match Self::slot(mapping.channel, mapping.cc) {
            Some(slot) if is_mappable(mapping.cc) => {
                self.slots[slot].store(mapping.pack(), Ordering::Release);
                self.changed();
                true
            }
            _ => false,
        }
    }

    /// Removes the link on `channel`/`cc`, if any.
    pub fn unmap(&self, channel: u8, cc: u8) {
        if let Some(slot) = Self::slot(channel, cc) {
            if self.slots[slot].swap(0, Ordering::AcqRel) != 0 {
                self.changed();
            }
        }
    }

    /// Removes every link to `param`.
    pub fn forget(&self, param: ParamHash) {
        if self.remove_param(param) {
            self.changed();
        }
    }

    fn remove_param(&self, param: u32) -> bool {
        let mut any = false;
        for slot in self.slots.iter() {
            let bits = slot.load(Ordering::Acquire);
            if bits & VALID != 0 && bits as u32 == param {
                any |= slot
                    .compare_exchange(bits, 0, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok();
            }
        }
        any
    }

    /// Removes every link and stops learning.
    pub fn clear(&self) {
        for slot in self.slots.iter() {
            slot.store(0, Ordering::Release);
        }
        self.learning.store(0, Ordering::Release);
        self.changed();
    }

    /// Every link, by channel then controller.
    pub fn mappings(&self) -> Vec<CcMapping> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| CcMapping::unpack(i, s.load(Ordering::Acquire)))
            .collect()
    }

    /// The links to `param`.
    pub fn mappings_for(&self, param: ParamHash) -> Vec<CcMapping> {
        self.mappings()
            .into_iter()
            .filter(|m| m.param == param)
            .collect()
    }

    /// Applies a control change, learning it first if a parameter is waiting.
    /// Returns the parameter hash and normalized value to set, or `None` if
    /// the controller isn't mapped (the plugin should get the event).
    /// Real-time safe.
    pub fn handle_cc(&self, channel: u8, cc: u8, value: f32) -> Option<(ParamHash, f32)> {
        let slot = Self::slot(channel, cc)?;
        let learning = self.learning.load(Ordering::Acquire);
        if learning & VALID != 0
            && is_learnable(cc)
            && self
                .learning
                .compare_exchange(learning, 0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            let param = learning as u32;
            self.remove_param(param);
            self.slots[slot].store(CcMapping::new(channel, cc, param).pack(), Ordering::Release);
            self.changed();
        }
        let mapping = CcMapping::unpack(slot, self.slots[slot].load(Ordering::Acquire))?;
        Some((mapping.param, mapping.value(value)))
    }

    /// When channels are read as [MPE](crate::mpe). Saved with the links.
    pub fn mpe(&self) -> MpeMode {
        let mode = self.mpe.load(Ordering::Relaxed);
        MpeMode::ALL[mode as usize % MpeMode::ALL.len()]
    }

    pub fn set_mpe(&self, mode: MpeMode) {
        self.mpe.store(mode as u8, Ordering::Relaxed);
        self.changed();
    }

    /// Whether MPE is being read now, for an editor to show.
    pub fn mpe_active(&self) -> bool {
        self.mpe_active.load(Ordering::Relaxed)
    }

    /// Follows the chosen mode, and says whether `reader` is reading MPE.
    /// Call it each block. Real-time safe.
    pub fn follow_mpe(&self, reader: &mut MpeReader) {
        reader.set_mode(self.mpe());
        self.mpe_active.store(reader.is_active(), Ordering::Relaxed);
    }

    /// The links as text, naming parameters by ID (`id_of` turns a hash into
    /// one; links to unknown parameters are left out). One line each:
    /// channel (1–16), controller, min, max, parameter ID.
    pub fn to_text(&self, id_of: impl Fn(ParamHash) -> Option<String>) -> String {
        let mut out = format!("{TEXT_HEADER}\n");
        if self.mpe() != MpeMode::Auto {
            out.push_str(&format!("{MPE_LINE}{}\n", self.mpe().name()));
        }
        for m in self.mappings() {
            if let Some(id) = id_of(m.param) {
                out.push_str(&format!(
                    "{} {} {} {} {id}\n",
                    m.channel + 1,
                    m.cc,
                    m.min,
                    m.max
                ));
            }
        }
        out
    }

    /// Replaces the links with ones read from [`MidiMap::to_text`]. Lines
    /// naming parameters `hash_of` doesn't know are skipped (a parameter
    /// removed in a later version). Returns `false`, changing nothing, if the
    /// text is malformed.
    pub fn load_text(&self, text: &str, hash_of: impl Fn(&str) -> Option<ParamHash>) -> bool {
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some(TEXT_HEADER) {
            return false;
        }
        let mut parsed = Vec::new();
        for line in lines
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let mut parts = line.splitn(5, ' ');
            let mut next = || parts.next().map(str::trim);
            let (Some(channel), Some(cc), Some(min), Some(max), Some(id)) =
                (next(), next(), next(), next(), next())
            else {
                return false;
            };
            let (Ok(channel), Ok(cc), Ok(min), Ok(max)) = (
                channel.parse::<u8>(),
                cc.parse::<u8>(),
                min.parse::<f32>(),
                max.parse::<f32>(),
            ) else {
                return false;
            };
            if !(1..=16).contains(&channel)
                || !is_mappable(cc)
                || !min.is_finite()
                || !max.is_finite()
            {
                return false;
            }
            if let Some(param) = hash_of(id) {
                parsed.push(CcMapping {
                    channel: channel - 1,
                    cc,
                    param,
                    min,
                    max,
                });
            }
        }
        let mode = text.lines().find_map(|l| l.trim().strip_prefix(MPE_LINE));
        let mode = mode.and_then(|name| MpeMode::ALL.into_iter().find(|m| m.name() == name));
        self.set_mpe(mode.unwrap_or_default());
        for slot in self.slots.iter() {
            slot.store(0, Ordering::Release);
        }
        for m in parsed {
            if let Some(slot) = Self::slot(m.channel, m.cc) {
                self.slots[slot].store(m.pack(), Ordering::Release);
            }
        }
        self.changed();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_scales_and_inverts() {
        let map = MidiMap::new();
        assert_eq!(map.handle_cc(0, 74, 0.5), None);
        assert!(map.map(CcMapping::new(0, 74, 42)));
        assert_eq!(map.handle_cc(0, 74, 0.5), Some((42, 0.5)));
        assert_eq!(map.handle_cc(1, 74, 0.5), None, "other channel");
        assert!(map.map(CcMapping {
            min: 0.8,
            max: 0.2,
            ..CcMapping::new(0, 74, 42)
        }));
        let (_, v) = map.handle_cc(0, 74, 0.0).unwrap();
        assert!((v - 0.8).abs() < 1e-4);
        let (_, v) = map.handle_cc(0, 74, 1.0).unwrap();
        assert!((v - 0.2).abs() < 1e-4);
        assert!(!map.map(CcMapping::new(0, 123, 1)), "channel mode");
        assert!(!map.map(CcMapping::new(16, 1, 1)));
        map.unmap(0, 74);
        assert!(map.mappings().is_empty());
    }

    #[test]
    fn learning_takes_the_next_ordinary_controller() {
        let map = MidiMap::new();
        map.map(CcMapping::new(0, 1, 7));
        let before = map.changes();
        map.learn(7);
        assert_eq!(map.learning(), Some(7));
        // the sustain pedal and bank select are ignored, and pass through
        assert_eq!(map.handle_cc(0, 64, 1.0), None);
        assert_eq!(map.handle_cc(0, 0, 1.0), None);
        assert_eq!(map.learning(), Some(7));
        assert_eq!(map.handle_cc(2, 21, 0.25), Some((7, 0.25)));
        assert_eq!(map.learning(), None);
        assert_eq!(
            map.mappings(),
            [CcMapping::new(2, 21, 7)],
            "the old link is replaced"
        );
        assert!(map.changes() > before);

        map.learn(9);
        map.cancel_learn();
        assert_eq!(map.handle_cc(0, 22, 1.0), None);
    }

    #[test]
    fn text_round_trips_by_parameter_id() {
        let map = MidiMap::new();
        map.map(CcMapping::new(0, 74, 1));
        map.map(CcMapping {
            min: 1.0,
            max: 0.0,
            ..CcMapping::new(15, 7, 2)
        });
        map.map(CcMapping::new(3, 3, 99)); // unknown parameter
        let names = |h: u32| match h {
            1 => Some("cutoff".to_string()),
            2 => Some("out gain".to_string()),
            _ => None,
        };
        let text = map.to_text(names);
        assert_eq!(text, "ichos-midi 1\n1 74 0 1 cutoff\n16 7 1 0 out gain\n");

        let back = MidiMap::new();
        back.map(CcMapping::new(5, 5, 5));
        let hash = |id: &str| match id {
            "cutoff" => Some(1),
            "out gain" => Some(2),
            _ => None,
        };
        assert!(back.load_text(&text, hash));
        assert_eq!(
            back.mappings(),
            map.mappings_for(1)
                .into_iter()
                .chain(map.mappings_for(2))
                .collect::<Vec<_>>()
        );
        assert!(!back.load_text("ichos-midi 1\n17 1 0 1 cutoff\n", hash));
        assert!(!back.load_text("nonsense", hash));
        assert_eq!(back.mappings().len(), 2, "unchanged after bad text");
    }
}
