//! A polyphonic sample player: regions mapped by key and velocity, round
//! robins, one-shot or gated playback, and voice stealing without clicks.
//!
//! A [`Bank`] holds the samples and the [`Region`]s that map them, built off
//! the audio thread and shared read-only. A [`Sampler`] plays a bank with a
//! fixed number of voices: [`Sampler::note_on`], [`Sampler::note_off`] and
//! [`Sampler::render`] are real-time safe (no allocation, no locks).
//!
//! It suits drums and other one-shot instruments as well as gated ones:
//! a region is one-shot (plays to its end, ignoring note offs) unless
//! [`Region::one_shot`] is off, when a note off fades it over the release
//! time. To choke a cymbal, send it a note off.
//!
//! ```
//! use ichos_sampler::player::{Bank, Region, Sampler};
//! use ichos_sampler::SampleData;
//! use std::sync::Arc;
//!
//! let hit = SampleData::new(&[vec![0.5; 4800]], 48_000.0);
//! let bank = Arc::new(Bank::new(vec![hit], vec![Region::new(0, 36)]));
//! let mut sampler = Sampler::new(bank, 8);
//! sampler.prepare(48_000.0);
//! sampler.note_on(36, 100);
//! let (mut left, mut right) = (vec![0.0; 64], vec![0.0; 64]);
//! sampler.render(&mut left, &mut right);
//! assert!(left[10] > 0.3);
//! ```

use crate::sample::SampleData;
use std::sync::Arc;

/// One sample mapped to a range of keys and velocities.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// Index into [`Bank::samples`].
    pub sample: usize,
    /// The key the sample sounds at its recorded pitch.
    pub root: u8,
    pub low_key: u8,
    pub high_key: u8,
    pub low_velocity: u8,
    pub high_velocity: u8,
    /// Regions matching the same note in the same group take turns, one
    /// per note (a round robin). Regions in different groups all play.
    pub round_robin: u16,
    /// Play to the end, ignoring note offs. Off: a note off releases it.
    pub one_shot: bool,
    /// Linear gain.
    pub gain: f32,
}

impl Region {
    /// `sample` on `key` only, at every velocity, one-shot.
    pub fn new(sample: usize, key: u8) -> Self {
        Self {
            sample,
            root: key,
            low_key: key,
            high_key: key,
            low_velocity: 1,
            high_velocity: 127,
            round_robin: 0,
            one_shot: true,
            gain: 1.0,
        }
    }

    pub fn velocities(mut self, low: u8, high: u8) -> Self {
        self.low_velocity = low.clamp(1, 127);
        self.high_velocity = high.clamp(self.low_velocity, 127);
        self
    }

    pub fn round_robin(mut self, group: u16) -> Self {
        self.round_robin = group;
        self
    }

    pub fn gated(mut self) -> Self {
        self.one_shot = false;
        self
    }

    fn matches(&self, key: u8, velocity: u8) -> bool {
        (self.low_key..=self.high_key).contains(&key)
            && (self.low_velocity..=self.high_velocity).contains(&velocity)
    }
}

/// Samples and the regions that play them, shared read-only by samplers.
#[derive(Debug, Default)]
pub struct Bank {
    pub samples: Vec<SampleData>,
    pub regions: Vec<Region>,
    /// Round-robin groups, numbered densely: one counter each.
    groups: usize,
}

impl Bank {
    /// Regions naming a missing sample are dropped.
    pub fn new(samples: Vec<SampleData>, regions: Vec<Region>) -> Self {
        let mut regions: Vec<Region> = regions
            .into_iter()
            .filter(|r| r.sample < samples.len())
            .collect();
        let mut ids: Vec<u16> = regions.iter().map(|r| r.round_robin).collect();
        ids.sort_unstable();
        ids.dedup();
        for r in &mut regions {
            r.round_robin = ids.binary_search(&r.round_robin).unwrap_or(0) as u16;
        }
        Self {
            samples,
            groups: ids.len(),
            regions,
        }
    }

    /// Memory the samples take.
    pub fn bytes(&self) -> usize {
        self.samples.iter().map(SampleData::bytes).sum()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Voice {
    active: bool,
    region: usize,
    key: u8,
    position: f64,
    step: f64,
    gain: f32,
    level: f32,
    /// Added to `level` each frame while fading in (or out, when stolen).
    fade: f32,
    released: bool,
    age: u64,
}

/// A voice and, when it was stolen, the note it's fading out.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    current: Voice,
    retiring: Voice,
}

/// Plays a [`Bank`] with a fixed number of voices.
#[derive(Debug)]
pub struct Sampler {
    bank: Arc<Bank>,
    slots: Vec<Slot>,
    turns: Vec<u64>,
    /// Scratch for counting regions per group; sized with the bank.
    counts: Vec<(usize, usize)>,
    sample_rate: f64,
    attack_ms: f32,
    release_ms: f32,
    attack_step: f32,
    release_step: f32,
    steal_step: f32,
    age: u64,
}

impl Sampler {
    /// A sampler with `voices` voices (at least one). Allocates.
    pub fn new(bank: Arc<Bank>, voices: usize) -> Self {
        let groups = bank.groups;
        let mut s = Self {
            bank,
            slots: vec![Slot::default(); voices.max(1)],
            turns: vec![0; groups],
            counts: vec![(0, 0); groups],
            sample_rate: 48_000.0,
            attack_ms: 0.0,
            release_ms: 50.0,
            attack_step: 0.0,
            release_step: 0.0,
            steal_step: 0.0,
            age: 0,
        };
        s.prepare(48_000.0);
        s
    }

    /// The output rate. Call before playing and whenever it changes.
    /// Silences every voice.
    pub fn prepare(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate.max(1.0);
        self.update_steps();
        self.reset();
    }

    /// Fade-in and release times. A zero attack starts notes at full level.
    pub fn set_envelope(&mut self, attack_ms: f32, release_ms: f32) {
        self.attack_ms = attack_ms.max(0.0);
        self.release_ms = release_ms.max(0.1);
        self.update_steps();
    }

    fn update_steps(&mut self) {
        let per_ms = self.sample_rate as f32 * 0.001;
        self.attack_step = if self.attack_ms > 0.0 {
            1.0 / (self.attack_ms * per_ms).max(1.0)
        } else {
            0.0
        };
        self.release_step = 1.0 / (self.release_ms * per_ms).max(1.0);
        // a stolen voice crosses into the new note over 5 ms
        self.steal_step = 1.0 / (5.0 * per_ms).max(1.0);
    }

    pub fn bank(&self) -> &Arc<Bank> {
        &self.bank
    }

    /// Silences every voice at once and restarts the round robins.
    pub fn reset(&mut self) {
        for s in &mut self.slots {
            *s = Slot::default();
        }
        self.turns.fill(0);
    }

    /// Voices sounding, not counting ones fading out after a steal.
    pub fn active_voices(&self) -> usize {
        self.slots.iter().filter(|s| s.current.active).count()
    }

    /// Starts `key` at `velocity` (1–127): every matching region, taking
    /// turns within each round-robin group.
    pub fn note_on(&mut self, key: u8, velocity: u8) {
        if velocity == 0 {
            self.note_off(key);
            return;
        }
        let bank = self.bank.clone();
        self.counts.fill((0, 0));
        for r in &bank.regions {
            if r.matches(key, velocity) {
                self.counts[r.round_robin as usize].0 += 1;
            }
        }
        for (i, r) in bank.regions.iter().enumerate() {
            if !r.matches(key, velocity) {
                continue;
            }
            let g = r.round_robin as usize;
            let (count, seen) = self.counts[g];
            self.counts[g].1 += 1;
            if seen == (self.turns[g] % count as u64) as usize {
                self.start(i, key, velocity);
            }
        }
        for (g, (count, _)) in self.counts.iter().enumerate() {
            if *count > 0 {
                self.turns[g] = self.turns[g].wrapping_add(1);
            }
        }
    }

    /// Releases `key`'s gated voices. One-shot voices play on.
    pub fn note_off(&mut self, key: u8) {
        let bank = &self.bank;
        for s in &mut self.slots {
            let v = &mut s.current;
            if v.active && v.key == key && !bank.regions[v.region].one_shot {
                v.released = true;
            }
        }
    }

    /// Releases every gated voice.
    pub fn release_all(&mut self) {
        let bank = &self.bank;
        for s in &mut self.slots {
            if s.current.active && !bank.regions[s.current.region].one_shot {
                s.current.released = true;
            }
        }
    }

    fn start(&mut self, region: usize, key: u8, velocity: u8) {
        let index = self
            .slots
            .iter()
            .position(|s| !s.current.active)
            .unwrap_or_else(|| {
                self.slots
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, s)| s.current.age)
                    .map_or(0, |(i, _)| i)
            });
        let r = &self.bank.regions[region];
        let sample = &self.bank.samples[r.sample];
        let step = crate::sample::playback_step(
            f32::from(r.root),
            f32::from(key),
            sample.sample_rate(),
            self.sample_rate,
        );
        self.age = self.age.wrapping_add(1);
        let slot = &mut self.slots[index];
        let stealing = slot.current.active;
        if stealing {
            slot.retiring = slot.current;
            slot.retiring.fade = -self.steal_step;
        }
        let ramp = if stealing {
            self.steal_step
        } else {
            self.attack_step
        };
        slot.current = Voice {
            active: true,
            region,
            key,
            position: 0.0,
            step,
            gain: f32::from(velocity) / 127.0 * r.gain,
            level: if ramp > 0.0 { 0.0 } else { 1.0 },
            fade: ramp,
            released: false,
            age: self.age,
        };
    }

    /// Adds the voices into `left` and `right` (the same length).
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        let bank = &*self.bank;
        let release = self.release_step;
        for slot in &mut self.slots {
            for v in [&mut slot.current, &mut slot.retiring] {
                if !v.active {
                    continue;
                }
                let sample = &bank.samples[bank.regions[v.region].sample];
                let end = sample.frames() as f64;
                for i in 0..frames {
                    if v.position >= end {
                        v.active = false;
                        break;
                    }
                    if v.fade != 0.0 {
                        v.level = (v.level + v.fade).clamp(0.0, 1.0);
                        if v.level >= 1.0 {
                            v.fade = 0.0;
                        }
                    } else if v.released {
                        v.level = (v.level - release).max(0.0);
                    }
                    if v.level <= 0.0 && v.fade <= 0.0 {
                        v.active = false;
                        break;
                    }
                    let (l, r) = sample.frame(v.position);
                    let g = v.gain * v.level;
                    left[i] += l * g;
                    right[i] += r * g;
                    v.position += v.step;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32, frames: usize) -> SampleData {
        SampleData::new(&[vec![level; frames]], 48_000.0)
    }

    fn sampler(regions: Vec<Region>, samples: Vec<SampleData>, voices: usize) -> Sampler {
        let mut s = Sampler::new(Arc::new(Bank::new(samples, regions)), voices);
        s.prepare(48_000.0);
        s
    }

    fn render(s: &mut Sampler, frames: usize) -> Vec<f32> {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        s.render(&mut l, &mut r);
        l
    }

    #[test]
    fn plays_by_velocity_layer() {
        let mut s = sampler(
            vec![
                Region::new(0, 36).velocities(1, 64),
                Region::new(1, 36).velocities(65, 127),
            ],
            vec![tone(0.25, 4800), tone(1.0, 4800)],
            4,
        );
        s.note_on(36, 127);
        assert!((render(&mut s, 16)[8] - 1.0).abs() < 0.01);
        s.reset();
        s.note_on(36, 32);
        let soft = render(&mut s, 16)[8];
        assert!((soft - 0.25 * 32.0 / 127.0).abs() < 0.01, "{soft}");
    }

    #[test]
    fn takes_turns_in_a_round_robin() {
        let mut s = sampler(
            vec![Region::new(0, 38), Region::new(1, 38)],
            vec![tone(0.25, 48), tone(0.5, 48)],
            1,
        );
        let mut levels = Vec::new();
        for _ in 0..4 {
            s.reset_voices_only();
            s.note_on(38, 127);
            levels.push(render(&mut s, 4)[2]);
        }
        assert!((levels[0] - 0.25).abs() < 0.01 && (levels[1] - 0.5).abs() < 0.01);
        assert!((levels[2] - 0.25).abs() < 0.01 && (levels[3] - 0.5).abs() < 0.01);
    }

    #[test]
    fn one_shots_ignore_note_offs_and_gated_ones_release() {
        let mut s = sampler(
            vec![Region::new(0, 36), Region::new(0, 46).gated()],
            vec![tone(1.0, 48_000)],
            4,
        );
        s.note_on(36, 127);
        s.note_on(46, 127);
        render(&mut s, 64);
        s.note_off(36);
        s.note_off(46);
        // release is 50 ms; after 100 ms only the one-shot sounds
        render(&mut s, 4800);
        assert_eq!(s.active_voices(), 1);
        assert!((render(&mut s, 4)[2] - 1.0).abs() < 0.01);
    }

    #[test]
    fn steals_the_oldest_voice_with_a_crossfade() {
        let mut s = sampler(vec![Region::new(0, 36)], vec![tone(1.0, 48_000)], 2);
        for _ in 0..3 {
            s.note_on(36, 127);
            render(&mut s, 8);
        }
        assert_eq!(s.active_voices(), 2);
        // the stolen voice fades out while the new one fades in: no jump
        let out = render(&mut s, 480);
        let jumps = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jumps < 0.02, "{jumps}");
        assert!((out[479] - 2.0).abs() < 0.01);
    }

    #[test]
    fn plays_pitched_from_the_root() {
        let samples: Vec<f32> = (0..4800).map(|i| i as f32 / 4800.0).collect();
        let mut s = sampler(
            vec![Region {
                high_key: 72,
                ..Region::new(0, 60)
            }],
            vec![SampleData::new(&[samples], 48_000.0)],
            2,
        );
        s.note_on(72, 127);
        let out = render(&mut s, 101);
        // an octave up reads two frames per output frame
        assert!((out[100] - 200.0 / 4800.0).abs() < 1e-3, "{}", out[100]);
    }

    impl Sampler {
        fn reset_voices_only(&mut self) {
            for s in &mut self.slots {
                *s = Slot::default();
            }
        }
    }
}
