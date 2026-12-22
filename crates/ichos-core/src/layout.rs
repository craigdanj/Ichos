//! Channel layouts: which speaker each channel of a bus feeds.
//!
//! Most plugins only need channel counts ([`crate::PluginInfo::input_channels`]),
//! and get mono, stereo or unnamed channels. Surround and immersive plugins
//! (5.1, 7.1.4 Atmos beds, ambisonics) also say which speaker each channel is,
//! so hosts route them correctly:
//!
//! ```
//! use ichos_core::{ChannelLayout, PluginInfo, Speaker};
//!
//! const INFO: PluginInfo = PluginInfo {
//!     name: "Bed Reverb",
//!     id: "com.example.bed-reverb",
//!     ..PluginInfo::effect()
//! }
//! .with_layouts(ChannelLayout::Atmos714, ChannelLayout::Atmos714);
//!
//! assert_eq!(INFO.output_channels, 12);
//! assert_eq!(ChannelLayout::Atmos714.index_of(Speaker::Lfe), Some(3));
//! ```
//!
//! # Channel order
//!
//! A bus's channels always arrive in the order [`ChannelLayout::speakers`]
//! lists them, in every format. That order is the VST3 one (ascending
//! speaker bit), and the CLAP and LV2 wrappers describe the same order to
//! their hosts, so no wrapper reorders audio. Ambisonic channels are in ACN
//! order with SN3D normalisation (AmbiX).

/// One loudspeaker position.
///
/// Names follow the VST3 speaker set. In 5.1 the surrounds are
/// [`Speaker::SurroundLeft`] / [`Speaker::SurroundRight`]; 7.1 adds the side
/// pair [`Speaker::SideLeft`] / [`Speaker::SideRight`], with the surrounds
/// behind the listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Speaker {
    Left,
    Right,
    Center,
    /// Low-frequency effects (the ".1").
    Lfe,
    SurroundLeft,
    SurroundRight,
    LeftOfCenter,
    RightOfCenter,
    /// Rear centre.
    SurroundCenter,
    SideLeft,
    SideRight,
    /// Directly overhead.
    TopCenter,
    TopFrontLeft,
    TopFrontCenter,
    TopFrontRight,
    TopRearLeft,
    TopRearCenter,
    TopRearRight,
    TopSideLeft,
    TopSideRight,
    /// A channel with no position: discrete outputs, or a layout the format
    /// can't name.
    Unnamed,
    /// An ambisonic component, by its ACN index (0–15).
    Ambisonic(u8),
}

impl Speaker {
    /// The VST3 `Speaker` bit for this position, or `None` for
    /// [`Speaker::Unnamed`].
    pub const fn vst3_bit(self) -> Option<u64> {
        let bit = match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Center => 2,
            Self::Lfe => 3,
            Self::SurroundLeft => 4,
            Self::SurroundRight => 5,
            Self::LeftOfCenter => 6,
            Self::RightOfCenter => 7,
            Self::SurroundCenter => 8,
            Self::SideLeft => 9,
            Self::SideRight => 10,
            Self::TopCenter => 11,
            Self::TopFrontLeft => 12,
            Self::TopFrontCenter => 13,
            Self::TopFrontRight => 14,
            Self::TopRearLeft => 15,
            Self::TopRearCenter => 16,
            Self::TopRearRight => 17,
            Self::TopSideLeft => 24,
            Self::TopSideRight => 25,
            Self::Ambisonic(n) => match n {
                0..=3 => 20 + n as u32,
                4..=15 => 38 + (n as u32 - 4),
                _ => return None,
            },
            Self::Unnamed => return None,
        };
        Some(1u64 << bit)
    }

    /// The CLAP surround position (`CLAP_SURROUND_*`), or `None` for
    /// ambisonic and unnamed channels.
    pub const fn clap_position(self) -> Option<u8> {
        Some(match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Center => 2,
            Self::Lfe => 3,
            Self::SurroundLeft => 4,
            Self::SurroundRight => 5,
            Self::LeftOfCenter => 6,
            Self::RightOfCenter => 7,
            Self::SurroundCenter => 8,
            Self::SideLeft => 9,
            Self::SideRight => 10,
            Self::TopCenter => 11,
            Self::TopFrontLeft => 12,
            Self::TopFrontCenter => 13,
            Self::TopFrontRight => 14,
            Self::TopRearLeft => 15,
            Self::TopRearCenter => 16,
            Self::TopRearRight => 17,
            Self::TopSideLeft => 18,
            Self::TopSideRight => 19,
            Self::Unnamed | Self::Ambisonic(_) => return None,
        })
    }

    /// The LV2 port-groups role (`pg:` designation), where there is one.
    pub const fn lv2_role(self) -> Option<&'static str> {
        Some(match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
            Self::Lfe => "lowFrequencyEffects",
            Self::SurroundLeft => "rearLeft",
            Self::SurroundRight => "rearRight",
            Self::LeftOfCenter => "centerLeft",
            Self::RightOfCenter => "centerRight",
            Self::SurroundCenter => "rearCenter",
            Self::SideLeft => "sideLeft",
            Self::SideRight => "sideRight",
            Self::Ambisonic(0) => "ACN0",
            Self::Ambisonic(1) => "ACN1",
            Self::Ambisonic(2) => "ACN2",
            Self::Ambisonic(3) => "ACN3",
            Self::Ambisonic(4) => "ACN4",
            Self::Ambisonic(5) => "ACN5",
            Self::Ambisonic(6) => "ACN6",
            Self::Ambisonic(7) => "ACN7",
            Self::Ambisonic(8) => "ACN8",
            Self::Ambisonic(9) => "ACN9",
            Self::Ambisonic(10) => "ACN10",
            Self::Ambisonic(11) => "ACN11",
            Self::Ambisonic(12) => "ACN12",
            Self::Ambisonic(13) => "ACN13",
            Self::Ambisonic(14) => "ACN14",
            Self::Ambisonic(15) => "ACN15",
            _ => return None,
        })
    }

    /// A short label for meters and channel strips: `"L"`, `"LFE"`, `"Tfl"`, `"W"`…
    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Left => "L",
            Self::Right => "R",
            Self::Center => "C",
            Self::Lfe => "LFE",
            Self::SurroundLeft => "Ls",
            Self::SurroundRight => "Rs",
            Self::LeftOfCenter => "Lc",
            Self::RightOfCenter => "Rc",
            Self::SurroundCenter => "Cs",
            Self::SideLeft => "Lss",
            Self::SideRight => "Rss",
            Self::TopCenter => "Tc",
            Self::TopFrontLeft => "Tfl",
            Self::TopFrontCenter => "Tfc",
            Self::TopFrontRight => "Tfr",
            Self::TopRearLeft => "Trl",
            Self::TopRearCenter => "Trc",
            Self::TopRearRight => "Trr",
            Self::TopSideLeft => "Tsl",
            Self::TopSideRight => "Tsr",
            Self::Unnamed => "",
            Self::Ambisonic(0) => "W",
            Self::Ambisonic(1) => "Y",
            Self::Ambisonic(2) => "Z",
            Self::Ambisonic(3) => "X",
            Self::Ambisonic(_) => "ACN",
        }
    }
}

use Speaker::*;

const MONO: &[Speaker] = &[Center];
const STEREO: &[Speaker] = &[Left, Right];
const LCR: &[Speaker] = &[Left, Right, Center];
const QUAD: &[Speaker] = &[Left, Right, SurroundLeft, SurroundRight];
const S50: &[Speaker] = &[Left, Right, Center, SurroundLeft, SurroundRight];
const S51: &[Speaker] = &[Left, Right, Center, Lfe, SurroundLeft, SurroundRight];
const S70: &[Speaker] = &[
    Left,
    Right,
    Center,
    SurroundLeft,
    SurroundRight,
    SideLeft,
    SideRight,
];
const S71: &[Speaker] = &[
    Left,
    Right,
    Center,
    Lfe,
    SurroundLeft,
    SurroundRight,
    SideLeft,
    SideRight,
];
const S512: &[Speaker] = &[
    Left,
    Right,
    Center,
    Lfe,
    SurroundLeft,
    SurroundRight,
    TopSideLeft,
    TopSideRight,
];
const S514: &[Speaker] = &[
    Left,
    Right,
    Center,
    Lfe,
    SurroundLeft,
    SurroundRight,
    TopFrontLeft,
    TopFrontRight,
    TopRearLeft,
    TopRearRight,
];
const S712: &[Speaker] = &[
    Left,
    Right,
    Center,
    Lfe,
    SurroundLeft,
    SurroundRight,
    SideLeft,
    SideRight,
    TopSideLeft,
    TopSideRight,
];
const S714: &[Speaker] = &[
    Left,
    Right,
    Center,
    Lfe,
    SurroundLeft,
    SurroundRight,
    SideLeft,
    SideRight,
    TopFrontLeft,
    TopFrontRight,
    TopRearLeft,
    TopRearRight,
];
const AMBI: &[Speaker] = &[
    Ambisonic(0),
    Ambisonic(1),
    Ambisonic(2),
    Ambisonic(3),
    Ambisonic(4),
    Ambisonic(5),
    Ambisonic(6),
    Ambisonic(7),
    Ambisonic(8),
    Ambisonic(9),
    Ambisonic(10),
    Ambisonic(11),
    Ambisonic(12),
    Ambisonic(13),
    Ambisonic(14),
    Ambisonic(15),
];
const UNNAMED: &[Speaker] = &[Unnamed; crate::MAX_CHANNELS];

/// What the channels of one bus are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ChannelLayout {
    /// Decided by the channel count: 1 is mono, 2 stereo, more are unnamed.
    /// The default, so plain plugins never mention layouts.
    #[default]
    Auto,
    Mono,
    Stereo,
    /// L R C.
    Lcr,
    /// L R Ls Rs.
    Quad,
    /// L R C Ls Rs.
    Surround50,
    /// L R C LFE Ls Rs.
    Surround51,
    /// L R C Ls Rs Lss Rss.
    Surround70,
    /// L R C LFE Ls Rs Lss Rss.
    Surround71,
    /// 5.1 with two overhead side speakers.
    Atmos512,
    /// 5.1 with four overhead speakers.
    Atmos514,
    /// 7.1 with two overhead side speakers.
    Atmos712,
    /// 7.1 with four overhead speakers: the common Dolby Atmos bed.
    Atmos714,
    /// Full-sphere ambisonics of order 1 to 3 (4, 9 or 16 channels), ACN/SN3D.
    Ambisonic(u8),
    /// `n` channels with no positions (multi-out instruments, say).
    Discrete(u32),
}

impl ChannelLayout {
    /// Every named layout, for menus and tests.
    pub const NAMED: &'static [ChannelLayout] = &[
        Self::Mono,
        Self::Stereo,
        Self::Lcr,
        Self::Quad,
        Self::Surround50,
        Self::Surround51,
        Self::Surround70,
        Self::Surround71,
        Self::Atmos512,
        Self::Atmos514,
        Self::Atmos712,
        Self::Atmos714,
        Self::Ambisonic(1),
        Self::Ambisonic(2),
        Self::Ambisonic(3),
    ];

    /// The layout `Auto` stands for with `channels` channels.
    pub const fn resolve(self, channels: u32) -> Self {
        match self {
            Self::Auto => match channels {
                1 => Self::Mono,
                2 => Self::Stereo,
                n => Self::Discrete(n),
            },
            other => other,
        }
    }

    /// The channel count, or `None` for `Auto`.
    pub const fn channels(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::Ambisonic(order) => Some((order as u32 + 1) * (order as u32 + 1)),
            Self::Discrete(n) => Some(n),
            named => Some(named.speakers().len() as u32),
        }
    }

    /// The speaker of each channel, in channel order. Empty for `Auto`; use
    /// [`ChannelLayout::resolve`] first.
    pub const fn speakers(self) -> &'static [Speaker] {
        let all: &[Speaker] = match self {
            Self::Auto => &[],
            Self::Mono => MONO,
            Self::Stereo => STEREO,
            Self::Lcr => LCR,
            Self::Quad => QUAD,
            Self::Surround50 => S50,
            Self::Surround51 => S51,
            Self::Surround70 => S70,
            Self::Surround71 => S71,
            Self::Atmos512 => S512,
            Self::Atmos514 => S514,
            Self::Atmos712 => S712,
            Self::Atmos714 => S714,
            Self::Ambisonic(order) => {
                let n = (order as usize + 1) * (order as usize + 1);
                return AMBI.split_at(if n < AMBI.len() { n } else { AMBI.len() }).0;
            }
            Self::Discrete(n) => {
                let n = n as usize;
                return UNNAMED
                    .split_at(if n < UNNAMED.len() { n } else { UNNAMED.len() })
                    .0;
            }
        };
        all
    }

    /// The channel that feeds `speaker`, if this layout has it.
    pub fn index_of(self, speaker: Speaker) -> Option<usize> {
        if speaker == Unnamed {
            return None;
        }
        self.speakers().iter().position(|&s| s == speaker)
    }

    /// Whether this is a valid layout: ambisonic orders 1–3, and no more
    /// than [`crate::MAX_CHANNELS`] channels.
    pub const fn is_valid(self) -> bool {
        match self {
            Self::Ambisonic(order) => order >= 1 && order <= 3,
            Self::Discrete(n) => n as usize <= crate::MAX_CHANNELS,
            _ => true,
        }
    }

    /// Whether the channels are ambisonic components rather than speakers.
    pub const fn is_ambisonic(self) -> bool {
        matches!(self, Self::Ambisonic(_))
    }

    /// The VST3 `SpeakerArrangement` (a bit per speaker). Mono is
    /// `kSpeakerM`; discrete layouts use the lowest bits, as other VST3
    /// plugins do.
    pub fn vst3_arrangement(self, channels: u32) -> u64 {
        match self.resolve(channels) {
            // VST3 mono is its own speaker, kSpeakerM
            Self::Mono => 1 << 19,
            Self::Discrete(n) => {
                if n >= 64 {
                    u64::MAX
                } else {
                    (1u64 << n) - 1
                }
            }
            named => named
                .speakers()
                .iter()
                .filter_map(|s| s.vst3_bit())
                .fold(0, |a, b| a | b),
        }
    }

    /// The CLAP channel map for this layout, or `None` when the layout has
    /// no CLAP surround description (ambisonic, discrete, mono, stereo).
    pub fn clap_channel_map(self, channels: u32) -> Option<Vec<u8>> {
        match self.resolve(channels) {
            Self::Mono | Self::Stereo | Self::Discrete(_) | Self::Ambisonic(_) | Self::Auto => None,
            named => named.speakers().iter().map(|s| s.clap_position()).collect(),
        }
    }

    /// A human name: `"5.1"`, `"7.1.4"`, `"Ambisonic (2nd order)"`…
    pub fn name(self) -> String {
        match self {
            Self::Auto => "Auto".into(),
            Self::Mono => "Mono".into(),
            Self::Stereo => "Stereo".into(),
            Self::Lcr => "LCR".into(),
            Self::Quad => "Quad".into(),
            Self::Surround50 => "5.0".into(),
            Self::Surround51 => "5.1".into(),
            Self::Surround70 => "7.0".into(),
            Self::Surround71 => "7.1".into(),
            Self::Atmos512 => "5.1.2".into(),
            Self::Atmos514 => "5.1.4".into(),
            Self::Atmos712 => "7.1.2".into(),
            Self::Atmos714 => "7.1.4".into(),
            Self::Ambisonic(1) => "Ambisonic (1st order)".into(),
            Self::Ambisonic(2) => "Ambisonic (2nd order)".into(),
            Self::Ambisonic(3) => "Ambisonic (3rd order)".into(),
            Self::Ambisonic(n) => format!("Ambisonic (order {n})"),
            Self::Discrete(n) => format!("{n} channels"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_layouts_are_in_vst3_bit_order() {
        for layout in ChannelLayout::NAMED {
            let bits: Vec<u64> = layout
                .speakers()
                .iter()
                .map(|s| s.vst3_bit().unwrap())
                .collect();
            assert!(bits.windows(2).all(|w| w[0] < w[1]), "{layout:?}");
            let arr = layout.vst3_arrangement(0);
            assert_eq!(arr.count_ones(), layout.channels().unwrap(), "{layout:?}");
        }
    }

    #[test]
    fn standard_vst3_arrangements() {
        // values from the VST3 SDK's vstspeaker.h
        assert_eq!(ChannelLayout::Mono.vst3_arrangement(1), 1 << 19); // kMono is kSpeakerM
        assert_eq!(ChannelLayout::Stereo.vst3_arrangement(2), 0b11);
        assert_eq!(ChannelLayout::Surround51.vst3_arrangement(6), 0b11_1111);
        assert_eq!(
            ChannelLayout::Surround71.vst3_arrangement(8),
            0b11_1111 | 1 << 9 | 1 << 10
        );
        assert_eq!(
            ChannelLayout::Atmos714.vst3_arrangement(12),
            0b11_1111 | 1 << 9 | 1 << 10 | 1 << 12 | 1 << 14 | 1 << 15 | 1 << 17
        );
        assert_eq!(ChannelLayout::Ambisonic(1).vst3_arrangement(4), 0xF << 20);
        assert_eq!(ChannelLayout::Auto.vst3_arrangement(4), 0b1111);
    }

    #[test]
    fn counts_and_lookup() {
        assert_eq!(ChannelLayout::Atmos714.channels(), Some(12));
        assert_eq!(ChannelLayout::Ambisonic(3).channels(), Some(16));
        assert_eq!(ChannelLayout::Ambisonic(3).speakers().len(), 16);
        assert_eq!(ChannelLayout::Discrete(5).speakers().len(), 5);
        assert_eq!(ChannelLayout::Auto.resolve(2), ChannelLayout::Stereo);
        assert_eq!(ChannelLayout::Surround51.index_of(Speaker::Lfe), Some(3));
        assert_eq!(ChannelLayout::Stereo.index_of(Speaker::Lfe), None);
        assert!(!ChannelLayout::Ambisonic(4).is_valid());
        assert_eq!(
            ChannelLayout::Surround51.clap_channel_map(6),
            Some(vec![0, 1, 2, 3, 4, 5])
        );
        assert_eq!(ChannelLayout::Ambisonic(1).clap_channel_map(4), None);
        assert_eq!(ChannelLayout::Atmos714.name(), "7.1.4");
    }
}
