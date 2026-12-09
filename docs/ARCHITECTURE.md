# Architecture

## The one idea

A developer implements `Plugin` once. A **wrapper** adapts it to each target:

```
                 ┌──────────────────────── your code ─────────────────────────┐
                 │  impl Plugin  (Params, prepare, process, editor)           │
                 └─────────────────────────────┬──────────────────────────────┘
                                               │
     ┌──────────────┬──────────────┬───────────┴───┬──────────────┬──────────────┐
 standalone       CLAP           VST3          AU (via        LV2      offline render
 (cpal+midir)   ichos-clap     ichos-vst3    clap-wrapper)   ichos-lv2     (tests)
```

Wrappers own everything host-specific: threads, device I/O, MIDI parsing,
parameter IDs, state chunks and window embedding. The plugin never sees them.

## The wrapper shell

`ichos_core::wrapper` holds what every format shares, so each wrapper only
translates its C API:

- `ParamTable`: the plugin's parameters plus a bypass parameter, indexed and
  findable by hash without allocating.
- `Shell`: per block, the wrapper copies host input into scratch buffers, queues
  events and parameter changes, calls `run`, and copies the output back. Copying
  means in-place host buffers are never borrowed twice. `run` splits the block at
  every parameter change (sample-accurate automation), handles bypass, catches
  panics (the plugin is silenced, never the host), scrubs NaN/inf, and holds a
  `DenormalGuard` (flush-to-zero) for the duration.

Format specifics:

| | CLAP | VST3 | LV2 |
|---|---|---|---|
| Parameter IDs | stable hash | hash masked to 31 bits, collisions nudged | port index |
| Values | 0..1, or whole steps for stepped params | normalized | plain units |
| MIDI CC / pitch bend | MIDI events | IMidiMapping → hidden params → events | atom MIDI |
| MIDI-learned params (`MidiMap`, applied in `Shell`) | output param-value events; saved in state | `outputParameterChanges`; saved in state | applied; saved in state (not reported: LV2 input ports are the host's) |
| GUI edits reach host via | output events / `request_flush` | IComponentHandler on the main thread (Linux: IRunLoop timer) | the UI's write function (instance-access UI; Linux: `idleInterface`), `ui:touch` gestures |
| State | text stream | IBStream | control ports, plus a `state:interface` chunk (parameters, MIDI links, plugin state) |

## Hosting

`ichos-host` turns any CLAP or VST3 into a `Box<dyn HostedPlugin>`. Libraries
are shared per path so entry/exit functions run once. Fields are ordered so a
library unloads only after the objects it created are released (getting this
wrong segfaults in `release()`). VST3 hosting supplies IHostApplication (which
creates IMessage/IAttributeList for controller↔processor messaging), a component
handler, preallocated event and parameter lists, and on Linux an IRunLoop that
`idle()` pumps.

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

- `run_window`: be the main window of a standalone app (eframe).
- `attach(parent)`: embed in a host-provided window (baseview), returning a
  handle that closes the editor when dropped.

Plugins create their editor once; wrappers open and close it as often as the
host asks, so the UI state lives behind an `Arc<Mutex<…>>` that only the GUI
thread locks. `ichos-egui` implements it with a closure,
`create_editor(size, state, |ui, state| …)`. Any egui widget library (for
example crug) works inside the closure; custom widgets report edits through
`gui_host(ui.ctx())`.

`ichos-egui-baseview` is a fork of egui-baseview kept on egui 0.38 so crug's
widgets (also 0.38) work in plugin windows.

## Smoothing and resets

Hosts commonly activate a plugin and then set its parameters just before the
first block. If smoothers start from the old values they glide audibly (a 100%
wet delay leaks dry signal). The examples set a `snap` flag in `reset` and jump
their smoothers to the current values on the next block. Do the same in your
plugins.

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

Larger DSP modules (sampler, granular, NAM models and so on) are written fresh
for `ichos-dsp` one at a time, each with tests, as examples need them, rather
than ported from Soniclaw. Oversampling and convolution are done.
