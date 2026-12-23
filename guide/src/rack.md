# The rack app

`ichos-rack` is a small app built on [`ichos-host`](hosting.md): a chain of
plugins you can play live, from an audio device's input (or an instrument at
the top) to its output. Use it to try plugins without a DAW, and as an example
of a complete host.

```sh
cargo run --release -p ichos-rack
cargo run --release -p ichos-rack -- --output "MacBook Pro Speakers" --buffer 128
cargo run --release -p ichos-rack -- --input "MacBook Pro Microphone" my-rack.json
```

## The window

- **The top bar** has Open, Save and Save as for setups, then the output and
  input devices and MIDI. The MIDI button connects every MIDI input again and
  lists them when you hover over it. Then come the tempo and Play, which plugins
  see as the host's transport, and the CPU load, the chain's latency and the
  sample rate. If the audio thread had to play silence, the count of missed
  buffers shows here too.
- **The plugin list** comes from a scan of the standard plugin folders, run in
  helper processes so a plugin that crashes while loading can't take the app
  down. On macOS the list also has the system's Audio Units. Type in the
  search box to filter, and double-click a plugin to add it at the end of the
  chain. Tick **Add in their own process** first to sandbox the plugins you
  add.
- **The chain** runs from top to bottom. Each plugin takes the output of the
  one above it, and a mono output feeds both channels of a stereo plugin. An
  instrument starts a new signal. Every plugin gets the MIDI coming in. Each
  row has buttons to show the plugin's parameters, open its editor, bypass
  it, move it up or down, and remove it.
- **The keys** at the bottom play two octaves from C3. The keys `A` to `K`
  on the computer keyboard also play the upper octave, as long as no text box
  has focus. Next to the keys are the output meters and the latest message.

## Plugins in their own process

A sandboxed plugin runs in a helper process. The helper is `ichos-rack`
itself, started in helper mode. If the plugin crashes or takes longer than
250 ms over a block, only that plugin goes silent. The chain is wired around
it, its row says why it stopped, and **Restart** loads it again in a new
process with its last state. Each block costs a round trip between the two
processes: about 90 µs for 256 stereo frames on an M-series Mac. Sandboxed
plugins can't show their editors yet.

## Editors

CLAP and VST3 plugins with an editor get an **Editor** button. The editor
opens in a window of its own, sized as the plugin asks, and resizable if the
plugin allows it. Closing the window closes the editor. The rack can't yet
show LV2 UIs, Audio Units' own views, or editors of sandboxed plugins.

## Setups

A setup is a JSON file that holds the tempo and, for each plugin in order:

- how to find the plugin again: its format, path, ID and name;
- whether it runs in its own process, and whether it is bypassed;
- its state, in base64.

Opening a setup replaces the chain. A plugin that can't be found or restored
is left out and named in the messages, and the rest still load. A setup
written by a newer `ichos-rack` is refused rather than misread.

```json
{
  "version": 1,
  "tempo": 120.0,
  "slots": [
    { "format": "clap", "path": "/Library/Audio/Plug-Ins/CLAP/Synth.clap",
      "id": "com.example.synth", "name": "Synth", "instrument": true,
      "state": "…" },
    { "format": "au", "path": "", "id": "aufx:lpas:appl", "name": "AULowpass",
      "bypassed": true }
  ]
}
```

## Limits

- Adding a plugin, opening its editor or restarting it happens on the main
  thread under the engine's lock. The audio thread waits up to a quarter of a
  buffer for the lock, then plays silence and counts a missed buffer. So these
  actions can cause a short dropout, but changing a parameter doesn't.
- MIDI that plugins send out isn't routed anywhere.
- Plugins' sidechain inputs aren't connected.

## Using the pieces

The window is a thin layer over the `ichos_rack` library, which tests and
other apps can use without a device or a window:

```rust,ignore
use ichos_rack::{Engine, Rack, Setup};

let engine = Engine::new(48_000.0);
let mut rack = Rack::new();
rack.add(&engine, &description, /* sandboxed */ false)?;
let [left, right] = engine.lock().render_offline(0.5, 1024, &[]);
let (setup, _problems) = Setup::capture(&rack, &engine);
```

`Engine::open_output`, `open_input` and `connect_midi` connect it to real
devices.
