//! Reading SFZ instruments: `#define` and `#include` (anywhere on a line),
//! the `<control>`, `<global>`, `<master>`, `<group>`, `<region>` and
//! `<curve>` headers with inheritance, and the opcodes that place a sample
//! on the keyboard and set its level.
//!
//! [`read`] evaluates regions in the instrument's *default* state: every
//! MIDI controller at its `set_cc`/`set_hdcc` value (else 0), the default
//! keyswitch, the first round robin. Regions that only play otherwise
//! (pedal-down variants, alternative tunings, layers triggered by
//! controllers) are left out, and controller modulation of volume and
//! velocity tracking is applied at those defaults, through its curves.
//!
//! What's kept is what a sample player needs to place each sample: key and
//! velocity ranges, pitch, gain, velocity tracking, release triggers,
//! start offsets and fixed low-pass filters. Envelopes, LFOs and effects
//! are not read.

use crate::{Result, SamplerError};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One region with every inherited opcode resolved.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Region {
    /// The sample file, resolved against the instrument's folder and
    /// `default_path`.
    pub sample: PathBuf,
    pub lo_key: u8,
    pub hi_key: u8,
    /// The pitch the sample plays at unshifted, as a fractional MIDI note
    /// (`pitch_keycenter` less `transpose` and `tune`).
    pub root: f32,
    pub lo_vel: u8,
    pub hi_vel: u8,
    /// `volume` (plus `global_volume`, `master_volume`, `group_volume`),
    /// `amplitude` and controller modulation at the defaults.
    pub gain_db: f32,
    /// `amp_veltrack` / 100, with controller modulation, clamped to 0..=1.
    pub veltrack: f32,
    /// Plays on key-up (`trigger=release`).
    pub release: bool,
    /// Release regions: dB per second they fade the longer the key was held.
    pub rt_decay: f32,
    /// Frames to skip at the start of the sample.
    pub offset: u64,
    /// A fixed low-pass filter on the region (Hz), if it has one.
    pub cutoff: Option<f32>,
}

/// The opcodes in effect for a region, by name.
type Opcodes = HashMap<String, String>;

/// Reads `path` and every file it includes, expanding `#define`s.
fn preprocess(
    path: &Path,
    root_dir: &Path,
    defines: &mut HashMap<String, String>,
    depth: u32,
) -> Result<String> {
    if depth > 16 {
        return Err(SamplerError::format(path, "#include nested too deeply"));
    }
    let raw = std::fs::read(path).map_err(|e| SamplerError::io(path, e))?;
    let text = String::from_utf8_lossy(&raw);
    let text = strip_comments(&text);
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    // directives may sit anywhere on a line (`<region> #define $KEY 021
    // #include "x.txt"`): text between them is expanded with the defines
    // in force at that point
    let mut seg = 0;
    let mut i = 0;
    while i < b.len() {
        let at_word = i == 0 || b[i - 1].is_ascii_whitespace() || b[i - 1] == b'>';
        if b[i] != b'#' || !at_word {
            i += 1;
            continue;
        }
        let rest = &text[i..];
        if rest.starts_with("#define") {
            out.push_str(&expand(&text[seg..i], defines));
            let (name, after_name) = word(&text, i + "#define".len());
            let (value, after_value) = word(&text, after_name);
            if !name.is_empty() {
                let value = expand(value, defines);
                defines.insert(name.to_string(), value);
            }
            i = after_value;
            seg = i;
        } else if rest.starts_with("#include") {
            out.push_str(&expand(&text[seg..i], defines));
            let start = i + "#include".len();
            let open = text[start..].find('"').map(|o| start + o + 1);
            let close = open.and_then(|o| text[o..].find('"').map(|c| o + c));
            let (Some(open), Some(close)) = (open, close) else {
                return Err(SamplerError::format(path, "bad #include"));
            };
            let name = expand(&text[open..close], defines);
            // relative to the instrument's folder, as players resolve them
            let inc = root_dir.join(name.replace('\\', "/"));
            out.push(' ');
            out.push_str(&preprocess(&inc, root_dir, defines, depth + 1)?);
            out.push(' ');
            i = close + 1;
            seg = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&expand(&text[seg..], defines));
    Ok(out)
}

/// The whitespace-delimited word at or after `from`, and where it ends.
fn word(text: &str, from: usize) -> (&str, usize) {
    let b = text.as_bytes();
    let mut s = from;
    while s < b.len() && b[s].is_ascii_whitespace() {
        s += 1;
    }
    let mut e = s;
    while e < b.len() && !b[e].is_ascii_whitespace() {
        e += 1;
    }
    (&text[s..e], e)
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let line = rest.find("//");
        let block = rest.find("/*");
        match (line, block) {
            (Some(l), b) if b.is_none_or(|b| l < b) => {
                out.push_str(&rest[..l]);
                rest = &rest[l..];
                rest = rest.find('\n').map_or("", |n| &rest[n..]);
            }
            (_, Some(b)) => {
                out.push_str(&rest[..b]);
                rest = rest[b..].find("*/").map_or("", |e| &rest[b + e + 2..]);
            }
            _ => {
                out.push_str(rest);
                return out;
            }
        }
    }
}

/// Replaces `$NAME`s, longest names first so `$A` can't eat `$AB`.
fn expand(line: &str, defines: &HashMap<String, String>) -> String {
    if !line.contains('$') {
        return line.to_string();
    }
    let mut names: Vec<&String> = defines.keys().collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut s = line.to_string();
    for n in names {
        if s.contains(n.as_str()) {
            s = s.replace(n.as_str(), &defines[n]);
        }
    }
    s
}

/// Splits the text into (header, opcodes) in order. Values may contain
/// spaces (sample paths): a value runs to the next `name=` or `<`.
fn tokenize(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end) = text[i..].find('>')
        {
            out.push((text[i + 1..i + end].trim().to_string(), Vec::new()));
            i += end + 1;
            continue;
        }
        // an opcode: name chars then '='
        if is_name_char(bytes[i])
            && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'>')
        {
            let start = i;
            let mut j = i;
            while j < bytes.len() && is_name_char(bytes[j]) {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                let name = text[start..j].to_string();
                let vstart = j + 1;
                let vend = value_end(bytes, vstart);
                let value = text[vstart..vend].trim().to_string();
                if let Some((_, ops)) = out.last_mut() {
                    ops.push((name, value));
                }
                i = vend;
                continue;
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    out
}

fn is_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Where a value starting at `from` ends: before the next `<header>` or
/// whitespace-separated `name=`, or at the line's end.
fn value_end(bytes: &[u8], from: usize) -> usize {
    let mut k = from;
    while k < bytes.len() {
        match bytes[k] {
            b'\n' | b'\r' | b'<' => return k,
            c if c.is_ascii_whitespace() => {
                let mut n = k + 1;
                while n < bytes.len() && is_name_char(bytes[n]) {
                    n += 1;
                }
                if n > k + 1 && n < bytes.len() && bytes[n] == b'=' {
                    return k;
                }
            }
            _ => {}
        }
        k += 1;
    }
    k
}

/// A MIDI note number from a number or a name like `c#4`, `Eb2`, `a0`
/// (SFZ's convention: `c4` is 60).
pub fn note(value: &str) -> Option<i32> {
    let v = value.trim();
    if let Ok(n) = v.parse::<i32>() {
        return Some(n);
    }
    let mut chars = v.chars();
    let letter = chars.next()?.to_ascii_lowercase();
    let base = match letter {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (shift, octave) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = octave.parse().ok()?;
    // SFZ: c4 = 60
    Some((octave + 1) * 12 + base + shift)
}

/// The instrument's default value of each controller (0..=127 scale).
fn cc_defaults(control: &Opcodes) -> HashMap<u32, f32> {
    let mut cc = HashMap::new();
    for (k, v) in control {
        if let Some(n) = k.strip_prefix("set_cc").and_then(|n| n.parse().ok()) {
            cc.insert(n, v.parse().unwrap_or(0.0));
        } else if let Some(n) = k.strip_prefix("set_hdcc").and_then(|n| n.parse().ok()) {
            cc.insert(n, v.parse::<f32>().unwrap_or(0.0) * 127.0);
        }
    }
    cc
}

/// Reads an SFZ instrument and returns its regions in the default state,
/// in file order. `#include`s are resolved against the instrument's folder.
pub fn read(path: &Path) -> Result<Vec<Region>> {
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut defines = HashMap::new();
    let text = preprocess(path, &dir, &mut defines, 0)?;
    let sections = tokenize(&text);

    let mut control: Opcodes = HashMap::new();
    let mut global: Opcodes = HashMap::new();
    let mut master: Opcodes = HashMap::new();
    let mut group: Opcodes = HashMap::new();
    let mut raw_regions: Vec<Opcodes> = Vec::new();
    let mut curves: Curves = HashMap::new();
    for (header, ops) in &sections {
        let current = header.as_str();
        match current {
            "control" => control.clear(),
            "global" => {
                global.clear();
                master.clear();
                group.clear();
            }
            "master" => {
                master.clear();
                group.clear();
            }
            "group" => group.clear(),
            _ => {}
        }
        let target = match current {
            "control" => &mut control,
            "global" => &mut global,
            "master" => &mut master,
            "group" => &mut group,
            "region" => {
                let mut r = global.clone();
                r.extend(master.clone());
                r.extend(group.clone());
                // ARIA's additive volumes: keep each level apart
                for (name, src) in [
                    ("global_volume", &global),
                    ("master_volume", &master),
                    ("group_volume", &group),
                ] {
                    if let Some(v) = src.get(name) {
                        r.insert(name.into(), v.clone());
                    }
                }
                for (k, v) in ops {
                    r.insert(k.clone(), v.clone());
                }
                raw_regions.push(r);
                continue;
            }
            "curve" => {
                let index = ops
                    .iter()
                    .find(|(k, _)| k == "curve_index")
                    .and_then(|(_, v)| v.parse().ok());
                if let Some(index) = index {
                    let mut points: Vec<(f32, f32)> = ops
                        .iter()
                        .filter_map(|(k, v)| {
                            let x: f32 = k.strip_prefix('v')?.parse().ok()?;
                            Some((x / 127.0, v.parse().ok()?))
                        })
                        .collect();
                    points.sort_by(|a, b| a.0.total_cmp(&b.0));
                    curves.insert(index, points);
                }
                continue;
            }
            _ => continue, // <effect>, …
        };
        for (k, v) in ops {
            target.insert(k.clone(), v.clone());
        }
    }

    let cc = cc_defaults(&control);
    let default_path = control.get("default_path").cloned().unwrap_or_default();
    let note_offset: i32 = control
        .get("note_offset")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let octave_offset: i32 = control
        .get("octave_offset")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // the keyswitch that's on at load
    let sw_default = raw_regions
        .iter()
        .find_map(|r| r.get("sw_default"))
        .and_then(|v| note(v));

    let mut regions = Vec::new();
    for r in &raw_regions {
        if let Some(region) = resolve(
            r,
            &cc,
            &curves,
            sw_default,
            &dir,
            &default_path,
            note_offset + 12 * octave_offset,
        ) {
            regions.push(region);
        }
    }
    Ok(regions)
}

/// `<curve>` definitions: points (x 0..=1, y).
type Curves = HashMap<u32, Vec<(f32, f32)>>;

/// A modulation curve at `x` (0..=1): a defined `<curve>`, else one of
/// SFZ's built-in ones.
fn shape(curves: &Curves, index: u32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if let Some(points) = curves.get(&index).filter(|p| !p.is_empty()) {
        let after = points
            .iter()
            .position(|p| p.0 >= x)
            .unwrap_or(points.len() - 1);
        if after == 0 {
            return points[0].1;
        }
        let (a, b) = (points[after - 1], points[after]);
        if x >= b.0 {
            return b.1;
        }
        return a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0).max(1e-9);
    }
    match index {
        1 => 2.0 * x - 1.0,
        2 => 1.0 - x,
        3 => 1.0 - 2.0 * x,
        4 => x * x,
        5 => x.sqrt(),
        6 => (1.0 - x).sqrt(),
        _ => x,
    }
}

fn get_f(r: &Opcodes, name: &str, default: f32) -> f32 {
    r.get(name)
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// A region in the default state, or `None` if it doesn't play then.
fn resolve(
    r: &Opcodes,
    cc: &HashMap<u32, f32>,
    curves: &Curves,
    sw_default: Option<i32>,
    dir: &Path,
    default_path: &str,
    shift: i32,
) -> Option<Region> {
    let sample = r.get("sample")?;
    if sample.starts_with('*') {
        return None; // generated waveforms (*sine, *silence)
    }
    // controller ranges, CC-triggered regions and keyswitches
    for (k, v) in r {
        let lohi = k
            .strip_prefix("locc")
            .map(|n| (n, true))
            .or_else(|| k.strip_prefix("hicc").map(|n| (n, false)));
        if let Some((n, lo)) = lohi {
            let Ok(n) = n.parse::<u32>() else { continue };
            let value = cc.get(&n).copied().unwrap_or(0.0);
            let bound: f32 = v.parse().unwrap_or(if lo { 0.0 } else { 127.0 });
            if (lo && value < bound) || (!lo && value > bound) {
                return None;
            }
        }
        if k.starts_with("on_locc")
            || k.starts_with("on_hicc")
            || k.starts_with("start_locc")
            || k.starts_with("start_hicc")
        {
            return None;
        }
    }
    if let Some(sw) = r.get("sw_last").and_then(|v| note(v))
        && Some(sw) != sw_default
    {
        return None;
    }
    if r.contains_key("sw_down") || r.contains_key("sw_up") || r.contains_key("sw_previous") {
        return None;
    }
    // first round robin only
    if get_f(r, "lorand", 0.0) > 0.0 {
        return None;
    }
    if get_f(r, "seq_position", 1.0) > 1.0 {
        return None;
    }
    let release = match r.get("trigger").map(String::as_str) {
        None | Some("attack") | Some("first") => false,
        Some("release") | Some("release_key") => true,
        Some(_) => return None, // legato
    };

    let key = r.get("key").and_then(|v| note(v));
    let lo_key = r.get("lokey").and_then(|v| note(v)).or(key).unwrap_or(0) + shift;
    let hi_key = r.get("hikey").and_then(|v| note(v)).or(key).unwrap_or(127) + shift;
    let center = r
        .get("pitch_keycenter")
        .and_then(|v| note(v))
        .or(key)
        .unwrap_or(60)
        + shift;
    if lo_key > 127 || hi_key < 0 || lo_key > hi_key {
        return None;
    }
    let transpose = get_f(r, "transpose", 0.0);
    let tune = get_f(r, "tune", 0.0) + get_f(r, "pitch", 0.0);
    // the sample plays at center when transposed: its root moves the other way
    let root = center as f32 - transpose - tune / 100.0;

    let mut volume = get_f(r, "volume", 0.0)
        + get_f(r, "global_volume", 0.0)
        + get_f(r, "master_volume", 0.0)
        + get_f(r, "group_volume", 0.0);
    let amplitude = get_f(r, "amplitude", 100.0) / 100.0;
    let mut veltrack = get_f(r, "amp_veltrack", 100.0);
    // CC modulation at the default controller values
    for (k, v) in r {
        let amount: f32 = v.parse().unwrap_or(0.0);
        // the controller's value through the modulation's curve
        let at = |prefix: &str| -> Option<f32> {
            let n: u32 = k.strip_prefix(prefix)?.parse().ok()?;
            let x = cc.get(&n).copied().unwrap_or(0.0) / 127.0;
            let curve_key = format!("{}curvecc{n}", prefix.trim_end_matches("oncc"));
            let index = r.get(&curve_key).and_then(|c| c.parse().ok()).unwrap_or(0);
            Some(shape(curves, index, x))
        };
        if let Some(x) = at("amp_veltrack_oncc") {
            veltrack += amount * x;
        } else if let Some(x) = at("volume_oncc").or_else(|| at("gain_oncc")) {
            volume += amount * x;
        }
    }
    let gain_db = volume + 20.0 * amplitude.max(1e-6).log10();

    let mut path = String::new();
    path.push_str(default_path);
    path.push_str(sample);
    let path = path.replace('\\', "/");
    Some(Region {
        sample: dir.join(path),
        lo_key: lo_key.clamp(0, 127) as u8,
        hi_key: hi_key.clamp(0, 127) as u8,
        root,
        lo_vel: (get_f(r, "lovel", 1.0) as i32).clamp(1, 127) as u8,
        hi_vel: (get_f(r, "hivel", 127.0) as i32).clamp(1, 127) as u8,
        gain_db,
        veltrack: (veltrack / 100.0).clamp(0.0, 1.0),
        release,
        rt_decay: get_f(r, "rt_decay", 0.0),
        offset: get_f(r, "offset", 0.0).max(0.0) as u64,
        // only plain low-passes; a cutoff the CCs move isn't fixed
        cutoff: r
            .get("cutoff")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|_| r.get("fil_type").is_none_or(|t| t.starts_with("lpf")))
            .filter(|_| {
                !r.keys()
                    .any(|k| k.starts_with("cutoff_oncc") || k.starts_with("cutoff_cc"))
            })
            .filter(|&c| c > 20.0 && c < 20_000.0),
    })
}

/// Every `.sfz` file under `dir`, at any depth, sorted.
pub fn find(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sfz")) {
                found.push(p);
            }
        }
    }
    found.sort();
    found
}

/// The instrument to use from a download holding several: the first (see
/// [`find`]) whose file name contains one of `prefer`, tried in order, else
/// the first. Names containing any of `avoid` are skipped. Matching ignores
/// case.
pub fn pick(dir: &Path, prefer: &[&str], avoid: &[&str]) -> Result<PathBuf> {
    let name = |p: &PathBuf| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let ok: Vec<PathBuf> = find(dir)
        .into_iter()
        .filter(|p| !avoid.iter().any(|a| name(p).contains(&a.to_lowercase())))
        .collect();
    for want in prefer {
        if let Some(p) = ok.iter().find(|p| name(p).contains(&want.to_lowercase())) {
            return Ok(p.clone());
        }
    }
    ok.into_iter()
        .next()
        .ok_or_else(|| SamplerError::format(dir, "no .sfz instrument"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves() {
        let mut c = Curves::new();
        assert_eq!(shape(&c, 2, 0.73), 1.0 - 0.73);
        assert_eq!(shape(&c, 0, 0.5), 0.5);
        c.insert(7, vec![(0.0, -0.3), (63.0 / 127.0, 0.0), (1.0, 1.0)]);
        assert!((shape(&c, 7, 0.0) + 0.3).abs() < 1e-6);
        assert!((shape(&c, 7, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn note_names() {
        assert_eq!(note("60"), Some(60));
        assert_eq!(note("c4"), Some(60));
        assert_eq!(note("C#4"), Some(61));
        assert_eq!(note("eb2"), Some(39));
        assert_eq!(note("a0"), Some(21));
        assert_eq!(note("B-1"), Some(11));
        assert_eq!(note("H2"), None);
    }

    #[test]
    fn values_with_spaces_and_comments() {
        let t = strip_comments("<region> sample=FF A#2.flac lokey=1 // note\n/* x */hikey=3");
        let s = tokenize(&t);
        assert_eq!(s.len(), 1);
        assert_eq!(
            s[0].1,
            vec![
                ("sample".to_string(), "FF A#2.flac".to_string()),
                ("lokey".to_string(), "1".to_string()),
                ("hikey".to_string(), "3".to_string()),
            ]
        );
    }

    #[test]
    fn reads_an_instrument() {
        let dir = std::env::temp_dir().join(format!("ichos-sfz-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Data")).unwrap();
        std::fs::write(
            dir.join("Data/layers.txt"),
            "<group> lovel=1 hivel=64 group_volume=-6\n<region> key=60 sample=p C4.$EXT\n\
             <group> lovel=65 hivel=127\n<region> lokey=59 hikey=61 pitch_keycenter=c4 tune=-10 sample=f C4.$EXT offset=10\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("piano.sfz"),
            "#define $EXT flac\n<control> default_path=Samples/ set_cc64=0 set_hdcc99=1\n\
             <global> amp_veltrack=50 amp_veltrack_oncc99=-50\n\
             #include \"Data/layers.txt\"\n\
             <group> locc64=64 hicc64=127\n<region> key=60 sample=pedal.flac\n\
             <group> trigger=release rt_decay=3\n<region> key=60 sample=rel.flac\n\
             <group> sw_last=c0 sw_default=c1\n<region> key=60 sample=other.flac\n",
        )
        .unwrap();
        let r = read(&dir.join("piano.sfz")).unwrap();
        let names: Vec<_> = r
            .iter()
            .map(|r| r.sample.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["p C4.flac", "f C4.flac", "rel.flac"]);
        assert_eq!(r[0].sample, dir.join("Samples/p C4.flac"));
        assert_eq!((r[0].lo_vel, r[0].hi_vel, r[0].gain_db), (1, 64, -6.0));
        assert_eq!((r[1].lo_key, r[1].hi_key, r[1].offset), (59, 61, 10));
        assert!((r[1].root - 60.1).abs() < 1e-5);
        assert!(r[0].veltrack.abs() < 1e-6, "50 - 50 at cc99=127");
        assert!(r[2].release && r[2].rt_decay == 3.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_and_picks_instruments() {
        let dir = std::env::temp_dir().join(format!("ichos-sfz-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        for f in [
            "a/Grand Close.sfz",
            "a/b/Grand Small.SFZ",
            "Grand Room.sfz",
            "notes.txt",
        ] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        assert_eq!(find(&dir).len(), 3);
        let name = |p: PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            name(pick(&dir, &["close"], &[]).unwrap()),
            "Grand Close.sfz"
        );
        assert_eq!(
            name(pick(&dir, &["room", "close"], &[]).unwrap()),
            "Grand Room.sfz"
        );
        assert_eq!(
            name(pick(&dir, &["small"], &["SMALL"]).unwrap()),
            "Grand Room.sfz"
        );
        assert!(pick(&dir.join("a/b/x"), &[], &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directives_mid_line() {
        let dir = std::env::temp_dir().join(format!("ichos-sfz-inline-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Data")).unwrap();
        std::fs::write(dir.join("Data/vel.txt"), "#define $VEL v1\n#define $T 5\n").unwrap();
        std::fs::write(
            dir.join("Data/region.txt"),
            "<region> tune=$T key=60 sample=C4$VEL.flac cutoff=1000\n",
        )
        .unwrap();
        std::fs::write(dir.join("Data/key.txt"), "sample=k_$KEY.flac key=$KEY\n").unwrap();
        std::fs::write(
            dir.join("p.sfz"),
            "#define $DIR Data\n<group> #include \"$DIR/vel.txt\" lovel=1 hivel=26 #include \"Data/region.txt\"\n\
             <group> lovel=27\n<region> #define $KEY 062 #include \"Data/key.txt\"\n",
        )
        .unwrap();
        let r = read(&dir.join("p.sfz")).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].sample, dir.join("C4v1.flac"));
        assert_eq!(
            (r[0].lo_vel, r[0].hi_vel, r[0].cutoff),
            (1, 26, Some(1000.0))
        );
        assert!((r[0].root - 59.95).abs() < 1e-5);
        assert_eq!(r[1].sample, dir.join("k_062.flac"));
        assert_eq!((r[1].lo_key, r[1].lo_vel, r[1].cutoff), (62, 27, None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
