//! A plugin's latency, tail and voices, for hosts to read while audio runs.

use crate::Tail;
use crate::voices::VoiceInfo;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What a [`Shell`](super::Shell) last knew of its plugin's latency, tail and
/// voices.
/// Hosts ask for these at any time; reading them here instead of locking the
/// shell can't hold up the audio thread.
#[derive(Debug, Default)]
pub struct Timing {
    prepared: AtomicU32,
    latency: AtomicU32,
    /// The samples, or one of the two values above any `u32`.
    tail: AtomicU64,
    /// The count and capacity, 31 bits each, then `overlapping` and whether
    /// there are any.
    voices: AtomicU64,
}

/// The most voices that fit.
const MOST: u32 = u32::MAX >> 1;
const NO_TAIL: u64 = 0;
const ENDLESS: u64 = u64::MAX;

impl Timing {
    /// The latency when the plugin was last prepared, in host samples. For
    /// formats that only let it change there (CLAP).
    pub fn prepared_latency(&self) -> u32 {
        self.prepared.load(Relaxed)
    }

    /// The latency as of the last block, in host samples.
    pub fn latency(&self) -> u32 {
        self.latency.load(Relaxed)
    }

    pub fn tail(&self) -> Tail {
        match self.tail.load(Relaxed) {
            NO_TAIL => Tail::None,
            ENDLESS => Tail::Infinite,
            n => Tail::Samples(n as u32),
        }
    }

    pub fn voices(&self) -> Option<VoiceInfo> {
        let bits = self.voices.load(Relaxed);
        (bits & 1 != 0).then_some(VoiceInfo {
            count: (bits >> 33) as u32,
            capacity: (bits >> 2) as u32 & MOST,
            overlapping: bits & 2 != 0,
        })
    }

    /// Notes the voices after a block; whether they're new.
    pub(super) fn follow_voices(&self, voices: Option<VoiceInfo>) -> bool {
        let bits = voices.map_or(0, |v| {
            let (count, capacity) = (v.count.min(MOST), v.capacity.min(MOST));
            (count as u64) << 33 | (capacity as u64) << 2 | (v.overlapping as u64) << 1 | 1
        });
        self.voices.swap(bits, Relaxed) != bits
    }

    pub(super) fn prepare(&self, latency: u32, tail: Tail) {
        self.prepared.store(latency, Relaxed);
        self.latency.store(latency, Relaxed);
        let tail = match tail {
            Tail::None => NO_TAIL,
            Tail::Samples(n) => n.into(),
            Tail::Infinite => ENDLESS,
        };
        self.tail.store(tail, Relaxed);
    }

    /// Notes the latency after a block; whether it's a new one.
    pub(super) fn follow(&self, latency: u32) -> bool {
        self.latency.swap(latency, Relaxed) != latency
    }
}
