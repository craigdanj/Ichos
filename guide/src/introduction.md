# Introduction

Ichos is a Rust framework for audio plugins and applications. You write your
audio code once, as a type that implements [`Plugin`], and Ichos runs it as:

- a **desktop app** for macOS, Windows and Linux, with audio and MIDI devices,
  recording and saved settings;
- a **CLAP, VST3, LV2 or AU plugin** for Ableton Live, Logic Pro, Reaper,
  Bitwig and other DAWs.

It can also **host** CLAP, VST3, LV2 and AU plugins, for building DAWs, effect racks
and test tools.

Ichos handles the parts every plugin needs and nobody wants to write twice:
thread-safe parameters with sample-accurate automation, presets that show up
in each DAW's browser, undo, MIDI learn, voices and tuning for instruments,
loading files off the audio thread, plugin windows, bundling and signing. You
write the DSP and the interface. Interfaces use [egui], and Ichos's widgets
(parameter sliders, preset bar, meters, scope, modulation matrix, CPU meter)
work with any egui widget library.

It also watches for the mistakes that are easy to make in audio code. In debug
builds it reports any allocation or lock inside `process`, with the line that
made it, and every plugin gets a CPU meter for free.

## How this guide is organised

- **Getting started** installs the tools, makes a project and walks through a
  complete plugin.
- **Writing plugins** covers each feature in turn: parameters, processing,
  editors, presets, instruments and the rest. Read the ones you need.
- **Real-time code** is about writing `process` well: the real-time guard,
  measuring CPU load, and the DSP building blocks Ichos provides.
- **Shipping** covers the standalone app and turning a crate into bundles
  for each format.
- **Hosting plugins** is for building your own host.
- **Reference** lists the conventions the API follows and links to the full
  [API reference](api-reference.md).

The complete examples in this guide are compiled as tests, so they match the
current API. The shorter fragments show one call in context; the [examples]
folder has whole plugins using each feature.

## Status

Ichos is at 0.2. Every format is implemented. CLAP passes clap-validator, VST3
passes Steinberg's validator, and LV2 processes audio correctly under lilv.
Testing in real DAWs on macOS and Windows is still going on, and the API may
change before 1.0 (the [API conventions](conventions.md) chapter says what's
settled).

[`Plugin`]: https://craigdanj.github.io/Ichos/api/ichos/trait.Plugin.html
[egui]: https://github.com/emilk/egui
[examples]: https://github.com/craigdanj/Ichos/tree/main/examples
