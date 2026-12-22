# Loading CLAP, VST3, LV2 and AU plugins

`ichos::host` loads and runs other people's CLAP, VST3 and LV2 plugins,
and Audio Units on macOS. It's for building a DAW, an effect rack, a
batch processor or a test tool. One trait, `HostedPlugin`, covers every
format.

## Finding and loading plugins

```rust,no_run
use ichos::host::{load, scan, ProcessBuffers};
use ichos::Transport;

fn main() {
    for found in scan() {
        println!("{} by {} ({:?})", found.name, found.vendor, found.format);
    }

    let found = scan().into_iter().find(|p| !p.instrument).expect("no effects installed");
    let mut plugin = load(&found).expect("load");
    plugin.activate(48_000.0, 512).expect("activate");

    let (inputs, _, outputs) = plugin.channels();
    let input = vec![vec![0.0f32; 512]; inputs];
    let mut output = vec![vec![0.0f32; 512]; outputs];
    let ins: Vec<&[f32]> = input.iter().map(Vec::as_slice).collect();
    let mut outs: Vec<&mut [f32]> = output.iter_mut().map(Vec::as_mut_slice).collect();

    plugin
        .process(ProcessBuffers { frames: 512, inputs: &ins, sidechain: &[], outputs: &mut outs }, &[], Transport::default())
        .expect("process");
}
```

`scan()` looks in each format's standard folders (`standard_paths()`), and
`describe(path)` reads one file, which can hold several plugins. Each comes
back as a `PluginDescription`: format, path, ID, name, vendor, version and
whether it's an instrument. Save these to skip scanning next time.

## Scanning safely

Some plugins crash or hang when loaded. In a host that's your crash, not
theirs. `IsolatedScan` reads each plugin file in a short-lived helper process,
several at a time, and reports the ones that crashed or hung instead of
going down with them:

```rust,ignore
fn main() {
    // First thing: returns at once unless this process is a scan helper.
    ichos::host::scan_helper_main();

    let report = ichos::host::IsolatedScan::new().scan(&ichos::host::standard_paths());
    for (path, why) in &report.failures {
        eprintln!("skipped {}: {why}", path.display());
    }
}
```

Keep the failures list to skip or flag those files next time.

## Running a plugin

- `activate(sample_rate, max_frames)` before processing and `deactivate()`
  after.
- `process(buffers, events, transport)` for each block. Events are timed
  within the block, in order. Afterwards, `output_events()` holds what the
  plugin sent (MIDI out, note ends) and `take_param_changes()` the
  parameter changes it made itself, for recording automation.
- `params()` lists the parameters, and `param`, `set_param` and
  `param_text` read, set and format them.
- `save_state()` and `load_state(bytes)` save and restore everything, for
  projects.
- `latency()` reports the plugin's delay, for compensating it.

## Threads

A `HostedPlugin` is `Send` but not `Sync`. Call `process` from one audio
thread and everything else from the main thread, never at the same time.
Plugins loaded with `load` run in your process, so a crashing plugin
crashes the host. Scanning in helpers catches the plugins that crash
while loading, and [sandboxing](#plugins-in-their-own-process) guards
against the rest.

## Editors

`has_editor()`, then `open_editor(parent)` with a `ParentWindow` (an
`NSView`, `HWND` or X11 window) opens the plugin's own interface inside your
window, and returns its size. While it's open, call `idle()` on the main
thread about 30 times a second. `can_resize_editor` and `resize_editor`
handle resizable editors; `close_editor` closes it.

## Try it

`cargo run -p ichos-host --example inspect -- <plugin>` loads any CLAP or
VST3 plugin and puts it through its paces: parameters, processing, state and
its editor.

`--all` inspects every plugin in a file that holds several, like a shell
plugin collection.

## VST3 plugins with separate controllers

Most VST3 plugins (every JUCE-made one, and most commercial ones) split into
two objects: a processor that makes the sound, and an edit controller that
owns the parameters and the editor. Ichos hosts both layouts the same way.
It creates the controller from the class the processor names, connects the
two so they can message each other, and keeps them in step:

- parameter changes go to the controller, and to the processor in the next
  block;
- changes the processor reports go back to the controller, so the editor
  follows automation;
- state is saved from both halves, and on loading, the processor's state is
  given to the controller as well (`setComponentState`), as the VST3
  specification asks.

`tests/vst3_separate_controller.rs` checks this against Steinberg's own
example plugins (AGain, ADelay, and all 34 mda plugins), which you build
from the VST3 SDK; the file says how.

## LV2 plugins

LV2 bundles (`.lv2` folders) are found, described and loaded like the
other formats, with `PluginFormat::Lv2` and the plugin's URI as its id.
Bundles are read with Ichos's own Turtle reader, so no C libraries (lilv,
serd, sord) are needed.

Each control input port becomes a parameter, normalized over its range,
logarithmically where the port says so. A port designated `lv2:enabled`
becomes the bypass parameter. MIDI reaches the plugin through its atom
input, and MIDI it sends comes back as output events. Sidechain ports,
latency ports, the worker and state work too. A plugin that requires a
feature the host doesn't have is refused with a list of what's missing.

Not yet supported: plugin UIs, `time:Position` (so tempo-synced plugins
don't see the transport), presets, and state that saves files.

## Audio Units

On macOS, `audio_units()` lists the system's Audio Units: effects,
instruments, MIDI-controlled effects and generators. `scan()` includes
them; add them to an `IsolatedScan` report yourself. Units aren't files, so a description's
`path` is empty and its `id` holds the type, subtype and manufacturer
codes (`aufx:dely:appl`). Listing them runs no plugin code.

`load` opens a unit through the version 2 API, which also opens version 3
units. Parameters use the unit's own value strings. Instruments and MIDI
effects get MIDI, and units can read tempo, position and play state.
Latency is reported, and state is saved as the unit's class info.

Not yet supported: editors, sidechain inputs, MIDI out, and change
notifications for parameters the unit changes itself.

## Plugins in their own process

`load` runs a plugin inside your host, so a plugin that crashes takes the
host down with it. `ichos_host::sandbox` runs each plugin in a helper
process instead:

```rust,ignore
use ichos_host::sandbox::Sandbox;

fn main() {
    ichos_host::scan_helper_main(); // first thing: this may be a helper
    // …
    let mut plugin = Sandbox::new().load(&found)?;
    plugin.activate(48_000.0, 512)?;
}
```

A sandboxed plugin is a `HostedPlugin` like any other, so it also works
as a graph node. If its helper crashes, or takes longer than
`process_timeout` (half a second by default) over a block, `process`
returns an error and outputs silence. `crashed()` then says why, and
your host carries on. `restart()` starts a new helper and sets the
parameters as they were. Saved state isn't restored by `restart()`: load
it again afterwards.

Each block goes to the helper over a local socket and back. In a release
build a 256-frame stereo block takes about 90 µs more on an Apple-silicon
Mac. Processing
doesn't allocate in the host. Sandboxed plugins have no editor yet.

The helper is your own executable unless `Sandbox::helper` names another;
the `ichos-scan-helper` program works for both scanning and sandboxing.

## Graphs of plugins

`ichos_host::graph::Graph` connects plugins into chains, splits, mixes and
sends, like a mixer's channel or a modular patch:

```rust,ignore
use ichos_host::graph::{Graph, Port};

let mut graph = Graph::new(2, 2); // stereo in and out
let synth = graph.add(load(&synth_found)?);
let comp = graph.add(load(&compressor_found)?);
let verb = graph.add(load(&reverb_found)?);

graph.connect_events(Graph::INPUT, synth)?;     // notes to the synth
graph.connect_all(synth, comp)?;                 // channel by channel
graph.connect_all(synth, verb)?;                 // a parallel send
graph.connect(Graph::INPUT, 0, comp, Port::Sidechain(0))?;
graph.connect_all(comp, Graph::OUTPUT)?;         // summed with…
graph.connect_all(verb, Graph::OUTPUT)?;         // …the reverb
graph.activate(48_000.0, 512)?;

// each block, on the audio thread:
graph.process(&inputs, &mut outputs, &events, transport)?;
```

Several connections into one input are summed, and events from several
nodes are merged in time order. Connections that would make a loop are
refused.

Paths are latency-compensated: the reverb's output above is delayed to
line up with the compressor's, and notes are delayed with the audio they
belong to. `graph.latency()` is what to report to your own host. Call
`graph.update_latency()` when a plugin says its latency changed.

`process` doesn't allocate or lock. Adding, removing and connecting
nodes do, so make changes while the audio thread isn't processing the
graph. `graph.plugin_mut(node)` reaches a plugin's parameters, state and
editor.

A node can be anything that implements `graph::Processor`: a loaded
plugin, your own DSP, or another `Graph`, so graphs nest.

## Limitations

Hosting is tested on Linux and macOS; Windows testing is still to come.
