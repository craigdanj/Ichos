//! The state as the audio thread sees it.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering, fence};

/// The beat, as of one moment. Works for any time near it.
///
/// Times are in microseconds, by [`Link::now`](crate::Link::now)'s clock.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct LinkState {
    /// Beats per minute.
    pub tempo: f64,
    /// Other apps and devices in step with this one.
    pub peers: usize,
    /// Whether someone pressed play last, or stop. Many apps leave this off,
    /// so follow it only if the user asks for that.
    pub playing: bool,
    /// When they did.
    pub playing_since: i64,
    beat_micros: i64,
    beat_zero: i64,
}

impl LinkState {
    pub(crate) fn new(
        beat_micros: i64,
        beat_zero: i64,
        playing: (bool, i64),
        peers: usize,
    ) -> Self {
        Self {
            // as sent, a beat is a whole number of microseconds: 174 BPM is 173.99998
            tempo: (60e6 / beat_micros.max(1) as f64 * 1000.0).round() / 1000.0,
            peers,
            playing: playing.0,
            playing_since: playing.1,
            beat_micros: beat_micros.max(1),
            beat_zero,
        }
    }

    /// The beat at a time. Which bar it is differs between apps; where in the
    /// bar doesn't.
    pub fn beat_at(&self, time: i64) -> f64 {
        time.saturating_sub(self.beat_zero) as f64 / self.beat_micros as f64
    }

    /// How far into a loop of `quantum` beats it is, `0..quantum`: what all
    /// apps with the same quantum agree on. A bar of 4/4 has 4.
    pub fn phase_at(&self, time: i64, quantum: f64) -> f64 {
        let phase = self.beat_at(time).rem_euclid(quantum);
        // rounding can give the quantum itself
        if phase < quantum { phase } else { 0.0 }
    }

    /// When a beat is.
    pub fn time_of(&self, beat: f64) -> i64 {
        let since = (beat * self.beat_micros as f64).round() as i64;
        self.beat_zero.saturating_add(since)
    }

    /// The first time from `time` on that a loop of `quantum` beats starts:
    /// when to come in after the user presses play.
    pub fn next_start(&self, time: i64, quantum: f64) -> i64 {
        let start = (self.beat_at(time) / quantum).ceil() * quantum;
        self.time_of(start).max(time)
    }
}

#[derive(Debug, Default)]
struct Slot {
    beat_micros: AtomicI64,
    beat_zero: AtomicI64,
    playing: AtomicBool,
    playing_since: AtomicI64,
    peers: AtomicUsize,
}

/// Written under a lock, read without: there are two copies, and writes go to
/// the one not in use.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    version: AtomicU64,
    slots: [Slot; 2],
}

impl Shared {
    /// One writer at a time.
    pub fn write(&self, s: &LinkState) {
        use Ordering::Relaxed;
        let version = self.version.load(Relaxed) + 1;
        // a reader that sees any of what follows sees the version before it too
        fence(Ordering::Release);
        let slot = &self.slots[(version & 1) as usize];
        slot.beat_micros.store(s.beat_micros, Relaxed);
        slot.beat_zero.store(s.beat_zero, Relaxed);
        slot.playing.store(s.playing, Relaxed);
        slot.playing_since.store(s.playing_since, Relaxed);
        slot.peers.store(s.peers, Relaxed);
        self.version.store(version, Ordering::Release);
    }

    pub fn read(&self) -> LinkState {
        use Ordering::Relaxed;
        loop {
            let version = self.version.load(Ordering::Acquire);
            let slot = &self.slots[(version & 1) as usize];
            let state = LinkState::new(
                slot.beat_micros.load(Relaxed),
                slot.beat_zero.load(Relaxed),
                (slot.playing.load(Relaxed), slot.playing_since.load(Relaxed)),
                slot.peers.load(Relaxed),
            );
            fence(Ordering::Acquire);
            // only two writes within these few loads would make it start over
            if self.version.load(Relaxed) == version {
                return state;
            }
        }
    }
}

/// Tells what time each block of audio starts, evenly.
///
/// Audio callbacks come early and late by a millisecond or so, though the sound
/// doesn't. Reading the clock in each would make the beat jitter as much.
#[derive(Debug, Clone)]
pub struct BlockClock {
    sample_rate: f64,
    next: Option<f64>,
}

impl BlockClock {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate,
            next: None,
        }
    }

    /// When a block of `frames` starts, in microseconds, if it was asked for at
    /// `now`. Call it once per callback. It's heard later by the device's
    /// latency, so add that.
    pub fn start(&mut self, now: i64, frames: usize) -> i64 {
        let now = now as f64;
        let time = match self.next {
            // drifts towards the clock, unless there was a gap in the sound
            Some(next) if (now - next).abs() < 50_000.0 => next + (now - next) * 0.01,
            _ => now,
        };
        self.next = Some(time + frames as f64 * 1e6 / self.sample_rate);
        time.round() as i64
    }

    /// Starts over, as when the sound stopped.
    pub fn reset(&mut self) {
        self.next = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beats_and_times_match() {
        // 120 BPM, beat 0 at 1 s
        let s = LinkState::new(500_000, 1_000_000, (false, 0), 0);
        assert_eq!(s.tempo, 120.0);
        assert_eq!(s.beat_at(3_250_000), 4.5);
        assert_eq!(s.phase_at(3_250_000, 4.0), 0.5);
        assert_eq!(s.phase_at(750_000, 4.0), 3.5, "before beat 0");
        assert_eq!(s.time_of(4.5), 3_250_000);
        assert_eq!(s.next_start(3_250_000, 4.0), 5_000_000);
        assert_eq!(s.next_start(5_000_000, 4.0), 5_000_000);
        assert_eq!(LinkState::new(344_828, 0, (false, 0), 0).tempo, 174.0);
        for t in 0..10_000 {
            let phase = s.phase_at(t * 997, 0.1);
            assert!((0.0..0.1).contains(&phase), "{phase}");
        }
    }

    #[test]
    fn readers_never_see_half_a_change() {
        let shared = Shared::default();
        let state = |n: i64| LinkState::new(n, n, (n % 2 == 0, n), n as usize);
        shared.write(&state(1));
        std::thread::scope(|s| {
            s.spawn(|| (1..200_000).for_each(|n| shared.write(&state(n))));
            for _ in 0..200_000 {
                let r = shared.read();
                assert_eq!(r, state(r.beat_zero));
            }
        });
    }

    #[test]
    fn blocks_are_evenly_spaced() {
        // 256 frames at 48 kHz, up to 2 ms late, by a clock 0.02 % fast
        let mut clock = BlockClock::new(48_000.0);
        let (mut last, mut worst) = (None, 0.0f64);
        for i in 0..5000i64 {
            let late = (i * 7919) % 2000;
            let now = (i as f64 * 256.0 / 0.048 * 1.0002) as i64 + late;
            let t = clock.start(now, 256);
            if let (Some(last), true) = (last, i > 500) {
                worst = worst.max(((t - last) as f64 - 256.0 / 0.048).abs());
                assert!((t - now).abs() < 2_500);
            }
            last = Some(t);
        }
        assert!(worst < 25.0, "{worst} us");
        // after a gap it starts again from the clock
        assert_eq!(clock.start(90_000_000, 256), 90_000_000);
    }
}
