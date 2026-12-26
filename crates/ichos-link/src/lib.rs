//! Keeps tempo and beat in step with other music apps and devices on the local
//! network: Ableton Live and the many apps and boxes that speak Ableton Link.
//!
//! ```no_run
//! use ichos_link::Link;
//!
//! let link = Link::new(120.0); // joins whoever is there, at their tempo
//! let now = link.now();
//! let state = link.state(); // no locks: fine on the audio thread
//! println!("{} BPM, beat {:.2} of the bar", state.tempo, state.phase_at(now, 4.0));
//! link.set_tempo(128.0); // for everyone
//! ```
//!
//! There's nothing to connect: apps with Link on find each other. Everyone
//! has the same tempo, which anyone can change, and the same place in the bar.
//! A bar here can be bar 5 there, so songs that are at different places play
//! together too.
//!
//! On the audio thread, [`BlockClock`] tells when each block starts, without
//! jitter; add the output's latency to hear it on the beat:
//!
//! ```no_run
//! # let (link, latency_micros, frames) = (ichos_link::Link::new(120.0), 5_000, 256);
//! let mut clock = ichos_link::BlockClock::new(48_000.0);
//! // in the callback:
//! let heard = clock.start(link.now(), frames) + latency_micros;
//! let beat = link.state().beat_at(heard);
//! ```
//!
//! This is an implementation of its own, not Ableton's library, which can only
//! be used under the GPL or an agreement with them. It covers tempo, beat and
//! start/stop over IPv4, on the network the computer uses by default. "Ableton
//! Link" is their name: ask them before you put it, or its badge, on a product.
//!
//! On macOS 15 and later, the system asks the user to let an app use the local
//! network. Say why in your app's `Info.plist`, as
//! `NSLocalNetworkUsageDescription`.

mod net;
mod peer;
mod shared;
mod wire;

pub use shared::{BlockClock, LinkState};

use peer::{Outbox, Peer};
use shared::Shared;
use std::hash::{BuildHasher, Hasher};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

struct Inner {
    started: Instant,
    peer: Mutex<Peer>,
    shared: Shared,
    stop: AtomicBool,
}

impl Inner {
    fn now(&self) -> i64 {
        self.started.elapsed().as_micros() as i64
    }

    fn update(&self, f: impl FnOnce(&mut Peer, &mut Outbox)) -> Outbox {
        let mut peer = self.peer.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        f(&mut peer, &mut out);
        self.shared.write(&LinkState::new(
            peer.beat_micros(),
            peer.beat_zero(),
            peer.playing(),
            peer.count(),
        ));
        out
    }
}

/// A place in the local network's shared beat, until it's dropped.
///
/// Runs two threads that mostly sleep. Without a network, it's a clock of its
/// own, and joins when there is one.
pub struct Link {
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Link").field(&self.state()).finish()
    }
}

/// Eight random letters and signs.
fn random_id() -> wire::Id {
    // the standard library's hash maps have random keys
    let mut n = std::hash::RandomState::new().build_hasher().finish();
    std::array::from_fn(|_| {
        let c = b'!' + (n % 94) as u8;
        n /= 94;
        c
    })
}

impl Link {
    /// Starts at a tempo in BPM (20 to 999), which the others' replaces if
    /// there are any.
    pub fn new(tempo: f64) -> Self {
        Self::start(tempo, None, net::PORT)
    }

    /// As [`new`](Self::new), on the network where this computer has this
    /// address, rather than the one it uses by default.
    pub fn on(tempo: f64, address: Ipv4Addr) -> Self {
        Self::start(tempo, Some(address), net::PORT)
    }

    fn start(tempo: f64, address: Option<Ipv4Addr>, port: u16) -> Self {
        let inner = Arc::new(Inner {
            started: Instant::now(),
            peer: Mutex::new(Peer::new(random_id(), tempo, 0)),
            shared: Shared::default(),
            stop: AtomicBool::new(false),
        });
        inner.update(|_, _| ());
        let thread = std::thread::Builder::new().name("link".into()).spawn({
            let inner = inner.clone();
            move || net::run(&inner, address, port)
        });
        if let Err(e) = &thread {
            log::warn!("Link couldn't start: {e}");
        }
        Self {
            inner,
            thread: thread.ok(),
        }
    }

    /// The time in microseconds, which [`LinkState`] goes by. Real-time safe.
    pub fn now(&self) -> i64 {
        self.inner.now()
    }

    /// The tempo and beat. Real-time safe.
    pub fn state(&self) -> LinkState {
        self.inner.shared.read()
    }

    /// Changes everyone's tempo, 20 to 999 BPM. Takes a lock, as do the others
    /// below: not for the audio thread.
    pub fn set_tempo(&self, bpm: f64) {
        self.now_do(|peer, now| peer.set_tempo(bpm, now));
    }

    /// Tells everyone that playing starts, or stops, now. Apps that don't follow
    /// it go on as they were.
    pub fn set_playing(&self, playing: bool) {
        self.now_do(|peer, now| peer.set_playing(playing, now));
    }

    /// Makes now this beat, for everyone: theirs jumps too. To follow something
    /// outside of Link; to come in with the others, wait for
    /// [`LinkState::next_start`] instead.
    pub fn set_beat(&self, beat: f64) {
        self.now_do(|peer, now| peer.set_beat(beat, now));
    }

    fn now_do(&self, f: impl FnOnce(&mut Peer, i64)) {
        // the thread tells the others within 50 ms
        self.inner.update(|peer, _| f(peer, self.inner.now()));
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Real sockets, but nothing leaves this computer, and real Link apps use
    /// another port.
    fn here(tempo: f64) -> Link {
        Link::start(tempo, Some(Ipv4Addr::LOCALHOST), 21_808)
    }

    fn wait(what: &str, until: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !until() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn two_apps_on_one_computer_keep_together() {
        let a = here(101.0);
        // older than b by more than half a second, so b joins a
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!((a.state().tempo, a.state().peers), (101.0, 0));
        let b = here(140.0);
        wait("they meet", || a.state().peers == 1 && b.state().peers == 1);
        assert_eq!(b.state().tempo, 101.0);
        let together = || {
            // read as one, or the time between counts as a difference
            let mut apart = [0.0; 9];
            for x in &mut apart {
                let (ta, tb) = (a.now(), b.now());
                let phases = (a.state().phase_at(ta, 4.0), b.state().phase_at(tb, 4.0));
                *x = ((phases.0 - phases.1 + 2.0).rem_euclid(4.0) - 2.0).abs();
            }
            apart.sort_by(f64::total_cmp);
            apart[4] * 60.0 / a.state().tempo * 1000.0
        };
        assert!(together() < 1.0, "{} ms apart", together());

        b.set_tempo(133.0);
        assert_eq!(b.state().tempo, 133.0);
        wait("the tempo gets there", || a.state().tempo == 133.0);
        assert!(together() < 1.0, "{} ms apart", together());
        a.set_playing(true);
        wait("so does playing", || b.state().playing);

        drop(b);
        wait("leaving is noticed", || a.state().peers == 0);
        assert_eq!(a.state().tempo, 133.0);
    }
}
