//! Complex FFT with plans and scratch owned up front, so transforms never
//! allocate. Backed by `rustfft`.

use std::fmt;
use std::sync::Arc;

pub use rustfft::num_complex::Complex32;
use rustfft::{Fft as Plan, FftPlanner};

/// Why an [`Fft`] could not be created or run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FftError {
    /// The size is not a power of two in `16..=32768`.
    InvalidSize(usize),
    /// The data length doesn't match the transform size.
    WrongLength { expected: usize, got: usize },
}

impl fmt::Display for FftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize(n) => write!(f, "FFT size {n} is not a power of two in 16..=32768"),
            Self::WrongLength { expected, got } => {
                write!(f, "FFT expected {expected} values, got {got}")
            }
        }
    }
}

impl std::error::Error for FftError {}

/// A forward and inverse transform of one size.
///
/// The inverse is scaled by `1/n`, so `inverse(forward(x)) == x`.
pub struct Fft {
    forward: Arc<dyn Plan<f32>>,
    inverse: Arc<dyn Plan<f32>>,
    scratch: Vec<Complex32>,
    size: usize,
}

impl fmt::Debug for Fft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fft").field("size", &self.size).finish()
    }
}

impl Fft {
    /// Plans transforms of `size` points. Allocates; call off the audio thread.
    pub fn new(size: usize) -> Result<Self, FftError> {
        if !size.is_power_of_two() || !(16..=32768).contains(&size) {
            return Err(FftError::InvalidSize(size));
        }
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Ok(Self {
            forward,
            inverse,
            scratch: vec![Complex32::default(); scratch_len],
            size,
        })
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Transforms `data` in place (time to frequency, unscaled).
    pub fn forward(&mut self, data: &mut [Complex32]) -> Result<(), FftError> {
        self.check(data)?;
        self.forward.process_with_scratch(data, &mut self.scratch);
        Ok(())
    }

    /// Transforms `data` in place (frequency to time), scaled by `1/n`.
    pub fn inverse(&mut self, data: &mut [Complex32]) -> Result<(), FftError> {
        self.check(data)?;
        self.inverse.process_with_scratch(data, &mut self.scratch);
        let scale = self.size as f32;
        for x in data {
            *x /= scale;
        }
        Ok(())
    }

    fn check(&self, data: &[Complex32]) -> Result<(), FftError> {
        if data.len() == self.size {
            Ok(())
        } else {
            Err(FftError::WrongLength {
                expected: self.size,
                got: data.len(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_sine_bin() {
        let n = 64;
        let mut fft = Fft::new(n).unwrap();
        let input: Vec<Complex32> = (0..n)
            .map(|i| {
                Complex32::new(
                    (std::f32::consts::TAU * 4.0 * i as f32 / n as f32).sin(),
                    0.0,
                )
            })
            .collect();
        let mut data = input.clone();
        fft.forward(&mut data).unwrap();
        // a sine at bin 4 puts n/2 magnitude in bins 4 and n-4
        assert!((data[4].norm() - n as f32 / 2.0).abs() < 1e-3);
        assert!(data[5].norm() < 1e-3);
        fft.inverse(&mut data).unwrap();
        for (a, b) in data.iter().zip(&input) {
            assert!((a - b).norm() < 1e-5);
        }
    }

    #[test]
    fn rejects_bad_sizes() {
        assert_eq!(Fft::new(100).unwrap_err(), FftError::InvalidSize(100));
        assert_eq!(Fft::new(8).unwrap_err(), FftError::InvalidSize(8));
        let mut fft = Fft::new(16).unwrap();
        assert!(fft.forward(&mut [Complex32::default(); 15]).is_err());
    }
}
