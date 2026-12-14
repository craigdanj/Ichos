//! An eight-line feedback delay network reverb.

use super::{DelayLine, Lfo, MAX_FX_CHANNELS, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;

const LINES: usize = 8;
/// Line lengths in ms: spread between 31 and 74 ms with no common ratios,
/// so their echoes never line up into a pitched ring.
const LINE_MS: [f32; LINES] = [31.3, 37.9, 41.7, 47.3, 53.9, 59.1, 67.3, 73.7];
/// Slow, unrelated modulation rates for each line (Hz).
const LINE_LFO_HZ: [f32; LINES] = [0.13, 0.21, 0.17, 0.29, 0.11, 0.23, 0.19, 0.31];
/// Input diffusers per channel (ms), applied in series.
const DIFFUSER_MS: [f32; 4] = [4.71, 3.59, 12.73, 9.31];
/// Early reflections: (ms after predelay, gain) per tap.
const EARLY: [(f32, f32); 6] = [
    (7.1, 0.42),
    (11.9, 0.33),
    (17.3, 0.27),
    (23.9, 0.21),
    (31.1, 0.16),
    (38.3, 0.12),
];
const MAX_PREDELAY_MS: f32 = 200.0;
/// Deepest delay modulation, ms either side.
const MAX_MOD_MS: f32 = 0.6;

#[derive(Debug, Clone, Default)]
struct AllPass {
    line: DelayLine,
    len: usize,
}

impl AllPass {
    #[inline]
    fn tick(&mut self, x: f32, g: f32) -> f32 {
        let d = self.line.tap(self.len - 1);
        let v = x + g * d;
        self.line.push(flush(v));
        d - g * v
    }
}

/// A stereo feedback-delay-network reverb.
///
/// Signal path: predelay → four series all-pass diffusers per channel →
/// eight modulated delay lines mixed by an orthogonal (Hadamard) matrix.
/// Each line has a gain and an absorption filter computed from its length,
/// so lows decay over the RT60 and highs over a shorter time set by the
/// damping frequency, the same for every line, as in real rooms. Six early
/// reflections, slightly different per side, are added to the late tail.
/// Left and right outputs take orthogonal combinations of the lines, which
/// keeps the tail wide even from a mono source.
#[derive(Debug, Clone)]
pub struct Reverb {
    sr: f32,
    channels: usize,
    predelay: Vec<DelayLine>,
    diffusers: Vec<[AllPass; 4]>,
    lines: [DelayLine; LINES],
    line_len: [f32; LINES],
    gain: [f32; LINES],
    damp_state: [f32; LINES],
    /// Per-line pole of the absorption filter.
    damp_pole: [f32; LINES],
    lfos: [Lfo; LINES],
    // settings
    rt60: f32,
    mix: f32,
    damping: f32,
    predelay_ms: f32,
    diffusion: f32,
    modulation: f32,
    s_mix: Smoother,
    s_predelay: Smoother,
    s_diffusion: Smoother,
    s_modulation: Smoother,
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            sr: 48_000.0,
            channels: 0,
            predelay: Vec::new(),
            diffusers: Vec::new(),
            lines: Default::default(),
            line_len: [0.0; LINES],
            gain: [0.0; LINES],
            damp_state: [0.0; LINES],
            damp_pole: [0.0; LINES],
            lfos: [Lfo::default(); LINES],
            rt60: 2.0,
            mix: 0.25,
            damping: 6000.0,
            predelay_ms: 15.0,
            diffusion: 0.7,
            modulation: 0.3,
            s_mix: Smoother::new(20.0),
            s_predelay: Smoother::new(80.0),
            s_diffusion: Smoother::new(30.0),
            s_modulation: Smoother::new(30.0),
        }
    }
}

impl Reverb {
    /// Decay (RT60) `0.1..=15` s, mix `0..=1`, damping `500..=16000` Hz,
    /// predelay `0..=200` ms, diffusion `0..=1`, modulation `0..=1`.
    pub fn set(
        &mut self,
        rt60: f32,
        mix: f32,
        damping_hz: f32,
        predelay_ms: f32,
        diffusion: f32,
        modulation: f32,
    ) -> Result<(), OutOfRange> {
        in_ranges(
            &[rt60, mix, damping_hz, predelay_ms, diffusion, modulation],
            &[
                (0.1, 15.0),
                (0.0, 1.0),
                (500.0, 16_000.0),
                (0.0, MAX_PREDELAY_MS),
                (0.0, 1.0),
                (0.0, 1.0),
            ],
        )?;
        let decay_changed = rt60 != self.rt60 || damping_hz != self.damping;
        self.rt60 = rt60;
        self.mix = mix;
        self.damping = damping_hz;
        self.predelay_ms = predelay_ms;
        self.diffusion = diffusion;
        self.modulation = modulation;
        if decay_changed {
            self.update_decay();
        }
        Ok(())
    }

    /// Decay time at the top of the spectrum, relative to `rt60`: `damping`
    /// is roughly where the decay starts to shorten.
    fn high_ratio(&self) -> f32 {
        (self.damping / 16_000.0).powf(0.8).clamp(0.02, 1.0)
    }

    fn update_decay(&mut self) {
        let rt_high = self.rt60 * self.high_ratio();
        for i in 0..LINES {
            // −60 dB after rt60 seconds: each pass through a line of length
            // L loses 60·L/(sr·rt60) dB. Low frequencies decay over rt60,
            // the highest over rt_high; a one-pole low-pass per line with
            // those gains at DC and Nyquist keeps the two decay times
            // consistent across lines of different lengths.
            let g0 = 10f32.powf(-3.0 * self.line_len[i] / (self.sr * self.rt60));
            let g1 = 10f32.powf(-3.0 * self.line_len[i] / (self.sr * rt_high));
            self.gain[i] = g0;
            self.damp_pole[i] = if g0 + g1 > 0.0 {
                (g0 - g1) / (g0 + g1)
            } else {
                0.0
            };
        }
    }

    /// Allocates the network. Call off the audio thread.
    #[allow(clippy::needless_range_loop)]
    pub fn prepare(&mut self, sample_rate: f64, channels: usize) {
        let sample_rate = sample_rate as f32;
        self.sr = sample_rate;
        self.channels = channels.min(MAX_FX_CHANNELS);
        let ms = |m: f32| (m * 0.001 * sample_rate).round().max(2.0);
        let max_mod = ms(MAX_MOD_MS) as usize + 4;
        for i in 0..LINES {
            self.line_len[i] = ms(LINE_MS[i]);
            self.lines[i] = DelayLine::new(self.line_len[i] as usize + max_mod);
            // start each LFO at a different point
            self.lfos[i] = Lfo::default();
            self.lfos[i].advance(i as f32 * 0.137, 1.0);
        }
        let pre = ms(MAX_PREDELAY_MS + EARLY[EARLY.len() - 1].0 + 1.0) as usize;
        self.predelay = (0..self.channels).map(|_| DelayLine::new(pre)).collect();
        self.diffusers = (0..self.channels)
            .map(|c| {
                std::array::from_fn(|i| {
                    // the right side's diffusers are a little longer
                    let len = ms(DIFFUSER_MS[i] * (1.0 + 0.037 * c as f32)) as usize;
                    AllPass {
                        line: DelayLine::new(len + 1),
                        len,
                    }
                })
            })
            .collect();
        for s in [
            &mut self.s_mix,
            &mut self.s_predelay,
            &mut self.s_diffusion,
            &mut self.s_modulation,
        ] {
            s.set_sample_rate(sample_rate as f64);
        }
        self.update_decay();
        self.reset();
    }

    pub fn reset(&mut self) {
        for l in self.lines.iter_mut().chain(self.predelay.iter_mut()) {
            l.clear();
        }
        for d in self.diffusers.iter_mut().flatten() {
            d.line.clear();
        }
        self.damp_state = [0.0; LINES];
        self.s_mix.reset(self.mix);
        self.s_predelay.reset(self.predelay_ms);
        self.s_diffusion.reset(self.diffusion);
        self.s_modulation.reset(self.modulation);
    }

    /// Processes one frame in place. Channels past the prepared count pass through.
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        let n = self.channels.min(frame.len());
        if n == 0 || self.lines[0].max_delay() == 0 {
            return;
        }
        self.s_mix.set_target(self.mix);
        self.s_predelay.set_target(self.predelay_ms);
        self.s_diffusion.set_target(self.diffusion);
        self.s_modulation.set_target(self.modulation);
        let mix = self.s_mix.next_sample();
        let pre = self.s_predelay.next_sample() * 0.001 * self.sr;
        let diffusion = self.s_diffusion.next_sample();
        let mod_depth = self.s_modulation.next_sample() * MAX_MOD_MS * 0.001 * self.sr;
        let ms = 0.001 * self.sr;

        // predelay, early reflections and diffusion per input channel
        let mut early = [0.0f32; MAX_FX_CHANNELS];
        let mut diffused = [0.0f32; MAX_FX_CHANNELS];
        for c in 0..n {
            let line = &mut self.predelay[c];
            line.push(flush(frame[c]));
            let skew = if c % 2 == 1 { 1.07 } else { 1.0 };
            early[c] = EARLY
                .iter()
                .map(|(t, g)| line.read(pre + t * ms * skew) * g)
                .sum::<f32>();
            let mut x = line.read(pre.max(1.0));
            // all-passes keep the energy at any setting; diffusion sets how
            // far each one smears the signal (0 passes it straight through)
            for d in &mut self.diffusers[c] {
                x = d.tick(x, 0.75 * diffusion);
            }
            diffused[c] = x;
        }
        let left = diffused[0];
        let right = if n > 1 { diffused[1] } else { left };

        // read the lines (modulated), damp them
        let mut v = [0.0f32; LINES];
        for i in 0..LINES {
            let m = mod_depth * self.lfos[i].at(0.0);
            self.lfos[i].advance(LINE_LFO_HZ[i], self.sr);
            let y = self.lines[i].read(self.line_len[i] + m) * self.gain[i];
            let p = self.damp_pole[i];
            // DC gain 1 (the line gain is applied above), Nyquist (1-p)/(1+p)
            self.damp_state[i] = flush((1.0 - p) * y + p * self.damp_state[i]);
            v[i] = self.damp_state[i];
        }
        // outputs: two orthogonal sign patterns over the lines
        let (mut out_l, mut out_r) = (0.0, 0.0);
        for (i, x) in v.iter().enumerate() {
            out_l += x;
            out_r += if i & 1 == 0 { *x } else { -*x };
        }
        let scale = 1.0 / (LINES as f32).sqrt();
        // the late tail at about the dry level for a 2 s decay
        const LATE_GAIN: f32 = 0.5;
        // mix the lines with a normalized Hadamard matrix and feed them back
        hadamard8(&mut v);
        for (i, x) in v.iter().enumerate() {
            let input = if i & 2 == 0 { left } else { right } * 0.5;
            self.lines[i].push(flush(x * scale + input));
        }
        let late = [out_l * scale * LATE_GAIN, out_r * scale * LATE_GAIN];
        for c in 0..n {
            let wet = late[c % 2] + early[c];
            frame[c] = frame[c] * (1.0 - mix) + wet * mix;
        }
    }

    /// Processes planar channel slices in place.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        for_each_frame(channels, |f| self.process_frame(f));
    }
}

/// In-place fast Walsh–Hadamard transform of 8 values (unnormalized).
#[inline]
fn hadamard8(v: &mut [f32; LINES]) {
    let mut h = 1;
    while h < LINES {
        for i in (0..LINES).step_by(h * 2) {
            for j in i..i + h {
                let (a, b) = (v[j], v[j + h]);
                v[j] = a + b;
                v[j + h] = a - b;
            }
        }
        h *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse_response(rt60: f32, damping: f32, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let mut r = Reverb::default();
        r.set(rt60, 1.0, damping, 20.0, 0.7, 0.3).unwrap();
        r.prepare(48_000.0, 2);
        let n = (seconds * 48_000.0) as usize;
        let (mut l, mut rr) = (vec![0.0; n], vec![0.0; n]);
        l[0] = 1.0;
        rr[0] = 1.0;
        r.process(&mut [&mut l[..], &mut rr[..]]);
        (l, rr)
    }

    fn energy(x: &[f32]) -> f32 {
        x.iter().map(|v| v * v).sum()
    }

    #[test]
    fn predelay_and_measured_decay_matches_rt60() {
        let (l, r) = impulse_response(1.0, 16_000.0, 2.0);
        // nothing before the predelay plus the first reflection
        assert!(l[..900].iter().all(|x| *x == 0.0));
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        // energy in 100 ms windows 0.3 s apart should fall by about 18 dB
        let w = 4800;
        let a = energy(&l[14_400..14_400 + w]) + energy(&r[14_400..14_400 + w]);
        let b = energy(&l[28_800..28_800 + w]) + energy(&r[28_800..28_800 + w]);
        let db = 10.0 * (a / b).log10();
        assert!((12.0..24.0).contains(&db), "fell {db} dB in 0.3 s");
    }

    #[test]
    fn damping_shortens_the_highs_and_tail_is_wide() {
        let (bright, br) = impulse_response(3.0, 16_000.0, 1.5);
        let (dark, _) = impulse_response(3.0, 800.0, 1.5);
        // first difference is a crude high-pass
        let hf = |x: &[f32]| {
            x[24_000..]
                .windows(2)
                .map(|w| (w[1] - w[0]).powi(2))
                .sum::<f32>()
        };
        assert!(hf(&dark) < hf(&bright) * 0.2);
        // left and right tails are far from identical
        let late = 24_000..72_000;
        let corr: f32 = bright[late.clone()]
            .iter()
            .zip(&br[late.clone()])
            .map(|(a, b)| a * b)
            .sum();
        let norm = (energy(&bright[late.clone()]) * energy(&br[late])).sqrt();
        assert!((corr / norm).abs() < 0.5, "correlation {}", corr / norm);
    }

    #[test]
    fn longest_decay_stays_bounded_and_reset_silences() {
        let mut r = Reverb::default();
        r.set(15.0, 1.0, 16_000.0, 0.0, 1.0, 1.0).unwrap();
        r.prepare(44_100.0, 2);
        let (mut l, mut rr) = (
            crate::fx::noise(44_100 * 4, 9),
            crate::fx::noise(44_100 * 4, 10),
        );
        r.process(&mut [&mut l[..], &mut rr[..]]);
        assert!(l.iter().chain(&rr).all(|x| x.is_finite() && x.abs() < 50.0));
        r.reset();
        let (mut a, mut b) = (vec![0.0; 4800], vec![0.0; 4800]);
        r.process(&mut [&mut a[..], &mut b[..]]);
        assert!(a.iter().chain(&b).all(|x| *x == 0.0));
        assert_eq!(r.set(20.0, 0.5, 6000.0, 0.0, 0.5, 0.5), Err(OutOfRange));
    }
}
