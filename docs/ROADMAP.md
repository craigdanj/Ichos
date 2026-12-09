# Roadmap

Target hosts: **Ableton Live, Logic Pro and Reaper** first, then Bitwig and Cubase.
That needs VST3 (Ableton, Reaper, Cubase), AU (Logic), and CLAP (Bitwig, Reaper).

| Phase | Deliverable | Status |
|---|---|---|
| 0 | Workspace, core, params, DSP, real-time rules, CI on 3 OSes | Done |
| 1 | Standalone runner, egui editor, poly-synth example | Done |
| 2 | CLAP export | Done, clap-validator clean |
| 3 | Embedded editors (baseview + egui 0.38), parameter gestures | Done on Linux/X11 and macOS (NSView, CLAP and VST3) |
| 4 | Multichannel input, recording, WAV/FLAC, resampling, file playback | Done |
| 5 | VST3, LV2, AU | Done; Steinberg's VST3 validator 47/47, AU via clap-wrapper v0.18.0, `auval` clean on macOS |
| 6 | `ichos-host`: scan and load CLAP/VST3 | Done (crash-safe scanning; plugins run in-process) |
| 7 | `cargo ichos`: new, bundle, install, validate, sign, universal macOS bundles | Done; docs site and API freeze remain |

## What's left before 1.0

Verification (highest priority):
- Test on Windows: editors in HWND, VST3 module entry points. macOS is done (tests,
  NSView editors via the `ichos-host` `editor` example, ad-hoc signed bundles, AU passing
  `auval`) except notarization with a Developer ID.
- Run a `--universal` bundle's x86_64 slice in a DAW under Rosetta (bundles build,
  link and sign; the x86_64 half hasn't been run yet).
- Load the example plugins in Ableton Live, Logic Pro, Reaper and Bitwig.
- In a DAW, check what the new integration pieces only have automated tests for:
  presets in each host's browser (and AU factory presets through clap-wrapper) and the
  editor's preset bar following them, MIDI
  learn recording automation, the native file dialog inside a plugin window (macOS
  sheet, Windows, Linux portal), and CLAP note-end events with polyphonic modulation.
- Host a separate-controller VST3 (the most common layout in commercial plugins) with `ichos-host`.

Features:
- LV2: check the UI in Ardour, Carla and Reaper on Linux (it reports the host's
  parent window as its widget, since baseview doesn't expose the editor's own), and run
  lv2lint. Done: UI, `state:interface` (MIDI links, plugin state), factory presets.
- Done in `ichos-host`: MIDI CC, channel pressure and pitch bend to VST3 plugins via
  IMidiMapping, and scanning in helper processes (`IsolatedScan`), so a plugin that
  crashes or hangs while loading is reported instead of taking the host down.
- Done: tempo sync (`ichos::tempo`: note lengths, `BeatClock`, `TempoLfo`,
  `StepSequencer`). Done: 64-bit (double) processing (`Plugin::process_f64`, converted for `f32` plugins). Done: presets (`Preset`,
  `PresetLibrary`, the egui `PresetBar`) and publishing them to DAW browsers (CLAP
  preset discovery and preset-load, AU factory presets via clap-wrapper, VST3 program
  lists, LV2 `pset:Preset`s), kept in step with the editor's bar through `PresetSync`.
- A crug example (skeuomorphic knobs bound to parameters via `gui_host`).
- Hi-DPI testing at 150%/200% on each OS; resize handling against real hosts.
- More `ichos-dsp` building blocks as examples need them. Done: a granular engine
  (`Granular`), band-limited wavetable oscillators (`WavetableOscillator`), a look-ahead
  limiter and compressor (`dynamics`), oversampling (linear- and minimum-phase half-band cascades to 16×) and zero-latency
  partitioned convolution (`Convolver`, `fx::ConvolutionReverb`, IRs loaded with
  `ichos_io::read_impulse_response`).
- API review, docs site, publish to crates.io.

Out of scope for 1.0: iOS AUv3, Android, web, AAX (needs an Avid agreement and PACE signing).
