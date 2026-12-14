# Bundling, validating and signing

Each plugin format wants its own folder layout, metadata and file names.
`cargo ichos` builds them all from one crate.

## Bundle

```sh
cargo ichos bundle my-synth --release
```

This builds the crate and writes bundles to `target/bundled/`: a `.clap` and
a `.vst3` everywhere, an `.lv2` on Linux and an AU `.component` on macOS.
`--format clap,vst3` picks formats. The bundle name is the package name, or
`name` under `[package.metadata.ichos]` in `Cargo.toml`.

The AU is built with [clap-wrapper] and needs CMake (`brew install cmake`).
Without it, `bundle` skips the AU and builds the rest; `--format au` makes it
required.

On macOS, `--universal` builds one binary for Apple silicon and Intel. It
needs both Rust targets:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

## Install

```sh
cargo ichos install my-synth --release
```

copies the bundles to your user plugin folders, where DAWs look. Rescan in
the DAW to pick up a new plugin.

## Validate

```sh
cargo ichos validate my-synth --release
```

runs every validator it finds: clap-validator for CLAP, Steinberg's
`validator` for VST3, lv2lint for LV2, `auval` for AU (on macOS), and
pluginval. A missing validator is reported, with where to get it, and
skipped. Run it before each release; hosts are less forgiving than
validators.

## Sign and notarize (macOS)

macOS won't load unsigned plugins downloaded from the internet. With a
"Developer ID Application" certificate in your keychain:

```sh
cargo ichos sign my-synth --identity "Developer ID Application: Your Name (TEAMID)" --notarize my-profile
```

`--notarize` takes a keychain profile you've stored with `xcrun notarytool
store-credentials`. It submits each bundle to Apple and staples the result.

## Exporting formats by hand

`cargo ichos new` sets this up, but to do it yourself, build the crate as a
library too and export each format once:

```toml
[lib]
crate-type = ["cdylib", "rlib"]
```

```rust,ignore
ichos::clap::export_clap!(MySynth);
ichos::vst3::export_vst3!(MySynth);
ichos::lv2::export_lv2!(MySynth);
```

The AU comes from the CLAP build, so it needs no export of its own.

[clap-wrapper]: https://github.com/free-audio/clap-wrapper
