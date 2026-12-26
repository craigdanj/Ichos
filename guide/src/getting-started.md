# Installing and your first project

## What you need

- Rust 1.85 or newer (`rustup update`).
- On Linux, the ALSA and X11 headers:

  ```sh
  sudo apt install libasound2-dev libx11-dev libxkbcommon-dev libgl1-mesa-dev
  ```

- On macOS, CMake if you want Audio Units (`brew install cmake`). Without it,
  Ichos still builds CLAP and VST3.

## Try the examples

The repository has five example plugins. The synth is the quickest way to
hear Ichos:

```sh
git clone https://github.com/craigdanj/Ichos
cd Ichos
cargo run --release -p poly-synth
```

That opens a 16-voice synth. Play it with a MIDI keyboard, the on-screen keys,
or `A`–`L` on your computer keyboard (`Z` and `X` change octave). The other
examples are `sampler`, `delay`, `convolver` and `gain`.

## Make a project

`cargo ichos` is Ichos's command-line tool. It makes projects, builds plugin
bundles, installs them and runs validators. Install it once:

```sh
cargo install --path crates/cargo-ichos
```

Then make a project from one of the templates:

```sh
cargo ichos new my-synth                          # a polyphonic synth
cargo ichos new my-filter --template effect       # a stereo effect
cargo ichos new my-drive --template distortion    # an oversampled saturator
cargo ichos new my-arp --template midi-effect     # an arpeggiator
cd my-synth
cargo ichos dev                                   # run it, and again at each save
cargo test
```

Add `--gui vello` to any of them for an editor drawn with vector graphics on
the GPU, with knobs and switches instead of sliders (see
[Vector editors with Vello](vello-editors.md)). It needs Rust 1.89.

Each is a small working plugin with factory presets in `presets/`, tests in
`tests/plugin.rs`, and a GitHub Actions workflow in `.github/workflows` that
tests and bundles it on Linux, macOS and Windows. Change it into your own.

`cargo ichos dev` starts the standalone app and [reopens
it](standalone.md#rebuild-as-you-work) each time you save a file; `cargo run`
starts it once. The project is an ordinary crate with
two targets: a library holding the plugin (built as a `cdylib` for the plugin
formats) and a small `main.rs` that runs it as an app.

## Build plugins

```sh
cargo ichos bundle my-synth --release
cargo ichos install my-synth
```

`bundle` builds a `.clap` and a `.vst3`, plus an `.lv2` on Linux and an AU
`.component` on macOS, in `target/bundled`. `install` copies them to your
user plugin folders, where DAWs look. Rescan plugins in your DAW and it's
there.

The [shipping chapter](shipping.md) covers validation, universal macOS
binaries and code signing.
