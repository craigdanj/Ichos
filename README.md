# Ichos

A Rust framework for audio applications and plugins.

Write your audio code once as a `Plugin`, and run it as:

- a **desktop app** for macOS, Windows and Linux
- a **CLAP, VST3, LV2 or AU plugin** for Ableton Live, Logic Pro, Reaper, Bitwig and other DAWs

and Ichos can also **host** CLAP, VST3, LV2 and AU plugins, for building DAWs and effect racks.

Ichos handles audio and MIDI devices, thread-safe parameters with sample-accurate
automation, presets, recording, audio files, plugin windows and bundling. You write
the DSP and the interface, using egui or any egui widget library (crug included).

> **Status: 0.2.** Every format works in automated tests on Linux, macOS and
> Windows, but no plugin has been tried in a DAW yet. Expect breaking changes
> before 1.0.

**[Read the guide](https://craigdanj.github.io/Ichos/)** ·
[API reference](https://craigdanj.github.io/Ichos/api/ichos/)

## How well each part is tested

Every change is linted and tested on Linux, macOS and Windows, where the
synth example is also bundled as a plugin, validated and loaded into the Ichos
host. "By hand" is what else has been checked at least once.

| Part | On every change | By hand | Not yet |
|---|---|---|---|
| CLAP export | clap-validator, on all three systems | | DAWs |
| VST3 export | host-style tests, then loaded and rendered in the Ichos host, on all three | Steinberg's validator 47/47 on macOS | DAWs |
| LV2 export | host-style tests on all three; found by lilv (`lv2ls`) on Linux | lilv's `lv2apply` renders the right audio | lv2lint; the UI in a Linux DAW |
| AU export | | builds with `cargo ichos bundle` and passes `auval` on macOS | Logic Pro |
| Editors in plugin windows | | CLAP and VST3 editors open in X11 windows on Linux and in the Ichos host on macOS; Vello editors on macOS | Windows; DAWs; screen readers read aloud |
| Hosting | CLAP, VST3 and LV2 plugins load, render, crash and restart in tests on all three; AUs on macOS | Steinberg's SDK examples (AGain, ADelay, Note Expression Synth, 34 mda plugins) and their editors on macOS | commercial plugins |
| Standalone apps | offline tests of the audio engine and saved settings | played through a Mac's speakers | MIDI hardware; Linux and Windows sound cards |
| Rack app | chains, bypass, order, crashes and setups | on macOS, a CLAP synth into an Audio Unit, to the speakers | audio input, MIDI hardware, Linux and Windows |
| Installers | made, run and the result loaded, on macOS and Windows | | signed and notarized ones |

## Try it

```sh
cargo run --release -p poly-synth
```

This opens a 16-voice synth. Play it with a MIDI keyboard, the on-screen
keys, or `A`–`L` on your computer keyboard (`Z` and `X` change octave).

```sh
cargo run --release -p poly-synth -- --list-devices
cargo run --release -p poly-synth -- --output "MacBook Pro Speakers" --buffer 128
cargo run --release -p poly-synth -- --record take1.wav --record-format 24
```

In a standalone app, the device's input channels feed the plugin's main input
first and its sidechain after that. `--record-input` captures every input
channel before the plugin.

The standalone app remembers its settings between launches: parameters, MIDI
learn links and the plugin's own state (the sampler's loaded file, say). They
are restored at launch and saved on quit and every 10 seconds, in the
system's app settings folder (`~/Library/Application Support/<vendor>/<name>`
on macOS). `--state <file>` keeps them elsewhere, `--fresh` starts from the
defaults, and `--no-state` neither restores nor saves. Apps built on
`Session` call `session.saved_state(path)` for the same thing.

## Not tried with the real thing yet

These work in tests, on data the tests make or that's published, but wait for a
first try with what they're for:

- MPE, with a Seaboard, LinnStrument or other controller;
- SoundFonts and neural amp models, with files from elsewhere;
- Ableton Link, with other makers' apps.

## Making a plugin

```sh
cargo install --path crates/cargo-ichos     # once
cargo ichos new my-synth                    # --template synth, effect, distortion or midi-effect
cd my-synth
cargo run                                   # standalone app
cargo ichos dev                             # the same, rebuilt and reopened each time you save
cargo ichos bundle my-synth --release       # .clap, .vst3 (+ .lv2 on Linux, .component on macOS)
cargo ichos validate my-synth               # runs whatever validators you have installed
cargo ichos install my-synth                # copies bundles to your plugin folders
cargo ichos sign my-synth --identity "Developer ID Application: …" --notarize my-profile   # macOS
cargo ichos bundle my-synth --release --universal   # macOS: arm64 + x86_64 in one binary
cargo ichos installer my-synth --universal  # a .pkg on macOS, a setup program on Windows
```

Each template is a working plugin to change, not an empty shell:

| Template | What it makes |
|---|---|
| `synth` (the default) | a 16-voice synth: oscillator, resonant filter and envelope per voice |
| `effect` | a stereo tone filter with smoothed gain and a dry/wet mix |
| `distortion` | a saturator with four curves, oversampled 4× against aliasing |
| `midi-effect` | an arpeggiator at the host's tempo: rate, direction, octaves, gate |

Every project comes with factory presets, tests in `tests/plugin.rs`
(offline renders that check the sound and, in debug builds, that `process`
never allocates), a README, and a GitHub Actions workflow that runs clippy
and the tests and bundles the plugins on Linux, macOS and Windows. The
generated code passes clippy with `-D warnings` and `cargo fmt --check`, and
the distortion and arpeggiator pass Steinberg's VST3 validator (47/47).

`--universal` needs both Rust targets (`rustup target add aarch64-apple-darwin x86_64-apple-darwin`).
On macOS the AU (`.component`) is built with CMake (`brew install cmake`). Without it,
`bundle` and `install` skip the AU and still build CLAP and VST3; `--format au` makes it required.

To export formats yourself, add `crate-type = ["cdylib", "rlib"]` and:

```rust
ichos::clap::export_clap!(MySynth);
ichos::vst3::export_vst3!(MySynth);
ichos::lv2::export_lv2!(MySynth);
```

## A minimal plugin

```rust
use ichos::prelude::*;

#[derive(Params)]
struct GainParams {
    gain: FloatParam,
}

struct Gain {
    params: Arc<GainParams>,
}

impl Default for Gain {
    fn default() -> Self {
        let gain = FloatParam::new("gain", "Gain", 0.0, FloatRange::Linear { min: -60.0, max: 12.0 })
            .with_unit(" dB");
        Self { params: Arc::new(GainParams { gain }) }
    }
}

impl Plugin for Gain {
    const INFO: PluginInfo = PluginInfo {
        name: "Gain",
        vendor: "Me",
        id: "com.example.gain",
        ..PluginInfo::effect()
    };
    type Params = GainParams;

    fn params(&self) -> Arc<GainParams> {
        self.params.clone()
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus {
        buffer.apply_gain(ichos::dsp::db_to_gain(self.params.gain.value()));
        ProcessStatus::Normal
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        Some(ichos::gui::create_editor((320, 120), params, |ui, params| {
            ichos::gui::generic_ui(ui, &**params);
        }))
    }
}

fn main() {
    ichos::standalone::run::<Gain>().unwrap();
}
```

Real code would smooth the gain with `ichos::dsp::Smoother` to avoid zipper
noise. The poly-synth example shows how.

## Catching real-time mistakes

`process` must not allocate, free memory or wait on a lock: any of these can
take longer than the block lasts, and the result is a click on someone's
busy machine that never showed up in testing. In debug builds Ichos checks
this for you. Every call to `process` (in each plugin format, the standalone
app and `ichos::render`) is marked as audio-thread code, and an allocator
installed by the `ichos` crate reports anything allocated or freed there,
once per place, with where it happened:

```text
ichos: allocated 256 bytes on the audio thread, in process():
    <my_synth::Synth as ichos_core::plugin::Plugin>::process
        at src/lib.rs:36:42
```

Ichos's own blocking calls (the undo history, preset sync, the editor's
parameter queue) report themselves the same way, and
`ichos::audio_thread::check("…")` does it for yours, before a lock, say.
A plain `std::sync::Mutex` can't be noticed on its own, so use `try_lock` on
the audio thread or call `check` first.

Set `ICHOS_AUDIO_THREAD_GUARD=panic` to make `process` panic when it
returns (a test fails; a plugin in a host goes silent, as after any panic),
`abort` to stop at once, or `off`. `ichos::audio_thread::allow(|| …)` permits
something on purpose, and `audio_thread::violations()` counts them, for
tests. Release builds don't install the allocator. A plugin with its own
global allocator turns off the `audio-thread-guard` feature, or wraps it in
`ichos::audio_thread::GuardedAllocator` to keep the checks.

## CPU meter and profiling

Every block is timed by the wrapper (in each plugin format and the
standalone app), so every plugin knows how much of the audio thread it
uses: the time spent processing over the time the block lasts. Put
`ichos::gui::cpu_meter(ui)` in an editor for a small meter showing the
recent load and peak, and overruns (blocks that took longer than they
last) in red. Hover it for the average, the busiest block and any
real-time violations; click it to start again. The standalone app prints
the totals when it quits:

```text
CPU 0.5 % on average, 1.3 % at most (0.07 ms), 0 overruns in 1875 blocks
```

To see where the time goes inside `process`, time its parts with an
`ichos::cpu::Profile` and show them with `ichos::gui::profile_view`:

```rust
let profile = Arc::new(Profile::new(&["Voices", "Effects"])); // when created
let _voices = profile.section(0);                             // in process
```

`render_offline` returns the same figures in `Rendered::load`, so a test
or benchmark can check a plugin stays within budget. The poly-synth shows
both in its editor. Timing costs about 46 ns per block.

## Presets

A `Preset` is a named snapshot of the parameters (plus any `PluginState`),
stored as a small `.ichospreset` text file. A `PresetLibrary` holds the
factory presets you ship (embedded with `include_str!`) and the user's own,
saved in the platform's preset folder (`~/Library/Audio/Presets/<vendor>/<name>`
on macOS). `ichos::gui::PresetBar` gives an editor `◀ ▶`, Save and Delete, a
browser with search, tags and favourites, A/B compare, and a way to roll new
sounds or glide between two presets:

```rust
let presets = PresetBar::new(PresetLibrary::new(&Self::INFO, factory_presets()));
// in the editor closure:
presets.show(ui, &*params, None);
```

Loading a preset sends each change through the host as an edit, so DAWs
record it. See `examples/poly-synth`.

Return the same presets from `Plugin::factory_presets()` and they also show up
in each DAW's own preset browser, followed by the user's saved ones:

- **CLAP**: a preset-discovery factory (factory presets inside the plugin, the
  user folder as files) and the `preset-load` extension.
- **AU**: factory presets, through clap-wrapper's mapping of the CLAP ones.
- **VST3**: a program list on the root unit and a program-change parameter.
- **LV2**: `pset:Preset`s in the bundle's Turtle (factory presets only; LV2
  hosts keep users' presets themselves).

```rust
fn factory_presets() -> Vec<Preset> {
    FACTORY.iter().map(|t| Preset::parse(t).expect("valid")).collect()
}
```

A preset chosen in the DAW sets every parameter except bypass and tells the
host to re-read the values. The editor's `PresetBar` stays in step with the
DAW through a shared `PresetSync` (`GuiHost::presets()`): it shows the preset
the DAW loaded, and a preset loaded in the bar becomes the VST3 host's
current program. Saving or deleting a user preset in the bar refreshes the
VST3 program list. (If a plugin had no presets at all when it loaded, VST3 has
no program parameter, so presets saved later appear after a reload.) A
reopened editor shows the preset loaded last.

## Undo and redo

Every egui editor records its parameter edits: one step per drag, click or
typed value (quick repeats of one control merge), and one step per preset
load. `ichos::gui::undo_buttons(ui, &*params)` adds ↶ ↷ buttons and the
⌘Z / ⇧⌘Z (Ctrl+Z / Ctrl+Y) shortcuts; `generic_ui` handles the shortcuts by
itself. Undo replays the old values through the host, so automation
recording sees them. To record your own multi-parameter actions as one
step, wrap them in `GuiHost::begin_group` / `end_group`.

## Voices for instruments

`ichos::voices::Voices<V>` runs a fixed pool of your voices. You implement
`Voice` (`start`, `release`, `is_active`, `reset`), and it decides which voice
plays which note:

- polyphonic, mono or legato modes, with stealing by oldest, quietest, lowest
  or highest note (released notes go first);
- glide (always, or legato only), unison with a spread for detune and pan,
  and the sustain and sostenuto pedals;
- pitch bend, channel pressure, poly aftertouch, and per-note expressions
  (MPE and CLAP/VST3 note expressions) matched by note ID;
- note ends reported back to the host, so CLAP polyphonic modulation knows
  when a voice finishes.

`process` splits the block at events and every few frames (`control_frames`),
so a voice reads `note.frequency()` and its expressions once per chunk. It
never allocates. `examples/poly-synth` uses it:

```rust
self.voices.process(context.events, frames, |voices, range| {
    for (voice, note) in voices.active_mut() {
        voice.osc.set_frequency(note.frequency(), sample_rate);
        // render `range` of the output
    }
});
self.voices.take_note_ends(context.output_events, 0);
```

### Microtuning

`ichos::tuning` reads Scala scales (`.scl`) and keyboard maps (`.kbm`) into a
`Tuning`, a pitch for every key, and `Voices::set_tuning` plays it. Held
notes retune on the spot, glides run between tuned pitches, bend and tuning
expressions work on top, and keys a map leaves out don't play. Parse the
files off the audio thread (with a `loader`) and copy the `Tuning` in:

```rust
let tuning = Tuning::new(&Scale::parse(&scl)?, &KeyboardMap::parse(&kbm)?);
self.voices.set_tuning(&tuning); // in process(), when it changes
```

To follow an MTS-ESP master (MTS-ESP Suite, Bitwig and others retune every
plugin in a project at once), make an `ichos::mts::MtsClient` and poll it
each block. It loads the user's installed `libMTS` at run time, so there's
nothing to link, and without MTS-ESP it just never has a master:

```rust
if self.mts.update(&mut self.tuning, None) {
    self.voices.set_tuning(&self.tuning);
}
```

### Polyphonic modulation (CLAP)

Mark a parameter `.with_poly_modulation()` and CLAP hosts such as Bitwig can modulate it
per note. The modulation arrives as `EventKind::ParamMod` offsets, which never
change the parameter itself. `Voices` tracks them per note (and the all-notes
kind too), so a voice reads its own value:

```rust
let cutoff = note.modulate(&params.cutoff, smoothed_cutoff); // plain units
```

poly-synth modulates cutoff and resonance this way. VST3 has no polyphonic
modulation, so there a voice just sees the parameter.

### Modulation matrix

`ichos::modulation::ModMatrix` routes sources to parameters per voice: up to
32 routes, each a source (velocity, key, pressure, brightness, mod wheel,
unison spread, a per-note random value, or up to 32 of your own such as LFOs
and envelopes), an optional *via* source that scales it, a destination and an
amount. The editor changes it without locks, and since it's a `PluginState`
the routes save with the project. Each block, take a snapshot; per voice,
apply it and read parameters through it, which adds the host's polyphonic
modulation too:

```rust
let routes = self.matrix.routes(); // once per block
// per voice:
let mut sources = ModSources::from_note(note);
sources.set(ModSource::custom(0), lfo_value);
let cutoff = routes.apply(&sources).modulate_note(note, &params.cutoff, cutoff_now);
```

`ichos::gui::mod_matrix(ui, &matrix, &ModSource::BUILT_IN, &[&params.cutoff])`
edits it.

`ichos::modulation` also has sources to feed it. `Lfo` runs in Hz or synced to
the host's tempo (in phase with the song when free-running), free or
restarted with each note or once per note, with a delay, a fade-in and
smoothing for its steps. `ModEnvelope` is a delay-attack-hold-decay-sustain-release
envelope whose segments take exactly their set time, each with its own
curve, and which never jumps when notes start or end mid-way. Both work per
sample or per control chunk:

```rust
sources.set(ModSource::custom(0), voice.lfo.next_block(range.len()));
sources.set(ModSource::custom(1), voice.mod_env.next_block(range.len()));
```

The poly-synth gives each voice an LFO and a mod envelope, and routes
aftertouch to its filter by default.

## MIDI effects and MIDI 2.0

`PluginInfo::midi_effect()` makes a plugin with notes and MIDI in and out and
no audio: an arpeggiator, a chord generator, a transposer. DAWs list it with
their MIDI effects (CLAP `note-effect`, AU `aumi`, LV2 `MIDIPlugin`; VST3 has
no such category, so it's an Fx there). When bypassed, its input passes
through. As a standalone app it sends its output to a virtual MIDI port named
after it, or the port `--midi-output` names. `examples/chords` turns notes
into chords.

Hosts that speak MIDI 2.0 (CLAP's MIDI 2 dialect) keep its resolution: 16-bit
velocities and 32-bit controllers arrive as the same `f32` events, and
per-note controllers (`EventKind::PerNoteController`), RPN/NRPN
(`EventKind::ParameterNumber`), per-note pitch bend and exact note pitches
arrive too. `ichos::ump` converts Universal MIDI Packets both ways.

## MIDI learn

Every plugin that takes MIDI input can have hardware controllers linked to its
parameters. Right-click any `ichos-egui` parameter widget and choose
**MIDI Learn**, then move a knob on the controller. The same menu lists the
links and forgets them. For your own widgets, call
`ichos::gui::midi_learn_menu(ui, &response, param)`.

The wrapper applies the links (a `MidiMap`) before the plugin runs. A linked
controller becomes a sample-accurate parameter change, and the plugin doesn't
also get the CC. CLAP and VST3 report the change to the DAW so it can record
it, and the links are saved with the project. Learning skips bank select, the
sustain pedal and channel-mode messages. In code, `MidiMap::map` takes a
channel, a controller number and a range (reversed to invert):

```rust
if let Some(map) = gui_host(ctx).midi_map() {
    map.map(CcMapping { min: 1.0, max: 0.0, ..CcMapping::new(0, 74, params.cutoff.hash()) });
}
```

## Meters, scopes and spectra

`ichos::dsp::monitor` gets audio to the GUI without locking. A `LevelMeter`
(shared in an `Arc`) collects peak and RMS per channel; `MeterBallistics`
turns that into a meter display (falling peaks, peak hold, clip lights). An
`audio_tap` streams samples to the GUI for a `Scope` (a waveform that starts on
a zero crossing, so it stands still) or a `Spectrum` (windowed FFTs, in dB,
with log-spaced bands for drawing). The audio side never allocates or waits;
the GUI side is plain numbers, so any GUI library can draw it, and
`ichos::gui` has `level_meter`, `scope` and `spectrum` widgets. The convolver
example meters its output and shows its spectrum; the poly-synth has a scope.

## Loading files off the audio thread

`ichos::loader::<T>()` gives a `Loader` for the GUI or main thread and a
`LoadReceiver` for the audio thread. The loader runs each job (read a file,
resample it, build a wavetable or an IR) on its own worker thread; the
newest request wins. In `process`, `receiver.update(&mut slot)` swaps a
finished result in without blocking or allocating and sends the old value
back to be freed on the worker thread. `loader.status()` tells the editor
whether it's loading, loaded or failed. `examples/convolver` loads impulse
response files this way, saves the path with the project, and reloads it
when the sample rate changes. `examples/sampler` does the same for an
instrument: it plays the file per note through `Voices`, fades playing notes
out (and reports their ends with `Voices::stop_all`) before swapping in a new
sample, and shows the waveform with the `scope` widget.

To choose the file, `ichos::gui::FileDialog` shows the system's open, save or
folder dialog without blocking the editor. On macOS it's a sheet; the editor
polls for the answer each frame. It works the same in a plugin window and a
standalone app. `file_slot` combines a Browse… button, the file's name, the
loader's status and drag-and-drop (filtered by the dialog's file types):

```rust
// editor state: FileDialog::new("Load sample").filter("Audio", &["wav", "flac"])
if let Some(path) = file_slot(ui, &mut v.dialog, &v.loader.status(), "No sample") {
    v.loader.load(name_of(&path), move || read_sample(&path));
}
```

## Multi-sample instruments

The `sampler` feature (`ichos::sampler`) is for instruments recorded note by
note, such as pianos, drums and orchestral libraries:

- `sfz::read` reads an SFZ instrument's regions in its default state:
  `#define`/`#include`, header inheritance, controller defaults and curves,
  keyswitches, round robins and release triggers.
- `SoundFont` and `SoundFontPlayer` load `.sf2` files and play their presets.
- `prep::build` turns source recordings (WAV, AIFF, FLAC or MP3) into a library
  once. It trims silence and inaudible tails, thins velocity layers, applies
  fixed filters, matches levels, and writes 24-bit FLAC plus an
  `instrument.json`.
- `library::load` reads a library on several threads into 16-bit samples and
  a key × velocity map. Plugin instances in one process share it. Call it in
  a `loader` job.
- `SampleData::frame(pos)` plays a sample at any pitch with 4-point
  interpolation, and `playback_step` gives the step for a note.

See the guide's *Sampled instruments* chapter.

## Tempo sync

`ichos::tempo` keeps time with the host. `NoteValue` is a note length such as
`1/8.` (dotted) or `1/16T` (triplet), and works as an `EnumParam`. `BeatClock`
follows the host's tempo, bar and position, and runs on by itself while the
transport is stopped. `TempoLfo` and `StepSequencer` read the beat position
from it, so they stay in phase with the song and loops:

```rust
use ichos::tempo::{BeatClock, LfoShape, NoteValue, TempoLfo};

// in process():
self.clock.sync(&context.transport);
let rate = self.params.rate.value();             // EnumParam<NoteValue>
let wobble = TempoLfo::new(rate, LfoShape::Sine).value(&self.clock);
let delay_samples = self.clock.samples(rate);
// … render the block, then:
self.clock.advance(buffer.frames());
```

`StepSequencer::process` reports each step's start and gate end at the
exact sample, with swing and gate length. When the host jumps, it closes the
open gate. The delay example's Sync switch sets its time as a note length.

For apps, `ichos::link` shares tempo and beat with Ableton Link apps on the
network, and every standalone app has a `--link` option.

## Oversampling

`const OVERSAMPLING: Oversampling = Oversampling::linear(4);` in a `Plugin`
runs its whole `process` at 4× the host's rate, for distortion and saturation
that would otherwise alias. The wrapper upsamples, scales event times, filters
and downsamples, and reports the added latency to the host. It works in every
format, the standalone app and `render_offline`. A hard-clipped 7 kHz sine
goes from 15 dB of aliasing below the fundamental to 45 dB below, for about
0.4 % of a core per channel. `Oversampling::minimum_phase(n)` trades some
phase shift for less latency.

## Double precision

VST3 and CLAP hosts that run in double precision (64-bit audio) work with
every Ichos plugin: the wrapper converts to and from `f32` around `process`.
For DSP that benefits from it end to end, opt in and implement `process_f64`;
`Buffer<f64>` has the same methods:

```rust
const DOUBLE_PRECISION: bool = true;

fn process_f64(&mut self, buffer: &mut Buffer<'_, '_, f64>, _: &mut ProcessContext) -> ProcessStatus {
    buffer.apply_gain(f64::from(db_to_gain(self.params.gain.value())));
    ProcessStatus::Normal
}
```

The host still decides: in a single-precision host `process` runs instead.
Sidechain input stays `f32`.

## Crates

| Crate | Purpose |
|---|---|
| `ichos` | The one to depend on. Re-exports everything below. |
| `ichos-core` | `Plugin` trait, planar `Buffer`, events, transport, offline `render` |
| `ichos-params` | Lock-free parameters, ranges, text formatting, preset state |
| `ichos-dsp` | Oscillators (PolyBLEP and band-limited wavetable), state-variable filter, ADSR, smoothing, oversampling, convolution, granular engine, look-ahead limiter (true peaks too) and compressor, loudness meter (LUFS), linear-phase and dynamic EQ, vocoder, effects, physical modelling (strings, tubes, bars, bells and drums), FFT |
| `ichos-derive` | `#[derive(Params)]` |
| `ichos-standalone` | Desktop runner: audio devices (cpal), MIDI (midir), editor window, recording |
| `ichos-egui` | egui editors (standalone and embedded), parameter widgets with automation gestures, generic editor, on-screen keyboard |
| `ichos-egui-baseview` | egui 0.38 backend for plugin windows (fork of egui-baseview) |
| `ichos-clap`, `ichos-vst3`, `ichos-lv2` | Plugin format wrappers |
| `ichos-io` | WAV/AIFF/FLAC/MP3 reading, WAV/FLAC writing, sound regression tests, resampling, impulse-response loading, disk recording, file playback |
| `ichos-release` | License keys, trials and notices of new versions, for plugins you give out or sell (feature `release`) |
| `ichos-link` | Tempo and beat in step with Ableton Link apps on the local network (feature `link`) |
| `ichos-neural` | Neural amp models: plays `.nam` captures of real amps at any sample rate (feature `neural`) |
| `ichos-sampler` | Multi-sample instruments: SFZ reader, sample-library format and shared loader, interpolated playback, sample preparation (feature `sampler`) |
| `ichos-host` | Scan (crash-safe, in helper processes), load and run CLAP and VST3 plugins |
| `ichos-rack` | An app for chaining plugins and playing them live: devices, MIDI, editors, sandboxing, setups |
| `cargo-ichos` | `new`, `dev`, `bundle`, `install`, `validate`, `sign`, `installer`, `license` |

Examples: `poly-synth` (16-voice synth with presets and an on-screen keyboard), `sampler`
(plays a sound file across the keyboard and shows its waveform), `delay`
(stereo ping-pong delay), `convolver` (convolution reverb loading IR files), `chords` (a MIDI effect), `gain` (the plugin below). `cargo run -p ichos-host
--example inspect -- <plugin>` loads any CLAP or VST3 and puts it through its paces.
`cargo run --release -p ichos-rack` chains installed plugins and plays them live.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how it fits together.

## Linux

Install the ALSA and X11 headers first:

```sh
sudo apt install libasound2-dev libx11-dev libxkbcommon-dev libgl1-mesa-dev
```

## Licence

MIT. See [LICENSE](LICENSE).
