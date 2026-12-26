//! Decodes MPEG-1, 2 and 2.5 Layer III.
//!
//! Written for reading whole files off the audio thread: it favours plain
//! loops the compiler can vectorise over clever transforms.

mod tables;

use crate::{AudioData, IoError, Result};
use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::sync::OnceLock;
use tables::{LONG, SHORT, WINDOW};

/// Lines of a granule's spectrum, and samples it decodes to.
const LINES: usize = 576;
const BANDS: usize = 32;
/// Most bytes a frame may reach back into earlier ones.
const RESERVOIR: usize = 511;
/// How late the decoder itself is, in samples, by custom.
const DECODER_DELAY: usize = 529;

type Granule = [f32; LINES];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Header {
    /// MPEG-2 or 2.5: half the granules, simpler side information.
    low_rate: bool,
    /// Row of [`LONG`] and [`SHORT`].
    rate: usize,
    sample_rate: u32,
    channels: usize,
    mid_side: bool,
    intensity: bool,
    protected: bool,
    /// Whole frame in bytes.
    size: usize,
}

impl Header {
    fn read(bytes: &[u8]) -> Option<Self> {
        let &[sync, a, b, c, ..] = bytes else {
            return None;
        };
        // layer III only
        if sync != 0xFF || a & 0xE0 != 0xE0 || a & 0x06 != 0x02 {
            return None;
        }
        let version = (a >> 3) & 3; // 0: 2.5, 2: 2, 3: 1
        let (bitrate, rate) = (usize::from(b >> 4), usize::from((b >> 2) & 3));
        if version == 1 || rate == 3 || bitrate == 0 || bitrate == 15 {
            return None;
        }
        let low_rate = version != 3;
        let kbps = if low_rate {
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160][bitrate]
        } else {
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ][bitrate]
        };
        let divide = [4, 0, 2, 1][usize::from(version)];
        let sample_rate = [44_100, 48_000, 32_000][rate] / divide;
        let slots = if low_rate { 72_000 } else { 144_000 };
        let mode = c >> 6;
        Some(Self {
            low_rate,
            rate: rate + [6, 0, 3, 0][usize::from(version)],
            sample_rate,
            channels: if mode == 3 { 1 } else { 2 },
            mid_side: mode == 1 && c & 0x20 != 0,
            intensity: mode == 1 && c & 0x10 != 0,
            protected: a & 1 == 0,
            size: slots * kbps / sample_rate as usize + usize::from((b >> 1) & 1),
        })
    }

    /// Whether `other` can follow in the same stream.
    fn matches(&self, other: &Self) -> bool {
        self.rate == other.rate && self.low_rate == other.low_rate
    }

    fn side_size(&self) -> usize {
        match (self.low_rate, self.channels) {
            (false, 1) | (true, 2) => 17,
            (false, _) => 32,
            (true, _) => 9,
        }
    }

    fn granules(&self) -> usize {
        if self.low_rate { 1 } else { 2 }
    }

    /// The side information and what's after it.
    fn split<'a>(&self, frame: &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
        let start = if self.protected { 6 } else { 4 };
        frame.get(start..)?.split_at_checked(self.side_size())
    }
}

/// Whether these look like the first bytes of an MP3 file.
pub(crate) fn is_mp3(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ID3") || Header::read(bytes).is_some()
}

/// Skips the tags in front.
fn after_tags(mut bytes: &[u8]) -> &[u8] {
    while bytes.len() >= 10 && bytes.starts_with(b"ID3") {
        let size = bytes[6..10]
            .iter()
            .fold(0, |n, b| n << 7 | usize::from(b & 0x7F));
        let footer = if bytes[5] & 0x10 != 0 { 10 } else { 0 };
        bytes = bytes.get(10 + size + footer..).unwrap_or_default();
    }
    bytes
}

/// The next frame at or after `from`: where it is, and its header. One that
/// isn't where the last ended must have another behind it, to be told from
/// noise that looks like one.
fn next_frame(bytes: &[u8], from: usize, like: Option<&Header>) -> Option<(usize, Header)> {
    let mut at = from;
    while at + 4 <= bytes.len() {
        at += bytes[at..].iter().position(|&b| b == 0xFF)?;
        if let Some(h) = Header::read(&bytes[at..]) {
            let expected = like.is_none_or(|l| l.matches(&h));
            let next = bytes.get(at + h.size..).unwrap_or_default();
            let sure = (at == from && like.is_some())
                || next.len() < 4
                || Header::read(next).is_some_and(|n| n.matches(&h));
            if expected && sure {
                return Some((at, h));
            }
        }
        at += 1;
    }
    None
}

/// What an encoder says about the whole file, in a first frame without sound.
struct Info {
    /// Samples the encoder put in front and behind, if it says.
    gap: Option<(usize, usize)>,
}

fn info(h: &Header, frame: &[u8]) -> Option<Info> {
    // encoders put it where the side information of a frame without a checksum
    // would end
    let data = frame.get(4 + h.side_size()..)?;
    if frame.get(36..40) == Some(b"VBRI") {
        return Some(Info { gap: None });
    }
    if !data.starts_with(b"Xing") && !data.starts_with(b"Info") {
        return None;
    }
    let flags = *data.get(7)?;
    let sizes = [4, 4, 100, 4];
    let skip: usize = (0..4)
        .filter(|i| flags >> i & 1 == 1)
        .map(|i| sizes[i])
        .sum();
    let gap = data.get(8 + skip..).filter(|d| d.len() >= 24 && d[0] != 0);
    Some(Info {
        gap: gap.map(|d| {
            let [a, b, c] = [d[21], d[22], d[23]].map(usize::from);
            (a << 4 | b >> 4, (b & 15) << 8 | c)
        }),
    })
}

/// Decodes a whole file. Broken frames give silence.
pub(crate) fn decode(bytes: &[u8]) -> Result<AudioData> {
    let bytes = after_tags(bytes);
    let Some((mut at, first)) = next_frame(bytes, 0, None) else {
        return Err(IoError::Malformed("no MP3 sound in it".into()));
    };
    let mut gap = None;
    if let Some(info) = info(&first, &bytes[at..bytes.len().min(at + first.size)]) {
        at += first.size;
        gap = info.gap;
    }
    let mut decoder = Decoder::new();
    let mut channels = vec![Vec::new(); first.channels];
    while let Some((start, h)) = next_frame(bytes, at, Some(&first)) {
        // a file cut short
        let Some(frame) = bytes.get(start..start + h.size) else {
            break;
        };
        decoder.frame(&h, frame, &mut channels);
        at = start + h.size;
    }
    if let Some((before, mut after)) = gap {
        let start = before + DECODER_DELAY;
        if after < DECODER_DELAY {
            // the end is still in the filters
            decoder.flush(&mut channels);
            after += LINES;
        }
        let cut = after - DECODER_DELAY;
        for c in &mut channels {
            c.truncate(c.len().saturating_sub(cut));
            c.drain(..start.min(c.len()));
        }
    }
    Ok(AudioData {
        sample_rate: first.sample_rate,
        channels,
    })
}

/// Reads bits, first the highest of each byte. Past the end there are zeros.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// The next 32, left aligned (the last 7 may be missing).
    fn peek(&self) -> u32 {
        let byte = self.at / 8;
        let four = match self.data.get(byte..byte + 4) {
            Some(b) => [b[0], b[1], b[2], b[3]],
            None => std::array::from_fn(|i| self.data.get(byte + i).copied().unwrap_or(0)),
        };
        u32::from_be_bytes(four) << (self.at % 8)
    }

    /// At most 25.
    fn get(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        let v = self.peek() >> (32 - count);
        self.at += count as usize;
        v
    }

    fn flag(&mut self) -> bool {
        self.get(1) == 1
    }
}

/// A code table made quick to search.
struct Code {
    /// First code of each leaf, left aligned in 32 bits.
    starts: Vec<u32>,
    leaves: &'static [u16],
    /// The leaf by the next 8 bits, or 0 if it takes more to tell.
    quick: [u16; 256],
}

impl Code {
    fn new(leaves: &'static [u16]) -> Self {
        let mut starts = Vec::with_capacity(leaves.len());
        let mut quick = [0; 256];
        let mut at = 0u32;
        for &leaf in leaves {
            starts.push(at);
            let length = u32::from(leaf >> 8);
            if length <= 8 {
                let first = (at >> 24) as usize;
                quick[first..first + (1 << (8 - length))].fill(leaf);
            }
            // the last one's end is all the way round, at 0
            at = at.wrapping_add(1 << (32 - length));
        }
        Self {
            starts,
            leaves,
            quick,
        }
    }

    #[inline]
    fn read(&self, bits: &mut Bits) -> usize {
        let next = bits.peek();
        let mut leaf = self.quick[(next >> 24) as usize];
        if leaf == 0 {
            leaf = self.leaves[self.starts.partition_point(|&s| s <= next) - 1];
        }
        bits.at += usize::from(leaf >> 8);
        usize::from(leaf & 0xFF)
    }
}

/// Everything worked out once.
struct Shared {
    /// By table number, with the extra bits of a 15.
    codes: Vec<Option<(Code, u32)>>,
    quads: Code,
    /// `n^(4/3)`.
    powers: Vec<f32>,
    /// By line, then output sample.
    long: [[f32; 36]; 18],
    short: [[f32; 12]; 6],
    /// By block type.
    windows: [[f32; 36]; 4],
    /// By subband, then output.
    synthesis: Vec<[f32; 64]>,
    window: [f32; 512],
    /// Weights of the lines that mirror each other across subbands.
    alias: [(f32, f32); 8],
}

impl Shared {
    fn get() -> &'static Self {
        static SHARED: OnceLock<Shared> = OnceLock::new();
        SHARED.get_or_init(Self::new)
    }

    fn new() -> Self {
        let cosine = |line: usize, i: usize, size: usize| {
            let turn = (2 * i + 1 + size / 2) * (2 * line + 1);
            (std::f64::consts::PI / (2 * size) as f64 * turn as f64).cos() as f32
        };
        let rise = |i: usize, size: usize| (PI / size as f32 * (i as f32 + 0.5)).sin();
        let start = |i: usize| match i {
            0..18 => rise(i, 36),
            18..24 => 1.0,
            24..30 => rise(i - 18, 12),
            _ => 0.0,
        };
        let mut windows = [[0.0; 36]; 4];
        for i in 0..36 {
            windows[0][i] = rise(i, 36);
            windows[1][i] = start(i);
            windows[2][i] = if i < 12 { rise(i, 12) } else { 0.0 };
            windows[3][i] = start(35 - i);
        }
        let band = |k: usize| {
            std::array::from_fn(|i| {
                let turn = ((16 + i) * (2 * k + 1)) as f64;
                (turn * std::f64::consts::PI / 64.0).cos() as f32
            })
        };
        let coefficients = [
            -0.6f32, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
        ];
        Self {
            codes: (0..32)
                .map(|t| tables::pairs(t).map(|(leaves, extra)| (Code::new(leaves), extra)))
                .collect(),
            quads: Code::new(tables::quads()),
            powers: (0..15 + (1 << 13))
                .map(|n| f64::from(n).powf(4.0 / 3.0) as f32)
                .collect(),
            long: std::array::from_fn(|k| std::array::from_fn(|i| cosine(k, i, 36))),
            short: std::array::from_fn(|k| std::array::from_fn(|i| cosine(k, i, 12))),
            windows,
            synthesis: (0..BANDS).map(band).collect(),
            window: std::array::from_fn(|i| {
                let sign = if i / 64 % 2 == 1 { -1.0 } else { 1.0 };
                sign * WINDOW[i.min(512 - i)] as f32 / 65_536.0
            }),
            alias: coefficients.map(|c| {
                let length = (1.0 + c * c).sqrt();
                (1.0 / length, c / length)
            }),
        }
    }
}

/// How one channel's granule is coded.
#[derive(Debug, Clone, Copy, Default)]
struct Coding {
    /// Bits of scale factors and spectrum.
    length: usize,
    pairs: usize,
    gain: i32,
    scale_code: usize,
    /// 0: long, 1: into short, 2: short, 3: out of short.
    block: usize,
    mixed: bool,
    tables: [u8; 3],
    window_gain: [i32; 3],
    /// Lines at which the second and third code table take over.
    regions: [usize; 2],
    emphasis: bool,
    coarse: bool,
    plain_quads: bool,
}

impl Coding {
    fn read(bits: &mut Bits, h: &Header) -> Self {
        let mut c = Self {
            length: bits.get(12) as usize,
            pairs: bits.get(9) as usize,
            gain: bits.get(8) as i32,
            scale_code: bits.get(if h.low_rate { 9 } else { 4 }) as usize,
            ..Self::default()
        };
        let long = &LONG[h.rate];
        if bits.flag() {
            c.block = bits.get(2) as usize;
            c.mixed = bits.flag();
            c.tables = [bits.get(5) as u8, bits.get(5) as u8, 0];
            c.window_gain = std::array::from_fn(|_| bits.get(3) as i32);
            let first = if c.block == 2 {
                mixed_lines(h.rate)
            } else {
                long[8].into()
            };
            c.regions = [first, LINES];
        } else {
            c.tables = std::array::from_fn(|_| bits.get(5) as u8);
            let first = bits.get(4) as usize + 1;
            let second = first + bits.get(3) as usize + 1;
            c.regions = [first, second].map(|r| long[r.min(22)].into());
        }
        c.emphasis = !h.low_rate && bits.flag();
        c.coarse = bits.flag();
        c.plain_quads = bits.flag();
        c
    }

    fn short(&self) -> bool {
        self.block == 2
    }

    /// Lines at the bottom that are long whatever the block type.
    fn long_lines(&self, rate: usize) -> usize {
        match (self.short(), self.mixed) {
            (false, _) => LINES,
            (true, true) => mixed_lines(rate),
            (true, false) => 0,
        }
    }
}

/// The lines that stay long in a mixed block.
fn mixed_lines(rate: usize) -> usize {
    3 * usize::from(SHORT[rate][3])
}

/// A run of lines with one scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Band {
    start: usize,
    width: usize,
    /// In a short block, which of the three.
    window: Option<usize>,
}

impl Band {
    /// Where its `i`th line is once short blocks are sorted by frequency.
    fn line(&self, i: usize) -> usize {
        match self.window {
            // windows of a band follow each other: `start` is the first's
            Some(w) => self.start + 3 * i + w,
            None => self.start + i,
        }
    }
}

/// The bands in the order they're coded; at most 39.
fn bands(c: &Coding, rate: usize) -> Vec<Band> {
    let long_lines = c.long_lines(rate);
    let mut out = Vec::with_capacity(39);
    for w in LONG[rate].windows(2) {
        let (start, end) = (usize::from(w[0]), usize::from(w[1]));
        if end <= long_lines {
            out.push(Band {
                start,
                width: end - start,
                window: None,
            });
        }
    }
    for w in SHORT[rate].windows(2).filter(|_| c.short()) {
        let (start, end) = (usize::from(w[0]), usize::from(w[1]));
        if 3 * start >= long_lines {
            out.extend((0..3).map(|window| Band {
                start: 3 * start,
                width: end - start,
                window: Some(window),
            }));
        }
    }
    out
}

/// Scale factors by band, and whether each says "no position" when used as one
/// for intensity stereo.
#[derive(Debug, Clone, Copy)]
struct Factors {
    values: [u8; 39],
    no_position: [bool; 39],
}

impl Default for Factors {
    fn default() -> Self {
        Self {
            values: [0; 39],
            no_position: [false; 39],
        }
    }
}

/// Bits per scale factor and how many have them, for MPEG-2. The last says
/// whether high bands get a boost.
fn low_rate_lengths(c: &Coding, position: bool) -> ([(u32, usize); 4], bool) {
    let code = c.scale_code;
    let (lengths, table) = if position {
        let code = code / 2;
        match code {
            0..180 => ([code / 36, code % 36 / 6, code % 6, 0], 3),
            180..244 => {
                let code = code - 180;
                ([code >> 4, (code >> 2) & 3, code & 3, 0], 4)
            }
            _ => ([(code - 244) / 3, (code - 244) % 3, 0, 0], 5),
        }
    } else {
        match code {
            0..400 => ([code / 80, code / 16 % 5, code / 4 % 4, code % 4], 0),
            400..500 => {
                let code = code - 400;
                ([code / 20, code / 4 % 5, code % 4, 0], 1)
            }
            _ => ([(code - 500) / 3, (code - 500) % 3, 0, 0], 2),
        }
    };
    let kind = match (c.short(), c.mixed) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    };
    #[rustfmt::skip]
    let counts = [
        [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
        [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
        [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
        [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
        [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
        [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
    ][table][kind];
    let both = std::array::from_fn(|i| (lengths[i] as u32, counts[i]));
    (both, table == 2)
}

impl Factors {
    fn read_low_rate(bits: &mut Bits, c: &mut Coding, position: bool) -> Self {
        let mut f = Self::default();
        let (parts, emphasis) = low_rate_lengths(c, position);
        c.emphasis = emphasis;
        let mut band = 0;
        for (length, count) in parts {
            for _ in 0..count {
                let v = bits.get(length);
                f.values[band] = v as u8;
                f.no_position[band] = length > 0 && v == (1 << length) - 1;
                band += 1;
            }
        }
        f
    }

    /// `same`: which quarters are as in the granule before.
    fn read(bits: &mut Bits, c: &Coding, same: [bool; 4], before: &Self) -> Self {
        let mut f = Self::default();
        let low = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4][c.scale_code];
        let high = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3][c.scale_code];
        if c.short() {
            let first = if c.mixed { 17 } else { 18 };
            for (i, v) in f.values[..first + 18].iter_mut().enumerate() {
                *v = bits.get(if i < first { low } else { high }) as u8;
            }
        } else {
            let quarters = [(0..6, low), (6..11, low), (11..16, high), (16..21, high)];
            for ((range, length), same) in quarters.into_iter().zip(same) {
                if same {
                    f.values[range.clone()].copy_from_slice(&before.values[range]);
                } else {
                    f.values[range]
                        .iter_mut()
                        .for_each(|v| *v = bits.get(length) as u8);
                }
            }
        }
        f.no_position = f.values.map(|v| v >= 7);
        f
    }
}

/// What a channel keeps from granule to granule.
struct Channel {
    /// Second halves of the last blocks, by subband.
    overlap: [[f32; 18]; BANDS],
    /// The synthesis filter's past, newest first from `newest`.
    past: [f32; 1024],
    newest: usize,
}

struct Decoder {
    shared: &'static Shared,
    channels: [Channel; 2],
    /// Sound data of earlier frames that later ones may use, then this one's.
    data: Vec<u8>,
}

impl Decoder {
    fn new() -> Self {
        Self {
            shared: Shared::get(),
            channels: std::array::from_fn(|_| Channel {
                overlap: [[0.0; 18]; BANDS],
                past: [0.0; 1024],
                newest: 0,
            }),
            data: Vec::new(),
        }
    }

    /// Decodes a granule of silence, for what's left in the filters.
    fn flush(&mut self, out: &mut [Vec<f32>]) {
        for (channel, out) in self.channels.iter_mut().zip(out) {
            channel.granule(self.shared, 0, &Coding::default(), [0.0; LINES], out);
        }
    }

    /// Decodes a frame onto the end of `out`. If the stream turns from mono to
    /// stereo or back, the channels `out` has are filled as well as can be.
    fn frame(&mut self, h: &Header, frame: &[u8], out: &mut [Vec<f32>]) {
        let mut spectra = [[[0.0; LINES]; 2]; 2];
        let mut codings = [[Coding::default(); 2]; 2];
        if let Some((side, sound)) = h.split(frame) {
            let keep = self.data.len().saturating_sub(RESERVOIR);
            self.data.drain(..keep);
            let mut side = Bits::new(side);
            let back = side.get(if h.low_rate { 8 } else { 9 }) as usize;
            let start = self.data.len().checked_sub(back);
            self.data.extend_from_slice(sound);
            // without what it reaches back to, the frame stays silent
            if let Some(start) = start {
                let data = &self.data[start..];
                codings = decode_spectra(self.shared, h, &mut side, data, &mut spectra);
            }
        }
        for (coding, spectrum) in codings.iter().zip(&mut spectra).take(h.granules()) {
            for (c, out) in out.iter_mut().enumerate() {
                let from = c.min(h.channels - 1);
                self.channels[c].granule(self.shared, h.rate, &coding[from], spectrum[from], out);
            }
        }
    }
}

/// Everything up to the filters, for all of a frame's granules and channels.
fn decode_spectra(
    shared: &Shared,
    h: &Header,
    side: &mut Bits,
    data: &[u8],
    spectra: &mut [[Granule; 2]; 2],
) -> [[Coding; 2]; 2] {
    let mut same = [[false; 4]; 2];
    match (h.low_rate, h.channels) {
        (true, channels) => side.at += channels,
        (false, channels) => {
            side.at += if channels == 1 { 5 } else { 3 };
            for s in &mut same[..channels] {
                *s = std::array::from_fn(|_| side.flag());
            }
        }
    }
    let mut codings = [[Coding::default(); 2]; 2];
    for granule in &mut codings[..h.granules()] {
        for c in &mut granule[..h.channels] {
            *c = Coding::read(side, h);
        }
    }
    let mut bits = Bits::new(data);
    let mut factors = [Factors::default(); 2];
    for (g, spectrum) in spectra.iter_mut().enumerate().take(h.granules()) {
        for ch in 0..h.channels {
            let c = &mut codings[g][ch];
            let end = bits.at + c.length;
            factors[ch] = if h.low_rate {
                Factors::read_low_rate(&mut bits, c, h.intensity && ch == 1)
            } else {
                let same = if g == 1 { same[ch] } else { [false; 4] };
                Factors::read(&mut bits, c, same, &factors[ch])
            };
            // more than there is: a broken frame
            if end <= data.len() * 8 {
                read_lines(
                    shared,
                    h.rate,
                    &mut bits,
                    end,
                    c,
                    &factors[ch],
                    &mut spectrum[ch],
                );
            }
            bits.at = end;
        }
        if h.mid_side || h.intensity {
            let [left, right] = spectrum;
            join(h, &codings[g][1], &factors[1], left, right);
        }
    }
    codings
}

/// Reads a granule's spectrum up to the bit `end` and scales it.
fn read_lines(
    shared: &Shared,
    rate: usize,
    bits: &mut Bits,
    end: usize,
    c: &Coding,
    factors: &Factors,
    out: &mut Granule,
) {
    let mut raw = [0.0f32; LINES];
    let mut signed = |bits: &mut Bits, at: usize, v: usize| {
        if v > 0 {
            let size = shared.powers[v];
            raw[at] = if bits.flag() { -size } else { size };
        }
    };
    let coded = (2 * c.pairs).min(LINES);
    let mut at = 0;
    for (table, until) in c
        .tables
        .into_iter()
        .zip([c.regions[0], c.regions[1], LINES])
    {
        let until = until.min(coded);
        let Some((code, extra)) = &shared.codes[usize::from(table)] else {
            // all zeros
            at = until.max(at);
            continue;
        };
        while at < until && bits.at < end {
            let both = code.read(bits);
            for (i, mut v) in [both >> 4, both & 15].into_iter().enumerate() {
                if v == 15 {
                    v += bits.get(*extra) as usize;
                }
                signed(bits, at + i, v);
            }
            at += 2;
        }
    }
    at = coded;
    while at + 4 <= LINES && bits.at < end {
        let four = if c.plain_quads {
            15 - bits.get(4) as usize
        } else {
            shared.quads.read(bits)
        };
        let before = bits.at + four.count_ones() as usize;
        // the encoder's padding, not sound
        if before > end {
            break;
        }
        for i in 0..4 {
            signed(bits, at + i, four >> (3 - i) & 1);
        }
        at += 4;
    }

    #[rustfmt::skip]
    const EMPHASIS: [i32; 22] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0];
    let step = if c.coarse { 4 } else { 2 };
    let mut from = 0;
    for (i, band) in bands(c, rate).iter().enumerate() {
        let mut factor = i32::from(factors.values[i]);
        let mut quarters = c.gain - 210;
        match band.window {
            Some(w) => quarters -= 8 * c.window_gain[w],
            None if c.emphasis => factor += EMPHASIS[i],
            None => {}
        }
        quarters -= step * factor;
        let gain = (quarters as f32 / 4.0).exp2();
        for (j, v) in raw[from..from + band.width].iter().enumerate() {
            out[band.line(j)] = v * gain;
        }
        from += band.width;
    }
}

/// Undoes joint stereo. `c` and `factors` are the right channel's.
fn join(h: &Header, c: &Coding, factors: &Factors, left: &mut Granule, right: &mut Granule) {
    let bands = bands(c, h.rate);
    // Where the right channel has nothing more to say, from there up
    // positions may stand in its place: by window, for a short block.
    let mut silent_from = [0; 3];
    if h.intensity {
        for (i, band) in bands.iter().enumerate() {
            if (0..band.width).any(|j| right[band.line(j)] != 0.0) {
                match band.window {
                    Some(w) => silent_from[w] = i + 1,
                    None => silent_from = [i + 1; 3],
                }
            }
        }
    }
    let step = if c.short() { 3 } else { 1 };
    for (i, band) in bands.iter().enumerate() {
        let silent = i
            >= match band.window {
                Some(w) => silent_from[w],
                None => silent_from.into_iter().max().unwrap_or(0),
            };
        // the last bands have no factor: they go by the ones below
        let place = if i + step >= bands.len() && i >= step {
            i - step
        } else {
            i
        };
        let position = if place != i && place < silent_from[band.window.unwrap_or(0)] {
            // where the one below isn't a position either: the middle
            Some(if h.low_rate { 0 } else { 3 })
        } else {
            (!factors.no_position[place]).then_some(factors.values[place])
        };
        match position.filter(|_| h.intensity && silent) {
            Some(p) => {
                let (l, r) = if h.low_rate {
                    let base = if c.scale_code % 2 == 1 { -0.5 } else { -0.25 };
                    let less = (base * f32::from(p.div_ceil(2))).exp2();
                    if p % 2 == 1 { (less, 1.0) } else { (1.0, less) }
                } else {
                    let ratio = (f32::from(p) * PI / 12.0).tan();
                    // the last, 6, is all left
                    if p >= 6 {
                        (1.0, 0.0)
                    } else {
                        (ratio / (1.0 + ratio), 1.0 / (1.0 + ratio))
                    }
                };
                for j in 0..band.width {
                    let line = band.line(j);
                    let v = left[line];
                    (left[line], right[line]) = (v * l, v * r);
                }
            }
            None if h.mid_side => {
                for j in 0..band.width {
                    let line = band.line(j);
                    let (m, s) = (left[line] * FRAC_1_SQRT_2, right[line] * FRAC_1_SQRT_2);
                    (left[line], right[line]) = (m + s, m - s);
                }
            }
            None => {}
        }
    }
}

impl Channel {
    /// From a spectrum to 576 samples.
    fn granule(
        &mut self,
        shared: &Shared,
        rate: usize,
        c: &Coding,
        mut lines: Granule,
        out: &mut Vec<f32>,
    ) {
        let long_bands = c.long_lines(rate) / 18;
        for band in 1..long_bands {
            for (i, (keep, cross)) in shared.alias.iter().enumerate() {
                let (below, above) = (18 * band - 1 - i, 18 * band + i);
                let (u, d) = (lines[below], lines[above]);
                lines[below] = u * keep - d * cross;
                lines[above] = d * keep + u * cross;
            }
        }

        // by time, then subband
        let mut subbands = [[0.0f32; BANDS]; 18];
        for (band, x) in lines.chunks_exact(18).enumerate() {
            let mut block = [0.0f32; 36];
            if band < long_bands || !c.short() {
                for (&v, wave) in x.iter().zip(&shared.long).filter(|(v, _)| **v != 0.0) {
                    for (b, w) in block.iter_mut().zip(wave) {
                        *b += v * w;
                    }
                }
                // the bottom of a mixed block is always plain
                let kind = if c.mixed && band < mixed_lines(rate) / 18 {
                    0
                } else {
                    c.block
                };
                for (b, w) in block.iter_mut().zip(&shared.windows[kind]) {
                    *b *= w;
                }
            } else {
                for window in 0..3 {
                    let part = &mut block[6 + 6 * window..][..12];
                    for (k, wave) in shared.short.iter().enumerate() {
                        let v = x[3 * k + window];
                        for ((b, w), shape) in part.iter_mut().zip(wave).zip(&shared.windows[2]) {
                            *b += v * w * shape;
                        }
                    }
                }
            }
            let overlap = &mut self.overlap[band];
            for (i, row) in subbands.iter_mut().enumerate() {
                let v = block[i] + overlap[i];
                // every other subband runs backwards
                row[band] = if band % 2 == 1 && i % 2 == 1 { -v } else { v };
            }
            overlap.copy_from_slice(&block[18..]);
        }
        for row in &subbands {
            self.synthesize(shared, row, out);
        }
    }

    /// From one sample of each subband to 32 samples.
    fn synthesize(&mut self, shared: &Shared, subbands: &[f32; BANDS], out: &mut Vec<f32>) {
        self.newest = (self.newest + 1024 - 64) % 1024;
        let mut now = [0.0f32; 64];
        for (&v, wave) in subbands
            .iter()
            .zip(&shared.synthesis)
            .filter(|(v, _)| **v != 0.0)
        {
            for (n, w) in now.iter_mut().zip(wave) {
                *n += v * w;
            }
        }
        self.past[self.newest..self.newest + 64].copy_from_slice(&now);
        let mut sum = [0.0f32; 32];
        for (i, window) in shared.window.chunks_exact(32).enumerate() {
            // of each 128, the first quarter and the last in turn
            let at = (self.newest + 128 * (i / 2) + 96 * (i % 2)) % 1024;
            let past = &self.past[at..at + 32];
            for ((s, p), w) in sum.iter_mut().zip(past).zip(window) {
                *s += p * w;
            }
        }
        out.extend_from_slice(&sum);
    }
}

#[cfg(test)]
mod tests;
