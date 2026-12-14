# API conventions

Ichos follows these rules across every crate, so that knowing one part of the
API helps you guess the rest. New code should follow them too. The
[API review](https://github.com/craigdanj/Ichos/blob/main/docs/API_REVIEW.md)
explains how the API came to follow them, and the choices that were
considered and left alone.

## Names

- **Builders start with `with_`** and take `self`: `with_unit`,
  `with_decimals`, `with_poly_modulation`, `with_resizing`, `with_icon`,
  `with_transport`. That keeps them apart from getters of the same idea:
  `Editor::resizable()` asks, `EguiEditor::with_resizing(min)` sets.
- **Yes/no getters start with `is_`** (`is_active`, `is_poly_modulatable`),
  except where a trait in another crate set the name first.
- **DSP methods** say how much audio they handle:

  | Method | Means |
  |---|---|
  | `process(x) -> y` | one sample through an effect or filter |
  | `process_block(&mut buf)` | a mono block, in place |
  | `process_stereo(&mut l, &mut r)` | a stereo pair of blocks, in place |
  | `process_frame(&mut frame)` | one sample on every channel |
  | `next_sample() -> y` | one sample from a generator |
  | `render(&mut out)` | a block from a generator |
  | `set_sample_rate(sr)` | change the sample rate |
  | `reset()` | back to silence, keeping settings |

  `Plugin::process` and `Voices::process` keep `process`, since a block is
  what a plugin processes.
- **Frames and samples.** A *frame* is one moment across all channels; a
  *sample* is one value. Lengths of time are counted in frames
  (`buffer.frames()`, `max_block_frames`), except where hosts' own APIs say
  samples (`latency_samples`, `Tail::Samples`) and mean the same thing.
- **Modules are named for what they're about**: `cpu`, `loader`,
  `modulation`, `tuning`, `tempo`. One feature lives in one module.

## Types

- **Sample rates are `f64`**, as every host gives them. DSP converts once
  inside and computes per sample in `f32`, so this costs nothing at run time.
- **Audio is `f32`**, or generic over `Sample` (`f32` or `f64`) where double
  precision matters. `Sample` is sealed: only those two implement it.
- **Normalized parameter values are `f32` in `0.0..=1.0`**; plain values are
  in the parameter's own units.
- **Parameter hashes are `ParamHash`**, never a bare `u32`.
- **Ranges are Rust ranges** where the range is the point:
  `IntParam::new(id, name, default, 1..=16)`.

## Settings structs and enums

- **Settings are structs with public fields and a `Default`**, filled in with
  struct-update syntax:

  ```rust,ignore
  LfoSettings { rate: LfoRate::Hz(5.0), ..LfoSettings::default() }
  ```

  New fields can then be added with a default, without breaking anyone.
- **Enums that will grow are `#[non_exhaustive]`**: event kinds, waveforms,
  filter modes, error types, plugin formats. A `match` on one needs a `_`
  arm. Enums that are closed by definition (the parts of an edit gesture,
  the note expressions every format shares) stay exhaustive, so your
  `match` is checked.
- **Structs the framework fills in for you** (`ProcessContext`) are
  `#[non_exhaustive]` and come with a constructor for tests:
  `ProcessContext::new(events, &mut output, sample_rate)`.

## Errors

- **Each fallible area has its own error type**, implementing
  `std::error::Error` and `Display`: `StateError`, `PresetError`,
  `ParamsError`, `HostError`, `MtsError` and so on. They carry a message for
  people, and variants where code might act on the difference.
- **No dependency's types in signatures**, unless that dependency is the
  point: egui in the GUI crate, `Complex32` in the FFT. Errors from libraries
  Ichos uses internally are wrapped.

## Threads

- **Anything callable from `process` doesn't allocate, lock or block.**
  Anything that does is marked: it calls `audio_thread::check`, so the
  [guard](realtime-safety.md) reports it.
- **Shared between threads means atomics or lock-free queues**: parameters,
  `ProcessLoad`, `Profile`, `ModMatrix`, `LevelMeter`, `audio_tap`, the
  loader. Each says which side is which.
- **Constructors may allocate; `prepare` may allocate; `process` may not.**
  Types that need memory sized to the sample rate or block size take it in
  `new` or `set_sample_rate`, not on first use.

## Stability

Before 1.0, minor versions (0.2 → 0.3) may change the API. The rules above
are settled, so new and changed APIs will follow them.
