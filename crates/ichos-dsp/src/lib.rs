//! DSP building blocks. Everything here is allocation-free after construction
//! and safe to use on the audio thread.

pub mod convolution;
mod crossover;
mod deesser;
mod dynamic_eq;
pub mod dynamics;
mod envelope;
pub mod eq;
mod expander;
pub mod fft;
mod filter;
pub mod fx;
mod gate;
pub mod granular;
pub mod ladder;
mod linear_eq;
pub mod loudness;
pub mod minblep;
pub mod monitor;
mod multiband;
pub mod noise;
mod oscillator;
pub mod oversample;
pub mod physical;
pub mod pitch;
mod pitch_detector;
mod rate;
pub mod saturation;
mod smoother;
pub mod spectral;
pub mod stereo;
mod transient;
pub mod wavetable;

pub use convolution::{Convolver, ConvolverError};
pub use crossover::Crossover;
pub use deesser::DeEsser;
pub use dynamic_eq::{DynamicBand, DynamicEq, DynamicShape};
pub use dynamics::{Compressor, Detector, Limiter};
pub use envelope::{Adsr, AdsrSettings};
pub use eq::{EqBand, EqShape};
pub use expander::Expander;
pub use fft::{Complex32, Fft, FftError};
pub use filter::{DcBlocker, FilterMode, Slope, SteepFilter, Svf};
pub use fx::{
    Bitcrusher, CabinetIr, CabinetStage, Chorus, ConvolutionReverb, DelayLine, DelaySettings,
    Flanger, Impulse, Phaser, Reverb, RingModulator, StereoDelay, Tape, TapeSpeed, Tremolo,
    TremoloShape, Vocoder,
};
pub use gate::Gate;
pub use granular::{GrainSettings, GrainSource, GrainWindow, Granular};
pub use ladder::{Ladder, LadderMode};
pub use linear_eq::LinearPhaseEq;
pub use loudness::{LoudnessDisplay, LoudnessMeter, LoudnessReadings, TruePeak};
pub use minblep::MinBlep;
pub use monitor::{LevelMeter, MeterBallistics, Scope, Spectrum, audio_tap};
pub use multiband::MultibandCompressor;
pub use noise::{Noise, NoiseColor};
pub use oscillator::{Oscillator, Waveform, edge_correction};
pub use oversample::{Downsampler, Oversampler, Phase, Upsampler};
pub use pitch::{PitchShifter, TimeStretch};
pub use pitch_detector::PitchDetector;
pub use rate::RateConverter;
pub use saturation::{Curve, Saturator};
pub use smoother::Smoother;
pub use spectral::Spectral;
pub use stereo::{StereoWidth, from_mid_side, to_mid_side};
pub use transient::TransientShaper;
pub use wavetable::{Warp, Wavetable, WavetableError, WavetableOscillator, clm_frame_size};

/// Decibels to linear gain. `-inf` dB gives `0.0`.
#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Linear gain to decibels. Silence gives `-inf`.
#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.abs().log10()
}

/// MIDI note number (fractional allowed, for pitch bend) to Hz, with A4 = 440 Hz.
#[inline]
pub fn note_to_hz(note: f32) -> f32 {
    440.0 * 2f32.powf((note - 69.0) / 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert!((db_to_gain(-6.0) - 0.501).abs() < 1e-3);
        assert!((gain_to_db(0.5) + 6.02).abs() < 1e-2);
        assert_eq!(db_to_gain(f32::NEG_INFINITY), 0.0);
        assert_eq!(note_to_hz(69.0), 440.0);
        assert!((note_to_hz(60.0) - 261.626).abs() < 1e-2);
    }
}
