# CPU meter and profiling

The wrapper times every block, in each plugin format and the standalone app,
so every plugin knows how much of the audio thread it uses: the time spent
in `process` divided by the time the block lasts. At 100 %, the plugin takes
as long to compute the audio as the audio takes to play, and the host will
drop out.

## A meter in the editor

`ichos::gui::cpu_meter(ui)` draws a small meter with the recent load and
peak, and overruns (blocks that took longer than they last) in red. Hover it
for the average, the busiest block and any real-time violations; click it to
start counting again.

The standalone app prints the totals when it quits:

```text
CPU 0.5 % on average, 1.3 % at most (0.07 ms), 0 overruns in 1875 blocks
```

Debug builds are many times slower than release builds, so judge
performance with `--release`.

## Where the time goes

To time the parts of `process`, make an `ichos::cpu::Profile` with a name
for each section, and time each with a guard:

```rust,ignore
// when the plugin is created:
let profile = Arc::new(Profile::new(&["Voices", "Effects"]));

// in process():
let voices = self.profile.section(0);
// … render voices …
drop(voices);
let _effects = self.profile.section(1);
// … effects …
```

Share the `Arc<Profile>` with the editor and `ichos::gui::profile_view(ui,
&profile)` shows each section's share. A section costs about 40 ns, cheap
enough to leave in.

## In tests and benchmarks

`render_offline` returns the same figures in `Rendered::load`, so a test or
benchmark can check that a plugin stays within budget:

```rust,ignore
let rendered = render_offline(&mut synth, &job);
println!("{}", rendered.load);
assert!(rendered.load.max < 0.5);
```

In your own host or app, `ichos::cpu::ProcessLoad` does the timing:
`measure(frames, sample_rate, || …)` around the processing, or hold the
`LoadTimer` that `start()` returns. Timing costs about 46 ns per block.
