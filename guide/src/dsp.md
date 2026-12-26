# The DSP library

`ichos::dsp` has the building blocks most plugins need, written for Ichos:
allocation-free after construction, `f32` per sample, and `f64` sample rates
as hosts give them. Each type's API docs have the details and an example;
this chapter is the map.

## Naming

Every type follows the same scheme, so you can guess a method's name:

| Method | Means |
|---|---|
| `process(x) -> y` | one sample through an effect or filter |
| `process_block(&mut buf)` | a mono block, in place |
| `process_stereo(&mut l, &mut r)` | a stereo pair of blocks, in place |
| `process_frame(&mut frame)` | one sample on every channel |
| `next_sample() -> y` | one sample from a generator |
| `render(&mut out)` | a block from a generator |
| `set_sample_rate(sr)` | tell it the sample rate (call from `prepare`) |
| `reset()` | clear its state (silence, phase back to the start) |

## What's there

**Sources**

- `Oscillator`: sine, triangle, saw and square, with the edges smoothed
  (polyBLEP and polyBLAMP) so they barely alias.
- `WavetableOscillator` and `Wavetable`: band-limited wavetables with
  morphing between frames and bend or sync warps; reads wavetable WAV files
  that declare their frame size in a `clm ` chunk.
- `MinBlep`: band-limited steps for your own oscillators.
- `Noise`: white, pink and brown.
- `Granular`: a granular engine, with each grain's position, pitch,
  direction and pan set per grain.

**Shaping**

- `Adsr`: the classic envelope. (`ModEnvelope` and `Lfo`, for modulation,
  are in `ichos::modulation`.)
- `Smoother`: glides parameter changes to avoid zipper noise.

**Filters**

- `Svf`: a state-variable filter (low-pass, high-pass, band-pass, notch),
  stable when modulated quickly.
- `Ladder`: a ladder filter (4- and 2-pole low-pass, band-pass) with
  saturation.
- `SteepFilter`: slopes from 12 to 48 dB/octave.
- `EqBand`: parametric EQ bands (bell, shelves, low- and high-pass).
- `DcBlocker`.

**Dynamics and saturation**

- `Compressor` (peak or RMS detection) and a look-ahead `Limiter`.
- `Gate`: a noise gate with hysteresis and hold, so it doesn't chatter as a
  note dies away.
- `Saturator`: soft, cubic and hard curves, for use with `Oversampler`.

**Effects**

- `DelayLine`, `Chorus`, `Phaser`, `Reverb`, `ConvolutionReverb`.
- `StereoDelay`: an echo whose repeats darken as they fade, with ping-pong and
  a time that glides when it changes.
- `CabinetStage`: a speaker cabinet. It holds several impulse responses
  (prepared as `CabinetIr`s: mixed to mono, trimmed, levelled) and crossfades
  when you choose another or load a new one.
- `Convolver`: partitioned convolution for long impulse responses with low
  latency.
- `StereoWidth` and mid/side helpers.
- `PitchShifter` and `TimeStretch`.
- `Spectral`: overlap-add STFT processing; you change the bins.

**Analysis and utilities**

- `Fft`.
- `Oversampler`: up- and down-sampling around a nonlinear stage, with linear
  or minimum phase.
- `monitor`: meters, scopes and spectra for editors (see
  [Meters](meters.md)).
- `PitchDetector`: the pitch of a single note, for a tuner. Feed it through an
  `audio_tap` and show what it finds with the `Tuner` control.
- `db_to_gain`, `gain_to_db`, `note_to_hz`.

## Files

`ichos::io` reads WAV, AIFF, FLAC and MP3 and writes WAV and FLAC (`read_file`, `write_file`),
resamples (`resample`), loads impulse responses (`read_impulse_response`),
records to disk without blocking the audio thread (`start_recording`), and
plays files back (`FilePlayer`).
