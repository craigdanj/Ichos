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
- `physical`: parts for modelled instruments, with strings, tubes, a reed,
  an air jet, and bars, bells, drums and bodies that ring (see
  [Physical modelling](physical-modelling.md)).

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
- `LinearPhaseEq`: the same bands without shifting phases, for mastering, at
  the price of latency.
- `Crossover`: splits sound into bands at 24 dB per octave which add up to
  the original's level again, with no latency.
- `DcBlocker`.

**Dynamics and saturation**

- `Compressor` (peak or RMS detection) and a look-ahead `Limiter`,
  which can hold true peaks (between samples) as well.
- `MultibandCompressor`: a compressor for each band of a `Crossover`, with solo,
  so loud lows don't turn the highs down.
- `DynamicEq`: EQ bands that act only while their part of the sound is too loud,
  so a boomy note is tamed and the others are left alone. Each band can also
  listen to another track, to make room for it.
- `DeEsser`: softens the sharp "s" of a voice. It compares the highs with the
  rest, so it works alike on a whisper and a shout.
- `Gate`: a noise gate with hysteresis and hold, so it doesn't chatter as a
  note dies away.
- `Expander`: makes quiet parts quieter, more gently than a gate, to sink the
  noise between words or the bleed in a drum microphone.
- `TransientShaper`: more or less punch at the start of each hit, and more or less
  ring after it, however loud or soft it's played.
- `Saturator`: soft, cubic and hard curves, for use with `Oversampler`.

**Effects**

- `DelayLine`, `Chorus`, `Phaser`, `Reverb`, `ConvolutionReverb`.
- `Flanger`: a sweeping comb with feedback, and a through-zero mode that
  sounds like two tape machines passing each other (it adds 5 ms of latency).
- `Tremolo`: sine, triangle or square, in time with the song if you like.
  Spread the sides apart for an auto-pan, or set it to harmonic to dip lows and
  highs in turn.
- `RingModulator`: multiplies the sound by a tone, for bells and robots, without
  folding high frequencies back.
- `Bitcrusher`: fewer bits and a lower sample rate. The rate can be any
  frequency, so it glides smoothly and sounds the same in every project.
- `Tape`: a tape machine's wobble, warmth and hiss, at four speeds from a studio
  master to a cassette (it adds a few milliseconds of latency).
- `StereoDelay`: an echo whose repeats darken as they fade, with ping-pong and
  a time that glides when it changes.
- `CabinetStage`: a speaker cabinet. It holds several impulse responses
  (prepared as `CabinetIr`s: mixed to mono, trimmed, levelled) and crossfades
  when you choose another or load a new one.
- `Convolver`: partitioned convolution for long impulse responses with low
  latency.
- `StereoWidth` and mid/side helpers.
- `PitchShifter` and `TimeStretch`.
- `Vocoder`: a synth that talks, with formant shift, hold and noise for
  consonants.
- `Spectral`: overlap-add STFT processing; you change the bins.

**Analysis and utilities**

- `Fft`.
- `Oversampler`: up- and down-sampling around a nonlinear stage, with linear
  or minimum phase.
- `monitor`: meters, scopes and spectra for editors (see
  [Meters](meters.md)).
- `LoudnessMeter`: loudness in LUFS and true peaks (see [Meters](meters.md)).
- `PitchDetector`: the pitch of a single note, for a tuner. Feed it through an
  `audio_tap` and show what it finds with the `Tuner` control.
- `db_to_gain`, `gain_to_db`, `note_to_hz`.

## Neural amp models

`ichos::neural` (feature `neural`) plays `.nam` files: captures of real amps
and pedals, thousands of which are free to download.

```rust,ignore
use ichos::neural::{AmpModel, NeuralAmp};

// on a loader thread
let model = AmpModel::read(&path)?;
let amp = NeuralAmp::new(model, sample_rate);

// in process, with the input's gain as the amp's drive
amp.process(&mut mono);
```

`NeuralAmp` runs at any sample rate (captures are nearly all at 48 kHz; at
another rate, report `latency()`) and brings captures to about the same
loudness. `AmpModel::clone` shares the network, for a second channel. The usual
size takes a few percent of a core; `AmpModel::read_sized` picks the lighter one
in a file that has two. Most captures leave the speaker out, so put a
`CabinetStage` after them.

Resampling a running signal for something else that wants its own rate is
`dsp::RateConverter`.

## Files

`ichos::io` reads WAV, AIFF, FLAC and MP3 and writes WAV and FLAC (`read_file`, `write_file`),
resamples (`resample`), loads impulse responses (`read_impulse_response`),
records to disk without blocking the audio thread (`start_recording`), and
plays files back (`FilePlayer`).
