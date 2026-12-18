//! The audio thread's side of a loader never allocates or frees memory.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_core::{LoadStatus, loader};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

struct Counting;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    if TRACKING.with(Cell::get) {
        CALLS.with(|c| c.set(c.get() + 1));
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn receiving_and_retiring_do_not_allocate_or_free() {
    let (loader, mut rx) = loader::<Vec<f32>>();
    let mut sample = vec![0.0f32; 1000];
    for round in 0..5 {
        let label = format!("take {round}");
        loader.load(label.clone(), move || Ok(vec![round as f32; 48_000]));
        let start = Instant::now();
        while loader.status() != LoadStatus::Ready(label.clone()) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        // the "audio thread": swap in the new buffer, hand the old one back
        TRACKING.with(|t| t.set(true));
        let swapped = rx.update(&mut sample);
        let again = rx.update(&mut sample);
        TRACKING.with(|t| t.set(false));
        assert!(swapped && !again);
        assert_eq!(sample[0], round as f32);
    }
    assert_eq!(
        CALLS.with(Cell::get),
        0,
        "the audio thread allocated or freed"
    );
}

/// Polling before anything has loaded is what plugins do from their first
/// block: that must not allocate either (a lazily boxed mutex would).
#[test]
fn polling_a_fresh_loader_does_not_allocate() {
    let (_loader, mut rx) = loader::<Vec<f32>>();
    let mut sample = vec![0.0f32; 16];
    TRACKING.with(|t| t.set(true));
    let got = rx.try_recv().is_some();
    let swapped = rx.update(&mut sample);
    TRACKING.with(|t| t.set(false));
    assert!(!got && !swapped);
    assert_eq!(CALLS.with(Cell::get), 0, "polling a fresh loader allocated");
}
