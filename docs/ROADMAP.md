# Roadmap

Target hosts: **Ableton Live, Logic Pro and Reaper** first, then Bitwig and Cubase.
That needs VST3 (Ableton, Reaper, Cubase), AU (Logic), and CLAP (Bitwig, Reaper).

| Phase | Deliverable | Status |
|---|---|---|
| 0 | Workspace, `ichos-core`, `ichos-params`, `ichos-dsp`, real-time rules, CI on 3 OSes | **Done** |
| 1 | Standalone runner (audio + MIDI devices), egui editor, poly-synth example | **Done** |
| 2 | **CLAP** wrapper: `ichos::export_clap!(MyPlugin)`, bundling with `cargo ichos bundle` | Next |
| 3 | Plugin editor embedded in the host window (`baseview` + egui), parameter gestures for automation | |
| 4 | Audio input and recording: multichannel input, write to WAV/FLAC on a disk thread, file playback, resampling | |
| 5 | **VST3** (MIT-licensed SDK since 3.8), then **AU v2/v3** (Logic), then **LV2** | |
| 6 | `ichos-host`: scan and load third-party VST3/CLAP plugins (for Plektos) | |
| 7 | `cargo ichos` tool (new, bundle, sign, notarize, install, validate), docs site, examples, API freeze → 1.0 | |

## Next up: Phase 2 (CLAP)

1. An `ichos-clap` crate on `clap-sys`, with `unsafe` allowed and every callback wrapped in `catch_unwind`.
2. Map `PluginInfo` to the CLAP descriptor, `Params` to `clap_plugin_params` (IDs = `stable_hash`), and `save_state`/`load_state` to `clap_plugin_state`.
3. Note ports, sample-accurate events in and parameter changes out, and latency reporting.
4. Bundle `.clap` on all three OSes, validate with `clap-validator`, test in Reaper and Bitwig.

## Requirements captured so far

- Formats: CLAP, VST3, AU, LV2. AAX later (needs an Avid agreement and PACE signing).
- Parameters: smoothing, automation, gestures, host notification, presets with versioning.
- DAW expectations: latency reporting, tail length, bypass, sidechain and bus layouts, offline rendering, transport sync.
- Testing: offline render harness, allocation checks, golden-file DSP tests, pluginval / clap-validator / VST3 validator in CI.
- Packaging: macOS signing and notarization, Windows installers.
- Hi-DPI and resizable editor windows.
- Out of scope for 1.0: iOS AUv3, Android, web.
