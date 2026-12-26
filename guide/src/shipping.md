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

## Crash reports

When code in a plugin panics, the wrapper silences it and the host goes on.
In a release, it also writes a report that the user can send you: a text file
with the message, the line, the plugin's version, the host, the system and how
the code got there. Nothing is sent by itself, and the user's name is taken out
of the paths.

| | Where |
|---|---|
| macOS | `~/Library/Logs/<vendor>/<name>/` (also in the Console app) |
| Windows | `%LOCALAPPDATA%\<vendor>\<name>\Crashes\` |
| Linux | `~/.local/state/<vendor>/<name>/crashes/` |

- Set `url` in your `PluginInfo`: the report asks the user to send it there.
- `ichos::crash_reports(&MySynth::INFO)` lists them, newest first, so your
  editor can say that there is one.
- For function names in the report, don't strip them: leave `strip` out of the
  release profile in `Cargo.toml`. On Windows they're in the `.pdb` file, so keep
  that of each release.
- Memory errors in `unsafe` code or C libraries aren't panics. They end the
  host, and are in the system's or the DAW's own crash report.
- `ICHOS_CRASH_REPORTS` sets another folder, or `off`. Under `cargo` there are
  no reports unless it's set, as the panic is in the terminal.

## Telling people about new versions

With the `release` feature, an editor can say when there's a new version. Put a
small text file on your website, and change it at each release:

```text
version = 1.3.0
url = https://example.com/loud
notes = Two new amps, and it uses half as much CPU.
```

```rust,ignore
use ichos::release::Updates;

// when the editor opens
let updates = Updates::new(&Loud::INFO, "https://example.com/loud/version.txt");
updates.look(); // in the background, once a day at most

// where it's drawn, here with egui
if let Some(update) = updates.available() {
    ui.horizontal(|ui| {
        ui.label(format!("Version {} is out. {}", update.version, update.notes));
        if ui.button("Get it").clicked() {
            update.open(); // the page, in the browser
        }
        if ui.button("Skip").clicked() {
            updates.skip();
        }
    });
}
```

It only points to your page: nothing is downloaded or installed. Nothing about
the user is sent, but your server sees that someone at their internet address
asked. Say so where you describe the plugin, and offer a switch for
`updates.set_enabled(false)`.

The version it compares with is the one in your `PluginInfo`. Set that to
`env!("CARGO_PKG_VERSION")`, so it's always the one in `Cargo.toml`.

## License keys

If you sell a plugin, the `release` feature can check that people have a license.
A license is a few lines of text with their name in it, signed with a secret key
that only you have. The plugin has the public key that goes with it, so it can
check the license by itself, without the internet.

Make the keys once, and keep the secret one out of your repository:

```sh
cargo ichos license new-keys ~/secrets/loud.key
```

That prints the public key, for the plugin:

```rust,ignore
use ichos::release::{LicenseStatus, LicenseTerms, Licensing};

const TERMS: LicenseTerms = LicenseTerms {
    public_key: "ichos-public-…",
    released: Some("2026-12-26"), // the day this version came out
    trial_days: 14,               // 0 for no trial
};

// in the plugin's default(), in an Arc for the editor to share
let licensing = Arc::new(Licensing::new(&Loud::INFO, &TERMS));

// in the editor
match licensing.status() {
    LicenseStatus::Licensed(l) => { ui.label(format!("Licensed to {}", l.name)); }
    LicenseStatus::Trial { days_left } => { ui.label(format!("{days_left} days left")); }
    _ => { /* a text box to paste a license, and licensing.enter(&text) */ }
}
```

`licensing.is_active()` is real-time safe. What happens without a license is up
to you: a second of silence each minute is usual. `enter` says why a license
doesn't do, in words you can show.

For each sale, make a license and send it:

```sh
cargo ichos license make --key ~/secrets/loud.key --product com.us.loud --name "Jane Doe"
```

- `--updates-until 2027-12-31` makes it good for versions that came out by then,
  `--expires` for that long only, and `--note` adds an order number, say.
- A web shop can make them itself with `SecretKey::license`. In another language,
  it's an Ed25519 signature of the `key = value` lines, both in URL-safe base64
  without padding, with a dot between them.
- If you lose the secret key, you need a new one, a new version of the plugin and
  new licenses for everybody. Keep a copy.
- This keeps honest people honest. Someone determined can take a check out of any
  plugin, and the trial starts over if they delete its file.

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
