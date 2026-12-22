# Loading CLAP and VST3 plugins

`ichos::host` loads and runs other people's CLAP and VST3 plugins, for
building a DAW, an effect rack, a batch processor or a test tool. One trait,
`HostedPlugin`, covers both formats.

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
Plugins run in your process, so once loaded a crashing plugin crashes the
host; that's what scanning in helpers guards against.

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
