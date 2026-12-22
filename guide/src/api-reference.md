# API reference

The full API reference, generated from the source, is published alongside
this guide:

**[Ichos API reference](https://craigdanj.github.io/Ichos/api/ichos/)**

Start from the `ichos` crate. It re-exports everything, so its pages cover
the whole framework:

| Path | What's there |
|---|---|
| [`ichos`](https://craigdanj.github.io/Ichos/api/ichos/) | `Plugin`, `Buffer`, events, `render_offline`, and the modules below |
| [`ichos::prelude`](https://craigdanj.github.io/Ichos/api/ichos/prelude/) | what most plugins import |
| [`ichos::params`](https://craigdanj.github.io/Ichos/api/ichos_params/) | parameters |
| [`ichos::voices`](https://craigdanj.github.io/Ichos/api/ichos/voices/) | voice allocation for instruments |
| [`ichos::modulation`](https://craigdanj.github.io/Ichos/api/ichos/modulation/) | modulation matrix, LFOs and envelopes |
| [`ichos::dsp`](https://craigdanj.github.io/Ichos/api/ichos_dsp/) | oscillators, filters, effects and analysis |
| [`ichos::gui`](https://craigdanj.github.io/Ichos/api/ichos_egui/) | egui editors and widgets |
| [`ichos::io`](https://craigdanj.github.io/Ichos/api/ichos_io/) | audio files and recording |
| [`ichos::host`](https://craigdanj.github.io/Ichos/api/ichos_host/) | hosting CLAP, VST3, LV2 and AU plugins |

To read the reference offline, for the version you're using:

```sh
cargo doc --open -p ichos
```
