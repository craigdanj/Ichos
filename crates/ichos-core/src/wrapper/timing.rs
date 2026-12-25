//! A plugin's latency and tail, for hosts to read while audio runs.

use crate::Tail;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What a [`Shell`](super::Shell) last knew of its plugin's latency and tail.
/// Hosts ask for these at any time; reading them here instead of locking the
/// shell can't hold up the audio thread.
#[derive(Debug, Default)]
pub struct Timing {
    prepared: AtomicU32,
    latency: AtomicU32,
    /// The samples, or one of the two values above any `u32`.
    tail: AtomicU64,
}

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
