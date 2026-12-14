# API review before 1.0

A pass over every public item in the workspace (about 1,200: two thirds in
`ichos-core` and `ichos-dsp`) before the API is frozen. Each finding below
says what was wrong, what changed, and why. Items that were considered and
left alone are listed at the end, with the reason.

The rules that came out of it are in the guide's
[API conventions](../guide/src/conventions.md) chapter, so new code follows
them too.

## Changed

### 1. Enums that will grow are `#[non_exhaustive]`

No public type was `#[non_exhaustive]`, so adding a MIDI message, a plugin
kind (MIDI effects are planned), a window system (Wayland) or an error case
would have been a breaking change after 1.0.

Now non-exhaustive: `EventKind`, `PluginKind`, `ParentWindow`,
`ProcessStatus`, `LoadStatus`, every error enum
(`IoError`, `StateError`, `PresetError`, `ConvolverError`, `FftError`,
`WavetableError`, `ScanFailure`), `PluginFormat`, and the DSP
choice enums that can gain options (`Waveform`, `FilterMode`, `LadderMode`,
`EqShape`, `Curve`, `NoiseColor`, `Warp`, `GrainWindow`, `Detector`, `Slope`,
`Phase`, `LfoShape`, `VoiceMode`, `Stealing`, `Glide`).

Left exhaustive on purpose: `ParamEdit` and `ParamChange` (the edit
protocols between editor and wrapper, and plugin and host) and
`NoteExpression` (CLAP's fixed set). Every wrapper must handle all of their
variants, and the compiler checks that only while they're exhaustive. The
format wrappers now have a fallback for each non-exhaustive enum (a new
plugin kind is described as an effect; an unknown window system is refused),
so adding a variant means searching the wrappers for the enum's name to give
it proper handling.

Also: `ScanFailure` now implements `Display` and `Error` like the other error
types, and `Sample` is sealed (only `f32` and `f64`), so methods can be added
to it.

### 2. Tests can build a `ProcessContext` and `ProcessConfig` without listing every field

Plugin tests call `process` directly, and every one of them spelled out all
five `ProcessContext` fields, so any new field (and some will come: note
expressions, tuning) would have broken every plugin's tests. `ProcessContext`
is now non-exhaustive with a constructor and builders:

```rust
let mut context = ProcessContext::new(&events, &mut output, 48_000.0)
    .with_transport(transport)
    .with_sidechain(&side);
```

`ProcessConfig` gained `Default` (48 kHz, 512 frames, stereo, real time), so
`ProcessConfig { sample_rate: 44_100.0, ..ProcessConfig::default() }` works.

### 3. Sample rates are `f64` everywhere

`ProcessConfig`, `ProcessContext`, `Transport`, `BeatClock`, `Smoother`,
`Granular` and the dynamics took `f64`; the filters, oscillators, envelopes,
`Voices`, `Lfo` and `ModEnvelope` took `f32`. Every plugin was full of
`config.sample_rate as f32`. All 30 public functions that took an `f32`
sample rate (and `Spectrum::sample_rate`) now use `f64`, as the host gives it; DSP code converts once inside, so per-sample
maths stays `f32` and nothing gets slower.

### 4. One naming scheme for DSP processing methods

`process` meant one sample in some types and a whole block in others
(`WavetableOscillator::process(out)`, `PitchShifter::process(buf)`,
`Spectral::process(buf, f)`), and generators and effects were named alike.
Now:

| Method | Means |
|---|---|
| `process(x) -> y` | one sample through an effect or filter |
| `process_block(&mut buf)` | a mono block, in place |
| `process_stereo(&mut l, &mut r)` | a stereo pair of blocks, in place |
| `process_frame(&mut frame)` | one sample on every channel |
| `next_sample() -> y` | one sample from a generator |
| `render(&mut out)` | a block from a generator |

Renamed: `WavetableOscillator::process` → `render`, `PitchShifter::process`
→ `process_block`, `TimeStretch::process` → `render`, `Granular::process` →
`render`, `Spectral::process` → `process_block`, `StereoWidth::process_block`
(which took two channels) → `process_stereo`, and `Smoother::prepare` →
`set_sample_rate`, like every other type.

### 5. Parameters

- `FloatParam::modulatable()` (a builder taking `self`) shadowed
  `Param::modulatable()` (a getter), so `param.modulatable()` meant different
  things depending on the type in scope. The builder is now
  `with_poly_modulation()`, matching `with_unit` and `with_decimals`, and the
  getter `is_poly_modulatable()`, which says what it means: CLAP polyphonic
  modulation.
- `IntParam::new(id, name, default, min, max)` took the range as two
  arguments while `FloatParam` took a range value. It now takes a
  `RangeInclusive`: `IntParam::new("voices", "Voices", 8, 1..=16)`.
- Parameter hashes were bare `u32`s in a dozen places (`ModRoute`,
  `CcMapping`, `EventKind::ParamMod`, `Params::find_hash`...). They're now
  spelled `ParamHash` (an alias, so nothing breaks), which says what the
  number is.
- `validate` returned `Result<(), String>`. It now returns a
  `ParamsError` that implements `Error`.

### 6. One way to make an egui editor

Four functions covered combinations of two options
(`create_editor`, `create_resizable_editor`,
`create_resizable_editor_with_min_size`, `create_editor_with_icon`); a third
option would have needed four more. Now there's a builder, with
`create_editor` kept for the common case. The builders are named `with_…`
because `Editor::resizable()` is already a getter (the same clash as
`modulatable` above):

```rust
EguiEditor::new((560, 420), state, ui).with_resizing((400, 300)).with_icon(icon)
```

### 7. Names and leaks

- `ichos::load` (CPU load) sat next to `ichos::loader` (file loading). It's
  now `ichos::cpu`.
- `ichos::modulation` (the matrix) and `ichos::modulators` (LFOs and
  envelopes) were two modules for one feature. The LFO and envelope now live
  in `ichos::modulation`.
- `MtsClient::connect_to` returned `libloading::Error`, which would have
  tied Ichos's API to libloading's version. It returns `MtsError`.
- `NoteExpression::matches(note_id, channel, key, (i32, u8, u8))` took a
  tuple and was only used inside the crate. It's private now.

## Considered and left alone

- **Structs with public fields** that users fill in (`PluginInfo`,
  `Transport`, `VoiceConfig`, `LfoSettings`, `EnvelopeSettings`,
  `AdsrSettings`, `GrainSettings`, `OfflineRender`, `RecorderConfig`,
  `Options`). `#[non_exhaustive]` would forbid `..Default::default()` from
  outside the crate, which is how they're meant to be used. They all have a
  `Default` (or `PluginInfo::effect()`/`instrument()`), and the convention is
  to always end with `..Default::default()`; adding a field then breaks no
  one who follows it.
- **"Samples" and "frames".** `latency_samples`, `position_samples` and
  `max_block_frames` look inconsistent, but follow the plugin standards:
  latency and song position are counted in samples (per channel) by every
  format, and a block's length in frames. Both mean the same count here.
- **Message-only errors** (`EditorError`, `HostError`, `StandaloneError`)
  wrap a `String`. They're reported to people, not matched on, so an enum
  would add nothing yet; being tuple structs, they can gain a kind later
  only with a breaking change, which is acceptable for errors this rare.
- **Re-exported dependencies** (`egui` from `ichos-egui`, `baseview` from
  `ichos-egui-baseview`, `Complex32` from `rustfft`). These are deliberate:
  an editor has to use the same egui as Ichos. Their versions are part of
  Ichos's API, so upgrading them is a breaking change, noted in the
  changelog when it happens.
- **`ichos::wrapper`** is public but `#[doc(hidden)]`: the format crates need
  it. It isn't covered by the stability promise.
- **`Plugin: Default`.** Wrappers create plugins without arguments; that's
  what every format needs.
