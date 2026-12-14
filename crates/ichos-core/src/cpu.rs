//! How much of the audio thread's time a plugin uses.
//!
//! [`ProcessLoad`] is filled by the wrappers (each plugin format and the
//! standalone app) around every block, so every plugin has one: an editor
//! reads it through [`GuiHost::process_load`](crate::GuiHost::process_load),
//! and `ichos::gui::cpu_meter` draws it. [`render_offline`](crate::render_offline)
//! returns the same numbers for a render, for tests and benchmarks.
//!
//! Load is the time spent processing a block over the time the block lasts:
//! 0.25 means a quarter of the time the audio device allows, and anything
//! over 1.0 is an overrun, which drops out unless the host has buffers to
//! spare. The host's own work and other plugins share the rest.
//!
//! [`Profile`] times named parts of your own `process`, to see where the
//! time goes:
//!
//! ```
//! use ichos_core::cpu::Profile;
//! use std::sync::Arc;
//!
//! let profile = Arc::new(Profile::new(&["voices", "effects"]));
//! // in process
//! profile.time(0, || { /* render voices */ });
//! {
//!     let _effects = profile.section(1);
//!     // run effects
//! }
//! // in the editor, or a test
//! for part in profile.stats() {
//!     println!("{}: {:.1} µs per call, {:.0} %", part.name, part.mean.as_secs_f64() * 1e6, part.share * 100.0);
//! }
//! ```

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// An `f32` in an `AtomicU32`. One thread writes, any reads.
#[derive(Debug, Default)]
struct AtomicF32(AtomicU32);

impl AtomicF32 {
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// The audio thread's load from one plugin: written by the audio thread
/// (real-time safe), read from anywhere. See the [module docs](self).
#[derive(Debug, Default)]
pub struct ProcessLoad {
    blocks: AtomicU64,
    busy_ns: AtomicU64,
    audio_ns: AtomicU64,
    overruns: AtomicU64,
    longest_ns: AtomicU64,
    recent: AtomicF32,
    peak: AtomicF32,
    max: AtomicF32,
}

impl ProcessLoad {
    /// How quickly [`LoadStats::recent`] follows the load (a time constant
    /// in seconds of audio).
    pub const RECENT_SECONDS: f64 = 0.3;
    /// How quickly [`LoadStats::peak`] falls back after a busy block.
    pub const PEAK_SECONDS: f64 = 2.0;

    pub fn new() -> Self {
        Self::default()
    }

    /// Starts timing a block; [`LoadTimer::finish`] records it.
    #[inline]
    pub fn start(&self) -> LoadTimer<'_> {
        LoadTimer {
            load: self,
            start: Instant::now(),
        }
    }

    /// Times `f` as a block of `frames` at `sample_rate`.
    pub fn measure<R>(&self, frames: usize, sample_rate: f64, f: impl FnOnce() -> R) -> R {
        let timer = self.start();
        let r = f();
        timer.finish(frames, sample_rate);
        r
    }

    /// Records a block of `frames` at `sample_rate` that took `busy` to
    /// process. Real-time safe; call from one thread at a time.
    pub fn record(&self, busy: Duration, frames: usize, sample_rate: f64) {
        if frames == 0 || sample_rate <= 0.0 {
            return;
        }
        let block = frames as f64 / sample_rate;
        let load = (busy.as_secs_f64() / block) as f32;
        let busy_ns = busy.as_nanos().min(u128::from(u64::MAX)) as u64;
        self.blocks.fetch_add(1, Ordering::Relaxed);
        self.busy_ns.fetch_add(busy_ns, Ordering::Relaxed);
        self.audio_ns
            .fetch_add((block * 1e9) as u64, Ordering::Relaxed);
        if load > 1.0 {
            self.overruns.fetch_add(1, Ordering::Relaxed);
        }
        self.longest_ns.fetch_max(busy_ns, Ordering::Relaxed);
        // smoothed over audio time, so any block size gives the same curve
        let follow = 1.0 - (-block / Self::RECENT_SECONDS).exp() as f32;
        let recent = self.recent.get();
        self.recent.set(recent + (load - recent) * follow);
        let fall = (-block / Self::PEAK_SECONDS).exp() as f32;
        self.peak.set(load.max(self.peak.get() * fall));
        if load > self.max.get() {
            self.max.set(load);
        }
    }

    /// The numbers so far.
    pub fn stats(&self) -> LoadStats {
        let busy = self.busy_ns.load(Ordering::Relaxed);
        let audio = self.audio_ns.load(Ordering::Relaxed);
        LoadStats {
            blocks: self.blocks.load(Ordering::Relaxed),
            average: if audio == 0 {
                0.0
            } else {
                (busy as f64 / audio as f64) as f32
            },
            recent: self.recent.get(),
            peak: self.peak.get(),
            max: self.max.get(),
            overruns: self.overruns.load(Ordering::Relaxed),
            longest_block: Duration::from_nanos(self.longest_ns.load(Ordering::Relaxed)),
            audio: Duration::from_nanos(audio),
        }
    }

    /// Starts counting again (blocks being recorded meanwhile may survive).
    pub fn reset(&self) {
        for a in [
            &self.blocks,
            &self.busy_ns,
            &self.audio_ns,
            &self.overruns,
            &self.longest_ns,
        ] {
            a.store(0, Ordering::Relaxed);
        }
        for f in [&self.recent, &self.peak, &self.max] {
            f.set(0.0);
        }
    }
}

/// Times one block: see [`ProcessLoad::start`].
#[derive(Debug)]
#[must_use = "finish records the block"]
pub struct LoadTimer<'a> {
    load: &'a ProcessLoad,
    start: Instant,
}

impl LoadTimer<'_> {
    /// Records the block (`frames` long at `sample_rate`).
    #[inline]
    pub fn finish(self, frames: usize, sample_rate: f64) {
        self.load.record(self.start.elapsed(), frames, sample_rate);
    }
}

/// A [`ProcessLoad`]'s numbers. Loads are fractions of the time available
/// (`1.0` is all of it).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadStats {
    /// Blocks recorded.
    pub blocks: u64,
    /// The load over everything recorded.
    pub average: f32,
    /// The load lately (smoothed over [`ProcessLoad::RECENT_SECONDS`]).
    pub recent: f32,
    /// The busiest block lately, falling back over [`ProcessLoad::PEAK_SECONDS`].
    pub peak: f32,
    /// The busiest block of all.
    pub max: f32,
    /// Blocks that took longer than they last.
    pub overruns: u64,
    /// The longest any block took.
    pub longest_block: Duration,
    /// The audio processed.
    pub audio: Duration,
}

impl std::fmt::Display for LoadStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "CPU {:.1} % on average, {:.1} % at most ({:.2} ms), {} overrun{} in {} blocks",
            self.average * 100.0,
            self.max * 100.0,
            self.longest_block.as_secs_f64() * 1e3,
            self.overruns,
            if self.overruns == 1 { "" } else { "s" },
            self.blocks
        )
    }
}

/// Times named parts of a plugin's `process`. Real-time safe to time with;
/// share it with the editor in an `Arc`. See the [module docs](self).
#[derive(Debug)]
pub struct Profile {
    names: Box<[&'static str]>,
    ns: Box<[AtomicU64]>,
    calls: Box<[AtomicU64]>,
}

impl Profile {
    /// One section per name, numbered in order. Allocates: make it when the
    /// plugin is created.
    pub fn new(names: &[&'static str]) -> Self {
        Self {
            names: names.into(),
            ns: names.iter().map(|_| AtomicU64::new(0)).collect(),
            calls: names.iter().map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Times section `index` until the returned timer drops. An index
    /// past the end is ignored.
    #[inline]
    pub fn section(&self, index: usize) -> SectionTimer<'_> {
        SectionTimer {
            profile: self,
            index,
            start: Instant::now(),
        }
    }

    /// Times `f` as section `index`.
    #[inline]
    pub fn time<R>(&self, index: usize, f: impl FnOnce() -> R) -> R {
        let _timer = self.section(index);
        f()
    }

    /// Adds `took` to section `index` by hand.
    pub fn record(&self, index: usize, took: Duration) {
        if let (Some(ns), Some(calls)) = (self.ns.get(index), self.calls.get(index)) {
            ns.fetch_add(
                took.as_nanos().min(u128::from(u64::MAX)) as u64,
                Ordering::Relaxed,
            );
            calls.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Each section's numbers, in order. Allocates: not for the audio thread.
    pub fn stats(&self) -> Vec<SectionStats> {
        let total: u64 = self.ns.iter().map(|n| n.load(Ordering::Relaxed)).sum();
        self.names
            .iter()
            .zip(self.ns.iter().zip(&*self.calls))
            .map(|(&name, (ns, calls))| {
                let (ns, calls) = (ns.load(Ordering::Relaxed), calls.load(Ordering::Relaxed));
                SectionStats {
                    name,
                    total: Duration::from_nanos(ns),
                    calls,
                    mean: Duration::from_nanos(ns.checked_div(calls).unwrap_or(0)),
                    share: if total == 0 {
                        0.0
                    } else {
                        (ns as f64 / total as f64) as f32
                    },
                }
            })
            .collect()
    }

    pub fn reset(&self) {
        for a in self.ns.iter().chain(&*self.calls) {
            a.store(0, Ordering::Relaxed);
        }
    }
}

/// Times a [`Profile`] section until dropped.
#[derive(Debug)]
pub struct SectionTimer<'a> {
    profile: &'a Profile,
    index: usize,
    start: Instant,
}

impl Drop for SectionTimer<'_> {
    #[inline]
    fn drop(&mut self) {
        self.profile.record(self.index, self.start.elapsed());
    }
}

/// One [`Profile`] section's numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionStats {
    pub name: &'static str,
    /// All the time it took.
    pub total: Duration,
    pub calls: u64,
    /// The time per call.
    pub mean: Duration,
    /// Its part of all the sections' time, `0..=1`.
    pub share: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    #[test]
    fn load_is_busy_time_over_block_time() {
        let load = ProcessLoad::new();
        // 512 frames at 48 kHz last 10.667 ms: 2.667 ms busy is 25 %
        let block = Duration::from_secs_f64(512.0 / SR);
        for _ in 0..1000 {
            load.record(block / 4, 512, SR);
        }
        let s = load.stats();
        assert_eq!(s.blocks, 1000);
        assert!((s.average - 0.25).abs() < 1e-4, "{}", s.average);
        // ten seconds at a steady 25 %: recent has settled there
        assert!((s.recent - 0.25).abs() < 1e-3, "{}", s.recent);
        assert!((s.peak - 0.25).abs() < 1e-4 && (s.max - 0.25).abs() < 1e-4);
        assert_eq!(s.overruns, 0);
        assert!((s.audio.as_secs_f64() - 1000.0 * 512.0 / SR).abs() < 1e-5);

        // one block that takes twice its time: an overrun, the peak and max
        load.record(block * 2, 512, SR);
        let s = load.stats();
        assert_eq!(s.overruns, 1);
        assert!((s.max - 2.0).abs() < 1e-4 && (s.peak - 2.0).abs() < 1e-4);
        assert!((s.longest_block.as_secs_f64() - 2.0 * 512.0 / SR).abs() < 1e-6);
        // the peak falls back to 1/e of its excess in PEAK_SECONDS of audio,
        // the max stays
        let blocks = (ProcessLoad::PEAK_SECONDS * SR / 512.0).round() as usize;
        for _ in 0..blocks {
            load.record(block / 4, 512, SR);
        }
        let s = load.stats();
        assert!(
            (s.peak - 2.0 / std::f32::consts::E).abs() < 0.01,
            "{}",
            s.peak
        );
        assert!((s.max - 2.0).abs() < 1e-4);
        assert_eq!(
            s.to_string(),
            "CPU 25.1 % on average, 200.0 % at most (21.33 ms), 1 overrun in 1189 blocks"
        );
        load.reset();
        assert_eq!(load.stats(), LoadStats::default());
    }

    #[test]
    fn recent_load_follows_audio_time_whatever_the_block_size() {
        // a step from 0 to 50 %: after RECENT_SECONDS it's 1 - 1/e of the way,
        // in blocks of 32 or 2048
        for frames in [32, 2048] {
            let load = ProcessLoad::new();
            let block = Duration::from_secs_f64(frames as f64 / SR);
            let blocks = (ProcessLoad::RECENT_SECONDS * SR / frames as f64).round() as usize;
            for _ in 0..blocks {
                load.record(block / 2, frames, SR);
            }
            let r = load.stats().recent;
            assert!(
                (r - 0.5 * (1.0 - (-1.0f32).exp())).abs() < 0.02,
                "{frames}: {r}"
            );
        }
        // empty blocks change nothing
        let load = ProcessLoad::new();
        load.record(Duration::from_millis(1), 0, SR);
        assert_eq!(load.stats().blocks, 0);
    }

    #[test]
    fn profile_sections() {
        let p = Profile::new(&["a", "b"]);
        p.record(0, Duration::from_micros(30));
        p.record(0, Duration::from_micros(10));
        p.record(1, Duration::from_micros(60));
        p.record(7, Duration::from_micros(60));
        let s = p.stats();
        assert_eq!(
            (s[0].name, s[0].calls, s[0].mean),
            ("a", 2, Duration::from_micros(20))
        );
        assert!((s[0].share - 0.4).abs() < 1e-6 && (s[1].share - 0.6).abs() < 1e-6);
        // real timing: a section that sleeps is timed at least that long
        p.reset();
        p.time(1, || std::thread::sleep(Duration::from_millis(2)));
        assert!(p.stats()[1].total >= Duration::from_millis(2));
        assert_eq!(p.stats()[0].calls, 0);
    }
}
