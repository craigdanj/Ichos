//! Oversampling done by the wrapper: see [`Plugin::OVERSAMPLING`](crate::Plugin::OVERSAMPLING).

pub use ichos_dsp::Phase;

/// How many times the sample rate a plugin's [`process`](crate::Plugin::process)
/// runs at, and the filters the wrapper uses to get there and back.
///
/// Distortion, saturation and other nonlinear processing makes harmonics
/// above half the sample rate, which fold back down as aliasing: inharmonic
/// tones that sound harsh. Running at 2×, 4× or more leaves room for them,
/// and the wrapper filters them out on the way back down.
///
/// ```
/// # use ichos_core::Oversampling;
/// assert_eq!(Oversampling::linear(4).factor(), 4);
/// assert_eq!(Oversampling::NONE.factor(), 1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Oversampling {
    factor: usize,
    phase: Phase,
}

impl Oversampling {
    /// Runs at the host's rate.
    pub const NONE: Self = Self {
        factor: 1,
        phase: Phase::Linear,
    };

    /// `factor` × the host's rate (2, 4, 8 or 16) with linear-phase filters:
    /// no phase change, a little more latency (which the wrapper reports to
    /// the host, so it's compensated).
    ///
    /// # Panics
    /// At compile time in a `const`, if `factor` isn't 1, 2, 4, 8 or 16.
    pub const fn linear(factor: usize) -> Self {
        assert!(
            matches!(factor, 1 | 2 | 4 | 8 | 16),
            "oversampling factor must be 1, 2, 4, 8 or 16"
        );
        Self {
            factor,
            phase: Phase::Linear,
        }
    }

    /// `factor` × the host's rate with minimum-phase filters: a few samples
    /// of latency and about a quarter of the filtering work, with some phase
    /// shift near the top of the audible band. Suits live playing (guitar
    /// amps) where latency matters more.
    ///
    /// # Panics
    /// As [`Oversampling::linear`].
    pub const fn minimum_phase(factor: usize) -> Self {
        assert!(
            matches!(factor, 1 | 2 | 4 | 8 | 16),
            "oversampling factor must be 1, 2, 4, 8 or 16"
        );
        Self {
            factor,
            phase: Phase::Minimum,
        }
    }

    pub const fn factor(self) -> usize {
        self.factor
    }

    pub const fn phase(self) -> Phase {
        self.phase
    }
}

impl Default for Oversampling {
    fn default() -> Self {
        Self::NONE
    }
}
