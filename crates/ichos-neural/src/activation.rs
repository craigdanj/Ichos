//! The curves between a network's layers, written so the compiler can work on
//! several values at once.

/// A curve, by its name in the files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Activation {
    Tanh,
    /// An approximation some models are trained with.
    FastTanh,
    HardTanh,
    /// Slopes below 0.
    Relu(f32),
    Sigmoid,
    Silu,
    HardSwish,
    /// Bounds, then the slopes beyond them.
    LeakyHardTanh {
        low: f32,
        high: f32,
        low_slope: f32,
        high_slope: f32,
    },
    SoftSign,
}

/// `e^x`, within 2 parts in 10 million where the result is a normal number.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.clamp(-87.0, 88.0);
    // the nearest whole power of two, by letting the sum round it
    const ROUND: f32 = 12_582_912.0; // 1.5 * 2^23
    let sum = x * std::f32::consts::LOG2_E + ROUND;
    let n = sum - ROUND;
    let r = x - n * 0.693_145_75 - n * 1.428_606_8e-6;
    let p = 1.0
        + r * (1.0
            + r * (0.5
                + r * (0.166_666_57 + r * (0.041_666_55 + r * (0.008_333_6 + r * 0.001_389)))));
    let power = f32::from_bits((sum.to_bits() << 23).wrapping_add(127 << 23));
    p * power
}

#[inline(always)]
pub(crate) fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + exp(-x))
}

#[inline(always)]
pub(crate) fn tanh(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp(2.0 * x))
}

#[inline(always)]
fn fast_tanh(x: f32) -> f32 {
    let a = x.abs();
    let x2 = x * x;
    x * (2.455_507_5 + 2.455_507_5 * a + (0.893_229_85 + 0.821_226_7 * a) * x2)
        / (2.445_066_3 + (2.445_066_3 + x2) * (x + 0.814_642_7 * x * a).abs())
}

#[inline(always)]
fn each(values: &mut [f32], f: impl Fn(f32) -> f32) {
    for v in values {
        *v = f(*v);
    }
}

impl Activation {
    pub(crate) fn apply(self, values: &mut [f32]) {
        match self {
            Self::Tanh => each(values, tanh),
            Self::FastTanh => each(values, fast_tanh),
            Self::HardTanh => each(values, |x| x.clamp(-1.0, 1.0)),
            Self::Relu(slope) => each(values, |x| if x > 0.0 { x } else { slope * x }),
            Self::Sigmoid => each(values, sigmoid),
            Self::Silu => each(values, |x| x * sigmoid(x)),
            Self::HardSwish => each(values, |x| x * (x + 3.0).clamp(0.0, 6.0) / 6.0),
            Self::LeakyHardTanh {
                low,
                high,
                low_slope,
                high_slope,
            } => each(values, |x| {
                if x < low {
                    (x - low) * low_slope + low
                } else if x > high {
                    (x - high) * high_slope + high
                } else {
                    x
                }
            }),
            Self::SoftSign => each(values, |x| x / (1.0 + x.abs())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_curves_are_close_to_the_real_ones() {
        for i in -40_000..=40_000 {
            let x = i as f32 * 0.0005;
            assert!((tanh(x) - x.tanh()).abs() < 4e-7, "{x}");
            assert!((fast_tanh(x) - x.tanh()).abs() < 3e-3, "{x}");
            let real = 1.0 / (1.0 + (-x).exp());
            assert!((sigmoid(x) - real).abs() < 4e-7, "{x}");
            assert!((exp(x) / x.exp() - 1.0).abs() < 1e-6, "{x}");
        }
        assert_eq!((tanh(1e9), tanh(-1e9)), (1.0, -1.0));
        assert_eq!((sigmoid(1e9), sigmoid(-1e9) < 1e-30), (1.0, true));
    }

    #[test]
    fn shapes() {
        let at = |a: Activation, x: f32| {
            let mut v = [x];
            a.apply(&mut v);
            v[0]
        };
        assert_eq!(at(Activation::Relu(0.01), -2.0), -0.02);
        assert_eq!(at(Activation::Relu(0.0), 2.0), 2.0);
        assert_eq!(at(Activation::HardTanh, -3.0), -1.0);
        assert_eq!(at(Activation::HardSwish, 1.0), 4.0 / 6.0);
        assert_eq!(at(Activation::HardSwish, -4.0), 0.0);
        assert_eq!(at(Activation::SoftSign, -1.0), -0.5);
        let leaky = Activation::LeakyHardTanh {
            low: -1.0,
            high: 1.0,
            low_slope: 0.5,
            high_slope: 0.25,
        };
        let bent = [-3.0, 0.5, 5.0].map(|x| at(leaky, x));
        assert_eq!(bent, [-2.0, 0.5, 2.0]);
    }
}
