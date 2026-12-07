//! Recording from the audio thread to disk.

use crate::wav::{SampleFormat, WavWriter};
use crate::{IoError, Result};
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// What and where to record.
#[derive(Debug, Clone, PartialEq)]
pub struct RecorderConfig {
    pub path: PathBuf,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormat,
    /// Ring buffer size. The disk thread must keep up within this window.
    pub buffer_seconds: f32,
}

impl RecorderConfig {
    pub fn new(path: impl Into<PathBuf>, sample_rate: u32, channels: u16) -> Self {
        Self {
            path: path.into(),
            sample_rate,
            channels,
            format: SampleFormat::Float32,
            buffer_seconds: 2.0,
        }
    }
}

/// The audio-thread side of a recording. Real-time safe: it only copies into
/// a lock-free ring buffer.
#[derive(Debug)]
pub struct RecordInput {
    ring: rtrb::Producer<f32>,
    channels: usize,
    dropped: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
}

impl RecordInput {
    /// Appends one block of planar audio. Missing channels are written as
    /// silence. If the ring is full the block is dropped and counted (the
    /// file stays aligned because whole frames are kept or dropped).
    pub fn push(&mut self, channels: &[&[f32]]) {
        if self.stopping.load(Ordering::Relaxed) {
            return;
        }
        let frames = channels.iter().map(|c| c.len()).max().unwrap_or(0);
        let needed = frames * self.channels;
        let Ok(mut chunk) = self.ring.write_chunk_uninit(needed) else {
            self.dropped.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        };
        let (a, b) = chunk.as_mut_slices();
        let mut i = 0;
        for frame in 0..frames {
            for c in 0..self.channels {
                let s = channels
                    .get(c)
                    .and_then(|ch| ch.get(frame))
                    .copied()
                    .unwrap_or(0.0);
                let slot = if i < a.len() {
                    &mut a[i]
                } else {
                    &mut b[i - a.len()]
                };
                slot.write(s);
                i += 1;
            }
        }
        // SAFETY of the read side: every slot was just initialized above.
        unsafe_commit(chunk, needed);
    }
}

#[allow(unsafe_code)]
fn unsafe_commit(chunk: rtrb::chunks::WriteChunkUninit<'_, f32>, n: usize) {
    // SAFETY: the caller wrote all `n` slots.
    unsafe { chunk.commit(n) };
}

/// The main-thread side of a recording.
#[derive(Debug)]
pub struct Recording {
    thread: Option<JoinHandle<Result<u64>>>,
    stopping: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    path: PathBuf,
}

/// The result of a finished recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingSummary {
    pub path: PathBuf,
    pub frames: u64,
    /// Frames lost because the disk couldn't keep up. Should be 0.
    pub dropped_frames: u64,
}

/// Opens the file and starts the disk thread.
pub fn start_recording(config: RecorderConfig) -> Result<(RecordInput, Recording)> {
    let channels = config.channels.max(1);
    let file = BufWriter::with_capacity(1 << 16, File::create(&config.path)?);
    let mut writer = WavWriter::new(file, config.sample_rate, channels, config.format)?;
    let capacity = ((config.sample_rate as f32 * config.buffer_seconds.max(0.1)) as usize)
        .max(1024)
        * channels as usize;
    let (tx, mut rx) = rtrb::RingBuffer::<f32>::new(capacity);
    let stopping = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicU64::new(0));
    let stop = stopping.clone();
    let ch = channels as usize;

    let thread = std::thread::Builder::new()
        .name("ichos-recorder".into())
        .spawn(move || -> Result<u64> {
            let mut frames = 0u64;
            let mut scratch = Vec::with_capacity(capacity);
            loop {
                let finishing = stop.load(Ordering::Acquire);
                let available = rx.slots() - rx.slots() % ch;
                if available > 0 {
                    let chunk = rx
                        .read_chunk(available)
                        .map_err(|e| IoError::Malformed(e.to_string()))?;
                    let (a, b) = chunk.as_slices();
                    scratch.clear();
                    scratch.extend_from_slice(a);
                    scratch.extend_from_slice(b);
                    chunk.commit_all();
                    writer.write_interleaved(&scratch)?;
                    frames += (available / ch) as u64;
                } else if finishing {
                    writer.finish()?;
                    return Ok(frames);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        })?;

    Ok((
        RecordInput {
            ring: tx,
            channels: ch,
            dropped: dropped.clone(),
            stopping: stopping.clone(),
        },
        Recording {
            thread: Some(thread),
            stopping,
            dropped,
            path: config.path,
        },
    ))
}

impl Recording {
    /// Frames lost so far because the disk thread fell behind.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Stops recording, writes what's buffered and finalizes the file.
    pub fn stop(mut self) -> Result<RecordingSummary> {
        self.stopping.store(true, Ordering::Release);
        let frames = match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result?,
            _ => return Err(IoError::Malformed("recorder thread panicked".into())),
        };
        Ok(RecordingSummary {
            path: self.path.clone(),
            frames,
            dropped_frames: self.dropped_frames(),
        })
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        // Finalize even if the caller forgot to call stop().
        self.stopping.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_file;

    #[test]
    fn records_what_it_receives() {
        let path = std::env::temp_dir().join(format!("ichos-rec-{}.wav", std::process::id()));
        let (mut input, recording) =
            start_recording(RecorderConfig::new(&path, 48_000, 2)).unwrap();
        let left: Vec<f32> = (0..256).map(|i| i as f32 / 256.0).collect();
        let right = vec![-0.5f32; 256];
        let audio_thread = std::thread::spawn(move || {
            for _ in 0..100 {
                input.push(&[&left, &right]);
            }
            input.push(&[&left[..10]]); // missing right channel → silence
        });
        audio_thread.join().unwrap();
        let summary = recording.stop().unwrap();
        assert_eq!(summary.frames, 25_610);
        assert_eq!(summary.dropped_frames, 0);

        let data = read_file(&path).unwrap();
        assert_eq!(data.frames(), 25_610);
        assert_eq!(data.channels[0][255], 255.0 / 256.0);
        assert_eq!(data.channels[1][256], -0.5);
        assert_eq!(data.channels[1][25_605], 0.0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn overflow_drops_whole_blocks() {
        let path = std::env::temp_dir().join(format!("ichos-rec-ovf-{}.wav", std::process::id()));
        let mut config = RecorderConfig::new(&path, 1000, 1);
        config.buffer_seconds = 0.1; // minimum 1024 samples
        let (mut input, recording) = start_recording(config).unwrap();
        let block = vec![0.1f32; 4096]; // bigger than the ring: always dropped
        input.push(&[&block]);
        assert_eq!(recording.dropped_frames(), 4096);
        let summary = recording.stop().unwrap();
        assert_eq!(summary.frames, 0);
        let _ = std::fs::remove_file(path);
    }
}
