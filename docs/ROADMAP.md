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
| 6 | `ichos-host`: scan and load CLAP, VST3, LV2 and AU; plugin graphs; sandboxing | Done: crash-safe scanning, separate-controller VST3s, LV2 (own Turtle reader), AU on macOS, graphs with latency compensation, plugins in helper processes |
| 7 | `cargo ichos`: new (four templates), dev (rebuild at each save), bundle, install, validate, sign, universal macOS bundles, installers for macOS and Windows | Done; installers not yet tried signed |
| 8 | Vector editors: Vello on wgpu, egui fallback, crug's widgets, skins and themes, screen readers | Done; not yet tried in a DAW |
| 9 | Surround and immersive layouts (to 7.1.4 and third-order ambisonics) in every format | Done; Steinberg's validator 47/47 on a 7.1.4 plugin |
| 10 | `ichos-rack`: an app that chains plugins and plays them live, with editors, sandboxing and setups | Done; tried on macOS with speakers, not yet with audio input or MIDI hardware |

## What's left before 1.0

Verification (highest priority):
- Test on Windows: editors in HWND. (CI loads and renders the VST3 there.) macOS is done (tests,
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
- Check the new pieces that only have automated tests so far:
  - Vello editors and their screen-reader support. VoiceOver, Narrator and Orca
    haven't been heard reading them yet; macOS Accessibility queries and actions
    are tested.
  - Surround layouts in hosts that offer them (Logic, Reaper, Nuendo), and with
    clap-validator and `auval`.
  - `ichos-host` against commercial plugins: LV2 bundles from other makers, Audio
    Units with their own editors, and sandboxed plugins under load.

Features:
- LV2: check the UI in Ardour, Carla and Reaper on Linux (it reports the host's
  parent window as its widget, since baseview doesn't expose the editor's own), and run
  lv2lint. Done: UI, `state:interface` (MIDI links, plugin state), factory presets.
- Done in `ichos-host`:
  - MIDI CC, channel pressure and pitch bend to VST3 plugins via IMidiMapping.
  - Separate-controller VST3s, tested against Steinberg's SDK examples.
  - Scanning in helper processes (`IsolatedScan`), so a plugin that crashes or
    hangs while loading is reported instead of taking the host down.
  - Running plugins in helper processes (`sandbox`). A crash or hang mutes that
    plugin, and it can be restarted.
  - Plugin graphs (`graph`) with latency compensation.
  - LV2 and AU hosting.
- Still to do in `ichos-host`: editors for sandboxed plugins, LV2 UIs and AU
  editors, LV2 `time:Position` and presets, and AU sidechains and MIDI out.
- Done: tempo sync (`ichos::tempo`: note lengths, `BeatClock`, `TempoLfo`,
  `StepSequencer`). Done: 64-bit (double) processing (`Plugin::process_f64`, converted for `f32` plugins). Done: presets (`Preset`,
  `PresetLibrary`, the egui `PresetBar`) and publishing them to DAW browsers (CLAP
  preset discovery and preset-load, AU factory presets via clap-wrapper, VST3 program
  lists, LV2 `pset:Preset`s), kept in step with the editor's bar through `PresetSync`.
- ARA2 (plugin side, for Melodyne-style editors in Logic, Studio One, Cubase and
  Reaper). It's built against Celemony's open-source ARA SDK and tested with its
  test host.
- Done: an audio-thread safety guard and a CPU meter with profiling hooks;
  MIDI effect plugins and MIDI 2.0 events; whole-plugin oversampling.
- Hi-DPI testing at 150%/200% on each OS; resize handling against real hosts.
- More `ichos-dsp` building blocks as examples need them. Done: a granular engine
  (`Granular`), band-limited wavetable oscillators (`WavetableOscillator`), a look-ahead
  limiter and compressor (`dynamics`), oversampling (linear- and minimum-phase half-band cascades to 16×) and zero-latency
  partitioned convolution (`Convolver`, `fx::ConvolutionReverb`, IRs loaded with
  `ichos_io::read_impulse_response`), a noise gate (`Gate`), a tuner's pitch detector
  (`PitchDetector`), a stereo and ping-pong delay (`StereoDelay`), a cabinet stage
  (`CabinetStage`), a flanger, a tremolo, a ring modulator, a bitcrusher, a
  `Crossover` and a multiband compressor, physical modelling (`physical`: strings,
  tubes with a reed or a jet, and bars, bells, drums and bodies), a dynamic EQ, an
  expander, a transient shaper, a de-esser and tape.
- Done: API review and the docs site. Still to do: publish to crates.io.

Out of scope for 1.0: iOS AUv3, Android, web, AAX (needs an Avid agreement and PACE signing).
