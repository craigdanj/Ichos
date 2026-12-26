# Bundling, signing and installers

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

## Installers

```sh
cargo ichos installer my-synth --universal
```

makes one file to give to people, in `target/bundled`: `MySynth 1.0.0.pkg` on
macOS, `MySynth 1.0.0 Setup.exe` on Windows. It's always a release build.
People can choose which formats to install. The plugins go where every DAW
looks, for everyone who uses the computer; on macOS you can also install just
for yourself. Installing a new version replaces the old one.

- `--format clap,vst3` picks what goes in, as for `bundle`.
- Without `--universal`, a `.pkg` made on Apple silicon turns Intel Macs away.
- `license-file` in `Cargo.toml` is shown before installing.
- `vendor` under `[package.metadata.ichos]` is the publisher Windows shows.

Windows setup programs are made with [Inno Setup], which is free; install it
first. They add an entry to Installed apps to uninstall the plugins. On Linux,
share the bundles in an archive.

### Signed installers

macOS warns people about unsigned installers from the internet. Signing takes
two certificates, "Developer ID Application" for the plugins and "Developer ID
Installer" for the `.pkg`:

```sh
cargo ichos installer my-synth --universal \
    --identity "Developer ID Application: Your Name (TEAMID)" \
    --installer-identity "Developer ID Installer: Your Name (TEAMID)" \
    --notarize my-profile
```

There's no need to run `cargo ichos sign` first. On Windows, sign the setup
program with Microsoft's `signtool`.

[Inno Setup]: https://jrsoftware.org/isinfo.php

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
