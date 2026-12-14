//! Catches real-time mistakes in `process` while you develop.
//!
//! `process` runs on the audio thread, where allocating or freeing memory,
//! or waiting on a lock, can take longer than the block lasts and click.
//! These mistakes rarely show up in testing and then glitch on someone's
//! busy machine. The guard finds them as soon as they happen:
//!
//! * The wrappers (CLAP, VST3, LV2, AU, the standalone app and
//!   [`render`](crate::render)) mark each call to `process` as audio-thread
//!   code with [`enter`].
//! * [`GuardedAllocator`], installed by the `ichos` crate in debug builds
//!   (its default `audio-thread-guard` feature), notices any allocation or
//!   free made there and prints where it came from:
//!
//! ```text
//! ichos: allocated 64 bytes on the audio thread, in process():
//!     my_synth::Synth::process
//!         at src/lib.rs:212:23
//!     ...
//! ```
//!
//! * Ichos's own blocking calls (the undo history, preset sync, the editor's
//!   parameter queue, a loader's status) report themselves the same way
//!   through [`check`]. A plain `std::sync::Mutex` can't be noticed by
//!   itself: call [`check`] before locking one that the audio thread could
//!   reach, or use `try_lock` there.
//!
//! Each place is reported once. Set `ICHOS_AUDIO_THREAD_GUARD` to `off`,
//! `warn` (the default), `panic` (`process` panics when it returns, so a
//! test fails, and a plugin in a host goes silent as after any panic) or
//! `abort`, or call [`set_mode`]. [`allow`] permits something on purpose.
//!
//! A plugin with its own global allocator turns the feature off, or wraps
//! its allocator so it keeps the guard:
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOC: ichos::audio_thread::GuardedAllocator<mimalloc::MiMalloc> =
//!     ichos::audio_thread::GuardedAllocator(mimalloc::MiMalloc);
//! ```
//!
//! Release builds don't install the allocator, so the guard costs nothing
//! there; [`enter`] still marks the thread (two thread-local writes per block).

#![allow(unsafe_code)] // implementing GlobalAlloc

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

/// What the guard does when it catches something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardMode {
    /// Nothing.
    Off,
    /// Prints where it happened, once per place, to stderr.
    Warn,
    /// As `Warn`, then `process` panics when it returns: a test fails; a
    /// plugin in a host is silenced, as after any panic in `process`.
    Panic,
    /// As `Warn`, then stops the program at once.
    Abort,
}

const IN_PROCESS: u8 = 1;
/// Set while the guard reports, and inside [`allow`]: nothing is checked.
const SUSPENDED: u8 = 2;
/// A violation is waiting to panic when the scope ends ([`GuardMode::Panic`]).
const PENDING_PANIC: u8 = 4;

thread_local! {
    static STATE: Cell<u8> = const { Cell::new(0) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

/// Not yet read from the environment.
const UNSET: u8 = u8::MAX;
static MODE: AtomicU8 = AtomicU8::new(UNSET);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
/// Hashes of the places already reported, so each is reported once.
static REPORTED: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

fn state() -> u8 {
    STATE.try_with(Cell::get).unwrap_or(SUSPENDED)
}

fn set_state(s: u8) {
    let _ = STATE.try_with(|c| c.set(s));
}

/// Marks this thread as running `process` until the returned scope drops.
/// The wrappers do this; call it yourself when calling `process` directly
/// (in a custom host or a test). Nests.
#[must_use = "the thread is marked only while the scope lives"]
pub fn enter() -> AudioThreadScope {
    let previous = state();
    set_state(previous | IN_PROCESS);
    AudioThreadScope { previous }
}

/// See [`enter`].
#[derive(Debug)]
pub struct AudioThreadScope {
    previous: u8,
}

impl Drop for AudioThreadScope {
    fn drop(&mut self) {
        let pending = state() & PENDING_PANIC;
        if self.previous & IN_PROCESS != 0 {
            // an inner scope: the outermost one panics
            set_state(self.previous | pending);
            return;
        }
        set_state(self.previous & !PENDING_PANIC);
        if pending != 0 && !std::thread::panicking() {
            panic!("ichos: real-time violation on the audio thread (see the report above)");
        }
    }
}

/// Whether this thread is inside `process` (and not inside [`allow`]).
#[inline]
pub fn is_audio_thread() -> bool {
    state() & (IN_PROCESS | SUSPENDED) == IN_PROCESS
}

/// Runs `f` without checks: for an allocation or lock that's deliberate.
pub fn allow<R>(f: impl FnOnce() -> R) -> R {
    let previous = state();
    set_state(previous | SUSPENDED);
    struct Restore(u8);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_state((state() & PENDING_PANIC) | self.0);
        }
    }
    let _restore = Restore(previous);
    f()
}

/// Reports `what` (`"locked the preset list"`, say) if it's happening on the
/// audio thread. Put it before anything that can block.
#[inline]
pub fn check(what: &'static str) {
    if is_audio_thread() {
        violation(Violation::Call(what));
    }
}

/// How many violations this thread has made (each counted, even when the
/// place was reported before).
pub fn violations() -> usize {
    COUNT.try_with(Cell::get).unwrap_or(0)
}

/// How many violations all threads have made: for showing in an editor.
pub fn total_violations() -> usize {
    TOTAL.load(Ordering::Relaxed)
}

/// Whether [`GuardedAllocator`] is the global allocator (it has allocated
/// at least once), so allocations are being checked.
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// Sets what happens on a violation, overriding `ICHOS_AUDIO_THREAD_GUARD`.
pub fn set_mode(mode: GuardMode) {
    MODE.store(mode as u8, Ordering::Relaxed);
}

/// The current mode.
pub fn mode() -> GuardMode {
    match MODE.load(Ordering::Relaxed) {
        UNSET => {
            // read once, outside any check (reading the environment allocates)
            let previous = state();
            set_state(previous | SUSPENDED);
            let mode = match std::env::var("ICHOS_AUDIO_THREAD_GUARD")
                .as_deref()
                .map(str::trim)
            {
                Ok("off" | "0") => GuardMode::Off,
                Ok("panic") => GuardMode::Panic,
                Ok("abort") => GuardMode::Abort,
                _ => GuardMode::Warn,
            };
            set_state(previous);
            let _ = MODE.compare_exchange(UNSET, mode as u8, Ordering::Relaxed, Ordering::Relaxed);
            mode_from(MODE.load(Ordering::Relaxed))
        }
        m => mode_from(m),
    }
}

fn mode_from(m: u8) -> GuardMode {
    [
        GuardMode::Off,
        GuardMode::Warn,
        GuardMode::Panic,
        GuardMode::Abort,
    ][usize::from(m).min(3)]
}

enum Violation {
    Alloc(usize),
    Free(usize),
    Realloc(usize, usize),
    Call(&'static str),
}

#[cold]
#[inline(never)]
fn violation(what: Violation) {
    let previous = state();
    // nothing in here is checked (it allocates to report)
    set_state(previous | SUSPENDED);
    let _ = COUNT.try_with(|c| c.set(c.get() + 1));
    TOTAL.fetch_add(1, Ordering::Relaxed);
    let mode = mode();
    let mut after = previous;
    if mode != GuardMode::Off {
        report(&what);
        match mode {
            GuardMode::Abort => std::process::abort(),
            GuardMode::Panic => after |= PENDING_PANIC,
            _ => {}
        }
    }
    set_state(after);
}

fn report(what: &Violation) {
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let frames = user_frames(&trace);
    // once per place: the frames identify it
    let hash = frames.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, f| {
        f.bytes()
            .fold(h, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }) | 1;
    let mut fresh = false;
    for slot in &REPORTED {
        match slot.compare_exchange(0, hash, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
                fresh = true;
                break;
            }
            Err(h) if h == hash => break,
            Err(_) => {}
        }
    }
    if !fresh {
        return;
    }
    let what = match what {
        Violation::Alloc(n) => format!("allocated {n} bytes"),
        Violation::Free(n) => format!("freed {n} bytes"),
        Violation::Realloc(a, b) => format!("reallocated {a} bytes to {b}"),
        Violation::Call(what) => (*what).to_string(),
    };
    let mut text = format!("ichos: {what} on the audio thread, in process():\n");
    if frames.is_empty() {
        text.push_str("    (no backtrace: build with debug info to see where)\n");
    }
    for f in &frames {
        text.push_str(f);
    }
    text.push_str(
        "    (ICHOS_AUDIO_THREAD_GUARD=panic or abort to stop here, off to silence; \
         ichos::audio_thread::allow(|| ...) permits one deliberate call)\n",
    );
    eprint!("{text}");
}

/// The backtrace's frames from the code that did it up to the wrapper that
/// called `process`, each as "    name\n        at file:line\n".
fn user_frames(trace: &str) -> Vec<String> {
    let mut frames: Vec<(String, Option<String>)> = Vec::new();
    for line in trace.lines() {
        let t = line.trim_start();
        if let Some(location) = t.strip_prefix("at ") {
            if let Some(last) = frames.last_mut() {
                last.1.get_or_insert_with(|| location.to_string());
            }
        } else if let Some((n, name)) = t.split_once(": ") {
            if n.chars().all(|c| c.is_ascii_digit()) {
                frames.push((name.to_string(), None));
            }
        }
    }
    // the standard library (by where its source is) and the guard itself
    let machinery = |name: &str, at: Option<&str>| {
        let name = name.trim_start_matches('<');
        at.is_some_and(|at| at.starts_with("/rustc/") || at.contains("/library/"))
            || [
                "std::",
                "core::",
                "alloc::",
                "__rust",
                "rust_",
                "ichos_core::audio_thread::",
            ]
            .iter()
            .any(|p| name.starts_with(p))
            || name.contains("GuardedAllocator")
    };
    // ichos's own blocking calls: the report starts at their caller
    let ichos_call = |name: &str| {
        let name = name.trim_start_matches('<');
        [
            "ichos_core::preset::",
            "ichos_core::undo::",
            "ichos_core::editor::",
            "ichos_core::loader::",
        ]
        .iter()
        .any(|p| name.starts_with(p))
    };
    // where `process` was called from: the report stops there
    let caller = |name: &str| {
        let name = name.trim_start_matches('<');
        [
            "std::panicking",
            "std::panic::catch_unwind",
            "std::rt::",
            "std::thread::",
            "test::",
            "ichos_core::wrapper::",
            "ichos_core::offline::",
            "ichos_standalone::",
        ]
        .iter()
        .any(|p| name.starts_with(p))
            || name.contains("AssertUnwindSafe")
    };
    frames
        .into_iter()
        .take_while(|(name, _)| !caller(name))
        .filter(|(name, at)| !machinery(name, at.as_deref()) && !ichos_call(name))
        .take(8)
        .map(|(name, at)| match at {
            Some(at) => format!("    {name}\n        at {at}\n"),
            None => format!("    {name}\n"),
        })
        .collect()
}

/// A global allocator that reports allocations and frees made inside
/// `process`, then hands every request to `A`. See the [module docs](self).
#[derive(Debug, Default, Clone, Copy)]
pub struct GuardedAllocator<A = System>(pub A);

impl GuardedAllocator<System> {
    /// Guards the system allocator.
    pub const fn system() -> Self {
        Self(System)
    }
}

impl<A> GuardedAllocator<A> {
    #[inline]
    fn note(&self, what: impl FnOnce() -> Violation) {
        if !INSTALLED.load(Ordering::Relaxed) {
            INSTALLED.store(true, Ordering::Relaxed);
        }
        if is_audio_thread() {
            violation(what());
        }
    }
}

// SAFETY: every request goes to `A` unchanged; the checks only read and
// write thread-locals and atomics (and, when reporting, allocate through
// this same allocator with checks suspended, so they don't recurse).
unsafe impl<A: GlobalAlloc> GlobalAlloc for GuardedAllocator<A> {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.note(|| Violation::Alloc(layout.size()));
        unsafe { self.0.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        self.note(|| Violation::Alloc(layout.size()));
        unsafe { self.0.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.note(|| Violation::Free(layout.size()));
        unsafe { self.0.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        self.note(|| Violation::Realloc(layout.size(), new_size));
        unsafe { self.0.realloc(ptr, layout, new_size) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_and_allow_suspends() {
        assert!(!is_audio_thread());
        {
            let _outer = enter();
            assert!(is_audio_thread());
            {
                let _inner = enter();
                assert!(is_audio_thread());
            }
            assert!(is_audio_thread());
            allow(|| assert!(!is_audio_thread()));
            assert!(is_audio_thread());
        }
        assert!(!is_audio_thread());
    }

    #[test]
    fn check_counts_only_inside_process() {
        let before = violations();
        check("test call");
        assert_eq!(violations(), before);
        {
            let _s = enter();
            check("test call");
            allow(|| check("test call"));
        }
        assert_eq!(violations(), before + 1);
        assert!(total_violations() > 0);
    }

    #[test]
    fn frames_are_trimmed_to_the_plugin() {
        let trace = "\
   0: std::backtrace::Backtrace::force_capture
             at /rustc/abc/library/std/src/backtrace.rs:312:9
   1: ichos_core::audio_thread::report
   2: <ichos_core::audio_thread::GuardedAllocator<A> as core::alloc::global::GlobalAlloc>::alloc
   3: alloc::raw_vec::RawVec<T,A>::grow_one
   4: my_synth::helper
             at ./src/dsp.rs:9:5
   5: my_synth::Synth::process
             at ./src/lib.rs:212:23
   6: ichos_core::wrapper::shell::Segment::run::{{closure}}
   7: std::panicking::try
";
        let frames = user_frames(trace);
        assert_eq!(
            frames,
            vec![
                "    my_synth::helper\n        at ./src/dsp.rs:9:5\n",
                "    my_synth::Synth::process\n        at ./src/lib.rs:212:23\n"
            ]
        );
    }
}
