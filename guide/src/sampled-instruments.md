# Sampled instruments

A sampled instrument plays recordings: a piano recorded note by note at
several strengths, a drum kit, an orchestral section. `ichos::sampler`
(feature `sampler`) covers the parts every such instrument needs:

| Module | Does |
|---|---|
| `sfz` | Reads SFZ instruments, the common format for free sample libraries |
| `sf2` | Loads and plays SoundFonts |
| `prep` | Turns source recordings into a compact library, once |
| `library` | Loads a library into memory and shares it between plugin instances |
| `sample` | Plays a sample at any pitch |

How the notes respond (envelopes, dampers, pedals, round robins) is the
instrument's own business: write it with [`Voices`](instruments.md) or by
hand.

## Preparing a library

Downloaded libraries are big and irregular: long silent tails, more
velocity layers than a plugin needs, WAV, AIFF, FLAC or MP3 at any level.
`prep::build` turns their zones into one tidy library, a folder holding an
`instrument.json` and 24-bit FLAC files:

- it trims silence before the attack (if asked) and cuts each tail where it
  sinks into the recording's noise, fading it out;
- it keeps at most `max_layers` velocity layers per key range, evenly
  spread;
- it applies an SFZ region's fixed low-pass `cutoff`;
- it sets the level so the loudest zone at middle C peaks at −8 dBFS.

Run it in a build tool or a first-run step. It's file-heavy and takes
seconds to minutes:

```rust,no_run
use ichos::sampler::{prep, sfz};
use std::path::Path;

fn prepare() -> Result<(), ichos::sampler::SamplerError> {
    // a download may hold several instruments: choose one by name
    let sfz_file = sfz::pick(Path::new("downloads/grand"), &["close mics"], &["lite"])?;
    let zones = sfz::read(&sfz_file)?
        .into_iter()
        .map(prep::SourceZone::from)
        .collect();
    let settings = prep::BuildSettings {
        max_layers: 6,
        ..prep::BuildSettings::default()
    };
    let report = prep::build("grand", zones, Path::new("libraries/grand"), &settings, &|done, total| {
        eprintln!("{done}/{total}")
    })?;
    eprintln!("{} zones, {} MB in memory", report.zones, report.bytes >> 20);
    Ok(())
}
```

`sfz::read` evaluates the instrument in its default state: controllers at
their `set_cc` values, the default keyswitch, the first round robin.
Regions that only play otherwise (pedal-down layers, alternative mic
positions switched by a controller) are left out. Recordings without an
SFZ become zones by hand: fill in a `SourceZone` per file, with
`trim_onset: true` if the recordings start with silence.

## Loading it

`library::load` reads a library on several threads, keeping samples as
16-bit integers (half the memory of `f32`). It also builds a 128 × 128
key × velocity map that fills gaps with the nearest layer or key. If
another plugin instance in the process already holds that library, it
shares the copy instead of reading it again. Call it from a
[loader](loading-files.md) job, and show `Progress::fraction` in the
editor:

```rust,no_run
use ichos::sampler::{Library, library};
use std::path::PathBuf;
use std::sync::Arc;

let (loader, mut receiver) = ichos::loader::<Arc<Library>>();
let progress = Arc::new(library::Progress::default());
let p = progress.clone();
let dir = PathBuf::from("libraries/grand");
loader.load("Grand", move || library::load(&dir, &p).map_err(|e| e.to_string()));
// in process(): if let Some(new) = receiver.try_recv() { … }
# let _ = &mut receiver;
```

## Playing it

A voice looks up its zone once, at note-on, then steps through the sample.
`playback_step` gives the step for a note from the zone's root and the two
sample rates. `SampleData::frame` interpolates with a 4-point spline and
returns silence past the end. Both are real-time safe:

```rust
use ichos::sampler::{Library, playback_step};

struct SampleVoice {
    zone: usize,
    pos: f64,
    step: f64,
    gain: f32,
}

fn start(lib: &Library, key: u8, velocity: u8, output_rate: f64) -> Option<SampleVoice> {
    let zone = lib.map.get(key, velocity)?;
    let z = &lib.zones[zone];
    let sample = &lib.samples[z.sample as usize];
    Some(SampleVoice {
        zone,
        pos: 0.0,
        step: playback_step(z.root, key as f32, sample.sample_rate(), output_rate),
        gain: z.gain * lib.level,
    })
}

fn render(lib: &Library, v: &mut SampleVoice, left: &mut [f32], right: &mut [f32]) -> bool {
    let sample = &lib.samples[lib.zones[v.zone].sample as usize];
    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        if v.pos >= sample.frames() as f64 {
            return false; // finished
        }
        let (sl, sr) = sample.frame(v.pos);
        *l += sl * v.gain;
        *r += sr * v.gain;
        v.pos += v.step;
    }
    true
}
```

Zones also carry what SFZ libraries say about dynamics, and applying it is
up to the instrument:

- `veltrack` says how much quieter softer notes play within a velocity layer.
- `rt_decay` says how fast a release sample fades the longer the key was held.
- `Library::releases` and `release_map` hold the key-up samples, if the
  library has any.

## SoundFonts

A SoundFont (`.sf2`) is one file with both the recordings and the instruments
made from them, often a whole General MIDI set. Unlike an SFZ, it says how
everything plays, so `ichos::sampler::sf2` comes with a complete player:

```rust,ignore
use ichos::sampler::sf2::{SoundFont, SoundFontPlayer};

// on a loader thread
let font = Arc::new(SoundFont::read("strings.sf2".as_ref())?);
for preset in font.presets() {
    println!("{}:{} {}", preset.bank, preset.program, preset.name);
}

// in the plugin
if let Some(font) = self.receiver.try_recv() {
    if let Some(old) = self.player.set_font(Some(font)) {
        self.receiver.retire(old);
    }
}
self.player.process(ctx.events, left, right);
```

`process` adds to the buffers, so clear them first. `set_preset` chooses the
instrument; MIDI program changes do too, a channel at a time, with channel 10
for drums. The pedals, pitch bend, MPE and tunings of [`Voices`](instruments.md)
all work, and so do the font's loops, envelopes, LFOs, filters and layers.

Three things aren't read: a font's own modulators (the usual ones are built
in), 24-bit extensions (they play at 16 bits), and compressed `.sf3` fonts.
Most fonts are made by someone: check the licence before you ship one inside a
plugin.
