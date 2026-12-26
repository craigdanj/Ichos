//! Converting a running signal from one sample rate to another.

use std::f64::consts::PI;

/// Positions between two samples the filter is worked out for; between those
/// it's interpolated.
const PHASES: usize = 256;
/// Samples on each side of an output that shape it, at the lower rate.
const REACH: usize = 24;
/// Samples that can wait to be pulled.
const WAITING: usize = 1024;

/// Converts a stream between two fixed sample rates with a windowed sinc:
/// flat to about 0.42 of the lower rate, and about 70 dB down where the rates
/// would alias.
///
/// [`push`](Self::push) each input sample, then [`pull`](Self::pull) until
/// there's no more. Output `n` is the input at the time `n / to`, so it comes
/// [`look_ahead`](Self::look_ahead) input samples late. Pushing and pulling are
/// real-time safe. For whole files, `ichos::io::resample` is better.
///
/// ```
/// use ichos_dsp::RateConverter;
///
/// let mut up = RateConverter::new(44_100.0, 48_000.0);
/// let mut out = Vec::new();
/// for _ in 0..441 {
///     up.push(0.5);
///     while let Some(y) = up.pull() {
///         out.push(y);
///     }
/// }
/// assert!((out[300] - 0.5).abs() < 1e-3);
/// ```
#[derive(Debug, Clone)]
pub struct RateConverter {
    from: u64,
    to: u64,
    reach: usize,
    /// By phase, `2 * reach` weights each, and one phase more.
    table: Vec<f32>,
    /// Twice over, so any stretch is in one piece.
    past: Vec<f32>,
    size: usize,
    /// Inputs so far.
    pushed: u64,
    /// Where the next output is: whole inputs, and `to`ths of one.
    whole: u64,
    part: u64,
}

impl RateConverter {
    /// Rates are rounded to whole Hz.
    pub fn new(from: f64, to: f64) -> Self {
        let whole = |r: f64| (r.round() as u64).clamp(1, 10_000_000);
        let (from, to) = (whole(from), whole(to));
        // when going down, the filter is that much longer
        let ratio = (to as f64 / from as f64).min(1.0);
        let reach = (REACH as f64 / ratio).ceil() as usize;
        let cutoff = 0.94 * ratio;
        let window = |x: f64| {
            // Kaiser
            let bessel = |x: f64| {
                let (mut sum, mut term) = (1.0, 1.0);
                for k in 1..40 {
                    term *= (x / (2.0 * f64::from(k))).powi(2);
                    sum += term;
                }
                sum
            };
            let beta = 6.8;
            bessel(beta * (1.0 - x * x).max(0.0).sqrt()) / bessel(beta)
        };
        let mut table = Vec::with_capacity((PHASES + 1) * 2 * reach);
        for phase in 0..=PHASES {
            let between = phase as f64 / PHASES as f64;
            let row = (0..2 * reach).map(|i| {
                let t = i as f64 - (reach - 1) as f64 - between;
                let x = PI * cutoff * t;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                sinc * window(t / reach as f64)
            });
            // exactly 1 for a steady input
            let row: Vec<f64> = row.collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|w| (w / sum) as f32));
        }
        let size = 2 * reach + WAITING;
        Self {
            from,
            to,
            reach,
            table,
            past: vec![0.0; 2 * size],
            size,
            pushed: 0,
            whole: 0,
            part: 0,
        }
    }

    /// How many input samples past an output's time it takes to work it out.
    pub fn look_ahead(&self) -> usize {
        self.reach
    }

    /// Forgets the past and starts from time 0.
    pub fn reset(&mut self) {
        self.past.fill(0.0);
        (self.pushed, self.whole, self.part) = (0, 0, 0);
    }

    /// Takes one input. At most about a thousand can wait to be pulled; past
    /// that, the oldest are lost.
    #[inline]
    pub fn push(&mut self, x: f32) {
        let at = (self.pushed % self.size as u64) as usize;
        self.past[at] = x;
        self.past[at + self.size] = x;
        self.pushed += 1;
    }

    /// The next output, if the inputs for it are in.
    #[inline]
    pub fn pull(&mut self) -> Option<f32> {
        let end = self.whole + self.reach as u64;
        if self.pushed <= end {
            return None;
        }
        // from `whole - reach + 1`, which may be before the start
        let count = 2 * self.reach;
        let size = self.size as u64;
        let first = ((end + 1 + size - count as u64) % size) as usize;
        let past = &self.past[first..first + count];
        let place = self.part as f32 / self.to as f32 * PHASES as f32;
        let phase = place as usize;
        let between = place - phase as f32;
        let (a, b) = self.table[phase * count..][..2 * count].split_at(count);
        let mut sums = [0.0f32; 8];
        for ((x, a), b) in past.chunks(8).zip(a.chunks(8)).zip(b.chunks(8)) {
            for (((s, x), a), b) in sums.iter_mut().zip(x).zip(a).zip(b) {
                *s += x * (a + (b - a) * between);
            }
        }
        self.part += self.from;
        self.whole += self.part / self.to;
        self.part %= self.to;
        Some(sums.iter().sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(from: f64, to: f64, hz: f64, count: usize) -> Vec<f32> {
        let mut c = RateConverter::new(from, to);
        let mut out = Vec::new();
        for i in 0..count {
            c.push((i as f64 * hz / from * 2.0 * PI).sin() as f32);
            while let Some(y) = c.pull() {
                out.push(y);
            }
        }
        out
    }

    #[test]
    fn tones_keep_their_time_and_level() {
        for (from, to) in [
            (44_100.0, 48_000.0),
            (48_000.0, 44_100.0),
            (96_000.0, 48_000.0),
            (48_000.0, 192_000.0),
            (48_000.0, 48_000.0),
        ] {
            for hz in [100.0, 5_000.0, 17_000.0] {
                let out = convert(from, to, hz, 20_000);
                let expected = (20_000 - 24) as f64 * to / from;
                assert!((out.len() as f64 - expected).abs() < 60.0);
                for (n, y) in out.iter().enumerate().skip(500) {
                    let want = (n as f64 * hz / to * 2.0 * PI).sin() as f32;
                    assert!((y - want).abs() < 3e-3, "{from} {to} {hz} {n}: {y} {want}");
                }
            }
        }
    }

    #[test]
    fn what_would_alias_is_removed() {
        let out = convert(96_000.0, 48_000.0, 27_000.0, 20_000);
        let loud = out[500..].iter().fold(0.0f32, |m, y| m.max(y.abs()));
        assert!(loud < 5e-4, "{loud}");
    }

    #[test]
    fn reset_starts_again() {
        let mut c = RateConverter::new(44_100.0, 48_000.0);
        let mut run = || {
            let mut out = Vec::new();
            for i in 0..500 {
                c.push((i as f32 * 0.1).sin());
                out.extend(std::iter::from_fn(|| c.pull()));
            }
            c.reset();
            out
        };
        assert_eq!(run(), run());
    }
}
