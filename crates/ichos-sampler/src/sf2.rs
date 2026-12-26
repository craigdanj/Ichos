//! SoundFonts (`.sf2`): one file holding samples and any number of
//! instruments made from them, such as a whole General MIDI set.
//!
//! [`SoundFont::read`] loads a font, off the audio thread. A
//! [`SoundFontPlayer`] plays its presets as the format describes them: loops,
//! volume and modulation envelopes, both LFOs, the low-pass filter, layers,
//! stereo pairs, and hits that cut each other off (an open hi-hat and a closed
//! one). It's built on [`Voices`], so pedals, pitch bend, MPE and tunings work.
//!
//! ```no_run
//! use ichos_sampler::sf2::{SoundFont, SoundFontPlayer};
//! use std::sync::Arc;
//!
//! // off the audio thread
//! let font = Arc::new(SoundFont::read("piano.sf2".as_ref())?);
//! for preset in font.presets() {
//!     println!("{}:{} {}", preset.bank, preset.program, preset.name);
//! }
//! let mut player = SoundFontPlayer::new(64, 48_000.0);
//! player.set_font(Some(font));
//!
//! // in process
//! # let events: Vec<ichos_core::Event> = Vec::new();
//! let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
//! player.process(&events, &mut left, &mut right);
//! # Ok::<(), ichos_sampler::SamplerError>(())
//! ```
//!
//! A font's own modulators (rules such as "velocity opens the filter") aren't
//! read; the format's usual ones are built in: velocity, volume, expression,
//! pan and the mod wheel's vibrato. Reverb and chorus sends are left to the
//! plugin. Compressed fonts (`.sf3`) and 24-bit extensions aren't read, the
//! latter playing at 16 bits.

use crate::{Result, SamplerError, catmull_rom};
use ichos_core::voices::{NoteState, Voice, VoiceConfig, Voices};
use ichos_core::{Event, EventKind};
use ichos_dsp::{FilterMode, Svf};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

/// Most zones one note plays: a stereo pair is two.
const MAX_LAYERS: usize = 16;
/// Where a sound has died away, in dB.
const SILENCE: f32 = -100.0;

/// A font in memory. Read-only, so many instances can share one.
#[derive(Debug, Clone, Default)]
pub struct SoundFont {
    name: String,
    /// Every sample, one after the other.
    samples: Vec<i16>,
    presets: Vec<SoundFontPreset>,
}

/// One instrument of a font.
#[derive(Debug, Clone, Default)]
pub struct SoundFontPreset {
    pub name: String,
    /// 128 is for drums.
    pub bank: u16,
    pub program: u16,
    zones: Vec<Zone>,
}

/// How a sample repeats while its note sounds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Looping {
    Off,
    Always,
    /// Until the key is let go; then the rest of the sample plays.
    WhileHeld,
}

/// An envelope's times in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Envelope {
    delay: f32,
    attack: f32,
    hold: f32,
    decay: f32,
    /// dB below the peak for volume, `0..=1` for modulation.
    sustain: f32,
    release: f32,
    /// Timecents by which hold and decay shrink per key above 60.
    hold_by_key: f32,
    decay_by_key: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Lfo {
    delay: f32,
    hz: f32,
}

/// A sample placed on the keyboard, with everything about how it plays.
#[derive(Debug, Clone, PartialEq)]
struct Zone {
    keys: (u8, u8),
    velocities: (u8, u8),
    /// In [`SoundFont::samples`].
    start: usize,
    end: usize,
    loop_start: usize,
    loop_end: usize,
    looping: Looping,
    rate: f32,
    /// The key the sample was recorded at, less its fine tuning, in semitones.
    root: f32,
    /// Semitones per key.
    scale: f32,
    fixed_key: Option<u8>,
    fixed_velocity: Option<u8>,
    gain: f32,
    /// `-1..=1`.
    pan: f32,
    volume: Envelope,
    modulation: Envelope,
    vibrato: Lfo,
    wobble: Lfo,
    /// In cents above 8.176 Hz.
    cutoff: f32,
    resonance: f32,
    vibrato_to_pitch: f32,
    wobble_to_pitch: f32,
    wobble_to_cutoff: f32,
    /// dB.
    wobble_to_volume: f32,
    envelope_to_pitch: f32,
    envelope_to_cutoff: f32,
    /// Notes with the same number (not 0) cut each other off.
    exclusive: u16,
}

// Generators: the format's numbered settings.
const START: usize = 0;
const END: usize = 1;
const LOOP_START: usize = 2;
const LOOP_END: usize = 3;
const START_COARSE: usize = 4;
const WOBBLE_TO_PITCH: usize = 5;
const VIBRATO_TO_PITCH: usize = 6;
const ENVELOPE_TO_PITCH: usize = 7;
const CUTOFF: usize = 8;
const RESONANCE: usize = 9;
const WOBBLE_TO_CUTOFF: usize = 10;
const ENVELOPE_TO_CUTOFF: usize = 11;
const END_COARSE: usize = 12;
const WOBBLE_TO_VOLUME: usize = 13;
const PAN: usize = 17;
const WOBBLE_DELAY: usize = 21;
const WOBBLE_HZ: usize = 22;
const VIBRATO_DELAY: usize = 23;
const VIBRATO_HZ: usize = 24;
/// Delay, attack, hold, decay, sustain, release, key to hold, key to decay.
const MODULATION: usize = 25;
const VOLUME: usize = 33;
const INSTRUMENT: usize = 41;
const KEYS: usize = 43;
const VELOCITIES: usize = 44;
const LOOP_START_COARSE: usize = 45;
const FIXED_KEY: usize = 46;
const FIXED_VELOCITY: usize = 47;
const ATTENUATION: usize = 48;
const LOOP_END_COARSE: usize = 50;
const COARSE_TUNE: usize = 51;
const FINE_TUNE: usize = 52;
const SAMPLE: usize = 53;
const LOOPING: usize = 54;
const SCALE: usize = 56;
const EXCLUSIVE: usize = 57;
const ROOT: usize = 58;
const GENERATORS: usize = 61;

/// Every generator, set or not.
#[derive(Clone, Copy)]
struct Settings([Option<i16>; GENERATORS]);

impl Settings {
    const NONE: Self = Self([None; GENERATORS]);

    /// These, with `outer` where they're not set.
    fn or(&self, outer: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i].or(outer.0[i])))
    }

    fn range(&self, which: usize) -> (u8, u8) {
        self.0[which].map_or((0, 127), |v| {
            let [low, high] = v.to_le_bytes();
            (low.min(127), high.min(127))
        })
    }

    /// The instrument's value (or the format's default) plus the preset's.
    fn sum(&self, preset: &Self, which: usize) -> f32 {
        let own = self.0[which].unwrap_or_else(|| default_of(which));
        f32::from(own) + f32::from(preset.0[which].unwrap_or(0))
    }
}

fn default_of(generator: usize) -> i16 {
    match generator {
        CUTOFF => 13_500,
        WOBBLE_DELAY | VIBRATO_DELAY => -12_000,
        g if (MODULATION..MODULATION + 4).contains(&g) => -12_000,
        g if (VOLUME..VOLUME + 4).contains(&g) => -12_000,
        g if g == MODULATION + 5 || g == VOLUME + 5 => -12_000,
        FIXED_KEY | FIXED_VELOCITY | ROOT => -1,
        SCALE => 100,
        _ => 0,
    }
}

fn seconds(timecents: f32) -> f32 {
    // the format's shortest is "at once"
    if timecents <= -12_000.0 {
        0.0
    } else {
        (timecents.min(8_000.0) / 1200.0).exp2()
    }
}

/// A frequency in cents above MIDI note 0.
fn hertz(cents: f32) -> f32 {
    8.175_799 * (cents / 1200.0).exp2()
}

struct SampleHeader {
    start: u32,
    end: u32,
    loop_start: u32,
    loop_end: u32,
    rate: u32,
    root: u8,
    correction: i8,
    kind: u16,
}

/// The tables of the file, still pointing at each other by number.
#[derive(Default)]
struct Tables {
    /// Name, program, bank, first bag.
    presets: Vec<(String, u16, u16, u16)>,
    preset_bags: Vec<u16>,
    preset_generators: Vec<(u16, i16)>,
    /// Name, first bag.
    instruments: Vec<(String, u16)>,
    instrument_bags: Vec<u16>,
    instrument_generators: Vec<(u16, i16)>,
    samples: Vec<SampleHeader>,
}

fn u16_at(r: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([r[at], r[at + 1]])
}

fn u32_at(r: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]])
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

impl Tables {
    fn read(&mut self, id: &[u8], data: &[u8]) {
        let bags = |data: &[u8]| data.chunks_exact(4).map(|r| u16_at(r, 0)).collect();
        let generators = |data: &[u8]| {
            data.chunks_exact(4)
                .map(|r| (u16_at(r, 0), u16_at(r, 2) as i16))
                .collect()
        };
        match id {
            b"phdr" => {
                let one = |r: &[u8]| (text(&r[..20]), u16_at(r, 20), u16_at(r, 22), u16_at(r, 24));
                self.presets = data.chunks_exact(38).map(one).collect();
            }
            b"pbag" => self.preset_bags = bags(data),
            b"pgen" => self.preset_generators = generators(data),
            b"inst" => {
                let one = |r: &[u8]| (text(&r[..20]), u16_at(r, 20));
                self.instruments = data.chunks_exact(22).map(one).collect();
            }
            b"ibag" => self.instrument_bags = bags(data),
            b"igen" => self.instrument_generators = generators(data),
            b"shdr" => {
                let one = |r: &[u8]| SampleHeader {
                    start: u32_at(r, 20),
                    end: u32_at(r, 24),
                    loop_start: u32_at(r, 28),
                    loop_end: u32_at(r, 32),
                    rate: u32_at(r, 36),
                    root: r[40],
                    correction: r[41] as i8,
                    kind: u16_at(r, 44),
                };
                self.samples = data.chunks_exact(46).map(one).collect();
            }
            _ => {}
        }
    }

    /// The settings of each zone from bag `first` to `last`, those of a
    /// leading global one filled in, with what each ends in (an instrument or
    /// a sample).
    fn zones(
        bags: &[u16],
        generators: &[(u16, i16)],
        (first, last): (u16, u16),
        link: usize,
    ) -> Vec<(Settings, usize)> {
        let mut global = Settings::NONE;
        let mut zones = Vec::new();
        for bag in first..last {
            let of = |bag: usize| bags.get(bag).map(|&g| usize::from(g));
            let (Some(from), Some(to)) = (of(bag.into()), of(usize::from(bag) + 1)) else {
                break;
            };
            let mut own = Settings::NONE;
            for &(generator, amount) in generators.get(from..to).unwrap_or_default() {
                if let Some(slot) = own.0.get_mut(usize::from(generator)) {
                    *slot = Some(amount);
                }
            }
            match own.0[link] {
                Some(to) => zones.push((own.or(&global), usize::from(to as u16))),
                None if bag == first => global = own,
                None => {} // plays nothing
            }
        }
        zones
    }

    fn build(&self, sample_count: usize) -> Vec<SoundFontPreset> {
        // the last of each list only marks the end
        let next = |i: usize, all: &[u16]| all.get(i + 1).copied();
        let instrument_starts: Vec<u16> = self.instruments.iter().map(|i| i.1).collect();
        let preset_starts: Vec<u16> = self.presets.iter().map(|p| p.3).collect();
        let instruments: Vec<_> = (0..self.instruments.len())
            .map(|i| {
                let end = next(i, &instrument_starts).unwrap_or(0);
                Self::zones(
                    &self.instrument_bags,
                    &self.instrument_generators,
                    (instrument_starts[i], end),
                    SAMPLE,
                )
            })
            .collect();
        let mut presets = Vec::new();
        for (i, (name, program, bank, start)) in self.presets.iter().enumerate() {
            let Some(end) = next(i, &preset_starts) else {
                break;
            };
            let mut zones = Vec::new();
            let bags = (*start, end);
            let outer = Self::zones(&self.preset_bags, &self.preset_generators, bags, INSTRUMENT);
            for (preset, instrument) in outer {
                for (own, sample) in instruments.get(instrument).into_iter().flatten() {
                    let header = self.samples.get(*sample);
                    zones.extend(header.and_then(|h| zone(own, &preset, h, sample_count)));
                }
            }
            presets.push(SoundFontPreset {
                name: name.clone(),
                bank: *bank,
                program: *program,
                zones,
            });
        }
        presets.sort_by_key(|p| (p.bank, p.program));
        presets
    }
}

/// Puts an instrument zone's settings, the preset's additions to them and the
/// sample together. `None` if there's nothing to play.
fn zone(own: &Settings, preset: &Settings, s: &SampleHeader, count: usize) -> Option<Zone> {
    // in the synthesizer's ROM, or compressed
    if s.kind & 0x8010 != 0 {
        return None;
    }
    let meet = |which| {
        let (a, b) = (own.range(which), preset.range(which));
        let both = (a.0.max(b.0), a.1.min(b.1));
        (both.0 <= both.1).then_some(both)
    };
    let (keys, velocities) = (meet(KEYS)?, meet(VELOCITIES)?);
    let sum = |which| own.sum(preset, which);
    let only = |which: usize| own.0[which].unwrap_or_else(|| default_of(which));
    let at = |base: u32, fine: usize, coarse: usize| {
        let moved = i64::from(base) + i64::from(only(fine)) + 32_768 * i64::from(only(coarse));
        moved.clamp(0, count as i64) as usize
    };
    let (start, end) = (at(s.start, START, START_COARSE), at(s.end, END, END_COARSE));
    if end <= start {
        return None;
    }
    let loop_start = at(s.loop_start, LOOP_START, LOOP_START_COARSE);
    let loop_end = at(s.loop_end, LOOP_END, LOOP_END_COARSE).min(end);
    let looping = match only(LOOPING) & 3 {
        // too short to be one, or outside the sample
        _ if loop_start < start || loop_end < loop_start + 2 => Looping::Off,
        1 => Looping::Always,
        3 => Looping::WhileHeld,
        _ => Looping::Off,
    };
    let root = match only(ROOT) {
        r @ 0..=127 => r as u8,
        _ if s.root <= 127 => s.root,
        _ => 60,
    };
    let fine = sum(COARSE_TUNE) + (sum(FINE_TUNE) + f32::from(s.correction)) / 100.0;
    let fixed = |which| u8::try_from(only(which)).ok().filter(|&v| v <= 127);
    let envelope = |base: usize, sustain: fn(f32) -> f32| Envelope {
        delay: seconds(sum(base)),
        attack: seconds(sum(base + 1)),
        hold: seconds(sum(base + 2)),
        decay: seconds(sum(base + 3)),
        sustain: sustain(sum(base + 4)),
        release: seconds(sum(base + 5)),
        hold_by_key: sum(base + 6),
        decay_by_key: sum(base + 7),
    };
    // The hardware the format comes from made attenuation 0.4 of what the
    // specification says, and fonts are made to sound right that way.
    let attenuation = 0.4 * sum(ATTENUATION).clamp(0.0, 1440.0) / 10.0;
    Some(Zone {
        keys,
        velocities,
        start,
        end,
        loop_start,
        loop_end,
        looping,
        rate: s.rate.clamp(400, 384_000) as f32,
        root: f32::from(root) - fine,
        scale: sum(SCALE) / 100.0,
        fixed_key: fixed(FIXED_KEY),
        fixed_velocity: fixed(FIXED_VELOCITY),
        gain: ichos_dsp::db_to_gain(-attenuation),
        pan: (sum(PAN) / 500.0).clamp(-1.0, 1.0),
        volume: envelope(VOLUME, |centibels| (centibels / 10.0).clamp(0.0, 144.0)),
        modulation: envelope(MODULATION, |permille| {
            1.0 - (permille / 1000.0).clamp(0.0, 1.0)
        }),
        vibrato: Lfo {
            delay: seconds(sum(VIBRATO_DELAY)),
            hz: hertz(sum(VIBRATO_HZ)),
        },
        wobble: Lfo {
            delay: seconds(sum(WOBBLE_DELAY)),
            hz: hertz(sum(WOBBLE_HZ)),
        },
        cutoff: sum(CUTOFF).clamp(1500.0, 13_500.0),
        // no peak at 0 dB
        resonance: 10f32.powf((sum(RESONANCE).clamp(0.0, 960.0) / 10.0 - 3.01) / 20.0),
        vibrato_to_pitch: sum(VIBRATO_TO_PITCH) / 100.0,
        wobble_to_pitch: sum(WOBBLE_TO_PITCH) / 100.0,
        wobble_to_cutoff: sum(WOBBLE_TO_CUTOFF),
        wobble_to_volume: sum(WOBBLE_TO_VOLUME) / 10.0,
        envelope_to_pitch: sum(ENVELOPE_TO_PITCH) / 100.0,
        envelope_to_cutoff: sum(ENVELOPE_TO_CUTOFF),
        exclusive: only(EXCLUSIVE) as u16,
    })
}

impl SoundFont {
    /// Loads a font. Reads files and allocates: call it on a loader thread
    /// ([`ichos_core::loader()`]), never in `process`.
    pub fn read(path: &Path) -> Result<Self> {
        ichos_core::audio_thread::check("loaded a SoundFont");
        let file = std::fs::File::open(path).map_err(|e| SamplerError::io(path, e))?;
        let mut font = Self::from_reader(std::io::BufReader::new(file)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                SamplerError::format(path, e.to_string())
            } else {
                SamplerError::io(path, e)
            }
        })?;
        if font.name.is_empty() {
            font.name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        Ok(font)
    }

    /// Loads a font from memory or any other source. Malformed ones give
    /// [`InvalidData`](std::io::ErrorKind::InvalidData).
    pub fn from_reader(mut r: impl Read + Seek) -> std::io::Result<Self> {
        let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
        let mut head = [0; 12];
        r.read_exact(&mut head)
            .map_err(|_| bad("not a SoundFont"))?;
        if &head[..4] != b"RIFF" || &head[8..] != b"sfbk" {
            return Err(bad("not a SoundFont"));
        }
        let mut font = Self::default();
        let mut tables = Tables::default();
        let mut chunk = [0; 8];
        while r.read_exact(&mut chunk).is_ok() {
            let size = u64::from(u32_at(&chunk, 4));
            // step into the lists; their parts have different names
            if &chunk[..4] == b"LIST" {
                r.seek(SeekFrom::Current(4))?;
                continue;
            }
            match &chunk[..4] {
                b"smpl" => font.samples = read_samples(&mut r, size)?,
                b"INAM" | b"phdr" | b"pbag" | b"pgen" | b"inst" | b"ibag" | b"igen" | b"shdr" => {
                    let mut data = Vec::new();
                    r.by_ref().take(size).read_to_end(&mut data)?;
                    if &chunk[..4] == b"INAM" {
                        font.name = text(&data);
                    } else {
                        tables.read(&chunk[..4], &data);
                    }
                }
                _ => {
                    r.seek(SeekFrom::Current(size as i64))?;
                }
            }
            if size % 2 == 1 {
                r.seek(SeekFrom::Current(1))?;
            }
        }
        font.presets = tables.build(font.samples.len());
        if font.presets.iter().all(|p| p.zones.is_empty()) {
            let compressed = tables.samples.iter().any(|s| s.kind & 0x10 != 0);
            return Err(bad(if compressed {
                "a compressed SoundFont (.sf3), which can't be read"
            } else {
                "nothing in it plays"
            }));
        }
        Ok(font)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its instruments, by bank and program.
    pub fn presets(&self) -> &[SoundFontPreset] {
        &self.presets
    }

    /// The preset for a MIDI bank and program: this very one, else the same
    /// program in bank 0, else the first there is.
    pub fn find(&self, bank: u16, program: u16) -> Option<usize> {
        let exact = |bank| {
            self.presets
                .iter()
                .position(|p| p.bank == bank && p.program == program)
        };
        // a drum channel's program may be missing: any drums are nearer
        let drums = || self.presets.iter().position(|p| p.bank == bank);
        exact(bank)
            .or_else(|| if bank == 128 { drums() } else { exact(0) })
            .or((!self.presets.is_empty()).then_some(0))
    }

    /// Memory the samples take.
    pub fn bytes(&self) -> usize {
        self.samples.len() * size_of::<i16>()
    }
}

fn read_samples(r: &mut impl Read, size: u64) -> std::io::Result<Vec<i16>> {
    let mut samples = Vec::new();
    let mut part = [0u8; 1 << 14];
    let mut left = size;
    while left > 0 {
        let want = left.min(part.len() as u64) as usize;
        // a file that was cut short: play what's there
        let mut got = 0;
        while got < want {
            match r.read(&mut part[got..want])? {
                0 => break,
                n => got += n,
            }
        }
        let pairs = part[..got].chunks_exact(2);
        samples.extend(pairs.map(|b| i16::from_le_bytes([b[0], b[1]])));
        left -= got as u64;
        if got < want {
            break;
        }
    }
    samples.shrink_to_fit();
    Ok(samples)
}

/// Where a layer's envelopes were when the key was let go.
#[derive(Debug, Clone, Copy)]
struct Release {
    at: f32,
    db: f32,
    modulation: f32,
}

impl Envelope {
    fn by_key(&self, key: f32) -> (f32, f32) {
        let shrink = |by: f32| (by * (60.0 - key) / 1200.0).exp2();
        (
            self.hold * shrink(self.hold_by_key),
            self.decay * shrink(self.decay_by_key),
        )
    }

    /// Volume in dB, `time` seconds into a held note.
    fn volume(&self, time: f32, key: f32) -> f32 {
        let (hold, decay) = self.by_key(key);
        let t = time - self.delay;
        if t < 0.0 {
            return SILENCE;
        }
        if t < self.attack {
            return (20.0 * (t / self.attack).max(1e-5).log10()).max(SILENCE);
        }
        let t = t - self.attack - hold;
        if t <= 0.0 {
            return 0.0;
        }
        (SILENCE * t / decay.max(1e-3))
            .max(-self.sustain)
            .max(SILENCE)
    }

    /// Whether a held note's sound has decayed to nothing.
    fn has_died(&self, time: f32, key: f32) -> bool {
        let (hold, decay) = self.by_key(key);
        self.sustain >= -SILENCE && time > self.delay + self.attack + hold + decay
    }

    /// `0..=1`, `time` seconds into a held note.
    fn modulation(&self, time: f32, key: f32) -> f32 {
        let (hold, decay) = self.by_key(key);
        let t = time - self.delay;
        if t < 0.0 {
            return 0.0;
        }
        if t < self.attack {
            return t / self.attack;
        }
        let t = t - self.attack - hold;
        (1.0 - t.max(0.0) / decay.max(1e-3)).max(self.sustain)
    }
}

impl Lfo {
    /// A triangle from 0 up, `-1..=1`.
    fn at(&self, time: f32) -> f32 {
        let phase = ((time - self.delay).max(0.0) * self.hz + 0.25).fract();
        1.0 - 4.0 * (phase - 0.5).abs()
    }
}

/// One zone of a sounding note.
#[derive(Debug, Clone)]
struct Layer {
    zone: usize,
    position: f64,
    gain: (f32, f32),
    filter: Svf,
    released: Option<Release>,
    done: bool,
}

/// What each voice of a [`SoundFontPlayer`] plays.
#[derive(Debug)]
struct FontVoice {
    layers: Vec<Layer>,
    preset: usize,
    time: f32,
    /// Started, but its layers haven't been looked up yet.
    fresh: bool,
    held: bool,
    /// Being cut off by a note that excludes it.
    cut: bool,
    level: f32,
}

impl Voice for FontVoice {
    fn start(&mut self, _: &NoteState) {
        self.layers.clear();
        self.time = 0.0;
        self.fresh = true;
        self.held = true;
        self.cut = false;
        self.level = 1.0;
    }

    fn release(&mut self, _: &NoteState) {
        self.held = false;
    }

    fn is_active(&self) -> bool {
        self.fresh || self.layers.iter().any(|l| !l.done)
    }

    fn reset(&mut self) {
        self.layers.clear();
        self.fresh = false;
    }

    fn level(&self) -> f32 {
        self.level
    }
}

/// A MIDI channel's settings.
#[derive(Debug, Clone, Copy)]
struct Channel {
    bank: u16,
    preset: usize,
    volume: f32,
    expression: f32,
    pan: f32,
    wheel: f32,
}

const CHANNEL: Channel = Channel {
    bank: 0,
    preset: 0,
    volume: 1.0,
    expression: 1.0,
    pan: 0.0,
    wheel: 0.0,
};

/// Plays a [`SoundFont`]. [`process`](Self::process) and
/// [`set_preset`](Self::set_preset) are real-time safe.
///
/// Every MIDI channel plays the preset chosen with `set_preset`, until a
/// program change gives it another.
#[derive(Debug)]
pub struct SoundFontPlayer {
    voices: Voices<FontVoice>,
    font: Option<Arc<SoundFont>>,
    channels: [Channel; 16],
    sample_rate: f32,
}

impl SoundFontPlayer {
    /// With at most `polyphony` notes at once.
    pub fn new(polyphony: usize, sample_rate: f64) -> Self {
        let config = VoiceConfig {
            polyphony,
            ..VoiceConfig::default()
        };
        let voice = |_| FontVoice {
            layers: Vec::with_capacity(MAX_LAYERS),
            preset: 0,
            time: 0.0,
            fresh: false,
            held: false,
            cut: false,
            level: 0.0,
        };
        Self {
            voices: Voices::new(config, sample_rate, voice),
            font: None,
            channels: [CHANNEL; 16],
            sample_rate: sample_rate as f32,
        }
    }

    /// Call it when the sample rate changes. Stops every note.
    pub fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate as f32;
        self.voices.set_sample_rate(sample_rate);
        self.voices.reset();
    }

    /// Plays another font, from its first preset, and stops every note.
    /// Returns the old one: if this may be the last [`Arc`] to it, drop it off
    /// the audio thread ([`LoadReceiver::retire`](ichos_core::LoadReceiver::retire)).
    pub fn set_font(&mut self, font: Option<Arc<SoundFont>>) -> Option<Arc<SoundFont>> {
        self.voices.reset();
        self.set_preset(0);
        std::mem::replace(&mut self.font, font)
    }

    pub fn font(&self) -> Option<&Arc<SoundFont>> {
        self.font.as_ref()
    }

    /// The preset (an index into [`SoundFont::presets`]) new notes on every
    /// channel play.
    pub fn set_preset(&mut self, index: usize) {
        for c in &mut self.channels {
            c.preset = index;
        }
    }

    /// The preset of a channel, `0..16`.
    pub fn preset(&self, channel: u8) -> usize {
        self.channels[usize::from(channel & 15)].preset
    }

    /// The notes' voices, to set the tuning, polyphony, glide and so on.
    pub fn voice_config(&self) -> VoiceConfig {
        *self.voices.config()
    }

    pub fn set_voice_config(&mut self, config: VoiceConfig) {
        self.voices.set_config(config);
    }

    pub fn set_tuning(&mut self, tuning: &ichos_core::Tuning) {
        self.voices.set_tuning(tuning);
    }

    /// Whether anything sounds.
    pub fn is_active(&self) -> bool {
        self.voices.is_active()
    }

    /// Stops every note at once and forgets controllers, but not programs.
    pub fn reset(&mut self) {
        self.voices.reset();
        for c in &mut self.channels {
            *c = Channel {
                bank: c.bank,
                preset: c.preset,
                ..CHANNEL
            };
        }
    }

    fn control(&mut self, event: &EventKind) {
        match *event {
            EventKind::ControlChange { channel, cc, value } => {
                let c = &mut self.channels[usize::from(channel & 15)];
                match cc {
                    0 => c.bank = (value * 127.0).round() as u16,
                    1 => c.wheel = value,
                    7 => c.volume = value * value,
                    10 => c.pan = value * 2.0 - 1.0,
                    11 => c.expression = value * value,
                    121 => {
                        (c.wheel, c.expression) = (0.0, 1.0);
                    }
                    _ => {}
                }
            }
            EventKind::ProgramChange { channel, program } => {
                let channel = usize::from(channel & 15);
                let c = &mut self.channels[channel];
                // General MIDI keeps channel 10 for drums
                let bank = if channel == 9 { 128 } else { c.bank };
                let found = self
                    .font
                    .as_ref()
                    .and_then(|f| f.find(bank, program.into()));
                c.preset = found.unwrap_or(c.preset);
            }
            _ => {}
        }
    }

    /// Plays `events` and adds the sound to `left` and `right`, which are as
    /// long as each other. Real-time safe.
    pub fn process(&mut self, events: &[Event], left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        let most = self.voices.config().control_frames.max(1);
        let (mut next, mut start) = (0, 0);
        while start < frames {
            while let Some(e) = events.get(next).filter(|e| e.time as usize <= start) {
                self.handle(&e.kind);
                next += 1;
            }
            let until = events.get(next).map_or(frames, |e| e.time as usize);
            let end = until.min(start + most).min(frames);
            self.render(&mut left[start..end], &mut right[start..end]);
            self.voices.advance((end - start) as u32);
            start = end;
        }
        for e in &events[next..] {
            self.handle(&e.kind);
        }
    }

    fn handle(&mut self, event: &EventKind) {
        self.control(event);
        self.voices.handle(event);
    }

    /// Adds a stretch without events.
    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let Some(font) = self.font.as_deref() else {
            return;
        };
        let (channels, rate) = (&self.channels, self.sample_rate);
        // what the notes that start here cut off
        let mut cuts = [(0usize, 0u16); MAX_LAYERS];
        let mut cut_count = 0;
        for (voice, note) in self.voices.active_mut().filter(|(v, _)| v.fresh) {
            voice.preset = channels[usize::from(note.channel & 15)].preset;
            voice.begin(font, note);
            for layer in &voice.layers {
                let class = font.presets[voice.preset].zones[layer.zone].exclusive;
                if class != 0 && cut_count < MAX_LAYERS {
                    cuts[cut_count] = (voice.preset, class);
                    cut_count += 1;
                }
            }
        }
        for (voice, note) in self.voices.active_mut() {
            let zones = font.presets.get(voice.preset).map(|p| &p.zones[..]);
            let zones = zones.unwrap_or_default();
            let excluded = |l: &Layer| {
                let class = (voice.preset, zones[l.zone].exclusive);
                cuts[..cut_count].contains(&class)
            };
            if voice.time > 0.0 && voice.layers.iter().any(excluded) {
                voice.cut = true;
            }
            let channel = &channels[usize::from(note.channel & 15)];
            voice.render(&font.samples, zones, note, channel, rate, left, right);
        }
    }
}

impl FontVoice {
    /// Finds the zones the note plays.
    fn begin(&mut self, font: &SoundFont, note: &NoteState) {
        self.fresh = false;
        let velocity = velocity_of(note);
        let Some(preset) = font.presets.get(self.preset) else {
            return;
        };
        for (i, z) in preset.zones.iter().enumerate() {
            let within = |v: u8, (low, high): (u8, u8)| (low..=high).contains(&v);
            if !within(note.key, z.keys) || !within(velocity, z.velocities) {
                continue;
            }
            if self.layers.len() == MAX_LAYERS {
                break;
            }
            self.layers.push(Layer {
                zone: i,
                position: z.start as f64,
                gain: (0.0, 0.0),
                filter: Svf::new(FilterMode::LowPass),
                released: None,
                done: false,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        samples: &[i16],
        zones: &[Zone],
        note: &NoteState,
        channel: &Channel,
        rate: f32,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let frames = left.len();
        let was = self.time;
        // settings for the end of this stretch, which the gain moves to
        self.time += frames as f32 / rate;
        let mut loudest = 0.0f32;
        for layer in self.layers.iter_mut().filter(|l| !l.done) {
            let z = &zones[layer.zone];
            let key = z.fixed_key.unwrap_or(note.key);
            let velocity = f32::from(z.fixed_velocity.unwrap_or(velocity_of(note))) / 127.0;
            let keyf = f32::from(key);
            if layer.released.is_none() && (!self.held || self.cut) {
                layer.released = Some(Release {
                    at: was,
                    db: z.volume.volume(was, keyf),
                    modulation: z.modulation.modulation(was, keyf),
                });
            }
            let (mut db, modulation) = match layer.released {
                None => (
                    z.volume.volume(self.time, keyf),
                    z.modulation.modulation(self.time, keyf),
                ),
                Some(r) => {
                    let since = self.time - r.at;
                    let fade = if self.cut {
                        0.01
                    } else {
                        z.volume.release.max(0.005)
                    };
                    (
                        r.db + SILENCE * since / fade,
                        (r.modulation - since / z.modulation.release.max(1e-3)).max(0.0),
                    )
                }
            };
            let wobble = z.wobble.at(self.time);
            // it won't come back: let it fade to nothing here and end
            let over =
                db <= SILENCE && (layer.released.is_some() || z.volume.has_died(self.time, keyf));
            db += wobble * z.wobble_to_volume;
            let gain = if db <= SILENCE {
                0.0
            } else {
                ichos_dsp::db_to_gain(db)
                    * z.gain
                    * velocity
                    * velocity
                    * channel.volume
                    * channel.expression
            };
            loudest = loudest.max(gain);
            let angle =
                ((z.pan + channel.pan).clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
            let target = (gain * angle.cos(), gain * angle.sin());
            let slope = (
                (target.0 - layer.gain.0) / frames as f32,
                (target.1 - layer.gain.1) / frames as f32,
            );

            let vibrato = z.vibrato.at(self.time) * (z.vibrato_to_pitch + 0.5 * channel.wheel);
            let pitch = (keyf - z.root) * z.scale
                + (note.pitch() - f32::from(note.key))
                + vibrato
                + wobble * z.wobble_to_pitch
                + modulation * z.envelope_to_pitch;
            let step = f64::from((pitch.clamp(-120.0, 120.0) / 12.0).exp2() * z.rate / rate);

            let cutoff = z.cutoff + wobble * z.wobble_to_cutoff + modulation * z.envelope_to_cutoff;
            // wide open, it would only cost time
            let filtered = cutoff < 13_500.0 || z.resonance > 0.75;
            if filtered {
                let hz = hertz(cutoff.clamp(1500.0, 13_500.0)).min(rate * 0.45);
                layer.filter.set(hz, z.resonance, f64::from(rate));
            }
            let makeup = 1.0 / (z.resonance * std::f32::consts::SQRT_2).sqrt();

            let looping = match z.looping {
                Looping::Off => false,
                Looping::Always => true,
                Looping::WhileHeld => layer.released.is_none(),
            };
            let source = Source {
                samples,
                start: z.start,
                end: z.end,
                repeat: looping.then_some((z.loop_start, z.loop_end)),
            };
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                if let Some((from, to)) = source.repeat {
                    if layer.position >= to as f64 {
                        let length = (to - from) as f64;
                        layer.position = from as f64 + (layer.position - from as f64) % length;
                    }
                } else if layer.position >= z.end as f64 {
                    layer.done = true;
                    break;
                }
                let mut s = source.at(layer.position);
                if filtered {
                    s = layer.filter.process(s) * makeup;
                }
                layer.gain.0 += slope.0;
                layer.gain.1 += slope.1;
                *l += s * layer.gain.0;
                *r += s * layer.gain.1;
                layer.position += step;
            }
            layer.gain = target;
            layer.done |= over;
        }
        self.level = loudest;
    }
}

fn velocity_of(note: &NoteState) -> u8 {
    (note.velocity * 127.0).round().clamp(1.0, 127.0) as u8
}

/// A sample being read, with its loop if it's in one.
struct Source<'a> {
    samples: &'a [i16],
    start: usize,
    end: usize,
    repeat: Option<(usize, usize)>,
}

impl Source<'_> {
    #[inline]
    fn at(&self, position: f64) -> f32 {
        let i = position as usize;
        let t = (position - i as f64) as f32;
        let x = if i > self.start && i + 2 < self.repeat.map_or(self.end, |r| r.1) {
            let s = &self.samples[i - 1..i + 3];
            [s[0], s[1], s[2], s[3]]
        } else {
            let get = |i: usize| {
                let i = match self.repeat {
                    Some((from, to)) if i >= to => from + (i - to) % (to - from),
                    _ => i,
                };
                if (self.start..self.end).contains(&i) {
                    self.samples[i]
                } else {
                    0
                }
            };
            [get(i.wrapping_sub(1)), get(i), get(i + 1), get(i + 2)]
        };
        catmull_rom(x.map(f32::from), t) / 32_768.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_1_SQRT_2;
    use std::io::Cursor;

    /// Writes a font: samples, instruments and presets given as zones of
    /// generators, the last of which is the link.
    struct Writer {
        samples: Vec<i16>,
        headers: Vec<u8>,
        kind: u16,
    }

    type Zones<'a> = &'a [&'a [(usize, i16)]];

    fn named(name: &str) -> Vec<u8> {
        let mut out = name.as_bytes().to_vec();
        out.resize(20, 0);
        out
    }

    fn chunk(id: &str, data: &[u8]) -> Vec<u8> {
        let mut out = id.as_bytes().to_vec();
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out.resize(out.len().next_multiple_of(2), 0);
        out
    }

    fn list(kind: &str, parts: &[Vec<u8>]) -> Vec<u8> {
        let mut data = kind.as_bytes().to_vec();
        data.extend(parts.concat());
        chunk("LIST", &data)
    }

    impl Writer {
        fn new() -> Self {
            Self {
                samples: Vec::new(),
                headers: Vec::new(),
                kind: 1,
            }
        }

        fn sample(&mut self, data: &[i16], repeat: (usize, usize), root: u8, correction: i8) {
            let start = self.samples.len();
            self.samples.extend(data);
            self.headers.extend(named("sample"));
            let ends = [0, data.len(), repeat.0, repeat.1].map(|v| (start + v) as u32);
            for v in ends.into_iter().chain([44_100]) {
                self.headers.extend(v.to_le_bytes());
            }
            self.headers.extend([root, correction as u8, 0, 0]);
            self.headers.extend(self.kind.to_le_bytes());
            self.samples.extend([0; 46]);
        }

        fn bytes(mut self, instruments: &[Zones], presets: &[(&str, u16, u16, Zones)]) -> Vec<u8> {
            let (mut bags, mut gens) = (Vec::new(), Vec::new());
            let (mut starts, mut bag_count, mut gen_count) = (Vec::new(), 0u16, 0u16);
            let mut write = |zones: Zones, bags: &mut Vec<u8>, gens: &mut Vec<u8>| {
                starts.push(bag_count);
                for zone in zones {
                    bags.extend([gen_count.to_le_bytes(), [0; 2]].concat());
                    bag_count += 1;
                    for (g, v) in *zone {
                        gens.extend((*g as u16).to_le_bytes());
                        gens.extend(v.to_le_bytes());
                        gen_count += 1;
                    }
                }
            };
            for zones in instruments {
                write(zones, &mut bags, &mut gens);
            }
            write(&[&[]], &mut bags, &mut gens); // the end
            let mut inst = Vec::new();
            for start in &starts {
                inst.extend(named("instrument"));
                inst.extend(start.to_le_bytes());
            }
            let (ibag, igen) = (bags, gens);

            let (mut bags, mut gens) = (Vec::new(), Vec::new());
            let (mut starts, mut bag_count, mut gen_count) = (Vec::new(), 0u16, 0u16);
            let mut write = |zones: Zones, bags: &mut Vec<u8>, gens: &mut Vec<u8>| {
                starts.push(bag_count);
                for zone in zones {
                    bags.extend([gen_count.to_le_bytes(), [0; 2]].concat());
                    bag_count += 1;
                    for (g, v) in *zone {
                        gens.extend((*g as u16).to_le_bytes());
                        gens.extend(v.to_le_bytes());
                        gen_count += 1;
                    }
                }
            };
            for (.., zones) in presets {
                write(zones, &mut bags, &mut gens);
            }
            write(&[&[]], &mut bags, &mut gens);
            let mut phdr = Vec::new();
            let end = [("end", 0, 0, [].as_slice())];
            for ((name, bank, program, _), start) in presets.iter().chain(&end).zip(&starts) {
                phdr.extend(named(name));
                for v in [program, bank, start] {
                    phdr.extend(v.to_le_bytes());
                }
                phdr.extend([0; 12]);
            }
            self.headers.extend([0; 46]);
            let pcm: Vec<u8> = self.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            let body = [
                b"sfbk".to_vec(),
                list("INFO", &[chunk("INAM", b"Test Font\0")]),
                list("sdta", &[chunk("smpl", &pcm)]),
                list(
                    "pdta",
                    &[
                        chunk("phdr", &phdr),
                        chunk("pbag", &bags),
                        chunk("pmod", &[0; 10]),
                        chunk("pgen", &gens),
                        chunk("inst", &inst),
                        chunk("ibag", &ibag),
                        chunk("imod", &[0; 10]),
                        chunk("igen", &igen),
                        chunk("shdr", &self.headers),
                    ],
                ),
            ];
            chunk("RIFF", &body.concat())
        }
    }

    /// 441 Hz (a little above A4), one cycle of which loops.
    fn sine() -> Vec<i16> {
        let wave = |i| (f64::from(i) * std::f64::consts::TAU / 100.0).sin();
        (0..400).map(|i| (wave(i) * 16_384.0) as i16).collect()
    }

    /// A tone split at middle C, a stereo pair and two hits that exclude each
    /// other.
    fn bytes() -> Vec<u8> {
        let mut w = Writer::new();
        w.sample(&sine(), (200, 300), 69, -4);
        w.sample(&[16_384; 20_000], (0, 0), 60, 0);
        let keys = |low: u8, high: u8| (KEYS, i16::from_le_bytes([low, high]));
        let looped = (LOOPING, 1);
        w.bytes(
            &[
                &[
                    &[looped, (ATTENUATION, 100)],
                    &[keys(0, 59), (ATTENUATION, 0), (SAMPLE, 0)],
                    &[keys(60, 127), (SAMPLE, 0)],
                ],
                &[
                    &[(PAN, -500), looped, (SAMPLE, 0)],
                    &[(PAN, 500), looped, (COARSE_TUNE, 12), (SAMPLE, 0)],
                ],
                &[
                    &[keys(42, 42), (EXCLUSIVE, 1), (SAMPLE, 1)],
                    &[keys(46, 46), (EXCLUSIVE, 1), (SAMPLE, 1)],
                    &[keys(50, 50), (SAMPLE, 1)],
                ],
            ],
            &[
                ("Drums", 128, 0, &[&[(INSTRUMENT, 2)]]),
                (
                    "Tone",
                    0,
                    3,
                    &[
                        &[(FINE_TUNE, 50)],
                        &[keys(0, 80), (ATTENUATION, 50), (INSTRUMENT, 0)],
                    ],
                ),
                ("Pair", 0, 4, &[&[(INSTRUMENT, 1)]]),
            ],
        )
    }

    fn font() -> SoundFont {
        SoundFont::from_reader(Cursor::new(bytes())).unwrap()
    }

    fn player(program: u16) -> SoundFontPlayer {
        let font = Arc::new(font());
        let mut p = SoundFontPlayer::new(8, 48_000.0);
        let preset = font.find(0, program).unwrap();
        p.set_font(Some(font));
        p.set_preset(preset);
        p
    }

    fn on(key: u8) -> EventKind {
        EventKind::from_midi(&[0x90, key, 127]).unwrap()
    }

    fn off(key: u8) -> EventKind {
        EventKind::from_midi(&[0x80, key, 0]).unwrap()
    }

    fn play(p: &mut SoundFontPlayer, events: &[EventKind], frames: usize) -> (Vec<f32>, Vec<f32>) {
        let events: Vec<Event> = events.iter().map(|&e| Event::new(0, e)).collect();
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        p.process(&events, &mut l, &mut r);
        (l, r)
    }

    /// From upward crossings of zero.
    fn frequency(x: &[f32]) -> f32 {
        let ups: Vec<f32> = x
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
            .map(|(i, w)| i as f32 + w[0] / (w[0] - w[1]))
            .collect();
        (ups.len() - 1) as f32 * 48_000.0 / (ups[ups.len() - 1] - ups[0])
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, s| m.max(s.abs()))
    }

    #[test]
    fn reads_presets_and_adds_up_their_settings() {
        let f = font();
        assert_eq!(f.name(), "Test Font");
        let names: Vec<_> = f
            .presets()
            .iter()
            .map(|p| (p.name.as_str(), p.bank))
            .collect();
        assert_eq!(names, [("Tone", 0), ("Pair", 0), ("Drums", 128)]);
        let zones = &f.presets()[0].zones;
        assert_eq!((zones[0].keys, zones[1].keys), ((0, 59), (60, 80)));
        assert_eq!(zones[0].looping, Looping::Always, "from the global zone");
        // 5 dB from the preset, and 10 more from the instrument's global zone,
        // of which 0.4 count
        assert!((ichos_dsp::gain_to_db(zones[0].gain) + 2.0).abs() < 1e-3);
        assert!((ichos_dsp::gain_to_db(zones[1].gain) + 6.0).abs() < 1e-3);
        // half a semitone up in the preset, 4 cents down in the sample
        assert!((zones[0].root - (69.0 - 0.46)).abs() < 1e-3);
        assert_eq!(
            (f.find(0, 4), f.find(8, 4), f.find(0, 99)),
            (Some(1), Some(1), Some(0))
        );
        assert_eq!(f.find(128, 25), Some(2), "any drums");
    }

    #[test]
    fn loops_in_tune_and_ends_when_let_go() {
        let mut p = player(3);
        // 0.46 semitones above 441 Hz
        let want = 441.0 * (0.46f32 / 12.0).exp2();
        let (l, r) = play(&mut p, &[on(69)], 24_000);
        assert!(
            (frequency(&l[2000..]) - want).abs() < 0.2,
            "{}",
            frequency(&l[2000..])
        );
        assert_eq!(l, r, "in the middle");
        // half a full-scale sine, 6 dB down, in the middle of the stereo
        // field; the loop has no step in it
        assert!((peak(&l[2000..]) - 0.5 * 0.501 * FRAC_1_SQRT_2).abs() < 2e-3);
        let step = l[2000..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < 0.0115, "{step}");
        let (low, _) = play(&mut p, &[off(69), on(57)], 24_000);
        assert!((frequency(&low[4000..]) - want / 2.0).abs() < 0.2);
        assert!(p.is_active());
        play(&mut p, &[off(57)], 2_000);
        assert!(!p.is_active());
        assert_eq!(
            peak(&play(&mut p, &[on(90)], 500).0),
            0.0,
            "no zone up there"
        );
    }

    #[test]
    fn pairs_controllers_and_bend() {
        let mut p = player(4);
        let (l, r) = play(&mut p, &[on(69)], 24_000);
        assert!((frequency(&r[2000..]) / frequency(&l[2000..]) - 2.0).abs() < 1e-3);
        // up two semitones, at half volume
        let events = [[0xE0, 127, 127], [0xB0, 7, 90]];
        let events = events.map(|b| EventKind::from_midi(&b).unwrap());
        let (bent, _) = play(&mut p, &events, 24_000);
        let ratio = frequency(&bent[2000..]) / frequency(&l[2000..]);
        assert!((ratio - (2.0f32 / 12.0).exp2()).abs() < 1e-3);
        assert!((peak(&bent[2000..]) / peak(&l[2000..]) - 0.502).abs() < 0.01);
    }

    #[test]
    fn hits_cut_each_other_off() {
        let mut p = player(3);
        let drums = EventKind::ProgramChange {
            channel: 9,
            program: 0,
        };
        let hit = |key| EventKind::from_midi(&[0x99, key, 127]).unwrap();
        let level = |x: &(Vec<f32>, Vec<f32>)| x.0[x.0.len() - 1] / (0.5 * FRAC_1_SQRT_2);
        let open = play(&mut p, &[drums, hit(46)], 1000);
        assert_eq!(p.preset(9), 2);
        assert!((level(&open) - 1.0).abs() < 0.01);
        let other = play(&mut p, &[hit(50)], 1000);
        assert!(
            (level(&other) - 2.0).abs() < 0.01,
            "a hit it has nothing to do with"
        );
        let closed = play(&mut p, &[hit(42)], 1000);
        assert!(
            (level(&closed) - 2.0).abs() < 0.01,
            "in place of the open one"
        );
        play(&mut p, &[], 70_000);
        assert!(!p.is_active(), "each plays to its end");
    }

    #[test]
    fn envelopes_and_lfos_follow_the_format() {
        let e = Envelope {
            delay: 0.1,
            attack: 0.1,
            hold: 0.1,
            decay: 1.0,
            sustain: 20.0,
            release: 1.0,
            hold_by_key: 0.0,
            decay_by_key: 100.0,
        };
        assert_eq!(e.volume(0.05, 60.0), SILENCE);
        assert!((e.volume(0.15, 60.0) + 6.02).abs() < 0.01, "half way up");
        assert_eq!(e.volume(0.25, 60.0), 0.0);
        // 100 dB over the decay time, down to the sustain level
        assert!((e.volume(0.4, 60.0) + 10.0).abs() < 0.01);
        assert_eq!(e.volume(2.0, 60.0), -20.0);
        // an octave up decays twice as fast
        assert!((e.volume(0.35, 72.0) + 10.0).abs() < 0.01);
        let lfo = Lfo {
            delay: 1.0,
            hz: 1.0,
        };
        let shape = [0.5, 1.0, 1.25, 1.5, 1.75].map(|t| (lfo.at(t) * 1e3).round() / 1e3);
        assert_eq!(shape, [0.0, 0.0, 1.0, 0.0, -1.0]);
        assert_eq!(seconds(-12_000.0), 0.0);
        assert_eq!(seconds(1200.0), 2.0);
    }

    #[test]
    fn broken_fonts_are_errors_or_play_safely() {
        let read = |b: &[u8]| SoundFont::from_reader(Cursor::new(b));
        assert!(read(b"").is_err());
        assert!(read(b"RIFF\x04\0\0\0WAVE").is_err());
        let mut w = Writer::new();
        w.kind = 0x11;
        w.sample(&sine(), (200, 300), 69, 0);
        let compressed = w.bytes(&[&[&[(SAMPLE, 0)]]], &[("A", 0, 0, &[&[(INSTRUMENT, 0)]])]);
        assert!(read(&compressed).unwrap_err().to_string().contains("sf3"));

        let good = bytes();
        let try_playing = |b: &[u8]| {
            if let Ok(f) = read(b) {
                let mut p = SoundFontPlayer::new(4, 48_000.0);
                let count = f.presets().len();
                p.set_font(Some(Arc::new(f)));
                for i in 0..count {
                    p.set_preset(i);
                    let (l, _) = play(&mut p, &[on(42), on(60), on(75)], 100);
                    assert!(l.iter().all(|s| s.is_finite()));
                }
            }
        };
        let tables = good.windows(4).position(|w| w == b"pdta").unwrap();
        for end in (tables..good.len()).step_by(7) {
            try_playing(&good[..end]);
        }
        // every byte of the tables changed, one at a time
        for at in tables..good.len() {
            for value in [0x00, 0x7F, 0xFF] {
                let mut b = good.clone();
                b[at] = value;
                try_playing(&b);
            }
        }
    }
}
