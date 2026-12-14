# Catching real-time mistakes

`process` runs against a deadline. If it misses one, the user hears a click
or a dropout. Three things can make it miss with no warning: **allocating or
freeing memory**, **waiting on a lock**, and **I/O**. Each is usually quick,
which is the trouble. It works every time on your machine, then takes 20 ms
once on a busy one, mid-performance.

Ichos checks for these in debug builds, so you find them while writing the
code rather than from a bug report.

## What it catches

Every call to `process` (in each plugin format, the standalone app and
`render_offline`) is marked as audio-thread code. The `ichos` crate installs
a global allocator that reports anything allocated or freed while it runs,
once for each place in your code, with where it happened:

```text
ichos: allocated 256 bytes on the audio thread, in process():
    <my_synth::Synth as ichos_core::plugin::Plugin>::process
        at src/lib.rs:36:42
```

Ichos's own blocking calls (the undo history, preset sync, the editor's
parameter queue, file loaders) report themselves the same way.

A plain `std::sync::Mutex` can't be noticed on its own. Use `try_lock` on the
audio thread, or call `ichos::audio_thread::check("locking the sample
table")` before locking, which reports it the same way if it's on the audio
thread.

## Modes

Set `ICHOS_AUDIO_THREAD_GUARD` to choose what happens:

| Value | Effect |
|---|---|
| `warn` (default) | print the report and carry on |
| `panic` | panic when `process` returns, so a test fails (a plugin in a DAW goes silent, as after any panic) |
| `abort` | stop at once, for a debugger |
| `off` | don't check |

`ichos::audio_thread::set_mode` does the same from code.

## In tests

`render_offline` counts as the audio thread, so a test that renders your
plugin checks every path it takes. `violations()` counts this thread's
violations so far, so a test can assert there were none:

```rust,ignore
let before = ichos::audio_thread::violations();
let rendered = render_offline(&mut synth, &job);
assert_eq!(ichos::audio_thread::violations(), before);
```

`total_violations()` counts every thread's, for showing in an editor; the
CPU meter's tooltip does.

## Allowing something on purpose

`ichos::audio_thread::allow(|| …)` runs a closure without checks, for the
rare allocation you've decided is acceptable. Prefer moving the work out of
`process` instead: allocate in `prepare`, hand finished data over with a
[loader](loading-files.md), and drop old data on another thread.

## Cost and release builds

Release builds don't install the allocator; the marking left in costs about
2 ns per block. A plugin that needs its own global allocator turns off the
`ichos` crate's `audio-thread-guard` feature, or wraps its allocator in
`ichos::audio_thread::GuardedAllocator` to keep the checks.
