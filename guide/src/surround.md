# Surround and immersive audio

By default a plugin's buses are described by their channel counts:
one channel is mono, two are stereo, and more are unnamed. A surround or
immersive plugin also names its speakers, so hosts connect the right channel
to the right speaker:

```rust,ignore
use ichos::{ChannelLayout, PluginInfo, Speaker};

const INFO: PluginInfo = PluginInfo {
    name: "Bed Reverb",
    vendor: "Example",
    id: "com.example.bed-reverb",
    ..PluginInfo::effect()
}
.with_layouts(ChannelLayout::Surround51, ChannelLayout::Atmos714);
```

`with_layouts` sets the channel counts too: 6 in and 12 out here. Pass
`ChannelLayout::Auto` to leave one side as it is (an instrument's input, say).

The layouts are mono, stereo, LCR, quad, 5.0, 5.1, 7.0, 7.1, 5.1.2, 5.1.4,
7.1.2, 7.1.4 (the common Dolby Atmos bed), first- to third-order ambisonics
and `Discrete(n)` for unnamed channels.

## Channel order

Channels arrive in the order `ChannelLayout::speakers()` lists them, in
every format, so the same code runs everywhere. Look a speaker up rather
than hard-coding its index:

```rust,ignore
let lfe = Self::INFO.output_layout().index_of(Speaker::Lfe);
```

The order is the VST3 one. The CLAP wrapper describes the same order to the
host through the surround extension, and the LV2 wrapper names each port and
gives it a port-group role (`pg:left`, `pg:lowFrequencyEffects`…). Ambisonic
buses are ACN-ordered with SN3D normalisation (AmbiX), and CLAP hosts are
told so through the ambisonic extension. AU plugins get their layouts from
the CLAP ones through clap-wrapper.

## What hosts may send

A bus whose layout you named only accepts those exact speakers. A VST3 host
that offers another arrangement is refused and asks again, rather than
feeding 7.1.4 audio to a plugin that expects twelve unrelated channels. Buses
you left on `Auto` accept any arrangement with the right channel count, as
they always have.

Layouts are fixed when the plugin is built. A plugin that wants to offer
several layouts is not supported yet.
