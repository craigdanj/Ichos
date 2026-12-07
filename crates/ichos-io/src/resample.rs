use std::f64::consts::PI;

/// Taps on each side of the interpolation point (at unity ratio).
const HALF_TAPS: usize = 32;
/// Kaiser window shape: ~80 dB stopband.
const BETA: f64 = 8.0;

/// Converts `input` from `from` Hz to `to` Hz with a Kaiser-windowed sinc
/// filter. When downsampling, the filter cutoff drops to the new Nyquist
/// frequency so nothing aliases. Offline: allocates the output.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64; // input samples per output sample
    let out_len = ((input.len() as f64) / ratio).round() as usize;
    // Cutoff relative to the input Nyquist, slightly below 1 for a transition band.
    let cutoff = (1.0 / ratio).min(1.0) * 0.95;
    let half = (HALF_TAPS as f64 / cutoff).ceil() as isize;
    let i0_beta = bessel_i0(BETA);

    let mut out = Vec::with_capacity(out_len);
    for n in 0..out_len {
        let t = n as f64 * ratio;
        let center = t.floor() as isize;
        let mut acc = 0.0f64;
        for k in (center - half + 1)..=(center + half) {
            let Some(&x) = usize::try_from(k).ok().and_then(|k| input.get(k)) else {
                continue;
            };
            let d = t - k as f64;
            let w = d / half as f64;
            if w.abs() >= 1.0 {
                continue;
            }
            let window = bessel_i0(BETA * (1.0 - w * w).sqrt()) / i0_beta;
            acc += x as f64 * cutoff * sinc(cutoff * d) * window;
        }
        out.push(acc as f32);
    }
    out
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Zeroth-order modified Bessel function of the first kind (series).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, half) = (1.0, 1.0, x / 2.0);
    for k in 1..50 {
        term *= (half / k as f64).powi(2);
        sum += term;
        if term < sum * 1e-12 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, rate: u32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| (2.0 * PI * freq * i as f64 / rate as f64).sin() as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn upsampling_keeps_frequency_and_level() {
        let input = sine(1000.0, 44_100, 44_100);
        let out = resample(&input, 44_100, 48_000);
        assert_eq!(out.len(), 48_000);
        let expected = sine(1000.0, 48_000, 48_000);
        let middle = 1000..47_000;
        let err: f32 = out[middle.clone()]
            .iter()
            .zip(&expected[middle.clone()])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(err < 1e-3, "max error {err}");
    }

    #[test]
    fn downsampling_removes_content_above_new_nyquist() {
        // 15 kHz can't exist at 22.05 kHz; it must be filtered, not folded to 7.05 kHz.
        let input = sine(15_000.0, 48_000, 48_000);
        let out = resample(&input, 48_000, 22_050);
        let level = rms(&out[1000..out.len() - 1000]);
        assert!(level < 1e-3, "alias level {level} (should be below -60 dB)");

        let pass = resample(&sine(1000.0, 48_000, 48_000), 48_000, 22_050);
        assert!((rms(&pass[1000..20_000]) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
    }
}
