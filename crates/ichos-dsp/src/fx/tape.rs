use super::{DelayLine, Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::{EqBand, EqShape, Noise, NoiseColor, Oversampler, Phase, Smoother};
use std::f64::consts::PI;

/// Saturation makes overtones, and at twice the sample rate those that would fold
/// back are more than 80 dB down.
const FACTOR: usize = 2;

/// How long the tape takes from one head to the other when it runs evenly, in
/// ms. A little more than the wobble ever takes off.
const TRAVEL_MS: f64 = 2.5;

/// The uneven turning of the reels and rollers: how often each goes round per
/// second, and how far it moves the sound at full wobble, in ms. Slow ones are
/// heard as wow and fast ones as flutter. Together they come to about a fifth of
/// a semitone each way.
const TURNING: [(f32, f32); 4] = [(0.55, 1.4), (0.87, 0.6), (6.3, 0.03), (9.9, 0.013)];
/// How far slips of the tape move it, in ms, and how many there are per second.
const SLIP_MS: f32 = 0.15;
const SLIPS_HZ: f32 = 6.0;

/// The level that keeps its loudness whatever the warmth: -12 dBFS, about where
/// music sits.
const USUAL_LEVEL: f32 = 0.25;

/// How fast the tape runs. The slower, the duller: the highs are packed closer
/// together on it than the head can tell apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TapeSpeed {
    /// 30 inches per second, for masters: clear to the top.
    Master,
    /// 15 inches per second, for multitrack studio machines.
    #[default]
    Studio,
    /// 7½ inches per second, on a reel-to-reel at home.
    Home,
    /// 1⅞ inches per second: soft and dull.
    Cassette,
}

/// What a machine does at a speed.
struct Machine {
    /// How much it boosts the highs while recording, in dB, and takes back when
    /// playing. The slower, the more it needs to stay above the hiss.
    emphasis_db: f64,
    /// Where the head picks up more bass than it should, in Hz and dB.
    bump: (f32, f32),
    /// Where the highs run out, in Hz.
    top: f32,
}

impl TapeSpeed {
    fn machine(self) -> Machine {
        let (emphasis_db, bump, top) = match self {
            Self::Master => (3.0, (110.0, 1.0), 24_000.0),
            Self::Studio => (5.0, (60.0, 2.0), 16_000.0),
            Self::Home => (7.0, (45.0, 2.5), 12_000.0),
            Self::Cassette => (9.0, (80.0, 2.0), 8_000.0),
        };
        Machine {
            emphasis_db,
            bump,
            top,
        }
    }
}

/// A first-order filter: `b0·x + b1·x₁ - a1·y₁`.
#[derive(Debug, Clone, Copy, Default)]
struct FirstOrder {
    b0: f32,
    b1: f32,
    a1: f32,
}

impl FirstOrder {
    /// Lifts everything above about 4 kHz by up to `db`.
    fn emphasis(db: f64, sample_rate: f64) -> Self {
        let g = (PI * 4_000.0 / sample_rate).tan();
        let gain = 10f64.powf(db / 20.0);
        // (gain·s + g) / (s + g), by the bilinear transform
        let norm = 1.0 / (1.0 + g);
        Self {
            b0: ((gain + g) * norm) as f32,
            b1: ((g - gain) * norm) as f32,
            a1: ((g - 1.0) * norm) as f32,
        }
    }

    /// The filter that undoes this one exactly.
    fn undone(self) -> Self {
        Self {
            b0: 1.0 / self.b0,
            b1: self.a1 / self.b0,
            a1: self.b1 / self.b0,
        }
    }

    /// `memory` holds the last input and output.
    #[inline]
    fn process(&self, memory: &mut [f32; 2], x: f32) -> f32 {
        let y = flush(self.b0 * x + self.b1 * memory[0] - self.a1 * memory[1]);
        *memory = [x, y];
        y
    }
}

/// One track of the tape.
#[derive(Debug, Clone)]
struct Track {
    over: Oversampler,
    boosted: [f32; 2],
    restored: [f32; 2],
    /// What is between the heads, at the higher rate.
    tape: DelayLine,
    hiss: Noise,
    bump: EqBand,
    top: EqBand,
}

/// Runs the sound through a tape machine: its wobble, its warmth and its hiss.
///
/// * **Warmth** is how hard the tape is driven. Loud moments are rounded off and
///   gain overtones, the highs first, while quiet ones pass through clean.
/// * **Wobble** is wow and flutter: the pitch drifts as the reels turn unevenly.
///   Around 0.3 it's a well-kept machine, and at 1 a worn-out cassette player.
/// * **Hiss** is the noise of the tape itself, from barely there to -45 dBFS.
///
/// The [speed](Self::set_speed) decides how bright it is and where the bass
/// bulges a little.
///
/// ```
/// use ichos_dsp::{Tape, TapeSpeed};
///
/// let mut tape = Tape::new(0.5, 0.3, 0.2)?; // warmth, wobble and hiss
/// tape.set_speed(TapeSpeed::Cassette);
/// tape.prepare(48_000.0, 2);
/// let (mut left, mut right) = (vec![0.1f32; 512], vec![0.1f32; 512]);
/// tape.process(&mut [&mut left, &mut right]);
/// # Ok::<(), ichos_dsp::fx::OutOfRange>(())
/// ```
///
/// The sound takes a few milliseconds from head to head: report
/// [`latency`](Self::latency) to the host. With wobble it comes a little earlier
/// or later than that all the time, so mixing it with the dry sound gives a
/// chorus rather than a blend.
#[derive(Debug, Clone)]
pub struct Tape {
    sr: f64,
    warmth: f32,
    wobble: f32,
    hiss: f32,
    speed: TapeSpeed,
    tracks: Vec<Track>,
    emphasis: FirstOrder,
    restore: FirstOrder,
    turning: [Lfo; TURNING.len()],
    /// The last slip and the next, and how far it is from one to the other.
    slips: [f32; 2],
    slip: Lfo,
    dice: Noise,
    /// How late the tape is, in samples at the higher rate.
    late: f32,
    s_warmth: Smoother,
    s_wobble: Smoother,
    s_hiss: Smoother,
    /// The warmth that `drive` and `level` are for.
    set_to: f32,
    drive: f32,
    level: f32,
}

impl Default for Tape {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            warmth: 0.4,
            wobble: 0.2,
            hiss: 0.0,
            speed: TapeSpeed::Studio,
            tracks: Vec::new(),
            emphasis: FirstOrder::default(),
            restore: FirstOrder::default(),
            turning: Default::default(),
            slips: [0.0; 2],
            slip: Lfo::default(),
            dice: Noise::new(NoiseColor::White, 48_000.0),
            late: 0.0,
            s_warmth: Smoother::new(30.0),
            s_wobble: Smoother::new(300.0),
            s_hiss: Smoother::new(30.0),
            set_to: -1.0,
            drive: 1.0,
            level: 1.0,
        }
    }
}

/// How loud the hiss is for its setting. Even steps on the knob are even steps
/// in dB, except that 0 is silence.
fn hiss_gain(hiss: f32) -> f32 {
    if hiss <= 0.0 {
        return 0.0;
    }
    // the noise itself is at -12 dBFS
    10f32.powf((40.0 * hiss - 85.0 + 12.0) / 20.0)
}

impl Tape {
    /// Warmth, wobble and hiss, each `0..=1`.
    pub fn new(warmth: f32, wobble: f32, hiss: f32) -> Result<Self, OutOfRange> {
        let mut t = Self::default();
        t.set(warmth, wobble, hiss)?;
        Ok(t)
    }

    /// Warmth, wobble and hiss, each `0..=1`. Smoothed.
    pub fn set(&mut self, warmth: f32, wobble: f32, hiss: f32) -> Result<(), OutOfRange> {
        in_ranges(&[warmth, wobble, hiss], &[(0.0, 1.0); 3])?;
        self.warmth = warmth;
        self.wobble = wobble;
        self.hiss = hiss;
        Ok(())
    }

    /// How fast the tape runs (default [`TapeSpeed::Studio`]). Meant for a switch:
    /// it isn't smoothed.
    pub fn set_speed(&mut self, speed: TapeSpeed) {
        if speed != self.speed {
            self.speed = speed;
            self.set_machine();
        }
    }

    /// The delay in samples: report it to the host.
    pub fn latency(&self) -> usize {
        self.tracks
            .first()
            .map_or(0, |t| t.over.latency() + self.travel())
    }

    /// From head to head, in samples.
    fn travel(&self) -> usize {
        (TRAVEL_MS * 0.001 * self.sr).ceil() as usize
    }

    fn set_machine(&mut self) {
        let machine = self.speed.machine();
        self.emphasis = FirstOrder::emphasis(machine.emphasis_db, self.sr * FACTOR as f64);
        self.restore = self.emphasis.undone();
        let top = machine.top.min((0.45 * self.sr) as f32);
        for track in &mut self.tracks {
            let (hz, db) = machine.bump;
            track.bump.set(EqShape::Bell, hz, 0.8, db, self.sr);
            track.top.set(EqShape::LowPass, top, 0.75, 0.0, self.sr);
        }
    }

    /// Allocates the tape. Call off the audio thread.
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        self.sr = sample_rate.max(1_000.0);
        // twice the travel, since the wobble goes as far one way as the other
        let longest = 2 * self.travel() * FACTOR;
        let track = Track {
            over: Oversampler::new(FACTOR, FACTOR, Phase::Linear),
            boosted: [0.0; 2],
            restored: [0.0; 2],
            tape: DelayLine::new(longest),
            hiss: Noise::new(NoiseColor::White, self.sr),
            bump: EqBand::new(),
            top: EqBand::new(),
        };
        self.tracks = vec![track; channels.min(MAX_FX_CHANNELS)];
        for s in [&mut self.s_warmth, &mut self.s_wobble, &mut self.s_hiss] {
            s.set_sample_rate(self.sr);
        }
        self.set_machine();
        self.reset();
    }

    /// Winds the tape back: clears what's on it and jumps the settings to their
    /// targets.
    pub fn reset(&mut self) {
        for (i, track) in self.tracks.iter_mut().enumerate() {
            track.over.reset();
            track.boosted = [0.0; 2];
            track.restored = [0.0; 2];
            track.tape.clear();
            // each track has a hiss of its own, so it surrounds you in stereo
            track.hiss.seed(i as u32 * 7_919 + 1);
            track.bump.reset();
            track.top.reset();
        }
        self.turning = Default::default();
        self.slips = [0.0; 2];
        self.slip = Lfo::default();
        self.dice.seed(12_345);
        self.s_warmth.reset(self.warmth);
        self.s_wobble.reset(self.wobble);
        self.s_hiss.reset(hiss_gain(self.hiss));
        self.late = (self.travel() * FACTOR) as f32;
    }

    /// Works out the drive for a warmth, and the level that goes with it.
    fn set_warmth(&mut self, warmth: f32) {
        self.set_to = warmth;
        // from next to nothing to 14 dB into the tape
        self.drive = 0.05 * 100f32.powf(warmth);
        // the curve is tanh: bring what sits at the usual level back to it
        self.level = USUAL_LEVEL / (self.drive * USUAL_LEVEL).tanh();
    }

    /// How late the tape is after the next sample, in samples at the higher rate.
    #[inline]
    fn next_late(&mut self) -> f32 {
        let sr = self.sr as f32;
        self.s_wobble.set_target(self.wobble);
        let wobble = self.s_wobble.next_sample();
        let mut ms = 0.0;
        for (lfo, (hz, depth)) in self.turning.iter_mut().zip(TURNING) {
            ms += depth * lfo.at(0.0);
            lfo.advance(hz, sr);
        }
        // slips: a smooth line from one random point to the next
        let before = self.slip;
        self.slip.advance(SLIPS_HZ, sr);
        if self.slip.phase < before.phase {
            // the noise is uniform up to about 0.43 either way
            self.slips = [self.slips[1], self.dice.next_sample() / 0.434];
        }
        let t = self.slip.phase as f32;
        let ease = t * t * (3.0 - 2.0 * t);
        ms += SLIP_MS * (self.slips[0] + (self.slips[1] - self.slips[0]) * ease);
        // squared, so the lower half of the knob has the fine steps
        let ms = ms * wobble * wobble;
        FACTOR as f32 * (self.travel() as f32 + ms * 0.001 * sr)
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        self.s_warmth.set_target(self.warmth);
        let warmth = self.s_warmth.next_sample();
        if warmth != self.set_to {
            self.set_warmth(warmth);
        }
        self.s_hiss.set_target(hiss_gain(self.hiss));
        let hiss = self.s_hiss.next_sample();
        // all tracks are on the same tape, so they wobble together
        let from = self.late;
        self.late = self.next_late();
        let step = (self.late - from) / FACTOR as f32;

        let (emphasis, restore) = (self.emphasis, self.restore);
        let (drive, level) = (self.drive, self.level);
        for (x, track) in frame.iter_mut().zip(&mut self.tracks) {
            let Track {
                over,
                boosted,
                restored,
                tape,
                ..
            } = track;
            let mut late = from;
            let y = over.process(flush(*x), |x| {
                // record: the highs go on louder, so they saturate first...
                let x = emphasis.process(boosted, x);
                tape.push((drive * x).tanh() * level);
                // ...and play back what went on a moment ago, evened out again
                late += step;
                restore.process(restored, tape.read(late))
            });
            let y = y + track.hiss.next_sample() * hiss;
            *x = track.top.process(track.bump.process(y));
        }
    }

    /// Processes planar channel slices in place.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        for_each_frame(channels, |f| self.process_frame(f));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::{amplitude_at, sine};
    use crate::gain_to_db;

    fn tape(warmth: f32, wobble: f32, hiss: f32, speed: TapeSpeed) -> Tape {
        let mut t = Tape::new(warmth, wobble, hiss).unwrap();
        t.set_speed(speed);
        t.prepare(48_000.0, 1);
        t
    }

    /// A tone through it, once settled.
    fn play(t: &mut Tape, hz: f32, amplitude: f32) -> Vec<f32> {
        let mut x = sine(52_800, hz, amplitude);
        t.process(&mut [&mut x[..]]);
        x.split_off(4_800)
    }

    #[test]
    fn with_everything_down_it_is_only_late() {
        let mut t = tape(0.0, 0.0, 0.0, TapeSpeed::Master);
        let late = t.latency();
        let input = sine(52_800, 1_000.0, 0.5);
        let x = play(&mut t, 1_000.0, 0.5);
        for i in 0..48_000 {
            let want = input[i + 4_800 - late];
            assert!((x[i] - want).abs() < 0.05, "{i}: {} {want}", x[i]);
        }
        for hz in [300.0, 1_000.0, 5_000.0, 10_000.0] {
            let got = gain_to_db(amplitude_at(&play(&mut t, hz, 0.1), hz) / 0.1);
            assert!(got.abs() < 0.8, "{hz} Hz: {got} dB");
        }
        t.reset();
        let mut silence = [0.0f32; 4_800];
        t.process(&mut [&mut silence[..]]);
        assert!(silence.iter().all(|x| *x == 0.0));
    }

    #[test]
    fn warmth_rounds_off_loud_sound_and_keeps_the_usual_level() {
        // the third overtone against the tone, in dB
        let third = |warmth, amplitude| {
            let x = play(
                &mut tape(warmth, 0.0, 0.0, TapeSpeed::Studio),
                440.0,
                amplitude,
            );
            gain_to_db(amplitude_at(&x, 1_320.0) / amplitude_at(&x, 440.0))
        };
        assert!(third(0.0, 0.5) < -70.0);
        assert!(
            (-50.0..-25.0).contains(&third(0.5, 0.5)),
            "{}",
            third(0.5, 0.5)
        );
        assert!(third(1.0, 0.5) > -20.0);
        assert!(third(1.0, 0.01) < -60.0);
        for warmth in [0.0, 0.3, 0.6, 1.0] {
            let x = play(&mut tape(warmth, 0.0, 0.0, TapeSpeed::Studio), 440.0, 0.25);
            let got = gain_to_db(amplitude_at(&x, 440.0) / 0.25);
            assert!(got.abs() < 1.5, "{warmth}: {got} dB");
        }
        // the highs give way first
        let squash = |hz| {
            let mut t = tape(0.7, 0.0, 0.0, TapeSpeed::Studio);
            amplitude_at(&play(&mut t, hz, 0.5), hz) / amplitude_at(&play(&mut t, hz, 0.01), hz)
        };
        assert!(squash(10_000.0) < 0.9 * squash(500.0));
    }

    #[test]
    fn nothing_folds_back() {
        // the third overtone of 11 kHz is at 33, which would fold to 15
        let mut t = tape(1.0, 0.0, 0.0, TapeSpeed::Master);
        let x = play(&mut t, 11_000.0, 0.5);
        let folded = gain_to_db(amplitude_at(&x, 15_000.0) / amplitude_at(&x, 11_000.0));
        assert!(folded < -60.0, "{folded}");
    }

    #[test]
    fn slower_tape_is_duller_with_a_bump_in_the_bass() {
        let gain = |speed, hz: f32| {
            let mut t = tape(0.0, 0.0, 0.0, speed);
            gain_to_db(amplitude_at(&play(&mut t, hz, 0.1), hz) / 0.1)
        };
        let highs = [
            TapeSpeed::Master,
            TapeSpeed::Studio,
            TapeSpeed::Home,
            TapeSpeed::Cassette,
        ]
        .map(|speed| gain(speed, 14_000.0));
        assert!(highs.windows(2).all(|w| w[1] < w[0] - 0.4), "{highs:?}");
        assert!(highs[3] < -8.0);
        assert!((gain(TapeSpeed::Studio, 60.0) - 2.0).abs() < 0.2);
    }

    /// How far the pitch of a 1 kHz tone strays, in cents, from the times it
    /// crosses zero.
    fn strays(wobble: f32) -> f64 {
        let mut t = tape(0.0, wobble, 0.0, TapeSpeed::Studio);
        let mut x = sine(48_000 * 6, 1_000.0, 0.5);
        t.process(&mut [&mut x[..]]);
        let crossings: Vec<f64> = (4_800..x.len() - 1)
            .filter(|&i| x[i] <= 0.0 && x[i + 1] > 0.0)
            .map(|i| i as f64 + f64::from(x[i] / (x[i] - x[i + 1])))
            .collect();
        crossings
            .windows(21)
            .map(|w| (1_200.0 * (960.0 / (w[20] - w[0])).log2()).abs())
            .fold(0.0, f64::max)
    }

    #[test]
    fn wobble_bends_the_pitch_by_as_much_as_it_says() {
        let [still, kept, worn] = [0.0, 0.3, 1.0].map(strays);
        assert!(still < 0.05, "{still}");
        assert!((0.5..4.0).contains(&kept), "{kept}");
        assert!((12.0..30.0).contains(&worn), "{worn}");
    }

    #[test]
    fn hiss_is_as_loud_as_it_says_and_differs_by_side() {
        let mut t = Tape::new(0.0, 0.0, 1.0).unwrap();
        t.set_speed(TapeSpeed::Master);
        t.prepare(48_000.0, 2);
        let (mut l, mut r) = (vec![0.0f32; 48_000], vec![0.0f32; 48_000]);
        t.process(&mut [&mut l, &mut r]);
        let mean = |a: &[f32], b: &[f32]| {
            a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>() / a.len() as f32
        };
        let level = 0.5 * gain_to_db(mean(&l, &l));
        assert!((level + 45.0).abs() < 1.5, "{level}");
        assert!(mean(&l, &r).abs() < 0.05 * mean(&l, &l));
    }

    #[test]
    fn settings_glide_and_nonsense_is_harmless() {
        assert!(Tape::new(1.1, 0.0, 0.0).is_err());
        assert!(Tape::new(0.0, f32::NAN, 0.0).is_err());
        for sr in [8_000.0, 44_100.0, 192_000.0] {
            let mut t = Tape::new(1.0, 1.0, 1.0).unwrap();
            t.prepare(sr, 2);
            t.process_frame(&mut [f32::NAN, f32::INFINITY]);
            let mut x = sine(sr as usize, 1_000.0, 1.0);
            t.process(&mut [&mut x[..]]);
            assert!(x.iter().all(|v| v.abs() < 4.0));
        }
        let mut t = tape(0.0, 0.0, 0.0, TapeSpeed::Studio);
        let mut x = sine(24_000, 100.0, 0.5);
        for (n, block) in x.chunks_mut(480).enumerate() {
            let v = if n % 2 == 0 { 1.0 } else { 0.0 };
            t.set(v, v, 0.0).unwrap();
            t.process(&mut [block]);
        }
        let jump = x
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.03, "{jump}");
    }
}
