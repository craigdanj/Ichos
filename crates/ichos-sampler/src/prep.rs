//! Turning source recordings into a [`library`](crate::library): trimming
//! silence and inaudible tails, thinning velocity layers, applying fixed
//! filters and matching levels, then writing 24-bit FLAC files and an
//! `instrument.json`.
//!
//! This is slow, file-heavy work for a build tool or a first-run step, not
//! for a plugin's audio or loader thread.

use crate::library::{FORMAT, Manifest, ZoneSpec};
use crate::{Result, SamplerError, sfz};
use ichos_io::{AudioData, FileFormat};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A zone before its audio is converted: a source file and where it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceZone {
    /// Any file [`ichos_io::read_file`] reads: WAV, AIFF or FLAC.
    pub path: PathBuf,
    /// Frames to skip at the start.
    pub offset: u64,
    /// Find the attack and drop the silence before it (for unedited
    /// recordings).
    pub trim_onset: bool,
    pub lo_key: u8,
    pub hi_key: u8,
    /// The pitch recorded, as a (fractional) MIDI note.
    pub root: f32,
    pub lo_vel: u8,
    pub hi_vel: u8,
    pub gain_db: f32,
    pub veltrack: f32,
    pub rt_decay: f32,
    /// A release (key-up) sample.
    pub release: bool,
    /// Low-pass the sample at this frequency (SFZ `cutoff`).
    pub cutoff: Option<f32>,
}

impl Default for SourceZone {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            offset: 0,
            trim_onset: false,
            lo_key: 0,
            hi_key: 127,
            root: 60.0,
            lo_vel: 1,
            hi_vel: 127,
            gain_db: 0.0,
            veltrack: 1.0,
            rt_decay: 0.0,
            release: false,
            cutoff: None,
        }
    }
}

impl From<sfz::Region> for SourceZone {
    fn from(r: sfz::Region) -> Self {
        Self {
            path: r.sample,
            offset: r.offset,
            trim_onset: false,
            lo_key: r.lo_key,
            hi_key: r.hi_key,
            root: r.root,
            lo_vel: r.lo_vel,
            hi_vel: r.hi_vel,
            gain_db: r.gain_db,
            veltrack: r.veltrack,
            rt_decay: r.rt_decay,
            release: r.release,
            cutoff: r.cutoff,
        }
    }
}

/// Keeps at most `max` velocity layers for each key range, evenly spread
/// (always keeping the loudest), and stretches the kept ones so they cover
/// velocities 1..=127 without gaps. Release zones are left alone.
pub fn reduce_layers(zones: Vec<SourceZone>, max: usize) -> Vec<SourceZone> {
    let max = max.max(1);
    let (releases, notes): (Vec<_>, Vec<_>) = zones.into_iter().partition(|z| z.release);
    let mut groups: Vec<((u8, u8), Vec<SourceZone>)> = Vec::new();
    for z in notes {
        match groups.iter_mut().find(|(k, _)| *k == (z.lo_key, z.hi_key)) {
            Some((_, g)) => g.push(z),
            None => groups.push(((z.lo_key, z.hi_key), vec![z])),
        }
    }
    let mut out = Vec::new();
    for (_, mut g) in groups {
        g.sort_by_key(|z| (z.hi_vel, z.lo_vel));
        if g.len() > max {
            let n = g.len();
            let keep: Vec<usize> = if max == 1 {
                vec![n - 1]
            } else {
                (0..max)
                    .map(|k| (k * (n - 1) + (max - 1) / 2) / (max - 1))
                    .collect()
            };
            g = g
                .into_iter()
                .enumerate()
                .filter(|(i, _)| keep.contains(i))
                .map(|(_, z)| z)
                .collect();
        }
        // contiguous ranges: each layer starts above the previous one
        let mut lo = 1u8;
        let last = g.len() - 1;
        for (i, mut z) in g.into_iter().enumerate() {
            z.lo_vel = lo;
            if i == last {
                z.hi_vel = 127;
            }
            lo = z.hi_vel.saturating_add(1).min(127);
            out.push(z);
        }
    }
    out.extend(releases);
    out
}

/// How [`trim`] cuts a recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimSettings {
    /// Frames to skip at the start.
    pub offset: u64,
    /// Drop the silence before the attack: the first sample above −30 dB of
    /// the peak, less 3 ms.
    pub find_onset: bool,
    /// Keep at most this long, in seconds.
    pub max_seconds: f32,
    /// The tail is cut where it falls this far below the peak, or into the
    /// recording's own noise (measured at its very end) if that's higher.
    pub tail_floor_db: f32,
    /// The cut fades out over this long (at most a quarter of what's kept).
    pub fade_seconds: f32,
}

impl Default for TrimSettings {
    fn default() -> Self {
        Self {
            offset: 0,
            find_onset: false,
            max_seconds: 60.0,
            tail_floor_db: -72.0,
            fade_seconds: 0.3,
        }
    }
}

/// Trims a note's silence, inaudible tail and anything too long, fading the
/// end with a raised cosine. A silent recording becomes one silent frame.
pub fn trim(audio: &AudioData, settings: &TrimSettings) -> AudioData {
    let frames = audio.frames();
    let rate = audio.sample_rate.max(1) as f32;
    let abs_at = |i: usize| {
        audio
            .channels
            .iter()
            .map(|c| c.get(i).map_or(0.0, |s| s.abs()))
            .fold(0.0f32, f32::max)
    };
    let mut start = (settings.offset as usize).min(frames);
    let peak = (start..frames).map(abs_at).fold(0.0f32, f32::max);
    if peak.is_nan() || peak <= 0.0 {
        return AudioData {
            sample_rate: audio.sample_rate,
            channels: audio.channels.iter().map(|_| vec![0.0; 1]).collect(),
        };
    }
    if settings.find_onset
        && let Some(i) = (start..frames).find(|&i| abs_at(i) > peak * 0.03)
    {
        start = i.saturating_sub((0.003 * rate) as usize).max(start);
    }
    // the tail ends where the note sinks into the noise or the floor
    let win = ((0.05 * rate) as usize).max(1);
    let rms = |from: usize, to: usize| {
        let n = (to - from).max(1) as f32;
        let sum: f32 = (from..to)
            .map(|i| {
                audio
                    .channels
                    .iter()
                    .map(|c| c.get(i).map_or(0.0, |s| s * s))
                    .sum::<f32>()
            })
            .sum();
        (sum / (n * audio.channels.len().max(1) as f32)).sqrt()
    };
    let noise = if frames - start > 20 * win {
        rms(frames - 8 * win, frames)
    } else {
        0.0
    };
    let floor = (peak * ichos_dsp::db_to_gain(settings.tail_floor_db))
        .max(noise * 2.0)
        .max(1e-5);
    let mut last = start;
    let mut w = frames;
    while w > start + win {
        if rms(w - win, w) > floor {
            last = w;
            break;
        }
        w -= win;
    }
    let max = (settings.max_seconds.max(0.0) * rate) as usize;
    let end = (last + win)
        .min(frames)
        .min(start.saturating_add(max.max(1)))
        .max(start + 1)
        .min(frames.max(start + 1));
    let len = end - start;
    let fade = ((settings.fade_seconds.max(0.0) * rate) as usize)
        .min(len / 4)
        .max(1);
    let channels = audio
        .channels
        .iter()
        .map(|c| {
            let mut v: Vec<f32> = (start..end)
                .map(|i| c.get(i).copied().unwrap_or(0.0))
                .collect();
            for (k, s) in v[len - fade..].iter_mut().enumerate() {
                let t = (k + 1) as f32 / fade as f32;
                *s *= 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
            }
            v
        })
        .collect();
    AudioData {
        sample_rate: audio.sample_rate,
        channels,
    }
}

/// A 12 dB/octave low-pass at `hz` (SFZ's default filter), in place.
/// Frequencies near Nyquist or above leave the audio alone.
pub fn low_pass(audio: &mut AudioData, hz: f32) {
    let sr = audio.sample_rate as f64;
    if hz.is_nan() || hz <= 0.0 || hz as f64 >= sr * 0.45 {
        return;
    }
    for c in &mut audio.channels {
        let mut f = ichos_dsp::EqBand::new();
        f.set(ichos_dsp::EqShape::LowPass, hz, 0.707, 0.0, sr);
        f.process_block(c);
    }
}

/// The highest absolute sample in the first `seconds` of `audio`.
pub fn peak(audio: &AudioData, seconds: f32) -> f32 {
    let n = ((audio.sample_rate as f32 * seconds.max(0.0)) as usize).min(audio.frames());
    audio
        .channels
        .iter()
        .flat_map(|c| &c[..n.min(c.len())])
        .fold(0.0f32, |m, s| m.max(s.abs()))
}

/// How [`build`] prepares a library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuildSettings {
    /// At most this many velocity layers per key range ([`reduce_layers`]).
    pub max_layers: usize,
    /// The longest note kept at A0 (key 21), in seconds.
    pub max_seconds: f32,
    /// The longest note kept at C8 (key 108); keys between are interpolated.
    /// Higher notes die away sooner, so they need less.
    pub max_seconds_top: f32,
    /// The longest release sample kept.
    pub release_seconds: f32,
    /// How the tails are found: see [`TrimSettings`].
    pub tail_floor_db: f32,
    pub fade_seconds: f32,
    /// The library's level is set so its loudest zone nearest this key peaks
    /// at [`target_peak_db`](Self::target_peak_db) in its first second, so
    /// libraries match each other.
    pub reference_key: u8,
    pub target_peak_db: f32,
    /// Threads converting files: 0 for one per core (at most 12).
    pub threads: usize,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self {
            max_layers: 8,
            max_seconds: 24.0,
            max_seconds_top: 6.0,
            release_seconds: 10.0,
            tail_floor_db: -72.0,
            fade_seconds: 0.3,
            reference_key: 60,
            target_peak_db: -8.0,
            threads: 0,
        }
    }
}

impl BuildSettings {
    /// The longest a zone recorded at `root` is kept.
    pub fn max_len(&self, root: f32) -> f32 {
        let t = ((root - 21.0) / 87.0).clamp(0.0, 1.0);
        self.max_seconds + (self.max_seconds_top - self.max_seconds) * t
    }
}

/// What [`build`] produced.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct BuildReport {
    pub zones: usize,
    pub releases: usize,
    /// Audio files written.
    pub files: usize,
    /// The most velocity layers any key range has.
    pub layers: usize,
    /// Memory the library takes when loaded.
    pub bytes: usize,
    /// Total length of the audio written.
    pub seconds: f64,
    pub level_db: f32,
}

/// One file to convert.
struct Job {
    path: PathBuf,
    trim: TrimSettings,
    cutoff: Option<f32>,
    /// Output, relative to the library's folder.
    name: String,
}

/// A written file: frames, sample rate, peak in its first second.
type Written = (usize, u32, f32);

fn safe_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    stem.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Converts `zones` into a library named `name` in `out`: thins their
/// layers, trims and filters each source file once (on several threads),
/// writes them as 24-bit FLAC under `samples/`, sets the level and writes
/// the manifest. `out` is replaced only once everything has succeeded.
///
/// `progress(done, total)` is called after each file, from worker threads.
pub fn build(
    name: &str,
    zones: Vec<SourceZone>,
    out: &Path,
    settings: &BuildSettings,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<BuildReport> {
    let zones = reduce_layers(zones, settings.max_layers);
    if zones.iter().all(|z| z.release) {
        return Err(SamplerError::format(out, "no notes to prepare"));
    }
    let missing: Vec<_> = zones.iter().filter(|z| !z.path.is_file()).collect();
    if let Some(z) = missing.first() {
        return Err(SamplerError::format(
            &z.path,
            format!("missing ({} source files are)", missing.len()),
        ));
    }

    // one output file per distinct (source, offset, filter)
    let mut jobs: Vec<Job> = Vec::new();
    let mut job_of: HashMap<(PathBuf, u64, Option<u32>), usize> = HashMap::new();
    let mut zone_job = Vec::with_capacity(zones.len());
    for z in &zones {
        let max = if z.release {
            settings.release_seconds
        } else {
            settings.max_len(z.root)
        };
        let key = (z.path.clone(), z.offset, z.cutoff.map(f32::to_bits));
        let j = *job_of.entry(key).or_insert_with(|| {
            jobs.push(Job {
                path: z.path.clone(),
                trim: TrimSettings {
                    offset: z.offset,
                    find_onset: z.trim_onset,
                    max_seconds: max,
                    tail_floor_db: settings.tail_floor_db,
                    fade_seconds: settings.fade_seconds,
                },
                cutoff: z.cutoff,
                name: format!("samples/{:04}-{}.flac", jobs.len(), safe_name(&z.path)),
            });
            jobs.len() - 1
        });
        // a file several zones share keeps the longest length asked of it
        let t = &mut jobs[j].trim;
        t.max_seconds = t.max_seconds.max(max);
        t.find_onset |= z.trim_onset;
        zone_job.push(j);
    }

    let tmp = out.with_extension("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("samples")).map_err(|e| SamplerError::io(&tmp, e))?;

    let results: Mutex<Vec<Option<Result<Written>>>> =
        Mutex::new((0..jobs.len()).map(|_| None).collect());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let threads = match settings.threads {
        0 => std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(12),
        n => n,
    }
    .clamp(1, jobs.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    let target = tmp.join(&job.name);
                    let r = ichos_io::read_file(&job.path)
                        .map_err(|e| SamplerError::audio(&job.path, e))
                        .and_then(|a| {
                            let mut a = trim(&a, &job.trim);
                            if let Some(hz) = job.cutoff {
                                low_pass(&mut a, hz);
                            }
                            ichos_io::write_file(&target, &a, FileFormat::Flac { bits: 24 })
                                .map_err(|e| SamplerError::audio(&target, e))?;
                            Ok((a.frames(), a.sample_rate, peak(&a, 1.0)))
                        });
                    results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                    progress(done.fetch_add(1, Ordering::Relaxed) + 1, jobs.len());
                }
            });
        }
    });
    let mut info = Vec::with_capacity(jobs.len());
    for r in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
        info.push(r.ok_or_else(|| SamplerError::format(out, "a file wasn't converted"))??);
    }

    let spec = |z: &SourceZone, j: usize| ZoneSpec {
        file: jobs[j].name.clone(),
        root: z.root,
        lo_key: z.lo_key,
        hi_key: z.hi_key,
        lo_vel: z.lo_vel,
        hi_vel: z.hi_vel,
        gain_db: z.gain_db,
        veltrack: z.veltrack,
        rt_decay: z.rt_decay,
    };
    let mut manifest = Manifest {
        format: FORMAT,
        name: name.to_string(),
        ..Manifest::default()
    };
    for (z, &j) in zones.iter().zip(&zone_job) {
        if z.release {
            manifest.releases.push(spec(z, j));
        } else {
            manifest.zones.push(spec(z, j));
        }
    }

    // level: the loudest zone nearest the reference key
    let reference = settings.reference_key;
    let probe = zones
        .iter()
        .zip(&zone_job)
        .filter(|(z, _)| !z.release)
        .min_by_key(|(z, _)| {
            let dist = if (z.lo_key..=z.hi_key).contains(&reference) {
                0
            } else {
                z.lo_key
                    .abs_diff(reference)
                    .min(z.hi_key.abs_diff(reference))
            };
            (dist, 255 - z.hi_vel)
        });
    if let Some((z, &j)) = probe {
        let peak_db = ichos_dsp::gain_to_db(info[j].2.max(1e-6)) + z.gain_db;
        manifest.level_db = settings.target_peak_db - peak_db;
    }
    manifest.write(&tmp)?;

    if out.exists() {
        std::fs::remove_dir_all(out).map_err(|e| SamplerError::io(out, e))?;
    }
    std::fs::rename(&tmp, out).map_err(|e| SamplerError::io(out, e))?;

    let mut ranges: Vec<(u8, u8)> = manifest
        .zones
        .iter()
        .map(|z| (z.lo_key, z.hi_key))
        .collect();
    ranges.sort_unstable();
    ranges.dedup();
    let per_range = |k: &(u8, u8)| {
        manifest
            .zones
            .iter()
            .filter(|z| (z.lo_key, z.hi_key) == *k)
            .count()
    };
    let frames: usize = info.iter().map(|i| i.0).sum();
    Ok(BuildReport {
        zones: manifest.zones.len(),
        releases: manifest.releases.len(),
        files: jobs.len(),
        layers: ranges.iter().map(per_range).max().unwrap_or(0),
        // 16-bit stereo, as library::load holds it
        bytes: frames * 4,
        seconds: info.iter().map(|i| i.0 as f64 / i.1.max(1) as f64).sum(),
        level_db: manifest.level_db,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(lo_vel: u8, hi_vel: u8) -> SourceZone {
        SourceZone {
            path: PathBuf::from(format!("{hi_vel}")),
            lo_key: 60,
            hi_key: 62,
            root: 61.0,
            lo_vel,
            hi_vel,
            ..SourceZone::default()
        }
    }

    #[test]
    fn layers_are_thinned_evenly_and_stay_contiguous() {
        let zones: Vec<_> = (0..16).map(|i| z(i * 8 + 1, i * 8 + 8)).collect();
        let r = reduce_layers(zones, 8);
        assert_eq!(r.len(), 8);
        assert_eq!(r[0].lo_vel, 1);
        assert_eq!(r.last().unwrap().hi_vel, 127);
        assert_eq!(
            r.last().unwrap().path,
            PathBuf::from("128"),
            "keeps the loudest"
        );
        for w in r.windows(2) {
            assert_eq!(w[1].lo_vel, w[0].hi_vel + 1);
        }
        assert_eq!(reduce_layers(vec![z(1, 60), z(61, 127)], 8).len(), 2);
        assert_eq!(reduce_layers(vec![z(1, 60), z(61, 127)], 1).len(), 1);
    }

    #[test]
    fn trim_finds_the_attack_and_cuts_the_tail() {
        let mut c = vec![0.0f32; 500];
        c.extend((0..3_000).map(|i| (-(i as f32) / 200.0).exp()));
        c.extend(vec![0.0; 2_000]);
        let a = AudioData {
            sample_rate: 1_000,
            channels: vec![c],
        };
        let settings = TrimSettings {
            find_onset: true,
            ..TrimSettings::default()
        };
        let t = trim(&a, &settings);
        assert!(t.frames() > 1_600 && t.frames() < 1_800, "{}", t.frames());
        assert!(t.channels[0][3] > 0.5, "starts at the attack");
        assert_eq!(*t.channels[0].last().unwrap(), 0.0, "fades out");
        let capped = trim(
            &a,
            &TrimSettings {
                max_seconds: 1.0,
                ..settings
            },
        );
        assert_eq!(capped.frames(), 1_000);
        let silent = AudioData {
            sample_rate: 1_000,
            channels: vec![vec![0.0; 50]],
        };
        assert_eq!(trim(&silent, &settings).frames(), 1);
        let offset_past_end = TrimSettings {
            offset: 99_999,
            ..settings
        };
        assert_eq!(trim(&a, &offset_past_end).frames(), 1);
    }

    #[test]
    fn low_pass_and_peak() {
        let mut a = AudioData {
            sample_rate: 48_000,
            channels: vec![
                (0..4_800)
                    .map(|i| if i % 2 == 0 { 0.5 } else { -0.5 })
                    .collect(),
            ],
        };
        assert_eq!(peak(&a, 1.0), 0.5);
        low_pass(&mut a, 1_000.0);
        assert!(peak(&a, 1.0) < 0.05, "Nyquist is filtered out");
    }

    #[test]
    fn builds_a_library() {
        use ichos_io::write_file;
        let dir = std::env::temp_dir().join(format!("ichos-prep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let tone = |level: f32, frames: usize| AudioData {
            sample_rate: 48_000,
            channels: vec![
                (0..frames)
                    .map(|i| level * (i as f32 * 0.05).sin() * (-(i as f32) / 20_000.0).exp())
                    .collect(),
            ],
        };
        let mut zones = Vec::new();
        for (i, level) in [0.1f32, 0.3, 0.9].into_iter().enumerate() {
            let path = dir.join(format!("src/C4 v{i}.wav"));
            let format = FileFormat::Wav(ichos_io::SampleFormat::Float32);
            write_file(&path, &tone(level, 48_000 + i), format).unwrap();
            zones.push(SourceZone {
                path,
                lo_key: 58,
                hi_key: 62,
                lo_vel: (i * 40 + 1) as u8,
                hi_vel: (i * 40 + 40) as u8,
                ..SourceZone::default()
            });
        }
        let release = dir.join("src/rel.wav");
        write_file(
            &release,
            &tone(0.05, 9_000),
            FileFormat::Wav(ichos_io::SampleFormat::Float32),
        )
        .unwrap();
        zones.push(SourceZone {
            path: release,
            release: true,
            rt_decay: 2.0,
            ..SourceZone::default()
        });

        let out = dir.join("lib");
        let settings = BuildSettings {
            max_layers: 2,
            ..BuildSettings::default()
        };
        let calls = AtomicUsize::new(0);
        let report = build("test", zones, &out, &settings, &|_, total| {
            calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(total, 3);
        })
        .unwrap();
        assert_eq!(calls.into_inner(), 3);
        assert_eq!(
            (report.zones, report.releases, report.files, report.layers),
            (2, 1, 3, 2)
        );
        assert!((report.level_db - (-8.0 - ichos_dsp::gain_to_db(0.9))).abs() < 0.2);
        assert!(!out.with_extension("tmp").exists());

        let lib = crate::library::read(&out, &crate::Progress::default()).unwrap();
        assert_eq!((lib.zones.len(), lib.releases.len()), (2, 1));
        assert!(lib.has_releases());
        assert_eq!(lib.map.get(60, 1), Some(0));
        assert_eq!(lib.map.get(60, 127), Some(1));
        assert_eq!(lib.release_map.get(30, 64), Some(0));
        assert!((lib.releases[0].rt_decay - 2.0).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
