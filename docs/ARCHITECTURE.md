# Architecture

## The one idea

A developer implements `Plugin` once. A **wrapper** adapts it to each target:

```
                 ┌──────────────────────── your code ─────────────────────────┐
                 │  impl Plugin  (Params, prepare, process, editor)           │
                 └─────────────────────────────┬──────────────────────────────┘
                                               │
     ┌──────────────┬──────────────┬───────────┴───┬──────────────┬──────────────┐
 standalone       CLAP           VST3             AU             LV2      offline render
 (cpal+midir)   (Phase 2)      (Phase 5)       (Phase 5)      (Phase 5)     (tests)
```

Wrappers own everything host-specific: threads, device I/O, MIDI parsing,
parameter IDs, state chunks and window embedding. The plugin never sees them.

## Threads

| Thread | Runs | May |
|---|---|---|
| Main / GUI | `Default`, `prepare`, `editor`, state save/load | allocate, lock, do I/O |
| Audio | `process`, `reset` | read atomics, use lock-free queues. **Nothing else.** |
| MIDI input | wrapper only | push into a lock-free queue |

Data crosses threads in two ways only:

1. **Parameters** are atomics (`AtomicF32` / `AtomicI32`). The GUI and host write
   normalized values and the audio thread reads plain values. No locks, no tearing.
2. **Events** travel through single-producer, single-consumer ring buffers
   (`event_queue`, built on `rtrb`). If a queue fills, events wait for the next
   block or are dropped and counted. Nothing ever stalls the audio thread or
   permanently stops a plugin.

`examples/poly-synth/tests/synth.rs` installs a counting allocator and fails
if `process` allocates. Every example plugin should have that test.

## Audio layout

Buffers are **planar** (one `&mut [f32]` per channel), because that's what
CLAP, VST3 and AU provide, so wrappers can pass host memory through without
copying. Processing is **in place**: effects receive input in the buffer and
overwrite it, and instruments receive silence.

`OwnedBuffer::with_buffer` builds the channel table on the stack, so lending a
`Buffer` never allocates.

## Parameters

- The string ID is the stable identity: saved projects and presets use it. Its
  FNV-1a hash (`stable_hash`) is the numeric ID that CLAP and VST3 need.
  `validate()` catches duplicates and hash collisions in a unit test.
- Ranges (`Linear`, `Skewed`, `skewed_around`) map plain ↔ normalized values.
- State is plain text (`ichos-state 1`, then `id = value` lines) in **plain units**,
  so changing a range doesn't change how old presets sound. Unknown IDs are
  ignored. A malformed state changes nothing.

`#[derive(Params)]` lists a struct's fields in order. `#[param(nested)]`
flattens a sub-struct (shared sections such as a filter or an envelope), and
`#[param(skip)]` leaves a field out.

GUI edits go through `GuiHost` as begin → set → end gestures, so DAWs can
record automation. Wrappers use `QueuedHost`, which the audio thread drains
without blocking.

## GUI

`Editor` is GUI-library-agnostic and has two jobs:

- `run_window`: be the main window of a standalone app (done).
- `attach(parent)`: embed in a host-provided window (Phase 3, via `baseview`).

`ichos-egui` implements it with a closure, `create_editor(size, state, |ui, state| …)`.
Any egui widget library (for example crug) works inside the closure.

## Fault containment (lessons from Soniclaw)

- Every call into plugin code from a wrapper runs inside `catch_unwind`. A
  panic silences the plugin and sets a flag. It never aborts the host.
- Output is sanitized before it reaches a device: NaN and infinity become 0, and
  samples are clamped to ±2.
- Overflowing an event queue drops events; it never stops processing.
- Input and output devices run on separate clocks, so the standalone runner
  trims the input backlog to about two buffers to keep latency bounded.

## What came from Soniclaw

Ichos is a fresh codebase. The following were kept **as ideas** and rewritten
in simpler code:

- stable hashed parameter IDs and boundary validation
- lock-free audio paths, sizes fixed in `prepare`, and allocation tests
- `catch_unwind` at every ABI boundary (the Soniclaw review found it missing in places)

Deliberately left behind:

- interleaved buffers, which don't match plugin APIs
- a 35-crate, ~2,500-item public API. Ichos aims for a small surface and adds crates only when a feature needs one
- dense single-letter naming and 70 KB files

Soniclaw's larger DSP modules (convolution, oversampling, sampler, granular,
NAM models and so on) can be ported into `ichos-dsp` one at a time, each with
tests, as examples need them.
