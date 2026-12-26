# Meters, scopes and spectra

`ichos::dsp::monitor` gets audio from the audio thread to the editor without
locking. The audio side never allocates or waits. The editor side is plain
numbers, so any GUI library can draw it, and `ichos::gui` has widgets for
each.

- **Levels.** A `LevelMeter`, shared in an `Arc`, collects peak and RMS per
  channel as the audio thread writes to it. In the editor, `MeterBallistics`
  turns the readings into what a meter shows: falling peaks, peak hold and
  clip lights. `ichos::gui::level_meter` draws them.
- **Loudness.** `LoudnessMeter` measures as streaming services do, in LUFS:
  momentary, short-term and integrated loudness, loudness range, and the true
  peak between samples. It runs on the audio thread; a shared
  `LoudnessDisplay` carries its readings to the editor, and a click on "start
  again" back.
- **Waveforms and spectra.** `audio_tap(channels, capacity)` makes a stream
  of samples from the audio thread to the editor. Feed it to a `Scope`, a
  waveform that starts on a zero crossing so it stands still, drawn by
  `ichos::gui::scope`. Or feed it to a `Spectrum`, windowed FFTs in dB with
  log-spaced bands, drawn by `ichos::gui::spectrum`.

```rust,ignore
// when the plugin is created:
let (tap, tap_reader) = audio_tap(1, 8192);
// in process():
self.tap.write(&[buffer.channel(0)]);
// in the editor, with `wave = Scope::new(1, 600)` in its state:
tap_reader.drain(|frame| wave.push(frame));
ichos::gui::scope(ui, &wave.window(), egui::vec2(300.0, 80.0));
```

The `convolver` example meters its output and shows its spectrum. The
`poly-synth` has a scope.
