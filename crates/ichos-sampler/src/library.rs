//! A prepared multi-sample instrument: on disk, an `instrument.json` naming
//! audio files and the keys and velocities each plays; in memory, a
//! [`Library`] ready to play.
//!
//! [`prep::build`](crate::prep::build) writes libraries; [`load`] reads them.

use crate::{KeyMap, Result, SampleData, SamplerError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The library's index file.
pub const MANIFEST: &str = "instrument.json";
/// The manifest format this version reads and writes.
pub const FORMAT: u32 = 1;

/// The contents of `instrument.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// What the library is (for messages; loading doesn't use it).
    #[serde(default)]
    pub name: String,
    /// Overall level, so different libraries play at similar loudness.
    #[serde(default)]
    pub level_db: f32,
    /// Notes.
    pub zones: Vec<ZoneSpec>,
    /// Release (key-up) samples, if the library has them.
    #[serde(default)]
    pub releases: Vec<ZoneSpec>,
}

/// One sample and where on the keyboard it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneSpec {
    /// Relative to the library folder.
    pub file: String,
    /// The pitch recorded, as a (fractional) MIDI note.
    pub root: f32,
    pub lo_key: u8,
    pub hi_key: u8,
    pub lo_vel: u8,
    pub hi_vel: u8,
    #[serde(default)]
    pub gain_db: f32,
    /// How much quieter softer notes play within this zone's velocity
    /// range, 0..=1 (SFZ `amp_veltrack` / 100). Applying it is up to the
    /// instrument.
    #[serde(default)]
    pub veltrack: f32,
    /// Release samples: how fast they fade the longer the key was held,
    /// in dB per second (SFZ `rt_decay`).
    #[serde(default)]
    pub rt_decay: f32,
}

impl ZoneSpec {
    pub fn keys(&self) -> std::ops::RangeInclusive<u8> {
        self.lo_key..=self.hi_key
    }

    pub fn velocities(&self) -> std::ops::RangeInclusive<u8> {
        self.lo_vel..=self.hi_vel
    }
}

impl Manifest {
    /// Reads `dir`'s manifest.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&path).map_err(|e| SamplerError::io(&path, e))?;
        let m: Manifest =
            serde_json::from_str(&text).map_err(|e| SamplerError::format(&path, e.to_string()))?;
        if m.format != FORMAT {
            return Err(SamplerError::format(
                &path,
                format!(
                    "format {}, this version reads {FORMAT}: prepare it again",
                    m.format
                ),
            ));
        }
        if m.zones.is_empty() {
            return Err(SamplerError::format(&path, "no zones"));
        }
        Ok(m)
    }

    /// Writes the manifest into `dir`.
    pub fn write(&self, dir: &Path) -> Result<()> {
        let path = dir.join(MANIFEST);
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| SamplerError::format(&path, e.to_string()))?;
        std::fs::write(&path, text).map_err(|e| SamplerError::io(&path, e))
    }

    /// Whether `dir` holds a library (it may still fail to load).
    pub fn exists(dir: &Path) -> bool {
        dir.join(MANIFEST).is_file()
    }
}

/// A sample placed on the keyboard, ready to play.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    /// Index into [`Library::samples`].
    pub sample: u32,
    pub root: f32,
    /// Linear gain.
    pub gain: f32,
    pub veltrack: f32,
    pub rt_decay: f32,
}

impl Zone {
    /// A zone for `spec` playing sample `sample`.
    pub fn new(spec: &ZoneSpec, sample: u32) -> Self {
        Self {
            sample,
            root: spec.root,
            gain: ichos_dsp::db_to_gain(spec.gain_db),
            veltrack: spec.veltrack.clamp(0.0, 1.0),
            rt_decay: spec.rt_decay.max(0.0),
        }
    }
}

/// An instrument in memory: everything read-only, so the audio thread can
/// play it while other threads share it.
#[derive(Debug, Default)]
pub struct Library {
    pub samples: Vec<SampleData>,
    pub zones: Vec<Zone>,
    /// Which of [`zones`](Self::zones) plays each key and velocity.
    pub map: KeyMap,
    pub releases: Vec<Zone>,
    /// Which of [`releases`](Self::releases) plays each key and velocity.
    pub release_map: KeyMap,
    /// Linear overall level.
    pub level: f32,
}

impl Library {
    pub fn has_releases(&self) -> bool {
        !self.releases.is_empty()
    }

    /// Memory the samples take.
    pub fn bytes(&self) -> usize {
        self.samples.iter().map(SampleData::bytes).sum()
    }
}

/// How far a load has got: share one with a UI to show it.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU32,
    total: AtomicU32,
}

impl Progress {
    /// Files loaded so far.
    pub fn done(&self) -> u32 {
        self.done.load(Ordering::Relaxed)
    }

    /// Files to load, once known.
    pub fn total(&self) -> u32 {
        self.total.load(Ordering::Relaxed)
    }

    /// `0.0..=1.0`.
    pub fn fraction(&self) -> f32 {
        let total = self.total();
        if total == 0 {
            return 0.0;
        }
        (self.done() as f32 / total as f32).min(1.0)
    }

    pub(crate) fn start(&self, total: usize) {
        self.total.store(total as u32, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
    }

    pub(crate) fn step(&self) -> u32 {
        self.done.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// Libraries loaded in this process, while something still holds them.
static LOADED: Mutex<Vec<(PathBuf, Weak<Library>)>> = Mutex::new(Vec::new());

/// The library in `dir`: the copy already in memory if any plugin instance
/// in this process holds one, else read from disk with [`read`].
///
/// Reads files and allocates: call it on a loader thread
/// ([`ichos_core::loader()`]), never in `process`.
pub fn load(dir: &Path, progress: &Progress) -> Result<Arc<Library>> {
    ichos_core::audio_thread::check("loaded a sample library");
    let key = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let shared = {
        let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        loaded.retain(|(_, w)| w.strong_count() > 0);
        loaded
            .iter()
            .find(|(p, _)| *p == key)
            .and_then(|(_, w)| w.upgrade())
    };
    if let Some(lib) = shared {
        progress.start(1);
        progress.step();
        return Ok(lib);
    }
    let lib = Arc::new(read(dir, progress)?);
    LOADED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((key, Arc::downgrade(&lib)));
    Ok(lib)
}

/// Reads the library in `dir`, decoding its files on up to 8 threads. Each
/// file is read once however many zones play it. Prefer [`load`], which
/// shares libraries between plugin instances.
pub fn read(dir: &Path, progress: &Progress) -> Result<Library> {
    let manifest = Manifest::read(dir)?;
    let mut files: Vec<&str> = manifest
        .zones
        .iter()
        .chain(&manifest.releases)
        .map(|z| z.file.as_str())
        .collect();
    files.sort_unstable();
    files.dedup();
    progress.start(files.len());

    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8);
    let next = AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<Result<SampleData>>>> =
        Mutex::new((0..files.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..threads.min(files.len().max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    let path = dir.join(file);
                    let sample = ichos_io::read_file(&path)
                        .map(|a| SampleData::from_audio(&a))
                        .map_err(|e| SamplerError::audio(&path, e));
                    slots.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(sample);
                    progress.step();
                }
            });
        }
    });
    let mut samples = Vec::with_capacity(files.len());
    for slot in slots.into_inner().unwrap_or_else(|e| e.into_inner()) {
        let missing = || SamplerError::format(dir, "a sample wasn't loaded");
        samples.push(slot.ok_or_else(missing)??);
    }
    let place = |specs: &[ZoneSpec]| -> Vec<Zone> {
        specs
            .iter()
            .map(|z| {
                let index = files.binary_search(&z.file.as_str()).unwrap_or(0);
                Zone::new(z, index as u32)
            })
            .collect()
    };
    let map = |specs: &[ZoneSpec]| KeyMap::new(specs.iter().map(|z| (z.keys(), z.velocities())));
    Ok(Library {
        zones: place(&manifest.zones),
        map: map(&manifest.zones),
        releases: place(&manifest.releases),
        release_map: map(&manifest.releases),
        samples,
        level: ichos_dsp::db_to_gain(manifest.level_db),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_io::{AudioData, FileFormat, write_file};

    fn spec(file: &str, keys: (u8, u8), vels: (u8, u8)) -> ZoneSpec {
        ZoneSpec {
            file: file.into(),
            root: keys.0 as f32,
            lo_key: keys.0,
            hi_key: keys.1,
            lo_vel: vels.0,
            hi_vel: vels.1,
            gain_db: -6.0,
            veltrack: 2.0,
            rt_decay: 0.0,
        }
    }

    #[test]
    fn writes_reads_and_shares() {
        let dir = std::env::temp_dir().join(format!("ichos-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, level) in [("soft.flac", 0.1), ("loud.flac", 0.8)] {
            let audio = AudioData {
                sample_rate: 48_000,
                channels: vec![vec![level; 4_100]],
            };
            write_file(dir.join(name), &audio, FileFormat::Flac { bits: 24 }).unwrap();
        }
        let manifest = Manifest {
            format: FORMAT,
            name: "test".into(),
            level_db: -6.0,
            // both zones play the soft file: it's read once
            zones: vec![
                spec("soft.flac", (60, 64), (1, 64)),
                spec("loud.flac", (60, 64), (65, 127)),
                spec("soft.flac", (65, 65), (1, 127)),
            ],
            releases: vec![],
        };
        manifest.write(&dir).unwrap();
        assert!(Manifest::exists(&dir));
        assert_eq!(Manifest::read(&dir).unwrap(), manifest);

        let progress = Progress::default();
        let a = load(&dir, &progress).unwrap();
        assert_eq!(a.samples.len(), 2);
        assert_eq!((progress.done(), progress.fraction()), (2, 1.0));
        let loud = a.map.get(62, 100).unwrap();
        let s = &a.samples[a.zones[loud].sample as usize];
        assert_eq!((s.frames(), s.sample_rate()), (4_100, 48_000.0));
        assert!((s.frame(100.0).0 - 0.8).abs() < 1e-3);
        assert!((a.zones[loud].gain - 0.501).abs() < 1e-3);
        assert_eq!(a.zones[loud].veltrack, 1.0, "clamped");
        assert!(!a.has_releases());

        let b = load(&dir.join("."), &Progress::default()).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "a second instance shares it");
        drop((a, b));
        let c = load(&dir, &Progress::default()).unwrap();
        assert_eq!(c.zones.len(), 3, "read again once nobody held it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_bad_libraries() {
        let dir = std::env::temp_dir().join(format!("ichos-lib-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(Manifest::read(&dir), Err(SamplerError::Io { .. })));
        std::fs::write(dir.join(MANIFEST), r#"{"format": 9, "zones": []}"#).unwrap();
        assert!(
            Manifest::read(&dir)
                .unwrap_err()
                .to_string()
                .contains("format 9")
        );
        let m = Manifest {
            format: FORMAT,
            zones: vec![spec("gone.flac", (60, 60), (1, 127))],
            ..Manifest::default()
        };
        m.write(&dir).unwrap();
        assert!(matches!(
            read(&dir, &Progress::default()),
            Err(SamplerError::Audio { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
