//! Samples in memory and playing them at any pitch.

/// Silent frames kept before and after every sample, so 4-point
/// interpolation never reads outside it.
const PAD_BEFORE: usize = 1;
const PAD_AFTER: usize = 3;

/// A stereo sample held as 16-bit integers (half the memory of `f32`),
/// scaled so its peak uses the full range: about 96 dB below the peak, more
/// than any recording's noise floor.
///
/// Mono samples play the same on both sides.
#[derive(Debug, Clone, Default)]
pub struct SampleData {
    left: Vec<i16>,
    right: Vec<i16>,
    /// Multiplies the integers back to the original level.
    scale: f32,
    frames: usize,
    sample_rate: f64,
}

impl SampleData {
    /// From one channel (played on both sides) or more (the first two are
    /// used). Channels shorter than the first are padded with silence.
    pub fn new(channels: &[Vec<f32>], sample_rate: f64) -> Self {
        let empty = Vec::new();
        let left = channels.first().unwrap_or(&empty);
        let right = channels.get(1).unwrap_or(left);
        let frames = left.len();
        let peak = left
            .iter()
            .chain(right.iter().take(frames))
            .fold(
                0.0f32,
                |m, s| if s.is_finite() { m.max(s.abs()) } else { m },
            )
            .max(1e-9);
        let k = 32767.0 / peak;
        let pack = |c: &[f32]| {
            let mut v = Vec::with_capacity(PAD_BEFORE + frames + PAD_AFTER);
            v.resize(PAD_BEFORE, 0);
            v.extend(c.iter().take(frames).map(|s| {
                if s.is_finite() {
                    (s * k).round().clamp(-32767.0, 32767.0) as i16
                } else {
                    0
                }
            }));
            v.resize(PAD_BEFORE + frames + PAD_AFTER, 0);
            v
        };
        Self {
            left: pack(left),
            right: pack(right),
            scale: peak / 32767.0,
            frames,
            sample_rate,
        }
    }

    /// From decoded audio.
    pub fn from_audio(audio: &ichos_io::AudioData) -> Self {
        Self::new(&audio.channels, audio.sample_rate as f64)
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The rate it was recorded at.
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Memory the audio takes.
    pub fn bytes(&self) -> usize {
        (self.left.len() + self.right.len()) * std::mem::size_of::<i16>()
    }

    /// The stereo frame at fractional position `pos`, interpolated with a
    /// 4-point Catmull-Rom spline. `pos` runs from 0 to [`frames`](Self::frames);
    /// past the end is silence. Real-time safe.
    #[inline]
    pub fn frame(&self, pos: f64) -> (f32, f32) {
        if !(pos >= 0.0 && pos < self.frames as f64) {
            return (0.0, 0.0);
        }
        let i = pos as usize;
        let t = (pos - i as f64) as f32;
        let at = i + PAD_BEFORE - 1;
        let point = |c: &[i16]| {
            [
                c[at] as f32,
                c[at + 1] as f32,
                c[at + 2] as f32,
                c[at + 3] as f32,
            ]
        };
        (
            catmull_rom(point(&self.left), t) * self.scale,
            catmull_rom(point(&self.right), t) * self.scale,
        )
    }
}

/// The 4-point Catmull-Rom spline through `x` at `t` (`0..1` between `x[1]`
/// and `x[2]`): smooth and cheap, good to well above the audible range for
/// pitch shifts of an octave or so.
#[inline]
pub fn catmull_rom(x: [f32; 4], t: f32) -> f32 {
    let [xm1, x0, x1, x2] = x;
    let c1 = 0.5 * (x1 - xm1);
    let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
    let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
    ((c3 * t + c2) * t + c1) * t + x0
}

/// How far to move through a sample per output frame to play `note` (a
/// fractional MIDI note) from a sample recorded at `root`, converting from
/// the sample's rate to the output's.
#[inline]
pub fn playback_step(root: f32, note: f32, sample_rate: f64, output_rate: f64) -> f64 {
    2f64.powf((note - root) as f64 / 12.0) * sample_rate / output_rate.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_interpolates() {
        let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 400.0).collect();
        let s = SampleData::new(std::slice::from_ref(&ramp), 44_100.0);
        assert_eq!(s.frames(), 100);
        assert_eq!(s.sample_rate(), 44_100.0);
        let (l, r) = s.frame(40.5);
        assert!((l - 40.5 / 400.0).abs() < 1e-3, "{l}");
        assert_eq!(l, r, "mono plays on both sides");
        assert_eq!(s.frame(100.0), (0.0, 0.0));
        assert_eq!(s.frame(-1.0), (0.0, 0.0));
        assert!(s.frame(99.9).0.is_finite());
    }

    #[test]
    fn empty_and_odd_inputs_are_safe() {
        let s = SampleData::new(&[], 48_000.0);
        assert_eq!((s.frames(), s.frame(0.0)), (0, (0.0, 0.0)));
        let s = SampleData::new(&[vec![0.5, f32::NAN, -0.5], vec![1.0]], 48_000.0);
        assert_eq!(s.frames(), 3);
        assert!(s.frame(1.0).0.abs() < 1e-6, "NaN becomes silence");
        assert!(
            s.frame(2.0).1.abs() < 1e-6,
            "a short right channel is padded"
        );
    }

    #[test]
    fn steps() {
        assert!((playback_step(60.0, 72.0, 48_000.0, 48_000.0) - 2.0).abs() < 1e-12);
        assert!((playback_step(60.0, 60.0, 44_100.0, 88_200.0) - 0.5).abs() < 1e-12);
    }
}
