# __DISPLAY__

__BLURB__

Made with [Ichos](https://github.com/craigdanj/Ichos). One crate builds a
standalone app and CLAP, VST3 and LV2 plugins (and an Audio Unit on macOS).

```sh
cargo run                              # the standalone app
cargo ichos dev                        # the same, reopened each time you save
cargo run -- --help                    # its options: devices, MIDI, sample rate
cargo test                             # the tests in tests/
cargo ichos bundle __NAME__ --release   # plugins, in target/bundled
cargo ichos install __NAME__ --release  # bundle and copy to your plugin folders
cargo ichos validate __NAME__           # check them with the format validators
```

## Where things are

- `src/lib.rs`: the plugin: its parameters and `process`.
- `src/editor.rs`: __EDITOR__
- `presets/`: factory presets, built in with `include_str!`. Save a new one
  from the standalone app's preset menu and drop the file here.
- `tests/plugin.rs`: renders the plugin offline and checks what comes out.
  Debug builds also fail a test if `process` allocates.
- `.github/workflows/ci.yml`: tests and bundles on Linux, macOS and Windows,
  and keeps the plugins as build artifacts.

Before you release, change `id` in `Cargo.toml` and `src/lib.rs` to your own
reverse-domain name, and pick your own Audio Unit codes. Hosts tell plugins
apart by these, so they must never change after that.
