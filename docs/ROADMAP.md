# Roadmap

Target hosts: **Ableton Live, Logic Pro and Reaper** first, then Bitwig and Cubase.
That needs VST3 (Ableton, Reaper, Cubase), AU (Logic), and CLAP (Bitwig, Reaper).

| Phase | Deliverable | Status |
|---|---|---|
| 0 | Workspace, core, params, DSP, real-time rules, CI on 3 OSes | Done |
| 1 | Standalone runner, egui editor, poly-synth example | Done |
| 2 | CLAP export | Done, clap-validator clean |
| 3 | Embedded editors (baseview + egui 0.38), parameter gestures | Done on Linux/X11 |
| 4 | Multichannel input, recording, WAV/FLAC, resampling, file playback | Done |
| 5 | VST3, LV2, AU | VST3 and LV2 done; AU via clap-wrapper, unverified |
| 6 | `ichos-host`: scan and load CLAP/VST3 | Done (in-process) |
| 7 | `cargo ichos`: new, bundle, install, validate, sign | Done; docs site and API freeze remain |

## What's left before 1.0

Verification (highest priority):
- Run Steinberg's VST3 validator on the VST3 builds (not run yet; `cargo ichos
  validate` uses it automatically once `validator` is on your PATH).
- Test on macOS and Windows: editors in NSView/HWND, VST3 module entry points, AU via
  clap-wrapper and `auval`, codesign/notarization.
- Load the example plugins in Ableton Live, Logic Pro, Reaper and Bitwig.
- Host a separate-controller VST3 (the most common layout in commercial plugins) with `ichos-host`.

Features:
- LV2 UI (X11UI) so LV2 builds get editors.
- `ichos-host`: MIDI CC/pitch bend to VST3 plugins via IMidiMapping; scanning in a
  helper process so a crashing plugin can't take the host down.
- Note expressions / MPE (CLAP note expressions, VST3 note expression events).
- 64-bit (double) processing, CLAP preset discovery, VST3 units/program lists.
- Custom (non-parameter) plugin state, for samples, wavetables and similar data.
- A crug example (skeuomorphic knobs bound to parameters via `gui_host`).
- Hi-DPI testing at 150%/200% on each OS; resize handling against real hosts.
- Port selected Soniclaw DSP into `ichos-dsp` as examples need it (oversampling, convolution).
- API review, docs site, publish to crates.io.

Out of scope for 1.0: iOS AUv3, Android, web, AAX (needs an Avid agreement and PACE signing).
