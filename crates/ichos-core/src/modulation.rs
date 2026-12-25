//! A modulation matrix: sources (velocity, key, pressure, your LFOs and
//! envelopes) routed to parameters, per voice, on top of the host's own
//! (CLAP polyphonic) modulation.
//!
//! A [`ModMatrix`] holds up to [`MAX_ROUTES`] routes, each a source, an
//! optional *via* source that scales it (an LFO through the mod wheel), a
//! destination and an amount. The editor changes it while the audio thread
//! reads it, without locks. It's a [`PluginState`], so returning it from
//! [`Plugin::state`](crate::Plugin::state) saves the routes with the project.
//!
//! In `process`, take a [`ModRoutes`] snapshot once per block. For each
//! voice, fill [`ModSources`] (the built-in ones come from the note; set
//! your own), [`apply`](ModRoutes::apply) the routes and read each
//! destination through [`ModTargets::modulate`], which also adds the host's
//! modulation of that note. Like the host's, matrix modulation moves a
//! parameter in normalized units, so it sweeps a log-scaled cutoff evenly,
//! and never changes the parameter itself. Nothing allocates.
//!
//! ```
//! use ichos_core::modulation::{ModMatrix, ModRoute, ModSource, ModSources};
//! use ichos_params::{FloatParam, FloatRange, Param};
//!
//! let cutoff = FloatParam::new("cutoff", "Cutoff", 1000.0, FloatRange::Linear { min: 0.0, max: 2000.0 });
//! let lfo = ModSource::custom(0);
//! let matrix = ModMatrix::new();
//! matrix.add(ModRoute::new(ModSource::VELOCITY, cutoff.hash(), 0.25));
//! matrix.add(ModRoute { via: ModSource::MOD_WHEEL, ..ModRoute::new(lfo, cutoff.hash(), 0.5) });
//!
//! // in process(): once per block, then per voice
//! let routes = matrix.routes();
//! let mut sources = ModSources::default(); // or ModSources::from_note(note)
//! sources.set(ModSource::VELOCITY, 1.0);
//! sources.set(ModSource::MOD_WHEEL, 0.5);
//! sources.set(lfo, -1.0);
//! let targets = routes.apply(&sources);
//! // +0.25 from velocity, −0.25 from the LFO through half the mod wheel
//! assert_eq!(targets.get(cutoff.hash()), 0.0);
//! assert_eq!(targets.modulate(&cutoff, 1000.0), 1000.0);
//! ```
//!
//! ## LFOs and envelopes
//!
//! [`Lfo`] and [`ModEnvelope`] are sources to feed it.
//!
//! Both run per sample ([`next_sample`](Lfo::next_sample)) or per control
//! chunk ([`next_block`](Lfo::next_block): the value for a chunk, then
//! moved on by its length), keep exact time either way, and never
//! allocate. Give each voice its own for per-note modulation, or keep one
//! for the whole instrument.
//!
//! ```
//! use ichos_core::modulation::{EnvelopeSettings, Lfo, LfoRate, LfoSettings, LfoTrigger, ModEnvelope};
//! use ichos_core::modulation::{ModSource, ModSources};
//! use ichos_core::tempo::LfoShape;
//!
//! // per voice: vibrato that waits 0.3 s and fades in over 0.5 s, and a
//! // filter envelope
//! let mut vibrato = Lfo::new(48_000.0);
//! vibrato.set(LfoSettings {
//!     rate: LfoRate::Hz(5.5),
//!     shape: LfoShape::Sine,
//!     trigger: LfoTrigger::Retrigger,
//!     delay: 0.3,
//!     fade: 0.5,
//!     ..LfoSettings::default()
//! });
//! let mut env = ModEnvelope::new(48_000.0);
//! env.set(EnvelopeSettings { attack: 0.01, decay: 0.4, sustain: 0.2, ..EnvelopeSettings::default() });
//! // at the note's start
//! vibrato.trigger();
//! env.note_on();
//! // per 32-frame chunk
//! let mut sources = ModSources::default();
//! sources.set(ModSource::custom(0), vibrato.next_block(32));
//! sources.set(ModSource::custom(1), env.next_block(32));
//! ```

pub use crate::modulators::{EnvelopeSettings, Lfo, LfoRate, LfoSettings, LfoTrigger, ModEnvelope};
use crate::voices::NoteState;
use crate::{NoteExpression, PluginState};
use ichos_params::Param;
use ichos_params::ParamHash;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Routes a matrix holds.
pub const MAX_ROUTES: usize = 32;
/// Sources there are: [`ModSource`] numbers `1..MAX_SOURCES`.
pub const MAX_SOURCES: usize = 64;
/// Your own sources: [`ModSource::custom`] `0..CUSTOM_SOURCES`.
pub const CUSTOM_SOURCES: u8 = 32;
/// Most destinations one voice's routes reach at once.
pub const MAX_TARGETS: usize = 16;
const TEXT_HEADER: &str = "ichos-mod 1";

/// Where modulation comes from: a number `1..64`. The built-in ones are
/// constants, filled from the note by [`ModSources::from_note`] (the mod
/// wheel too, from [`ModSources::set`] or your own CC tracking); your own,
/// such as LFOs and envelopes, are [`ModSource::custom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ModSource(pub u8);

impl ModSource {
    /// No source: an empty route, or no *via*.
    pub const NONE: Self = Self(0);
    /// The note's velocity, `0..=1`.
    pub const VELOCITY: Self = Self(1);
    /// The note's key, `0..=1` over MIDI keys 0 to 127 (key tracking).
    pub const KEY: Self = Self(2);
    /// The note's pressure (poly or channel aftertouch, MPE), `0..=1`.
    pub const PRESSURE: Self = Self(3);
    /// The note's brightness ("timbre", MPE's CC 74 and CLAP/VST3), `0..=1`.
    pub const BRIGHTNESS: Self = Self(4);
    /// The mod wheel (CC 1), `0..=1`: set it yourself.
    pub const MOD_WHEEL: Self = Self(5);
    /// This unison voice's place, `-1..=1`.
    pub const UNISON: Self = Self(6);
    /// A per-note random value, `-1..=1`, fixed when the note starts.
    pub const RANDOM: Self = Self(7);

    /// Your source `index` (`0..32`), such as an LFO or envelope.
    pub const fn custom(index: u8) -> Self {
        Self(32 + (index % CUSTOM_SOURCES))
    }

    /// The custom index, if this is one of yours.
    pub fn custom_index(self) -> Option<u8> {
        (self.0 >= 32 && (self.0 as usize) < MAX_SOURCES).then(|| self.0 - 32)
    }

    /// The built-in sources, with names, for menus.
    pub const BUILT_IN: [(Self, &'static str); 7] = [
        (Self::VELOCITY, "Velocity"),
        (Self::KEY, "Key"),
        (Self::PRESSURE, "Pressure"),
        (Self::BRIGHTNESS, "Brightness"),
        (Self::MOD_WHEEL, "Mod wheel"),
        (Self::UNISON, "Unison"),
        (Self::RANDOM, "Random"),
    ];
}

/// One source routed to one destination.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModRoute {
    pub source: ModSource,
    /// Scales the source by this one's value, or [`ModSource::NONE`].
    pub via: ModSource,
    /// The parameter's [`hash`](Param::hash), or an ID of your own.
    pub destination: ParamHash,
    /// `-1..=1`: how far a source at 1 moves the destination, in normalized
    /// units (so 1 sweeps the whole range).
    pub amount: f32,
}

impl ModRoute {
    pub fn new(source: ModSource, destination: ParamHash, amount: f32) -> Self {
        Self {
            source,
            via: ModSource::NONE,
            destination,
            amount,
        }
    }

    fn pack(&self) -> u64 {
        let amount = (self.amount.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
        (amount as u64) << 48
            | (self.via.0 as u64) << 40
            | (self.source.0 as u64) << 32
            | self.destination as u64
    }

    fn unpack(bits: u64) -> Option<Self> {
        let source = ModSource((bits >> 32) as u8);
        (source != ModSource::NONE).then_some(Self {
            source,
            via: ModSource((bits >> 40) as u8),
            destination: bits as u32,
            amount: ((bits >> 48) as u16 as i16) as f32 / 32767.0,
        })
    }
}

/// The routes, shared by the editor and the audio thread (see the
/// [module docs](self)).
pub struct ModMatrix {
    /// A packed [`ModRoute`] per slot, 0 when empty: one atomic each, so a
    /// route is never read half-changed.
    slots: [AtomicU64; MAX_ROUTES],
    changes: AtomicU32,
}

impl std::fmt::Debug for ModMatrix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModMatrix")
            .field("routes", &self.list())
            .finish()
    }
}

impl Default for ModMatrix {
    fn default() -> Self {
        Self::new()
    }
}

impl ModMatrix {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            changes: AtomicU32::new(0),
        }
    }

    /// The route in `slot` (`0..MAX_ROUTES`), if any.
    pub fn get(&self, slot: usize) -> Option<ModRoute> {
        ModRoute::unpack(self.slots.get(slot)?.load(Ordering::Acquire))
    }

    /// Puts `route` in `slot`, or empties it.
    pub fn set(&self, slot: usize, route: Option<ModRoute>) {
        if let Some(s) = self.slots.get(slot) {
            s.store(
                route
                    .filter(|r| r.source != ModSource::NONE)
                    .map_or(0, |r| r.pack()),
                Ordering::Release,
            );
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Puts `route` in the first empty slot and returns it, or `None` if
    /// the matrix is full.
    pub fn add(&self, route: ModRoute) -> Option<usize> {
        let slot = (0..MAX_ROUTES).find(|&i| self.get(i).is_none())?;
        self.set(slot, Some(route));
        Some(slot)
    }

    /// Empties every slot.
    pub fn clear(&self) {
        (0..MAX_ROUTES).for_each(|i| self.set(i, None));
    }

    /// Every route, with its slot. Allocates: for the editor.
    pub fn list(&self) -> Vec<(usize, ModRoute)> {
        (0..MAX_ROUTES)
            .filter_map(|i| self.get(i).map(|r| (i, r)))
            .collect()
    }

    /// Counts every change, so an editor can tell when to redraw.
    pub fn changes(&self) -> u32 {
        self.changes.load(Ordering::Relaxed)
    }

    /// The routes as they are now, for one block. Real-time safe.
    pub fn routes(&self) -> ModRoutes {
        let mut out = ModRoutes::default();
        for slot in &self.slots {
            if let Some(r) = ModRoute::unpack(slot.load(Ordering::Acquire)) {
                out.routes[out.len] = r;
                out.len += 1;
            }
        }
        out
    }

    /// The routes as text, one per line (what [`PluginState::save`] stores).
    pub fn to_text(&self) -> String {
        let mut out = format!("{TEXT_HEADER}\n");
        for (slot, r) in self.list() {
            out += &format!(
                "{slot} {} {} {:08x} {}\n",
                r.source.0, r.via.0, r.destination, r.amount
            );
        }
        out
    }

    /// Replaces every route with those in `text` from
    /// [`to_text`](Self::to_text). Leaves the matrix alone and returns
    /// `false` if the text isn't a matrix.
    pub fn load_text(&self, text: &str) -> bool {
        let mut lines = text.lines();
        if lines.next() != Some(TEXT_HEADER) {
            return false;
        }
        let mut routes = Vec::new();
        for line in lines.filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let parsed = (|| {
                let slot: usize = f.first()?.parse().ok()?;
                let route = ModRoute {
                    source: ModSource(f.get(1)?.parse().ok()?),
                    via: ModSource(f.get(2)?.parse().ok()?),
                    destination: u32::from_str_radix(f.get(3)?, 16).ok()?,
                    amount: f.get(4)?.parse().ok()?,
                };
                (slot < MAX_ROUTES
                    && (route.source.0 as usize) < MAX_SOURCES
                    && (route.via.0 as usize) < MAX_SOURCES)
                    .then_some((slot, route))
            })();
            match parsed {
                Some(r) => routes.push(r),
                None => return false,
            }
        }
        self.clear();
        for (slot, route) in routes {
            self.set(slot, Some(route));
        }
        true
    }
}

impl PluginState for ModMatrix {
    fn save(&self) -> Vec<u8> {
        self.to_text().into_bytes()
    }

    fn load(&self, data: &[u8]) -> bool {
        std::str::from_utf8(data).is_ok_and(|t| self.load_text(t))
    }
}

/// A block's copy of a [`ModMatrix`]'s routes (plain data, real-time safe).
#[derive(Debug, Clone, Copy)]
pub struct ModRoutes {
    routes: [ModRoute; MAX_ROUTES],
    len: usize,
}

impl Default for ModRoutes {
    fn default() -> Self {
        Self {
            routes: [ModRoute::new(ModSource::NONE, 0, 0.0); MAX_ROUTES],
            len: 0,
        }
    }
}

impl ModRoutes {
    pub fn iter(&self) -> impl Iterator<Item = &ModRoute> {
        self.routes[..self.len].iter()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether any route reads `source`, to skip computing sources nothing
    /// uses.
    pub fn uses(&self, source: ModSource) -> bool {
        self.iter().any(|r| r.source == source || r.via == source)
    }

    /// Each destination's total offset for one voice's `sources`. Routes to
    /// more than [`MAX_TARGETS`] destinations at once drop the rest.
    pub fn apply(&self, sources: &ModSources) -> ModTargets {
        let mut out = ModTargets::default();
        for r in self.iter() {
            let via = if r.via == ModSource::NONE {
                1.0
            } else {
                sources.get(r.via)
            };
            out.add(r.destination, r.amount * sources.get(r.source) * via);
        }
        out
    }
}

/// The value of every source for one voice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModSources([f32; MAX_SOURCES]);

impl Default for ModSources {
    fn default() -> Self {
        Self([0.0; MAX_SOURCES])
    }
}

impl ModSources {
    /// The built-in sources from `note` (all but the mod wheel); set the
    /// mod wheel and your own after.
    pub fn from_note(note: &NoteState) -> Self {
        let mut s = Self::default();
        s.set(ModSource::VELOCITY, note.velocity);
        s.set(ModSource::KEY, note.key as f32 / 127.0);
        s.set(ModSource::PRESSURE, note.pressure());
        s.set(
            ModSource::BRIGHTNESS,
            note.expression(NoteExpression::Brightness),
        );
        s.set(ModSource::UNISON, note.unison_spread());
        s.set(ModSource::RANDOM, note.random());
        s
    }

    #[inline]
    pub fn get(&self, source: ModSource) -> f32 {
        self.0.get(source.0 as usize).copied().unwrap_or(0.0)
    }

    #[inline]
    pub fn set(&mut self, source: ModSource, value: f32) {
        if let Some(v) = self
            .0
            .get_mut(source.0 as usize)
            .filter(|_| source != ModSource::NONE)
        {
            *v = value;
        }
    }
}

/// One voice's modulation offsets by destination, in normalized units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ModTargets {
    entries: [(u32, f32); MAX_TARGETS],
    len: usize,
}

impl ModTargets {
    fn add(&mut self, destination: u32, amount: f32) {
        if let Some(e) = self.entries[..self.len]
            .iter_mut()
            .find(|e| e.0 == destination)
        {
            e.1 += amount;
        } else if self.len < MAX_TARGETS {
            self.entries[self.len] = (destination, amount);
            self.len += 1;
        }
    }

    /// The total offset for `destination` (a parameter's hash or your own
    /// ID), 0 when nothing reaches it. Use it directly for destinations of
    /// your own, in whatever units you choose.
    #[inline]
    pub fn get(&self, destination: ParamHash) -> f32 {
        self.entries[..self.len]
            .iter()
            .find(|e| e.0 == destination)
            .map_or(0.0, |e| e.1)
    }

    /// `value` (in `param`'s plain units, such as a smoothed copy of it)
    /// moved by the matrix's offset for it, in normalized space.
    pub fn modulate(&self, param: &dyn Param, value: f32) -> f32 {
        offset(param, value, self.get(param.hash()))
    }

    /// As [`modulate`](Self::modulate), plus the host's modulation of
    /// `note` (CLAP polyphonic and monophonic modulation).
    pub fn modulate_note(&self, note: &NoteState, param: &dyn Param, value: f32) -> f32 {
        offset(
            param,
            value,
            self.get(param.hash()) + note.param_mod(param.hash()),
        )
    }
}

fn offset(param: &dyn Param, value: f32, amount: f32) -> f32 {
    if amount == 0.0 {
        return value;
    }
    param.plain_of((param.normalized_of(value) + amount).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voices::{Voice, VoiceConfig, Voices};
    use crate::{Event, EventKind};
    use ichos_params::{FloatParam, FloatRange};

    fn cutoff() -> FloatParam {
        FloatParam::new(
            "cutoff",
            "Cutoff",
            1000.0,
            FloatRange::Skewed {
                min: 20.0,
                max: 20_000.0,
                factor: 0.25,
            },
        )
    }

    #[test]
    fn routes_pack_and_slots_fill() {
        let m = ModMatrix::new();
        let r = ModRoute {
            source: ModSource::custom(3),
            via: ModSource::MOD_WHEEL,
            destination: 0xDEAD_BEEF,
            amount: -0.6,
        };
        let slot = m.add(r).unwrap();
        let got = m.get(slot).unwrap();
        assert_eq!(
            (got.source, got.via, got.destination),
            (r.source, r.via, r.destination)
        );
        assert!((got.amount - r.amount).abs() < 1e-4);
        assert_eq!(ModSource::custom(3).custom_index(), Some(3));
        assert_eq!(ModSource::VELOCITY.custom_index(), None);
        // amounts are kept to 1/32767 and clamped; a route without a source is an empty slot
        m.set(5, Some(ModRoute::new(ModSource::KEY, 1, 3.0)));
        assert_eq!(m.get(5).unwrap().amount, 1.0);
        m.set(5, Some(ModRoute::new(ModSource::NONE, 1, 0.5)));
        assert_eq!(m.get(5), None);
        for _ in 1..MAX_ROUTES {
            assert!(m.add(ModRoute::new(ModSource::KEY, 2, 0.1)).is_some());
        }
        assert_eq!(m.add(ModRoute::new(ModSource::KEY, 2, 0.1)), None);
        assert_eq!(m.routes().iter().count(), MAX_ROUTES);
        let before = m.changes();
        m.clear();
        assert!(m.routes().is_empty() && m.changes() > before);
    }

    #[test]
    fn sources_sum_scale_and_modulate_in_normalized_space() {
        let cutoff = cutoff();
        let lfo = ModSource::custom(0);
        let m = ModMatrix::new();
        m.add(ModRoute::new(ModSource::VELOCITY, cutoff.hash(), 0.5));
        m.add(ModRoute {
            via: ModSource::MOD_WHEEL,
            ..ModRoute::new(lfo, cutoff.hash(), 0.2)
        });
        m.add(ModRoute::new(ModSource::KEY, 77, 1.0)); // a destination of the plugin's own
        let routes = m.routes();
        assert!(routes.uses(ModSource::MOD_WHEEL) && !routes.uses(ModSource::PRESSURE));
        let mut s = ModSources::default();
        s.set(ModSource::VELOCITY, 0.5);
        s.set(lfo, 1.0);
        s.set(ModSource::MOD_WHEEL, 0.5);
        s.set(ModSource::KEY, 0.25);
        s.set(ModSource::NONE, 9.0); // ignored
        let t = routes.apply(&s);
        assert!((t.get(cutoff.hash()) - 0.35).abs() < 1e-4);
        assert_eq!(t.get(77), 0.25);
        assert_eq!(t.get(1234), 0.0);
        // +0.35 of the normalized range from 1000 Hz, clamped at the top
        let moved =
            cutoff.normalized_of(t.modulate(&cutoff, 1000.0)) - cutoff.normalized_of(1000.0);
        assert!((moved - 0.35).abs() < 1e-4, "{moved}");
        assert_eq!(t.modulate(&cutoff, 19_000.0), 20_000.0);
        // no routes: no change, exactly
        assert_eq!(
            ModRoutes::default().apply(&s).modulate(&cutoff, 1234.5),
            1234.5
        );
    }

    #[derive(Default)]
    struct Quiet;
    impl Voice for Quiet {
        fn start(&mut self, _: &NoteState) {}
        fn release(&mut self, _: &NoteState) {}
        fn is_active(&self) -> bool {
            true
        }
        fn reset(&mut self) {}
    }

    #[test]
    fn notes_feed_the_built_in_sources_and_add_host_modulation() {
        let cutoff = cutoff();
        let mut voices = Voices::new(
            VoiceConfig {
                unison: 2,
                ..VoiceConfig::default()
            },
            48_000.0,
            |_| Quiet,
        );
        let events = [
            Event::new(
                0,
                EventKind::NoteOn {
                    channel: 0,
                    key: 127,
                    velocity: 0.8,
                    note_id: 5,
                },
            ),
            Event::new(
                0,
                EventKind::ParamMod {
                    param: cutoff.hash(),
                    note_id: 5,
                    channel: -1,
                    key: -1,
                    amount: 0.1,
                },
            ),
            Event::new(
                0,
                EventKind::NoteExpression {
                    note_id: 5,
                    channel: -1,
                    key: -1,
                    expression: NoteExpression::Brightness,
                    value: 0.9,
                },
            ),
            Event::new(
                0,
                EventKind::ChannelPressure {
                    channel: 0,
                    pressure: 0.3,
                },
            ),
        ];
        let m = ModMatrix::new();
        m.add(ModRoute::new(ModSource::VELOCITY, cutoff.hash(), 0.5));
        let routes = m.routes();
        let mut seen = Vec::new();
        voices.process(&events, 64, |v, _| {
            seen.clear();
            for (_, note) in v.active_mut() {
                let s = ModSources::from_note(note);
                let t = routes.apply(&s);
                seen.push((s, t.modulate_note(note, &cutoff, 1000.0)));
            }
        });
        assert_eq!(seen.len(), 2);
        let (s, value) = seen[0];
        assert_eq!(s.get(ModSource::VELOCITY), 0.8);
        assert_eq!(s.get(ModSource::KEY), 1.0);
        assert_eq!(s.get(ModSource::PRESSURE), 0.3);
        assert_eq!(s.get(ModSource::BRIGHTNESS), 0.9);
        assert_eq!(s.get(ModSource::UNISON).abs(), 1.0);
        // unison voices of one note share its random value, which stays put
        let r = s.get(ModSource::RANDOM);
        assert!((-1.0..=1.0).contains(&r) && r == seen[1].0.get(ModSource::RANDOM));
        // matrix 0.4 plus the host's 0.1
        let moved = cutoff.normalized_of(value) - cutoff.normalized_of(1000.0);
        assert!((moved - 0.5).abs() < 1e-4, "{moved}");
    }

    #[test]
    fn saves_and_loads_as_plugin_state() {
        let m = ModMatrix::new();
        m.set(
            3,
            Some(ModRoute {
                via: ModSource::MOD_WHEEL,
                ..ModRoute::new(ModSource::custom(1), 0xABCD, -0.5)
            }),
        );
        m.set(7, Some(ModRoute::new(ModSource::VELOCITY, 42, 0.25)));
        let saved = PluginState::save(&m);
        let other = ModMatrix::new();
        other.add(ModRoute::new(ModSource::KEY, 9, 1.0));
        assert!(PluginState::load(&other, &saved));
        assert_eq!(other.list(), m.list());
        // junk leaves it alone
        assert!(!PluginState::load(&other, b"ichos-mod 1\n3 1 0 zz 0.5\n"));
        assert!(!PluginState::load(&other, b"something else"));
        assert!(!PluginState::load(&other, b"ichos-mod 1\n99 1 0 00 0.5\n"));
        assert_eq!(other.list(), m.list());
    }
}
