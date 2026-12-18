//! Loading files (or building anything slow) off the audio thread.
//!
//! [`loader`] makes a pair:
//!
//! * a [`Loader`], used from the GUI or main thread (an editor's "Load"
//!   button, [`crate::PluginState::load`], [`crate::Plugin::prepare`]): it
//!   runs jobs on its own worker thread and reports their [`LoadStatus`];
//! * a [`LoadReceiver`], kept by the audio thread: it picks up finished results
//!   without blocking or allocating, and hands replaced ones back so they're
//!   freed on the worker thread, not the audio thread.
//!
//! The newest request wins: a job asked for while another is queued replaces
//! it, and a result that's superseded (or replaced by a newer one before the
//! audio thread took it) is dropped unseen, on the worker thread.
//!
//! ```
//! use ichos_core::loader;
//! use std::sync::Arc;
//!
//! // in the plugin's Default: the loader goes to the editor, the receiver stays
//! let (loader, mut receiver) = loader::<Vec<f32>>();
//! let loader = Arc::new(loader);
//! let mut sample = vec![0.0f32; 16];
//!
//! // GUI thread: read and decode off the audio thread
//! loader.load("kick.wav", || Ok(vec![1.0; 48_000]));
//!
//! // audio thread, at the top of `process`: real-time safe
//! # while !receiver.update(&mut sample) { std::thread::yield_now(); }
//! receiver.update(&mut sample); // swaps in the new sample; the old one is freed elsewhere
//! # assert_eq!(sample.len(), 48_000);
//! ```

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Replaced values waiting to be freed.
const RETIRED_SLOTS: usize = 64;
/// How often the worker wakes to free retired values when idle.
const POLL: Duration = Duration::from_millis(20);

type Work<T> = Box<dyn FnOnce() -> Result<T, String> + Send>;

struct Job<T> {
    id: u64,
    label: String,
    work: Work<T>,
}

/// Where the latest load request is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadStatus {
    /// Nothing asked for yet.
    Idle,
    /// Running (or queued) on the worker thread.
    Loading(String),
    /// Done and waiting for the audio thread to pick it up.
    Ready(String),
    /// The audio thread has it.
    Loaded(String),
    /// The job returned an error (or panicked).
    Failed { label: String, error: String },
}

impl LoadStatus {
    /// The label of the request it describes.
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Loading(l) | Self::Ready(l) | Self::Loaded(l) | Self::Failed { label: l, .. } => {
                Some(l)
            }
        }
    }
}

/// The newest finished result, waiting for the audio thread.
type Mailbox<T> = Mutex<Option<(u64, T)>>;

#[derive(Debug)]
struct Shared {
    /// The newest request's id.
    latest: AtomicU64,
    /// The newest id the audio thread has taken.
    taken: AtomicU64,
    /// (id, status) of the newest request.
    status: Mutex<(u64, LoadStatus)>,
}

impl Shared {
    fn set(&self, id: u64, status: LoadStatus) {
        crate::audio_thread::check("locked a loader's status");
        let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if id >= s.0 {
            *s = (id, status);
        }
    }
}

/// Starts a worker thread for loading values of type `T`. Allocates and
/// spawns: call off the audio thread (in `Default` or `prepare`).
pub fn loader<T: Send + 'static>() -> (Loader<T>, LoadReceiver<T>) {
    let (jobs, job_rx) = mpsc::channel::<Job<T>>();
    let mailbox: Arc<Mailbox<T>> = Arc::new(Mutex::new(None));
    // Some platforms (macOS) allocate a std mutex the first time it's locked.
    // Lock it once here so that happens now and not in the audio thread's
    // first `try_recv`, which usually comes before any load has finished.
    drop(mailbox.lock());
    let (retired_tx, mut retired_rx) = rtrb::RingBuffer::<T>::new(RETIRED_SLOTS);
    let shared = Arc::new(Shared {
        latest: AtomicU64::new(0),
        taken: AtomicU64::new(0),
        status: Mutex::new((0, LoadStatus::Idle)),
    });
    let worker = shared.clone();
    let ready = mailbox.clone();
    let thread = std::thread::Builder::new()
        .name("ichos-loader".into())
        .spawn(move || {
            let mut free_retired = move || while retired_rx.pop().is_ok() {};
            loop {
                let job = match job_rx.recv_timeout(POLL) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => {
                        free_retired();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                free_retired();
                // only the newest queued request matters
                let mut job = job;
                while let Ok(newer) = job_rx.try_recv() {
                    job = newer;
                }
                let Job { id, label, work } = job;
                let result = catch_unwind(AssertUnwindSafe(work))
                    .unwrap_or_else(|_| Err("the loader panicked".to_string()));
                match result {
                    // superseded while it ran: drop it here
                    Ok(_) if worker.latest.load(Ordering::Acquire) != id => {}
                    Ok(value) => {
                        // replaces (and frees, here) a result the audio thread hasn't taken
                        let stale = ready
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .replace((id, value));
                        drop(stale);
                        worker.set(id, LoadStatus::Ready(label));
                    }
                    Err(error) => worker.set(id, LoadStatus::Failed { label, error }),
                }
            }
            free_retired();
        })
        .expect("couldn't start the loader thread");
    (
        Loader {
            jobs: Some(jobs),
            shared: shared.clone(),
            thread: Some(thread),
        },
        LoadReceiver {
            ready: mailbox,
            retired: retired_tx,
            shared,
        },
    )
}

/// Requests loads and reports their progress. Main/GUI thread side; share it
/// with an `Arc`. Dropping it waits for a running job to finish, so the worker
/// thread never outlives the plugin's code.
pub struct Loader<T> {
    jobs: Option<mpsc::Sender<Job<T>>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl<T> std::fmt::Debug for Loader<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loader")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> Loader<T> {
    /// Runs `work` on the worker thread; its result goes to the
    /// [`LoadReceiver`]. `label` (a file name, say) is for [`status`](Self::status).
    /// Replaces any request still waiting. Returns the request's id.
    pub fn load(
        &self,
        label: impl Into<String>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> u64 {
        let label = label.into();
        let id = self.shared.latest.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.set(id, LoadStatus::Loading(label.clone()));
        if let Some(jobs) = &self.jobs {
            if jobs
                .send(Job {
                    id,
                    label: label.clone(),
                    work: Box::new(work),
                })
                .is_err()
            {
                self.shared.set(
                    id,
                    LoadStatus::Failed {
                        label,
                        error: "the loader has stopped".into(),
                    },
                );
            }
        }
        id
    }
}

impl<T> Loader<T> {
    /// The newest request's progress.
    pub fn status(&self) -> LoadStatus {
        crate::audio_thread::check("read a loader's status");
        let (id, status) = self
            .shared
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match status {
            LoadStatus::Ready(label) if self.shared.taken.load(Ordering::Acquire) >= id => {
                LoadStatus::Loaded(label)
            }
            other => other,
        }
    }

    /// Whether the newest request is still running or waiting for the audio thread.
    pub fn is_busy(&self) -> bool {
        matches!(self.status(), LoadStatus::Loading(_) | LoadStatus::Ready(_))
    }
}

impl<T> Drop for Loader<T> {
    fn drop(&mut self) {
        self.jobs = None; // the worker sees the disconnect once its job is done
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The audio thread's end of a [`loader`]. Every method is real-time safe.
pub struct LoadReceiver<T> {
    ready: Arc<Mailbox<T>>,
    retired: rtrb::Producer<T>,
    shared: Arc<Shared>,
}

impl<T> std::fmt::Debug for LoadReceiver<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadReceiver").finish_non_exhaustive()
    }
}

impl<T> LoadReceiver<T> {
    /// The newest finished result, if there's one the audio thread hasn't
    /// taken. Never blocks: if the worker is putting a result in right now,
    /// this returns `None` and the next call gets it.
    pub fn try_recv(&mut self) -> Option<T> {
        let (id, value) = self.ready.try_lock().ok()?.take()?;
        self.shared.taken.fetch_max(id, Ordering::AcqRel);
        Some(value)
    }

    /// Hands a value back to be dropped on the worker thread. If that queue is
    /// full (more than 64 waiting, which shouldn't happen) it's dropped here.
    pub fn retire(&mut self, old: T) {
        let _ = self.retired.push(old);
    }

    /// If a new value is ready, puts it in `slot` and retires the old one.
    /// Returns whether it did.
    pub fn update(&mut self, slot: &mut T) -> bool {
        match self.try_recv() {
            Some(new) => {
                let old = std::mem::replace(slot, new);
                self.retire(old);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::thread::ThreadId;
    use std::time::Instant;

    fn wait_for<T>(rx: &mut LoadReceiver<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(v) = rx.try_recv() {
                return v;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "nothing arrived");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wait_until(f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn loads_report_their_status() {
        let (loader, mut rx) = loader::<String>();
        assert_eq!(loader.status(), LoadStatus::Idle);
        let gate = Arc::new(AtomicBool::new(false));
        let g = gate.clone();
        loader.load("a.wav", move || {
            while !g.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            Ok("A".into())
        });
        assert_eq!(loader.status(), LoadStatus::Loading("a.wav".into()));
        gate.store(true, Ordering::Release);
        wait_until(|| loader.status() == LoadStatus::Ready("a.wav".into()));
        assert_eq!(wait_for(&mut rx), "A");
        assert_eq!(loader.status(), LoadStatus::Loaded("a.wav".into()));
        assert!(!loader.is_busy());

        loader.load("bad.wav", || Err("not a WAV file".into()));
        wait_until(|| matches!(loader.status(), LoadStatus::Failed { .. }));
        assert_eq!(
            loader.status(),
            LoadStatus::Failed {
                label: "bad.wav".into(),
                error: "not a WAV file".into()
            }
        );

        loader.load("boom", || panic!("decoder bug"));
        wait_until(|| {
            matches!(loader.status(), LoadStatus::Failed { .. })
                && loader.status().label() == Some("boom")
        });
        assert!(rx.try_recv().is_none());
    }

    #[test]
    fn the_newest_request_wins() {
        let (loader, mut rx) = loader::<u32>();
        let gate = Arc::new(AtomicBool::new(false));
        let g = gate.clone();
        loader.load("slow", move || {
            while !g.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            Ok(1)
        });
        // queued behind the slow one: only the last of these runs
        loader.load("second", || Ok(2));
        loader.load("third", || Ok(3));
        gate.store(true, Ordering::Release);
        assert_eq!(wait_for(&mut rx), 3);
        std::thread::sleep(Duration::from_millis(50));
        assert!(rx.try_recv().is_none(), "superseded results never arrive");
    }

    #[test]
    fn retired_values_are_dropped_on_the_worker_thread() {
        struct Tracked(Arc<Mutex<Option<ThreadId>>>);
        impl Drop for Tracked {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = Some(std::thread::current().id());
            }
        }
        let dropped_on = Arc::new(Mutex::new(None));
        let (loader, mut rx) = loader::<Tracked>();
        let mut slot = Tracked(Arc::new(Mutex::new(None)));
        let first_drop = slot.0.clone();
        let d = dropped_on.clone();
        loader.load("new", move || Ok(Tracked(d)));
        wait_until(|| loader.status() == LoadStatus::Ready("new".into()));
        assert!(rx.update(&mut slot));
        assert!(!rx.update(&mut slot));
        wait_until(|| first_drop.lock().unwrap().is_some());
        assert_ne!(
            *first_drop.lock().unwrap(),
            Some(std::thread::current().id())
        );
        drop(rx);
        drop(slot);
        drop(loader); // joins the worker
        let _ = dropped_on;
    }

    #[test]
    fn results_wait_while_the_audio_thread_is_stopped() {
        let (loader, mut rx) = loader::<u32>();
        for i in 0..10 {
            loader.load(format!("{i}"), move || Ok(i));
            std::thread::sleep(Duration::from_millis(2));
        }
        wait_until(|| loader.status() == LoadStatus::Ready("9".into()));
        assert_eq!(
            rx.try_recv(),
            Some(9),
            "older results were replaced by the newest"
        );
        assert_eq!(rx.try_recv(), None);
    }
}
