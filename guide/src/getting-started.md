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

Then make a project. The default is an instrument; `--effect` makes an
effect:

```sh
cargo ichos new my-synth
cd my-synth
cargo run
```

`cargo run` starts the standalone app. The project is an ordinary crate with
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
