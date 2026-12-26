//! There's no encoder to test against, so these write their own streams.

use super::*;

/// The same numbers every time.
struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % n
    }
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    bits: usize,
}

impl Writer {
    fn put(&mut self, value: usize, count: usize) {
        for i in (0..count).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let last = self.bytes.last_mut().unwrap();
            *last |= ((value >> i & 1) as u8) << (7 - self.bits % 8);
            self.bits += 1;
        }
    }

    fn code(&mut self, leaves: &[u16], value: usize) {
        let mut at = 0u32;
        for leaf in leaves {
            let length = usize::from(leaf >> 8);
            if usize::from(leaf & 0xFF) == value {
                self.put((at >> (32 - length)) as usize, length);
                return;
            }
            at = at.wrapping_add(1 << (32 - length));
        }
        panic!("{value} isn't in the table");
    }
}

/// A channel's granule to write.
#[derive(Clone)]
struct Spec {
    c: Coding,
    /// Bands in the first two regions, less one.
    regions: [usize; 2],
    /// By band: value and bits.
    factors: Vec<(usize, usize)>,
    /// In the order they're coded.
    values: Vec<i32>,
}

impl Spec {
    fn new(values: Vec<i32>, table: u8, gain: i32) -> Self {
        let last = |limit: i32| values.iter().rposition(|v| v.abs() > limit);
        let c = Coding {
            pairs: last(if table == 0 { 9999 } else { 1 }).map_or(0, |i| i / 2 + 1),
            gain,
            tables: [table; 3],
            ..Coding::default()
        };
        Self {
            c,
            regions: [3, 3],
            factors: Vec::new(),
            values,
        }
    }

    fn write_sound(&self, w: &mut Writer) {
        for &(value, bits) in &self.factors {
            w.put(value, bits);
        }
        let magnitude = |i: usize| self.values.get(i).map_or(0, |v| v.unsigned_abs() as usize);
        let sign = |w: &mut Writer, i: usize| {
            if magnitude(i) > 0 {
                w.put(usize::from(self.values[i] < 0), 1);
            }
        };
        for i in (0..2 * self.c.pairs).step_by(2) {
            let region = self.c.regions.iter().filter(|&&r| i >= r).count();
            let Some((leaves, extra)) = tables::pairs(self.c.tables[region]) else {
                continue;
            };
            let part = |i| magnitude(i).min(if extra > 0 { 15 } else { 99 });
            w.code(leaves, part(i) << 4 | part(i + 1));
            for i in [i, i + 1] {
                if part(i) == 15 {
                    w.put(magnitude(i) - 15, extra as usize);
                }
                sign(w, i);
            }
        }
        let end = self
            .values
            .iter()
            .rposition(|&v| v != 0)
            .map_or(0, |i| i + 1);
        for i in (2 * self.c.pairs..end.min(LINES - 3)).step_by(4) {
            let four = (0..4).fold(0, |n, j| n << 1 | magnitude(i + j));
            if self.c.plain_quads {
                w.put(15 - four, 4);
            } else {
                w.code(tables::quads(), four);
            }
            (0..4).for_each(|j| sign(w, i + j));
        }
    }

    fn write_side(&self, w: &mut Writer, length: usize, low_rate: bool) {
        let c = &self.c;
        assert!(length < 4096, "{length} bits");
        w.put(length, 12);
        w.put(c.pairs, 9);
        w.put(c.gain as usize, 8);
        w.put(c.scale_code, if low_rate { 9 } else { 4 });
        w.put(usize::from(c.block != 0), 1);
        if c.block != 0 {
            w.put(c.block, 2);
            w.put(usize::from(c.mixed), 1);
            c.tables[..2].iter().for_each(|&t| w.put(t.into(), 5));
            c.window_gain.iter().for_each(|&g| w.put(g as usize, 3));
        } else {
            c.tables.iter().for_each(|&t| w.put(t.into(), 5));
            w.put(self.regions[0], 4);
            w.put(self.regions[1], 3);
        }
        if !low_rate {
            w.put(usize::from(c.emphasis), 1);
        }
        w.put(usize::from(c.coarse), 1);
        w.put(usize::from(c.plain_quads), 1);
    }
}

/// `mode` is the header's last byte: stereo, joint stereo and so on.
fn header(version: u8, rate: u8, mode: u8) -> [u8; 4] {
    [0xFF, 0xE0 | version << 3 | 0x03, 0xE0 | rate << 2, mode]
}

/// A frame of `specs`, granule by granule and in them channel by channel.
/// `same`: the scale factors of the second granule taken from the first.
fn frame(head: [u8; 4], specs: &mut [Spec], same: [[bool; 4]; 2]) -> Vec<u8> {
    let h = Header::read(&head).unwrap();
    assert_eq!(specs.len(), h.granules() * h.channels);
    let (mut sound, mut side) = (Writer::default(), Writer::default());
    let mut lengths = Vec::new();
    for s in specs.iter_mut() {
        let long = LONG[h.rate].map(usize::from);
        let first = match s.c.block {
            0 => long[s.regions[0] + 1],
            2 => mixed_lines(h.rate),
            _ => long[8],
        };
        let second = long[(s.regions[0] + s.regions[1] + 2).min(22)];
        s.c.regions = [first, if s.c.block == 0 { second } else { LINES }];
        let start = sound.bits;
        s.write_sound(&mut sound);
        lengths.push(sound.bits - start);
    }
    side.put(0, if h.low_rate { 8 } else { 9 });
    match (h.low_rate, h.channels) {
        (true, n) => side.put(0, n),
        (false, n) => {
            side.put(0, if n == 1 { 5 } else { 3 });
            let flags = same[..n].iter().flatten();
            flags.for_each(|&s| side.put(usize::from(s), 1));
        }
    }
    for (s, length) in specs.iter().zip(lengths) {
        s.write_side(&mut side, length, h.low_rate);
    }
    assert_eq!(side.bits, 8 * h.side_size());
    let mut out = [&head[..], &side.bytes, &sound.bytes].concat();
    assert!(out.len() <= h.size, "{} bytes into {}", out.len(), h.size);
    out.resize(h.size, 0);
    out
}

/// A stream that uses everything the format has, at random.
fn random_stream(version: u8, rate: u8, mode: u8, frames: usize, r: &mut Random) -> Vec<u8> {
    let head = header(version, rate, mode);
    let h = Header::read(&head).unwrap();
    let mut out = Vec::new();
    let (mut before, mut mixed) = ([0; 2], [false; 2]);
    for _ in 0..frames {
        let mut specs: Vec<Spec> = Vec::new();
        for g in 0..h.granules() {
            for ch in 0..h.channels {
                let table = [1, 2, 3, 5, 6, 7, 9, 10, 11, 12, 13, 15, 16, 24, 26][r.below(15)];
                let largest = tables::pairs(table)
                    .unwrap()
                    .0
                    .iter()
                    .max_by_key(|&l| l & 15);
                let largest = usize::from(largest.unwrap() & 15) + 1;
                let used = 20 + r.below(120);
                let quads = if ch == 1 { 0 } else { r.below(100) };
                let mut values: Vec<i32> = (0..used + quads)
                    .map(|i| {
                        let v = r.below(if i < used { largest } else { 2 }) as i32;
                        if r.below(2) == 0 { v } else { -v }
                    })
                    .collect();
                values.resize(LINES, 0);
                let mut s = Spec::new(values, table, 165 + r.below(12) as i32);
                s.regions = [r.below(16), r.below(8)];
                // long, into short, short, out of short: only in that order
                s.c.block = match before[ch] {
                    0 | 3 => r.below(2),
                    _ => 2 + r.below(2),
                };
                if before[ch] == 1 {
                    s.c.block = 2;
                }
                // and mixed from the one into short to the one out of it
                if s.c.block == 1 {
                    mixed[ch] = r.below(2) == 0;
                }
                s.c.mixed = s.c.block != 0 && mixed[ch];
                if ch == 1 && (h.mid_side || h.intensity) {
                    (s.c.block, s.c.mixed) = (specs[2 * g].c.block, specs[2 * g].c.mixed);
                }
                s.c.emphasis = !h.low_rate && r.below(3) == 0;
                s.c.coarse = r.below(3) == 0;
                s.c.plain_quads = r.below(2) == 0;
                s.c.window_gain = std::array::from_fn(|_| r.below(3) as i32);
                if s.c.block == 0 {
                    s.c.window_gain = [0; 3];
                }
                before[ch] = s.c.block;
                let mut lengths = Vec::new();
                if h.low_rate {
                    s.c.scale_code = r.below(512);
                    let (parts, _) = low_rate_lengths(&s.c, h.intensity && ch == 1);
                    for (bits, count) in parts {
                        lengths.extend(vec![bits as usize; count]);
                    }
                } else {
                    s.c.scale_code = r.below(16);
                    let low = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4][s.c.scale_code];
                    let high = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3][s.c.scale_code];
                    let (first, rest) = match (s.c.block, s.c.mixed) {
                        (2, true) => (17, 18),
                        (2, false) => (18, 18),
                        _ => (11, 10),
                    };
                    lengths.extend(vec![low; first]);
                    lengths.extend(vec![high; rest]);
                }
                s.factors = lengths.iter().map(|&b| (r.below(1 << b), b)).collect();
                specs.push(s);
            }
        }
        let mut same = [[false; 4]; 2];
        if h.granules() == 2 {
            for (ch, same) in same.iter_mut().enumerate().take(h.channels) {
                let second = &mut specs[h.channels + ch];
                if second.c.block != 2 && r.below(2) == 0 {
                    *same = [true, false, true, false];
                    second.factors.drain(11..16);
                    second.factors.drain(0..6);
                }
                if specs[ch].c.block == 2 && same[0] {
                    // nothing to copy from a short one: start over plain
                    *same = [false; 4];
                    specs[h.channels + ch].factors.clear();
                    specs[h.channels + ch].c.scale_code = 0;
                }
            }
        }
        out.extend(frame(head, &mut specs, same));
    }
    out
}

const STEREO: u8 = 0x00;
const MID_SIDE: u8 = 0x60;
const INTENSITY: u8 = 0x50;
const BOTH: u8 = 0x70;
const MONO: u8 = 0xC0;

#[test]
fn reads_back_every_table() {
    let shared = Shared::get();
    let mut r = Random(1);
    for table in (0..32).filter(|t| tables::pairs(*t).is_some()) {
        let (leaves, extra) = tables::pairs(table).unwrap();
        let total: f64 = leaves.iter().map(|l| 0.5f64.powi((l >> 8).into())).sum();
        assert_eq!(total, 1.0, "table {table} covers every pattern");
        // every pair, then some large ones, then ones to be read as fours
        let mut values = Vec::new();
        for leaf in leaves.iter().take(200) {
            for v in [leaf >> 4 & 15, leaf & 15] {
                let v = if v == 15 {
                    15 + r.below(1 << extra) as i32
                } else {
                    i32::from(v)
                };
                values.push(if r.below(2) == 0 { v } else { -v });
            }
        }
        values.extend([2 - i32::from(table < 2), 0]);
        while values.len() + 4 <= LINES {
            values.extend([1, 0, -1, r.below(2) as i32]);
        }
        values.resize(LINES, 0);
        for plain_quads in [false, true] {
            let mut s = Spec::new(values.clone(), table, 210);
            s.c.plain_quads = plain_quads;
            s.c.regions = [100, 200];
            let mut w = Writer::default();
            s.write_sound(&mut w);
            let mut out = [0.0; LINES];
            let mut bits = Bits::new(&w.bytes);
            read_lines(
                shared,
                0,
                &mut bits,
                w.bits,
                &s.c,
                &Factors::default(),
                &mut out,
            );
            assert_eq!(bits.at, w.bits, "table {table}");
            for (i, (&v, x)) in values.iter().zip(out).enumerate() {
                let want = (v as f32).signum() * (v.abs() as f32).powf(4.0 / 3.0);
                let want = if v == 0 { 0.0 } else { want };
                assert!(
                    (x - want).abs() <= want.abs() * 1e-5,
                    "{table} {i}: {x} {want}"
                );
            }
        }
    }
}

/// The opposite of the decoder's filters, for a mono sound: spectra by granule,
/// with the block type of each.
fn analyze(x: &[f32], blocks: &[(usize, bool)]) -> Vec<Granule> {
    let shared = Shared::get();
    let mut before = [[0.0f32; 18]; BANDS];
    let mut out = Vec::new();
    for (g, &(block, mixed)) in blocks.iter().enumerate() {
        let mut now = [[0.0f32; 18]; BANDS];
        for i in 0..18 {
            let newest = g * LINES + 32 * i + 31;
            for (k, band) in now.iter_mut().enumerate() {
                let mut sum = 0.0;
                for (j, w) in shared.window.iter().enumerate().take(newest + 1) {
                    let turn = (2 * k + 1) as f32 * (j % 128) as f32 - (2 * k + 1) as f32 * 16.0;
                    // the window with the sign of each 64 taken back out, since
                    // the cosine goes on
                    let w = if j / 64 % 2 == 1 { -w } else { *w };
                    sum += (turn * PI / 64.0).cos() * w * x.get(newest - j).unwrap_or(&0.0) / 32.0;
                }
                band[i] = if k % 2 == 1 && i % 2 == 1 { -sum } else { sum };
            }
        }
        let mut lines = [0.0f32; LINES];
        for band in 0..BANDS {
            let both = [before[band], now[band]].concat();
            let x = &mut lines[18 * band..][..18];
            let plain = mixed && band < 2;
            if block != 2 || plain {
                let window = &shared.windows[if plain { 0 } else { block }];
                for (x, wave) in x.iter_mut().zip(&shared.long) {
                    let sum: f32 = (0..36).map(|i| both[i] * window[i] * wave[i]).sum();
                    *x = sum / 9.0;
                }
            } else {
                for w in 0..3 {
                    let part = &both[6 + 6 * w..][..12];
                    for (k, wave) in shared.short.iter().enumerate() {
                        let shape = &shared.windows[2];
                        let sum: f32 = (0..12).map(|i| part[i] * shape[i] * wave[i]).sum();
                        x[3 * k + w] = sum / 3.0;
                    }
                }
            }
        }
        let long_bands = match (block, mixed) {
            (2, true) => 2,
            (2, false) => 0,
            _ => BANDS,
        };
        for band in 1..long_bands {
            for (i, (keep, cross)) in shared.alias.iter().enumerate() {
                let (below, above) = (18 * band - 1 - i, 18 * band + i);
                let (u, d) = (lines[below], lines[above]);
                lines[below] = u * keep + d * cross;
                lines[above] = d * keep - u * cross;
            }
        }
        before = now;
        out.push(lines);
    }
    out
}

/// Encodes one sound on both channels, the right at half the level.
fn encode(x: &[f32], blocks: &[(usize, bool)], mode: u8) -> Vec<u8> {
    let head = header(3, 0, mode);
    let h = Header::read(&head).unwrap();
    let spectra = analyze(x, blocks);
    let mut out = Vec::new();
    for (pair, kinds) in spectra.chunks_exact(2).zip(blocks.chunks_exact(2)) {
        let mut specs = Vec::new();
        for (lines, &(block, mixed)) in pair.iter().zip(kinds) {
            let c = Coding {
                block,
                mixed,
                ..Coding::default()
            };
            let mut order = Vec::new();
            for band in bands(&c, h.rate) {
                order.extend((0..band.width).map(|i| band.line(i)));
            }
            let levels: &[f32] = if h.mid_side {
                &[1.5 * FRAC_1_SQRT_2, 0.5 * FRAC_1_SQRT_2]
            } else {
                &[1.0, 0.5]
            };
            for level in levels {
                let gain = 154;
                let step = (f32::from(gain as u8) - 210.0) / 4.0;
                let quantize = |&line: &usize| {
                    let v = lines[line] * level / step.exp2();
                    v.signum() as i32 * (v.abs().powf(0.75) + 0.5) as i32
                };
                let mut s = Spec::new(order.iter().map(quantize).collect(), 31, gain);
                (s.c.block, s.c.mixed) = (block, mixed);
                specs.push(s);
            }
        }
        out.extend(frame(head, &mut specs, [[false; 4]; 2]));
    }
    out
}

fn tone(frames: usize) -> Vec<f32> {
    // quiet at first, then a sudden start
    let wave = |i: usize| (i as f32 * 0.1).sin() * 0.4 + (i as f32 * 0.37).sin() * 0.1;
    (0..frames)
        .map(|i| if i < 3000 { 0.0 } else { wave(i) })
        .collect()
}

/// Every kind of block, in an order that's allowed.
fn blocks() -> Vec<(usize, bool)> {
    let mut out = vec![(0, false); 4];
    out.extend([(1, false), (2, false), (2, false), (3, false), (0, false)]);
    out.extend([(1, true), (2, true), (2, true), (3, true), (1, false)]);
    out.extend([(2, false), (3, false)]);
    out
}

#[test]
fn a_sound_comes_back() {
    let x = tone(16 * LINES);
    for mode in [STEREO, MID_SIDE] {
        let audio = decode(&encode(&x, &blocks(), mode)).unwrap();
        assert_eq!((audio.sample_rate, audio.channels.len()), (44_100, 2));
        assert_eq!(audio.frames(), 16 * LINES);
        // the filters' delay, a granule of it the encoder's
        let delay = LINES + 481;
        for (y, level) in audio.channels.iter().zip([1.0, 0.5]) {
            let worst = (delay..y.len())
                .map(|i| (y[i] - level * x[i - delay]).abs())
                .fold(0.0, f32::max);
            assert!(worst < 2e-3, "{mode}: off by {worst}");
        }
    }
}

#[test]
fn trims_what_the_encoder_says_it_added() {
    let x = tone(16 * LINES);
    let head = header(3, 0, STEREO);
    let h = Header::read(&head).unwrap();
    let mut start = vec![0; h.size];
    start[..4].copy_from_slice(&head);
    let tag = &mut start[4 + h.side_size()..];
    tag[..4].copy_from_slice(b"Info");
    tag[7] = 1; // only the number of frames
    tag[12..16].copy_from_slice(b"LAME");
    // 528 samples in front and 700 behind
    let (before, after) = (LINES + 481 - DECODER_DELAY, 700);
    tag[33] = (before >> 4) as u8;
    tag[34] = ((before & 15) << 4 | after >> 8) as u8;
    tag[35] = (after & 255) as u8;
    let sound = encode(&x, &blocks(), STEREO);
    let mut file = b"ID3\x04\0\0\0\0\0\x05hello".to_vec();
    file.extend(&start);
    file.extend(&sound);
    file.extend(b"TAG and so on");
    assert!(is_mp3(&file) && is_mp3(&sound));
    let y = decode(&file).unwrap();
    assert_eq!(y.frames(), 16 * LINES - before - after);
    let worst = |y: &[f32]| {
        y.iter()
            .zip(&x)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    };
    assert!(worst(&y.channels[0]) < 2e-3, "in time with the original");

    // without padding, the last samples come out of the filters
    file[15 + 4 + h.side_size() + 34] = ((before & 15) << 4) as u8;
    file[15 + 4 + h.side_size() + 35] = 0;
    assert_eq!(decode(&file).unwrap().frames(), 16 * LINES - before);
}

/// Every version, rate and kind of stereo.
fn random_streams(frames: usize) -> Vec<(String, Vec<u8>)> {
    let mut r = Random(7);
    let mut out = Vec::new();
    for version in [3, 2, 0] {
        for rate in 0..3 {
            for (name, mode) in [
                ("stereo", STEREO),
                ("mid-side", MID_SIDE),
                ("intensity", INTENSITY),
                ("both", BOTH),
                ("mono", MONO),
            ] {
                let stream = random_stream(version, rate, mode, frames, &mut r);
                out.push((format!("v{version}-r{rate}-{name}"), stream));
            }
        }
    }
    out
}

#[test]
fn every_kind_of_stream_decodes() {
    for (name, stream) in random_streams(6) {
        let h = Header::read(&stream).unwrap();
        let y = decode(&stream).unwrap();
        assert_eq!(y.channels.len(), h.channels, "{name}");
        assert_eq!(y.frames(), 6 * LINES * h.granules(), "{name}");
        for c in &y.channels {
            let loud = c.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(loud > 1e-3 && loud < 10.0, "{name}: {loud}");
        }
        // to compare with what another decoder makes of them
        if let Ok(dir) = std::env::var("ICHOS_MP3_DUMP") {
            std::fs::write(format!("{dir}/{name}.mp3"), &stream).unwrap();
        }
    }
}

#[test]
fn broken_files_never_panic() {
    assert!(decode(b"").is_err());
    assert!(decode(&[0xFF; 64]).is_err());
    assert!(decode(b"ID3\x04\0\0\x7F\x7F\x7F\x7F").is_err());
    let mut r = Random(3);
    for (_, stream) in random_streams(3) {
        for _ in 0..10 {
            let mut broken = stream.clone();
            for _ in 0..1 + r.below(20) {
                let at = r.below(broken.len());
                broken[at] = r.below(256) as u8;
            }
            let end = r.below(broken.len());
            let _ = decode(&broken);
            let _ = decode(&broken[..end]);
            let _ = decode(&broken[end..]);
        }
    }
}
