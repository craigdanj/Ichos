use crate::{AudioData, FileFormat, SampleFormat, read_file, write_file};
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Samples compared at a time: 21 ms at 48 kHz.
const WINDOW: usize = 1024;

/// Fails a test when a change in the code changes the sound.
///
/// The first run saves what's rendered to a file: listen to it, and commit it
/// with the code. From then on the test passes while the sound stays the same.
///
/// ```no_run
/// use ichos_io::SoundTest;
///
/// # fn render() -> Vec<Vec<f32>> { vec![vec![0.0; 100]] }
/// let sound = render(); // with ichos::render, say
/// SoundTest::new("tests/sounds/lead.flac").check(&sound, 48_000.0).unwrap();
/// ```
///
/// When it fails, the message tells what's different (when it starts, how
/// much, louder or quieter, which frequencies) and the new sound is saved
/// next to the reference, as `lead.new.flac`, to compare them by ear. If the new
/// one is what you want, run the tests with `ICHOS_UPDATE_SOUNDS=1` to make it
/// the reference.
///
/// Keep what's rendered short, and the same every time: noise and random
/// drift need a fixed seed.
#[derive(Debug, Clone)]
pub struct SoundTest {
    path: PathBuf,
    tolerance_db: f32,
}

/// Why a [`SoundTest`] failed, to be read.
#[derive(Clone, PartialEq, Eq)]
pub struct SoundChanged(String);

impl std::fmt::Display for SoundChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// `unwrap` in a test prints this one
impl std::fmt::Debug for SoundChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SoundChanged {}

impl SoundTest {
    /// Compares with the file at `path`: in tests, that's from the folder with
    /// the crate's `Cargo.toml`. A `.flac` is half as large; a `.wav` can also
    /// hold sound above full scale.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            tolerance_db: -80.0,
        }
    }

    /// The loudest difference that still passes, in dB of full scale: -80 to
    /// begin with, which nobody hears. Computers differ a little in functions
    /// such as `sin`, so 0 difference is too much to ask.
    pub fn tolerance_db(mut self, db: f32) -> Self {
        self.tolerance_db = db;
        self
    }

    /// Compares `audio`, one `Vec` per channel, with the reference.
    pub fn check(&self, audio: &[Vec<f32>], sample_rate: f64) -> Result<(), SoundChanged> {
        let update = std::env::var_os("ICHOS_UPDATE_SOUNDS").is_some_and(|v| v != "0");
        self.compare(audio, sample_rate, update)
    }

    fn compare(&self, audio: &[Vec<f32>], rate: f64, update: bool) -> Result<(), SoundChanged> {
        let path = self.path.display();
        let fail = |why: String| Err(SoundChanged(why));
        let new = AudioData {
            sample_rate: rate.round() as u32,
            channels: audio.to_vec(),
        };
        if let Some(i) = audio
            .iter()
            .find_map(|c| c.iter().position(|x| !x.is_finite()))
        {
            return fail(format!("{path}: sample {i} is NaN or infinite"));
        }
        if update || !self.path.exists() {
            save(&self.path, &new)?;
            return if update {
                let _ = std::fs::remove_file(self.beside());
                Ok(())
            } else {
                fail(format!(
                    "{path} is new. Listen to it: if it's right, keep it, and this test \
                     passes from now on."
                ))
            };
        }
        let old = match read_file(&self.path) {
            Ok(old) => old,
            Err(e) => return fail(format!("{path}: {e}")),
        };
        let Some(difference) = difference(&old, &new, self.tolerance_db) else {
            let _ = std::fs::remove_file(self.beside());
            return Ok(());
        };
        let beside = self.beside();
        save(&beside, &new)?;
        fail(format!(
            "{path} sounds different now:\n{difference}\
             The new sound is in {}. If that's how it should be, run the tests again with \
             ICHOS_UPDATE_SOUNDS=1.",
            beside.display()
        ))
    }

    /// `lead.new.flac` for `lead.flac`.
    fn beside(&self) -> PathBuf {
        let end = self.path.extension().unwrap_or_default().to_string_lossy();
        self.path.with_extension(format!("new.{end}"))
    }
}

fn save(path: &Path, audio: &AudioData) -> Result<(), SoundChanged> {
    let fail = |why: String| SoundChanged(format!("{}: {why}", path.display()));
    let flac = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("flac"));
    let format = if flac {
        let peak = |c: &Vec<f32>| c.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let peak = audio.channels.iter().map(peak).fold(0.0, f32::max);
        if peak > 1.0 {
            return Err(fail(format!(
                "the sound is over full scale, at {:+.1} dB, which FLAC can't hold: render it \
                 quieter or use a .wav",
                db(peak)
            )));
        }
        FileFormat::Flac { bits: 24 }
    } else {
        FileFormat::Wav(SampleFormat::Float32)
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| fail(e.to_string()))?;
    }
    write_file(path, audio, format).map_err(|e| fail(e.to_string()))
}

fn db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

fn rms(x: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = x.fold((0.0f64, 0u32), |(s, n), x| {
        (s + f64::from(x).powi(2), n + 1)
    });
    (sum / f64::from(n.max(1))).sqrt() as f32
}

/// What's different, line by line, or `None` if it's nothing to speak of.
fn difference(old: &AudioData, new: &AudioData, tolerance_db: f32) -> Option<String> {
    let mut t = String::new();
    let counts = [
        (
            "sample rate",
            old.sample_rate as usize,
            new.sample_rate as usize,
        ),
        ("channels", old.channels.len(), new.channels.len()),
        ("length in samples", old.frames(), new.frames()),
    ];
    for (what, old, new) in counts.into_iter().filter(|c| c.1 != c.2) {
        let _ = writeln!(t, "- {what}: {old} before, {new} now");
    }
    if !t.is_empty() {
        return Some(t);
    }
    let seconds = |i: usize| i as f32 / old.sample_rate.max(1) as f32;
    // the loudest difference, and the first
    let (mut most, mut first) = ((0.0f32, 0, 0), None::<(usize, usize)>);
    for (c, (a, b)) in old.channels.iter().zip(&new.channels).enumerate() {
        for (w, (a, b)) in a.chunks(WINDOW).zip(b.chunks(WINDOW)).enumerate() {
            let apart = |(a, b): (&f32, &f32)| b - a;
            let d = rms(a.iter().zip(b).map(apart));
            if d > most.0 {
                most = (d, c, w * WINDOW);
            }
            if db(d) > tolerance_db && first.is_none_or(|(_, at)| w * WINDOW < at) {
                first = Some((c, w * WINDOW));
            }
        }
    }
    let (_, start) = first?;
    let (loudest, c, at) = most;
    let (a, b) = (&old.channels[c], &new.channels[c]);
    let _ = writeln!(t, "- it starts at {:.2} s", seconds(start));
    let _ = writeln!(
        t,
        "- the difference is loudest at {:.2} s in channel {}: {:.1} dB, with the sound at \
         {:.1} dB there ({tolerance_db} dB is allowed)",
        seconds(at),
        c + 1,
        db(loudest),
        db(rms(a[at..].iter().take(WINDOW).copied()))
    );
    if let Some(late) = shift(a, b, at) {
        let _ = writeln!(
            t,
            "- it's the same sound, {} samples {}",
            late.abs(),
            if late > 0 { "later" } else { "earlier" }
        );
        return Some(t);
    }
    let louder = db(rms(b.iter().copied())) - db(rms(a.iter().copied()));
    if louder.abs() > 0.05 {
        let _ = writeln!(t, "- it's {louder:+.1} dB overall");
    }
    let bands = bands(a, b, old.sample_rate as f32);
    if bands.is_empty() {
        let _ = writeln!(t, "- each octave is as loud as before, within 0.5 dB");
    }
    for (hz, change) in bands {
        let _ = writeln!(t, "- around {hz:.0} Hz: {change:+.1} dB");
    }
    Some(t)
}

/// By how many samples `b` is late, if that's all there is to it.
fn shift(a: &[f32], b: &[f32], at: usize) -> Option<isize> {
    const MOST: usize = 2048;
    let from = at.saturating_sub(WINDOW).max(MOST);
    let to = (from + 4 * WINDOW).min(a.len().saturating_sub(MOST));
    if from >= to {
        return None;
    }
    let a = &a[from..to];
    let level = rms(a.iter().copied());
    (-(MOST as isize)..=MOST as isize)
        .filter(|late| *late != 0)
        .find(|late| {
            let start = from.wrapping_add_signed(*late);
            let b = &b[start..start + a.len()];
            // most are out after a few samples
            let near = |n: usize| {
                let apart = a.iter().zip(b).take(n).map(|(a, b)| b - a);
                rms(apart) < level * 0.01
            };
            level > 1e-5 && near(64) && near(a.len())
        })
}

/// Octaves whose level changed by half a dB or more, and by how much.
fn bands(a: &[f32], b: &[f32], rate: f32) -> Vec<(f32, f32)> {
    let level = |x: &[f32], hz: f32| {
        // two band-passes an octave wide, one after the other
        let w = std::f32::consts::TAU * hz / rate;
        let alpha = w.sin() / (2.0 * 1.414);
        let (a0, a1, a2) = (1.0 + alpha, -2.0 * w.cos(), 1.0 - alpha);
        let mut z = [[0.0f32; 2]; 2];
        let filtered = x.iter().map(|x| {
            z.iter_mut().fold(*x, |x, z| {
                let y = alpha / a0 * x + z[0];
                z[0] = z[1] - a1 / a0 * y;
                z[1] = -alpha / a0 * x - a2 / a0 * y;
                y
            })
        });
        db(rms(filtered))
    };
    let mut found = Vec::new();
    let mut hz = 31.25;
    while hz < rate * 0.4 {
        let (old, new) = (level(a, hz), level(b, hz));
        // not in what's silent anyway
        if (new - old).abs() >= 0.5 && old.max(new) > -80.0 {
            found.push((hz, new - old));
        }
        hz *= 2.0;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saw(hz: f32, level: f32) -> Vec<f32> {
        (0..24_000)
            .map(|i| ((i as f32 * hz / 48_000.0).fract() * 2.0 - 1.0) * level)
            .collect()
    }

    fn told(test: &SoundTest, sound: &[f32]) -> String {
        let e = test
            .compare(&[sound.to_vec()], 48_000.0, false)
            .unwrap_err();
        format!("{e:?}")
    }

    #[test]
    fn notices_and_describes_changes() {
        let dir = std::env::temp_dir().join(format!("ichos-sounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for file in ["new/a.flac", "a.wav"] {
            let test = SoundTest::new(dir.join(file));
            let sound = saw(220.0, 0.5);
            assert!(told(&test, &sound).contains("is new"));
            test.compare(std::slice::from_ref(&sound), 48_000.0, false)
                .unwrap();

            // a rounding error or two is fine
            let nearly: Vec<f32> = sound.iter().map(|x| x * 1.000_01).collect();
            test.compare(&[nearly], 48_000.0, false).unwrap();

            // louder from the middle on
            let mut louder = sound.clone();
            louder[12_000..].iter_mut().for_each(|x| *x *= 1.2);
            let why = told(&test, &louder);
            assert!(why.contains("starts at 0.23 s"), "{why}");
            assert!(why.contains("+0.9 dB overall"), "{why}");
            assert!(test.beside().exists());

            // duller
            let mut last = 0.0;
            let duller: Vec<f32> = sound
                .iter()
                .map(|x| {
                    last += (x - last) * 0.3;
                    last
                })
                .collect();
            let why = told(&test, &duller);
            assert!(why.contains("around 8000 Hz: -"), "{why}");
            assert!(!why.contains("around 250 Hz"), "{why}");

            // late
            let mut late = vec![0.0; 7];
            late.extend(&sound[..24_000 - 7]);
            let why = told(&test, &late);
            assert!(why.contains("the same sound, 7 samples later"), "{why}");

            assert!(told(&test, &sound[..100]).contains("24000 before, 100 now"));
            assert!(told(&test, &[f32::NAN]).contains("NaN"));

            // the new one becomes the reference, and what was beside it goes
            test.compare(std::slice::from_ref(&duller), 48_000.0, true)
                .unwrap();
            assert!(!test.beside().exists());
            test.compare(&[duller], 48_000.0, false).unwrap();
        }
        let loud = SoundTest::new(dir.join("loud.flac"));
        assert!(told(&loud, &[1.5; 10]).contains("+3.5 dB"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
