//! Microtuning: Scala scales and keyboard maps, and the [`Tuning`] that
//! [`Voices`](crate::voices::Voices) plays through.
//!
//! A [`Scale`] (a Scala `.scl` file) lists the pitches of one period of a
//! scale, in cents or as ratios. A [`KeyboardMap`] (a `.kbm` file) says
//! which MIDI key plays which degree of it and fixes one key's frequency.
//! [`Tuning::new`] combines the two into a pitch for every key, and
//! [`Voices::set_tuning`](crate::voices::Voices::set_tuning) plays it,
//! retuning held notes on the spot; glides, pitch bend and tuning
//! expressions all work on top of it. Keys a map leaves out don't play.
//!
//! Parse files off the audio thread (a [`loader`](mod@crate::loader) is made for
//! it); a [`Tuning`] itself is plain data that can be copied into the audio
//! thread.
//!
//! ```
//! use ichos_core::tuning::{KeyboardMap, Scale, Tuning};
//!
//! // 5-limit just intonation, with C4 (key 60) at middle C
//! let scale = Scale::parse("! just.scl\nJust major\n 7\n9/8\n5/4\n4/3\n3/2\n5/3\n15/8\n2/1\n").unwrap();
//! let tuning = Tuning::new(&scale, &KeyboardMap::default());
//! // the default map steps one degree per key: key 62 is degree 2, 5/4
//! assert!((tuning.frequency(62).unwrap() - 261.6256 * 5.0 / 4.0).abs() < 1e-3);
//! ```

use std::fmt;

/// Why a Scala `.scl` or `.kbm` file couldn't be read.
#[derive(Debug, Clone, PartialEq)]
pub struct TuningError {
    /// 1-based line of the file, 0 for the file as a whole.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for TuningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for TuningError {}

fn error(line: usize, message: impl Into<String>) -> TuningError {
    TuningError {
        line,
        message: message.into(),
    }
}

/// The lines of a Scala file that aren't comments, with their line numbers.
fn content_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.starts_with('!'))
        .map(|(i, l)| (i + 1, l.trim_end_matches('\r')))
}

/// One period of a scale, as in a Scala `.scl` file.
#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    pub description: String,
    /// The pitch of each degree above the first, in cents, in file order;
    /// the last is the period (1200 for an octave).
    pub cents: Vec<f64>,
}

impl Scale {
    /// Reads a `.scl` file: a description line, the number of pitches, then
    /// one pitch per line, in cents if it has a `.` (`386.3137`), otherwise
    /// as a ratio or a whole number (`5/4`, `2`). Lines starting with `!`
    /// are comments, and anything after a pitch is ignored.
    pub fn parse(text: &str) -> Result<Self, TuningError> {
        let mut lines = content_lines(text);
        let (_, description) = lines.next().ok_or_else(|| error(0, "empty file"))?;
        let (n_line, count) = lines.next().ok_or_else(|| error(0, "no note count"))?;
        let count: usize = count
            .split_whitespace()
            .next()
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| error(n_line, "expected the number of notes"))?;
        let mut cents = Vec::with_capacity(count);
        for (line, text) in lines {
            if cents.len() == count {
                break;
            }
            let Some(word) = text.split_whitespace().next() else {
                continue;
            };
            cents.push(
                parse_pitch(word)
                    .ok_or_else(|| error(line, format!("can't read the pitch {word:?}")))?,
            );
        }
        if cents.len() != count {
            return Err(error(
                0,
                format!("expected {count} notes, found {}", cents.len()),
            ));
        }
        if count == 0 {
            return Err(error(n_line, "a scale needs at least one note"));
        }
        if cents[count - 1].abs() < 1e-9 {
            return Err(error(0, "the period (the last note) is a unison"));
        }
        Ok(Self {
            description: description.trim().to_owned(),
            cents,
        })
    }

    /// Equal steps of `period_cents` divided `steps` ways (12 and 1200 for
    /// the usual tuning).
    pub fn equal(steps: usize, period_cents: f64) -> Self {
        let steps = steps.max(1);
        Self {
            description: format!("{steps} equal divisions of {period_cents} cents"),
            cents: (1..=steps)
                .map(|i| period_cents * i as f64 / steps as f64)
                .collect(),
        }
    }

    /// Degrees per period.
    pub fn len(&self) -> usize {
        self.cents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cents.is_empty()
    }

    /// The period in cents (the last pitch).
    pub fn period(&self) -> f64 {
        self.cents[self.cents.len() - 1]
    }

    /// Cents of `degree` above degree 0, for any degree (negative ones and
    /// those past the period too).
    pub fn degree_cents(&self, degree: i64) -> f64 {
        let n = self.cents.len() as i64;
        let (periods, step) = (degree.div_euclid(n), degree.rem_euclid(n));
        periods as f64 * self.period()
            + if step == 0 {
                0.0
            } else {
                self.cents[step as usize - 1]
            }
    }
}

fn parse_pitch(word: &str) -> Option<f64> {
    if word.contains('.') {
        return word.parse::<f64>().ok().filter(|c| c.is_finite());
    }
    let (num, den) = match word.split_once('/') {
        Some((n, d)) => (n.parse::<u64>().ok()?, d.parse::<u64>().ok()?),
        None => (word.parse::<u64>().ok()?, 1),
    };
    (num > 0 && den > 0).then(|| 1200.0 * (num as f64 / den as f64).log2())
}

/// Which key plays which scale degree, as in a Scala `.kbm` file.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardMap {
    /// Lowest and highest keys that play.
    pub first_key: u8,
    pub last_key: u8,
    /// The key that plays degree 0.
    pub middle_key: u8,
    /// The key tuned to `reference_hz`.
    pub reference_key: u8,
    pub reference_hz: f64,
    /// The degree one repeat of the pattern moves by (the scale's length
    /// for an ordinary map). Unused when `degrees` is empty.
    pub octave_degree: i64,
    /// The degree each key of a repeating pattern plays, starting at
    /// `middle_key`; `None` leaves that key silent. Empty maps every key to
    /// the next degree.
    pub degrees: Vec<Option<i64>>,
}

impl Default for KeyboardMap {
    /// Every key to the next degree, degree 0 on middle C (key 60) at
    /// 261.6256 Hz, its pitch in the usual tuning.
    fn default() -> Self {
        Self::linear(60, 60, 440.0 * (-9.0f64 / 12.0).exp2())
    }
}

impl KeyboardMap {
    /// Every key to the next degree, degree 0 on `middle_key`, and
    /// `reference_key` at `reference_hz`.
    pub fn linear(middle_key: u8, reference_key: u8, reference_hz: f64) -> Self {
        Self {
            first_key: 0,
            last_key: 127,
            middle_key,
            reference_key,
            reference_hz,
            octave_degree: 0,
            degrees: Vec::new(),
        }
    }

    /// Reads a `.kbm` file: the pattern size, first and last keys, middle
    /// key, reference key, reference frequency, the degree a pattern spans,
    /// then the pattern, one degree or `x` (silent) per line. A pattern
    /// shorter than its size leaves the rest silent.
    pub fn parse(text: &str) -> Result<Self, TuningError> {
        let mut lines = content_lines(text).filter(|(_, l)| !l.trim().is_empty());
        let mut field = |name: &str| -> Result<(usize, String), TuningError> {
            let (line, text) = lines
                .next()
                .ok_or_else(|| error(0, format!("missing the {name}")))?;
            Ok((
                line,
                text.split_whitespace().next().unwrap_or("").to_owned(),
            ))
        };
        fn int<T: std::str::FromStr>(
            (line, word): (usize, String),
            name: &str,
        ) -> Result<T, TuningError> {
            word.parse()
                .map_err(|_| error(line, format!("can't read the {name} {word:?}")))
        }
        let size: usize = int(field("map size")?, "map size")?;
        let first_key: u8 = int(field("first key")?, "first key")?;
        let last_key: u8 = int(field("last key")?, "last key")?;
        let middle_key: u8 = int(field("middle key")?, "middle key")?;
        let reference_key: u8 = int(field("reference key")?, "reference key")?;
        let (line, hz) = field("reference frequency")?;
        let reference_hz: f64 = hz
            .parse()
            .ok()
            .filter(|f: &f64| f.is_finite() && *f > 0.0)
            .ok_or_else(|| error(line, format!("can't read the reference frequency {hz:?}")))?;
        let octave_degree: i64 = int(field("octave degree")?, "octave degree")?;
        let mut degrees = Vec::with_capacity(size);
        while degrees.len() < size {
            let Ok((line, word)) = field("") else { break };
            degrees.push(if word.eq_ignore_ascii_case("x") {
                None
            } else {
                Some(int((line, word), "degree")?)
            });
        }
        degrees.resize(size, None);
        if first_key > 127 || last_key > 127 || middle_key > 127 || reference_key > 127 {
            return Err(error(0, "keys must be 0 to 127"));
        }
        Ok(Self {
            first_key,
            last_key,
            middle_key,
            reference_key,
            reference_hz,
            octave_degree,
            degrees,
        })
    }

    /// The degree `key` plays, or `None` if it's silent.
    pub fn degree(&self, key: u8) -> Option<i64> {
        if key < self.first_key || key > self.last_key {
            return None;
        }
        self.unbounded_degree(key)
    }

    fn unbounded_degree(&self, key: u8) -> Option<i64> {
        let offset = key as i64 - self.middle_key as i64;
        if self.degrees.is_empty() {
            return Some(offset);
        }
        let n = self.degrees.len() as i64;
        let degree = self.degrees[offset.rem_euclid(n) as usize]?;
        Some(degree + offset.div_euclid(n) * self.octave_degree)
    }
}

/// A pitch for each MIDI key. Plain data: [`Copy`] it into the audio thread.
#[derive(Clone, Copy, PartialEq)]
pub struct Tuning {
    /// Pitch of each key in semitones on the MIDI scale (69 is A4 at
    /// 440 Hz), NaN where the key is silent.
    pitches: [f32; 128],
}

impl fmt::Debug for Tuning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let silent = self.pitches.iter().filter(|p| p.is_nan()).count();
        f.debug_struct("Tuning")
            .field("a4", &self.pitches[69])
            .field("silent_keys", &silent)
            .finish()
    }
}

impl Default for Tuning {
    fn default() -> Self {
        Self::equal()
    }
}

impl Tuning {
    /// The usual twelve-tone equal temperament with A4 at 440 Hz.
    pub fn equal() -> Self {
        Self {
            pitches: std::array::from_fn(|k| k as f32),
        }
    }

    /// `scale` played through `map`. The reference key is tuned as if the
    /// map played it even when it leaves it silent.
    pub fn new(scale: &Scale, map: &KeyboardMap) -> Self {
        let reference = map
            .unbounded_degree(map.reference_key)
            .unwrap_or(map.reference_key as i64 - map.middle_key as i64);
        let reference_cents = scale.degree_cents(reference);
        let reference_pitch = 69.0 + 12.0 * (map.reference_hz / 440.0).log2();
        Self {
            pitches: std::array::from_fn(|key| match map.degree(key as u8) {
                Some(d) => {
                    (reference_pitch + (scale.degree_cents(d) - reference_cents) / 100.0) as f32
                }
                None => f32::NAN,
            }),
        }
    }

    /// From the frequency of every key (as MTS-ESP gives them); keys at 0 Hz
    /// or less are silent.
    pub fn from_frequencies(hz: &[f64; 128]) -> Self {
        Self {
            pitches: std::array::from_fn(|k| {
                if hz[k] > 0.0 {
                    (69.0 + 12.0 * (hz[k] / 440.0).log2()) as f32
                } else {
                    f32::NAN
                }
            }),
        }
    }

    /// `key`'s pitch in semitones on the MIDI scale (69 is A4 at 440 Hz),
    /// or `None` if it's silent.
    #[inline]
    pub fn pitch(&self, key: u8) -> Option<f32> {
        let p = self.pitches[key as usize & 127];
        (!p.is_nan()).then_some(p)
    }

    /// `key`'s frequency in Hz, or `None` if it's silent.
    pub fn frequency(&self, key: u8) -> Option<f32> {
        self.pitch(key).map(|p| 440.0 * ((p - 69.0) / 12.0).exp2())
    }

    /// Silences `key` (or plays it again at `pitch`).
    pub fn set_pitch(&mut self, key: u8, pitch: Option<f32>) {
        self.pitches[key as usize & 127] = pitch.unwrap_or(f32::NAN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cents_between(a: f32, b: f32) -> f32 {
        (a - b) * 100.0
    }

    #[test]
    fn reads_scala_scales() {
        let text = "! meantone.scl\n!\nQuarter-comma meantone   \n 12\n!\n 76.04900\n 193.15686\n 310.26471\n 5/4\n 503.42157\n 579.47057\n 696.57843\n 25/16  ignored text\n 889.73529\n 1006.84314\n 1082.89214\n 2/1\n";
        let s = Scale::parse(text).unwrap();
        assert_eq!(s.description, "Quarter-comma meantone");
        assert_eq!(s.len(), 12);
        assert!((s.cents[3] - 386.3137).abs() < 1e-3);
        assert!((s.cents[7] - 772.6274).abs() < 1e-3);
        assert_eq!(s.period(), 1200.0);
        assert!((s.degree_cents(-1) - (1082.89214 - 1200.0)).abs() < 1e-9);
        assert!((s.degree_cents(16) - (1200.0 + 386.3137)).abs() < 1e-3);
        // an empty description is allowed; a bad count or pitch is not
        assert!(Scale::parse("\n1\n3/2\n").is_ok());
        assert_eq!(
            Scale::parse("x\n2\n100.0\n").unwrap_err().message,
            "expected 2 notes, found 1"
        );
        assert_eq!(Scale::parse("x\n1\nabc\n").unwrap_err().line, 3);
        assert!(Scale::parse("x\n1\n0/2\n").is_err());
        assert!(Scale::parse("x\n1\n1/1\n").is_err());
    }

    #[test]
    fn equal_temperament_is_the_default() {
        let twelve = Tuning::new(
            &Scale::equal(12, 1200.0),
            &KeyboardMap::linear(60, 69, 440.0),
        );
        for key in 0..128u8 {
            assert!(
                (twelve.pitch(key).unwrap() - key as f32).abs() < 1e-4,
                "key {key}"
            );
        }
        assert_eq!(Tuning::default().frequency(69), Some(440.0));
        // the default map: degree 0 on middle C, at middle C's usual pitch
        let t = Tuning::new(&Scale::equal(12, 1200.0), &KeyboardMap::default());
        assert!((t.pitch(60).unwrap() - 60.0).abs() < 1e-4);
        assert!((t.pitch(61).unwrap() - 61.0).abs() < 1e-4);
    }

    #[test]
    fn other_divisions_and_ratios() {
        // 19 equal steps: each key a 19th of an octave above the last
        let t = Tuning::new(&Scale::equal(19, 1200.0), &KeyboardMap::default());
        assert!((cents_between(t.pitch(79).unwrap(), t.pitch(60).unwrap()) - 1200.0).abs() < 1e-3);
        assert!(
            (cents_between(t.pitch(61).unwrap(), t.pitch(60).unwrap()) - 1200.0 / 19.0).abs()
                < 1e-3
        );
        // Bohlen–Pierce: 13 steps of a 3/1 "tritave"
        let steps: String = (1..=12)
            .map(|i| format!("{:.6}\n", 1200.0 * 3f64.log2() * i as f64 / 13.0))
            .collect();
        let bp = Scale::parse(&format!("BP\n13\n{steps}3/1\n")).unwrap();
        let t = Tuning::new(&bp, &KeyboardMap::default());
        assert!((t.frequency(73).unwrap() / t.frequency(60).unwrap() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn keyboard_maps_place_and_skip_keys() {
        // a 7-note scale on the white keys only: black keys silent, the
        // pattern repeating every 12 keys by 7 degrees, A4 at 432 Hz
        let kbm =
            "! white keys\n12\n0\n127\n60\n69\n432.0\n7\n0\nx\n1\nx\n2\n3\nx\n4\nx\n5\nx\n6\n";
        let map = KeyboardMap::parse(kbm).unwrap();
        let just = Scale::parse("just\n7\n9/8\n5/4\n4/3\n3/2\n5/3\n15/8\n2/1\n").unwrap();
        let t = Tuning::new(&just, &map);
        assert_eq!(t.pitch(61), None);
        assert!((t.frequency(69).unwrap() - 432.0).abs() < 1e-3);
        // C4 is a just sixth (5/3) below A4, E4 a just third above C4
        let c4 = t.frequency(60).unwrap();
        assert!((c4 - 432.0 * 3.0 / 5.0).abs() < 1e-3, "{c4}");
        assert!((t.frequency(64).unwrap() / c4 - 1.25).abs() < 1e-5);
        assert!((t.frequency(72).unwrap() / c4 - 2.0).abs() < 1e-5);
        assert!((t.frequency(59).unwrap() / c4 - 15.0 / 16.0).abs() < 1e-5);
        // keys outside the range are silent
        let narrow = KeyboardMap {
            first_key: 48,
            last_key: 72,
            ..map
        };
        assert_eq!(Tuning::new(&just, &narrow).pitch(47), None);
        assert!(Tuning::new(&just, &narrow).pitch(72).is_some());
        // a zero-size map is linear; a short pattern leaves the rest silent
        let linear = KeyboardMap::parse("0\n0\n127\n60\n69\n440.0\n0\n").unwrap();
        assert!(linear.degrees.is_empty());
        assert_eq!(linear.degree(61), Some(1));
        let short = KeyboardMap::parse("3\n0\n127\n60\n60\n261.6\n2\n0\n1\n").unwrap();
        assert_eq!(short.degrees, [Some(0), Some(1), None]);
        assert_eq!(short.degree(63), Some(2));
        assert!(
            KeyboardMap::parse("12\n0\n127\n60\n69\nfast\n12\n")
                .unwrap_err()
                .message
                .contains("reference frequency")
        );
        assert!(KeyboardMap::parse("12\n0\n200\n60\n69\n440\n12\n").is_err());
    }

    #[test]
    fn from_frequencies() {
        let mut hz = [0.0f64; 128];
        hz[69] = 440.0;
        hz[70] = 450.0;
        let t = Tuning::from_frequencies(&hz);
        assert_eq!(t.pitch(69), Some(69.0));
        assert!((t.frequency(70).unwrap() - 450.0).abs() < 1e-2);
        assert_eq!(t.pitch(0), None);
    }
}
