//! Presets: named snapshots of a plugin's parameters (and its own
//! [`PluginState`]), saved as small text files and grouped into a
//! [`PresetLibrary`] of factory and user presets.
//!
//! # File format
//!
//! A `.ichospreset` file is UTF-8 text: a header, `key = value` metadata, then
//! the parameters in the same `ichos-state` format hosts save:
//!
//! ```text
//! ichos-preset 1
//! name = Warm Pad
//! category = Pads
//! author = CJ
//! comment = Slow attack, dark filter.
//! tags = dark, slow, evolving
//! state = SGVsbG8=
//! ichos-state 1
//! cutoff = 1200
//! wave = 2
//! ```
//!
//! `state` (optional) is the plugin's [`PluginState`] bytes in base64. Values
//! are stored in plain units, so presets keep sounding the same if a range
//! changes; parameters a preset doesn't mention go to their defaults, so a
//! preset made before a parameter existed still sounds as it did.

use crate::vary::{Morph, Morphing};
use crate::{GuiHost, PluginInfo, PluginState};
use ichos_params::{Param, Params, StateError, parse_state, save_state, saved_values};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const HEADER: &str = "ichos-preset 1";
const STATE_HEADER: &str = "ichos-state 1";
/// The file extension of saved presets.
pub const PRESET_EXTENSION: &str = "ichospreset";

/// Why a preset couldn't be read, applied or saved.
#[derive(Debug)]
#[non_exhaustive]
pub enum PresetError {
    /// The text isn't an Ichos preset.
    UnknownFormat,
    /// The parameter section is malformed.
    Params(StateError),
    /// The `state` value isn't valid base64.
    BadState,
    /// The plugin refused the preset's [`PluginState`] bytes.
    StateRejected,
    /// A preset needs a name.
    EmptyName,
    /// Factory presets can't be changed or deleted.
    Factory,
    /// No preset at that index.
    NotFound,
    Io(std::io::Error),
}

impl fmt::Display for PresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFormat => write!(f, "not an Ichos preset (missing '{HEADER}' header)"),
            Self::Params(e) => write!(f, "preset parameters: {e}"),
            Self::BadState => f.write_str("the preset's plugin state isn't valid base64"),
            Self::StateRejected => f.write_str("the plugin couldn't use the preset's state"),
            Self::EmptyName => f.write_str("a preset needs a name"),
            Self::Factory => f.write_str("factory presets can't be changed"),
            Self::NotFound => f.write_str("no such preset"),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PresetError {}

impl From<std::io::Error> for PresetError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// A named snapshot of a plugin's sound.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Preset {
    pub name: String,
    /// Free-form group for browsing, such as "Pads" or "Bass". May be empty.
    pub category: String,
    pub author: String,
    pub comment: String,
    /// Words to find it by, such as "dark" or "plucked". Without commas.
    pub tags: Vec<String>,
    /// Parameter values in `ichos-state` text (see [`ichos_params::save_state`]).
    pub params: String,
    /// The plugin's [`PluginState`] bytes, if it has any.
    pub state: Option<Vec<u8>>,
}

impl Preset {
    /// Captures the current parameter values (and plugin state) under `name`.
    pub fn capture(
        name: impl Into<String>,
        params: &dyn Params,
        state: Option<&dyn PluginState>,
    ) -> Self {
        Self {
            name: name.into(),
            params: save_state(params),
            state: state.map(|s| s.save()),
            ..Self::default()
        }
    }

    /// Reads a preset file's text. Factory presets are often embedded with
    /// `include_str!` and read with this.
    pub fn parse(text: &str) -> Result<Self, PresetError> {
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some(HEADER) {
            return Err(PresetError::UnknownFormat);
        }
        let mut preset = Self::default();
        let mut params = String::new();
        for line in lines.by_ref() {
            let line = line.trim();
            if line == STATE_HEADER {
                params.push_str(STATE_HEADER);
                params.push('\n');
                break;
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(PresetError::UnknownFormat);
            };
            let value = unescape(value.trim());
            match key.trim() {
                "name" => preset.name = value,
                "category" => preset.category = value,
                "author" => preset.author = value,
                "comment" => preset.comment = value,
                "tags" => preset.tags = parse_tags(&value),
                "state" => preset.state = Some(base64_decode(&value).ok_or(PresetError::BadState)?),
                _ => {} // metadata from a newer version
            }
        }
        if params.is_empty() {
            return Err(PresetError::UnknownFormat);
        }
        for line in lines {
            params.push_str(line);
            params.push('\n');
        }
        parse_state(&params).map_err(PresetError::Params)?;
        preset.params = params;
        Ok(preset)
    }

    /// The preset as file text.
    pub fn to_text(&self) -> String {
        let mut out = format!("{HEADER}\nname = {}\n", escape(&self.name));
        let tags = self.tags.join(", ");
        for (key, value) in [
            ("category", &self.category),
            ("author", &self.author),
            ("comment", &self.comment),
            ("tags", &tags),
        ] {
            if !value.is_empty() {
                out.push_str(&format!("{key} = {}\n", escape(value)));
            }
        }
        if let Some(state) = &self.state {
            out.push_str(&format!("state = {}\n", base64_encode(state)));
        }
        if !self.params.starts_with(STATE_HEADER) {
            out.push_str(STATE_HEADER);
            out.push('\n');
        }
        out.push_str(&self.params);
        out
    }

    /// The preset's value for each parameter, as `(index in params.list(),
    /// normalized value)`; parameters it doesn't mention get their default.
    pub fn values(&self, params: &dyn Params) -> Result<Vec<f32>, PresetError> {
        let saved = saved_values(params, &self.params).map_err(PresetError::Params)?;
        let value = |(p, plain): (&&dyn Param, Option<f32>)| {
            plain.map_or(p.default_normalized(), |plain| p.normalized_of(plain))
        };
        Ok(params.list().iter().zip(saved).map(value).collect())
    }

    /// Applies the preset. Each parameter that changes goes through `host` as a
    /// complete edit, so a DAW records it and an undo history can take it back
    /// as one step (it's one [`GuiHost::begin_group`]). Then the plugin state,
    /// if both sides have one. Nothing
    /// changes if the preset is malformed. Main thread only.
    pub fn apply(
        &self,
        params: &dyn Params,
        host: &dyn GuiHost,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        let values = self.values(params)?;
        apply_values(&format!("Preset: {}", self.name), &values, params, host);
        load_plugin_state(self.state.as_deref(), state)
    }
}

/// Sets every parameter to its value in `values` (normalized, in
/// `params.list()` order) as one undoable step called `label`. Bypass is left
/// alone: it isn't part of the sound.
pub(crate) fn apply_values(label: &str, values: &[f32], params: &dyn Params, host: &dyn GuiHost) {
    host.begin_group(label);
    for (p, &value) in params.list().into_iter().zip(values) {
        if p.id() != crate::BYPASS_ID && (p.normalized() - value).abs() > 1e-6 {
            host.begin_edit(p);
            host.set_param(p, value);
            host.end_edit(p);
        }
    }
    host.end_group();
}

fn load_plugin_state(
    bytes: Option<&[u8]>,
    state: Option<&dyn PluginState>,
) -> Result<(), PresetError> {
    match (state, bytes) {
        (Some(state), Some(bytes)) if !state.load(bytes) => Err(PresetError::StateRejected),
        _ => Ok(()),
    }
}

/// Reads tags as people type them: separated by commas, each once.
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !tags.iter().any(|t| same_word(t, tag)) {
            tags.push(tag.to_owned());
        }
    }
    tags
}

fn same_word(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// What to look for among a [`PresetLibrary`]'s presets. The default finds
/// every one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetFilter {
    /// Words that must all appear somewhere in the preset's name, category,
    /// author, comment or tags.
    pub text: String,
    /// Only this category.
    pub category: Option<String>,
    /// Only presets with all of these tags.
    pub tags: Vec<String>,
    /// Only favourites.
    pub favourites: bool,
}

impl PresetFilter {
    /// Whether it lets every preset through.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
            && self.category.is_none()
            && self.tags.is_empty()
            && !self.favourites
    }

    /// Adds `tag`, or takes it out if it's there.
    pub fn toggle_tag(&mut self, tag: &str) {
        match self.tags.iter().position(|t| same_word(t, tag)) {
            Some(i) => _ = self.tags.remove(i),
            None => self.tags.push(tag.to_owned()),
        }
    }

    pub fn matches(&self, preset: &Preset, favourite: bool) -> bool {
        let category = |c: &String| same_word(c, &preset.category);
        let tagged = |tag: &String| preset.tags.iter().any(|t| same_word(t, tag));
        if (self.favourites && !favourite)
            || !self.category.iter().all(category)
            || !self.tags.iter().all(tagged)
        {
            return false;
        }
        let all = [
            preset.name.as_str(),
            &preset.category,
            &preset.author,
            &preset.comment,
            &preset.tags.join(" "),
        ]
        .join("\n")
        .to_lowercase();
        let words = self.text.to_lowercase();
        words.split_whitespace().all(|word| all.contains(word))
    }
}

/// One of the two sounds to compare; see [`PresetLibrary::compare_switch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CompareSlot {
    #[default]
    A,
    B,
}

impl CompareSlot {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

/// The sound in the slot that isn't playing.
#[derive(Debug, Clone)]
struct Kept {
    values: Vec<f32>,
    state: Option<Vec<u8>>,
    /// The preset it came from, and that preset's unedited values.
    preset: Option<PresetKey>,
    loaded: Vec<f32>,
}

/// Keeps values on one line: `\n` and `\\` are escaped.
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if digits.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 4 * 3);
    for chunk in digits.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for &b in &chunk[..4 - pad] {
            let v = B64.iter().position(|&c| c == b)? as u32;
            n = n << 6 | v;
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

/// Where a preset in a [`PresetLibrary`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetSource {
    /// Built into the plugin.
    Factory,
    /// A file in the user's preset folder.
    User,
}

/// One preset in a [`PresetLibrary`].
#[derive(Debug, Clone)]
pub struct PresetEntry {
    pub preset: Preset,
    pub source: PresetSource,
    /// The file it was read from (user presets).
    pub path: Option<PathBuf>,
}

impl PresetEntry {
    /// What identifies this preset in a [`PresetSync`].
    pub fn key(&self) -> PresetKey {
        PresetKey {
            source: self.source,
            name: self.preset.name.clone(),
            path: self.path.clone(),
        }
    }
}

/// Identifies a preset in a [`PresetLibrary`]: where it came from, its name
/// and (for user presets) its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetKey {
    pub source: PresetSource,
    pub name: String,
    pub path: Option<PathBuf>,
}

impl PresetKey {
    /// Where this preset is in `entries`: the same file, or else the first
    /// with the same source and name.
    pub fn find(&self, entries: &[PresetEntry]) -> Option<usize> {
        let same = |e: &&PresetEntry| e.source == self.source && e.preset.name == self.name;
        entries
            .iter()
            .position(|e| same(&e) && e.path.is_some() && e.path == self.path)
            .or_else(|| entries.iter().position(|e| same(&e)))
    }
}

/// Which preset is loaded, shared by a plugin instance's wrapper and its
/// editor, so the editor's preset bar and the DAW's preset browser agree.
///
/// The wrapper sets it when the DAW loads a preset; the editor's preset bar
/// (`ichos_egui::PresetBar`) reads it each frame (and sets it
/// when the user picks one there, so a reopened editor shows it too). The
/// editor also reports saving or deleting user presets, so wrappers with a
/// preset list (VST3) can read it again. Reached through
/// [`GuiHost::presets`]. Main thread.
#[derive(Debug, Default)]
pub struct PresetSync {
    /// A change count and the current preset.
    current: Mutex<(u64, Option<PresetKey>)>,
    list_changed: AtomicBool,
}

impl PresetSync {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, Option<PresetKey>)> {
        crate::audio_thread::check("locked the preset sync");
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records that `key` is loaded (`None`: no preset). Returns the new change
    /// count.
    pub fn set_current(&self, key: Option<PresetKey>) -> u64 {
        let mut current = self.lock();
        current.0 += 1;
        current.1 = key;
        current.0
    }

    /// The loaded preset.
    pub fn current(&self) -> Option<PresetKey> {
        self.lock().1.clone()
    }

    /// The loaded preset, if it changed since change count `seen` (which is
    /// brought up to date).
    pub fn changed_since(&self, seen: &mut u64) -> Option<Option<PresetKey>> {
        let current = self.lock();
        (current.0 != *seen).then(|| {
            *seen = current.0;
            current.1.clone()
        })
    }

    /// Notes that user presets were saved or deleted.
    pub fn mark_list_changed(&self) {
        self.list_changed.store(true, Ordering::Release);
    }

    /// Whether user presets were saved or deleted since the last call.
    pub fn take_list_changed(&self) -> bool {
        self.list_changed.swap(false, Ordering::AcqRel)
    }
}

/// The folder for a plugin's or app's settings, following each platform's
/// convention:
///
/// * macOS: `~/Library/Application Support/<vendor>/<name>`
/// * Windows: `%APPDATA%\<vendor>\<name>`
/// * Linux and others: `$XDG_CONFIG_HOME/<vendor>/<name>` (`~/.config/…` by
///   default)
pub fn user_config_dir(info: &PluginInfo) -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        env("APPDATA")?
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    let dir = base.join(file_name(info.vendor));
    Some(dir.join(file_name(info.name)))
}

/// The folder user presets are saved in, following each platform's convention:
///
/// * macOS: `~/Library/Audio/Presets/<vendor>/<name>` (where AU presets live too)
/// * Windows: `%APPDATA%\<vendor>\<name>\Presets`
/// * Linux and others: `$XDG_DATA_HOME/<vendor>/<name>/presets`
///   (`~/.local/share/…` by default)
pub fn user_preset_dir(info: &PluginInfo) -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let (vendor, name) = (file_name(info.vendor), file_name(info.name));
    if cfg!(target_os = "macos") {
        Some(
            env("HOME")?
                .join("Library/Audio/Presets")
                .join(vendor)
                .join(name),
        )
    } else if cfg!(target_os = "windows") {
        Some(env("APPDATA")?.join(vendor).join(name).join("Presets"))
    } else {
        let data = env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))?;
        Some(data.join(vendor).join(name).join("presets"))
    }
}

/// A name made safe to use as a file name on every platform.
pub(crate) fn file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "Untitled".into()
    } else {
        trimmed
    }
}

/// A plugin's factory presets plus the user's saved ones, and which is loaded.
///
/// Lives on the main (GUI) thread, typically in the editor's state. Applying a
/// preset goes through a [`GuiHost`], so the host records the change and an
/// editor's undo history can take it back.
#[derive(Debug)]
pub struct PresetLibrary {
    factory: Vec<Preset>,
    dir: Option<PathBuf>,
    entries: Vec<PresetEntry>,
    current: Option<usize>,
    /// Normalized values right after the current preset loaded or saved, to tell
    /// whether the sound has been edited since.
    loaded: Vec<f32>,
    favourites: Vec<(PresetSource, String)>,
    slot: CompareSlot,
    /// The other slot, once it's been used.
    kept: Option<Kept>,
    morphing: Option<Morphing>,
}

/// The file in the user preset folder that lists favourites.
const FAVOURITES: &str = "favourites.txt";

impl PresetLibrary {
    /// A library for `info`'s plugin, with user presets in [`user_preset_dir`].
    pub fn new(info: &PluginInfo, factory: Vec<Preset>) -> Self {
        Self::with_dir(user_preset_dir(info), factory)
    }

    /// A library with user presets in `dir` (`None`: factory presets only).
    pub fn with_dir(dir: Option<PathBuf>, factory: Vec<Preset>) -> Self {
        let mut lib = Self {
            factory,
            dir,
            entries: Vec::new(),
            current: None,
            loaded: Vec::new(),
            favourites: Vec::new(),
            slot: CompareSlot::A,
            kept: None,
            morphing: None,
        };
        lib.rescan();
        lib
    }

    /// The user preset folder, if there is one.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Re-reads the user folder (presets saved by another instance, say).
    /// Unreadable files are skipped. Keeps the current preset selected if it's
    /// still there.
    pub fn rescan(&mut self) {
        let current = self
            .current
            .and_then(|i| self.entries.get(i))
            .map(|e| (e.source, e.preset.name.clone(), e.path.clone()));
        let mut user = Vec::new();
        if let Some(Ok(read)) = self.dir.as_ref().map(std::fs::read_dir) {
            for path in read.flatten().map(|e| e.path()) {
                if path.extension().and_then(|e| e.to_str()) != Some(PRESET_EXTENSION) {
                    continue;
                }
                if let Some(preset) = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|t| Preset::parse(&t).ok())
                {
                    user.push(PresetEntry {
                        preset,
                        source: PresetSource::User,
                        path: Some(path),
                    });
                }
            }
        }
        let key = |e: &PresetEntry| {
            (
                e.preset.category.to_lowercase(),
                e.preset.name.to_lowercase(),
            )
        };
        user.sort_by_key(key);
        let mut factory: Vec<PresetEntry> = self
            .factory
            .iter()
            .map(|p| PresetEntry {
                preset: p.clone(),
                source: PresetSource::Factory,
                path: None,
            })
            .collect();
        factory.sort_by_key(key);
        self.entries = factory.into_iter().chain(user).collect();
        self.current = current.and_then(|(source, name, path)| {
            self.entries
                .iter()
                .position(|e| e.source == source && e.preset.name == name && e.path == path)
        });
        self.read_favourites();
    }

    /// The presets `filter` lets through, as indexes into
    /// [`entries`](Self::entries).
    pub fn search(&self, filter: &PresetFilter) -> Vec<usize> {
        (0..self.entries.len())
            .filter(|&i| filter.matches(&self.entries[i].preset, self.is_favourite(i)))
            .collect()
    }

    /// Every category in use, sorted.
    pub fn categories(&self) -> Vec<String> {
        distinct(self.entries.iter().map(|e| &e.preset.category))
    }

    /// Every tag in use, sorted.
    pub fn tags(&self) -> Vec<String> {
        distinct(self.entries.iter().flat_map(|e| &e.preset.tags))
    }

    /// Whether the user marked preset `index` as a favourite.
    pub fn is_favourite(&self, index: usize) -> bool {
        self.entries.get(index).is_some_and(|e| {
            let same = |(source, name): &(_, String)| *source == e.source && *name == e.preset.name;
            self.favourites.iter().any(same)
        })
    }

    /// Marks preset `index` as a favourite, or not. Kept in the user preset
    /// folder, for every instance of the plugin; without a folder, only as
    /// long as this library lives.
    pub fn set_favourite(&mut self, index: usize, favourite: bool) -> Result<(), PresetError> {
        let entry = self.entries.get(index).ok_or(PresetError::NotFound)?;
        let this = (entry.source, entry.preset.name.clone());
        // another instance may have changed them since
        self.read_favourites();
        self.favourites.retain(|f| *f != this);
        if favourite {
            self.favourites.push(this);
        }
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        let mut text = String::new();
        for (source, name) in &self.favourites {
            let source = match source {
                PresetSource::Factory => "factory",
                PresetSource::User => "user",
            };
            text.push_str(&format!("{source} = {}\n", escape(name)));
        }
        std::fs::create_dir_all(dir)?;
        write_whole(&dir.join(FAVOURITES), &text)?;
        Ok(())
    }

    fn read_favourites(&mut self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let text = match std::fs::read_to_string(dir.join(FAVOURITES)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return, // keep what we know
        };
        let read = |line: &str| {
            let (source, name) = line.split_once('=')?;
            let source = match source.trim() {
                "factory" => PresetSource::Factory,
                "user" => PresetSource::User,
                _ => return None,
            };
            Some((source, unescape(name.trim())))
        };
        self.favourites = text.lines().filter_map(read).collect();
    }

    /// Which of the two sounds to compare is playing.
    pub fn compare_slot(&self) -> CompareSlot {
        self.slot
    }

    /// Switches to the other of two sounds, keeping this one with its edits.
    /// The first time, both are the same: change one and switch back and
    /// forth. It's one undoable step, like loading a preset.
    pub fn compare_switch(
        &mut self,
        params: &dyn Params,
        host: &dyn GuiHost,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        self.morph_end(params, host);
        self.morphing = None;
        let playing = self.capture(params, state);
        let slot = self.slot.other();
        if let Some(other) = self.kept.replace(playing) {
            apply_values(
                &format!("Compare: {}", slot.name()),
                &other.values,
                params,
                host,
            );
            self.current = other.preset.and_then(|k| k.find(&self.entries));
            self.loaded = other.loaded;
            self.slot = slot;
            return load_plugin_state(other.state.as_deref(), state);
        }
        self.slot = slot;
        Ok(())
    }

    /// Makes the other sound the same as the one playing.
    pub fn compare_copy(&mut self, params: &dyn Params, state: Option<&dyn PluginState>) {
        self.morphing = None;
        self.kept = Some(self.capture(params, state));
    }

    /// How far between A (0) and B (1) the sound is: at the end of the one
    /// that's playing until a morph moves it, and again once it's edited.
    /// `None` until there's a B.
    pub fn morph_position(&self, params: &dyn Params) -> Option<f32> {
        self.kept.as_ref()?;
        let current = self
            .morphing
            .as_ref()
            .filter(|m| m.held || m.is_current(params));
        let end = match self.slot {
            CompareSlot::A => 0.0,
            CompareSlot::B => 1.0,
        };
        Some(current.map_or(end, |m| m.position))
    }

    /// Glides the sound that's playing between A and B: call it as a slider
    /// moves, then [`morph_end`](Self::morph_end) when it's let go. The whole
    /// move is one undoable step, and the sound in the other slot stays as it
    /// was. Does nothing until there's a B. A plugin's own
    /// [`PluginState`] can't be blended and isn't.
    pub fn morph_to(&mut self, position: f32, params: &dyn Params, host: &dyn GuiHost) {
        let Some(kept) = &self.kept else {
            return;
        };
        let stale = |m: &Morphing| !m.held && !m.is_current(params);
        if self.morphing.as_ref().is_none_or(stale) {
            let playing = params.list().iter().map(|p| p.normalized()).collect();
            let (from, to) = match self.slot {
                CompareSlot::A => (playing, kept.values.clone()),
                CompareSlot::B => (kept.values.clone(), playing),
            };
            self.morphing = Some(Morphing {
                morph: Morph { from, to },
                position,
                held: false,
            });
        }
        if let Some(m) = &mut self.morphing {
            if !m.held {
                m.begin(params, host);
            }
            m.set(position, params, host);
        }
    }

    /// Ends the edit [`morph_to`](Self::morph_to) began, if there is one.
    pub fn morph_end(&mut self, params: &dyn Params, host: &dyn GuiHost) {
        if let Some(m) = self.morphing.as_mut().filter(|m| m.held) {
            m.end(params, host);
        }
    }

    fn capture(&self, params: &dyn Params, state: Option<&dyn PluginState>) -> Kept {
        Kept {
            values: params.list().iter().map(|p| p.normalized()).collect(),
            state: state.map(|s| s.save()),
            preset: self.current.map(|i| self.entries[i].key()),
            loaded: self.loaded.clone(),
        }
    }

    /// Every preset: factory ones first, each group sorted by category then name.
    pub fn entries(&self) -> &[PresetEntry] {
        &self.entries
    }

    /// The index of the loaded preset in [`entries`](Self::entries).
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// The loaded preset's name.
    pub fn current_name(&self) -> Option<&str> {
        self.current.map(|i| self.entries[i].preset.name.as_str())
    }

    /// Marks the preset `key` as loaded (by the DAW, say), with the parameters'
    /// values now as its unedited sound. Re-reads the user folder if it's a
    /// user preset this library hasn't seen. `None`, or a preset that isn't
    /// there, selects no preset. Returns whether it was found.
    pub fn select(&mut self, key: Option<&PresetKey>, params: &dyn Params) -> bool {
        let mut index = key.and_then(|k| k.find(&self.entries));
        if let (None, Some(k)) = (index, key) {
            if k.source == PresetSource::User {
                self.rescan();
                index = k.find(&self.entries);
            }
        }
        self.current = index;
        self.remember(params);
        index.is_some()
    }

    /// Whether any parameter changed since the current preset was loaded or saved.
    pub fn is_modified(&self, params: &dyn Params) -> bool {
        self.current.is_some()
            && (params.list().len() != self.loaded.len()
                || params
                    .list()
                    .iter()
                    .zip(&self.loaded)
                    .any(|(p, v)| (p.normalized() - v).abs() > 1e-6))
    }

    /// Loads preset `index` (see [`Preset::apply`]).
    pub fn load(
        &mut self,
        index: usize,
        params: &dyn Params,
        host: &dyn GuiHost,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        let entry = self.entries.get(index).ok_or(PresetError::NotFound)?;
        entry.preset.apply(params, host, state)?;
        self.current = Some(index);
        self.remember(params);
        Ok(())
    }

    /// Loads the next preset (`step` 1) or previous (`step` -1), wrapping around.
    pub fn step(
        &mut self,
        step: isize,
        params: &dyn Params,
        host: &dyn GuiHost,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        let all: Vec<usize> = (0..self.entries.len()).collect();
        self.step_in(&all, step, params, host, state)
    }

    /// The same, among the presets in `list` (what a [`search`](Self::search)
    /// found). Starts at its first or last if the loaded preset isn't there.
    pub fn step_in(
        &mut self,
        list: &[usize],
        step: isize,
        params: &dyn Params,
        host: &dyn GuiHost,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        if list.is_empty() {
            return Err(PresetError::NotFound);
        }
        let from = list
            .iter()
            .position(|&i| Some(i) == self.current)
            .map_or(if step > 0 { -1 } else { 0 }, |at| at as isize);
        let at = (from + step).rem_euclid(list.len() as isize) as usize;
        self.load(list[at], params, host, state)
    }

    /// Saves the current sound as a user preset called `name` (replacing a
    /// user preset of that name), and selects it. A preset it replaces keeps
    /// its tags, author and comment.
    pub fn save(
        &mut self,
        name: &str,
        category: &str,
        params: &dyn Params,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        self.save_tagged(name, category, None, params, state)
    }

    /// The same, with `tags` (`None` keeps those of the preset it replaces).
    pub fn save_tagged(
        &mut self,
        name: &str,
        category: &str,
        tags: Option<&[String]>,
        params: &dyn Params,
        state: Option<&dyn PluginState>,
    ) -> Result<(), PresetError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(PresetError::EmptyName);
        }
        let dir = self
            .dir
            .clone()
            .ok_or(PresetError::Io(std::io::Error::other(
                "no user preset folder",
            )))?;
        std::fs::create_dir_all(&dir)?;
        let mut preset = Preset::capture(name, params, state);
        preset.category = category.trim().to_string();
        let path = dir.join(format!("{}.{PRESET_EXTENSION}", file_name(name)));
        let replaced = std::fs::read_to_string(&path);
        if let Some(old) = replaced.ok().and_then(|text| Preset::parse(&text).ok()) {
            preset.author = old.author;
            preset.comment = old.comment;
            preset.tags = old.tags;
        }
        if let Some(tags) = tags {
            preset.tags = parse_tags(&tags.join(","));
        }
        write_whole(&path, &preset.to_text())?;
        self.current = None;
        self.rescan();
        self.current = self
            .entries
            .iter()
            .position(|e| e.path.as_deref() == Some(path.as_path()));
        self.remember(params);
        Ok(())
    }

    /// Deletes user preset `index` (moves on to no preset if it was loaded).
    pub fn delete(&mut self, index: usize) -> Result<(), PresetError> {
        let entry = self.entries.get(index).ok_or(PresetError::NotFound)?;
        let path = match (entry.source, &entry.path) {
            (PresetSource::User, Some(path)) => path.clone(),
            _ => return Err(PresetError::Factory),
        };
        if self.is_favourite(index) {
            self.set_favourite(index, false)?;
        }
        std::fs::remove_file(path)?;
        if self.current == Some(index) {
            self.current = None;
        }
        self.rescan();
        Ok(())
    }

    fn remember(&mut self, params: &dyn Params) {
        self.loaded = params.list().iter().map(|p| p.normalized()).collect();
    }
}

/// Writes then renames, so a crash never leaves half a file.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Each word once, sorted, whatever its capitals; not the empty one.
fn distinct<'a>(words: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut words: Vec<String> = words.filter(|w| !w.is_empty()).cloned().collect();
    words.sort_by_key(|w| w.to_lowercase());
    words.dedup_by(|a, b| same_word(a, b));
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DirectHost;
    use ichos_params::{FloatParam, FloatRange, IntParam, Param};
    use std::sync::Mutex;

    struct P {
        cutoff: FloatParam,
        voices: IntParam,
    }
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.cutoff, &self.voices]
        }
    }
    fn params() -> P {
        P {
            cutoff: FloatParam::new(
                "cutoff",
                "Cutoff",
                1000.0,
                FloatRange::Linear {
                    min: 20.0,
                    max: 20_000.0,
                },
            ),
            voices: IntParam::new("voices", "Voices", 8, 1..=16),
        }
    }

    #[derive(Default)]
    struct Extra(Mutex<Vec<u8>>);
    impl PluginState for Extra {
        fn save(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone()
        }
        fn load(&self, data: &[u8]) -> bool {
            *self.0.lock().unwrap() = data.to_vec();
            true
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ichos-presets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn base64_round_trips() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"Hello"), "SGVsbG8=");
        assert!(base64_decode("SGV").is_none());
        assert!(base64_decode("S$Vs").is_none());
    }

    #[test]
    fn presets_round_trip_through_text() {
        let p = params();
        p.cutoff.set_plain(440.0);
        let extra = Extra(Mutex::new(vec![0, 1, 2, 255]));
        let mut preset = Preset::capture("Warm = Pad", &p, Some(&extra));
        preset.category = "Pads".into();
        preset.comment = "two\nlines \\ slash".into();
        preset.tags = parse_tags("dark, Slow pad,, DARK ,");
        assert_eq!(preset.tags, ["dark", "Slow pad"]);
        let back = Preset::parse(&preset.to_text()).unwrap();
        assert_eq!(back, preset);
        assert!(matches!(
            Preset::parse("ichos-state 1\ncutoff = 1"),
            Err(PresetError::UnknownFormat)
        ));
        assert!(matches!(
            Preset::parse("ichos-preset 1\nname = x\nichos-state 1\ncutoff = loud"),
            Err(PresetError::Params(_))
        ));
    }

    #[test]
    fn applying_sets_mentioned_values_and_defaults_the_rest() {
        let p = params();
        p.voices.set_plain(3.0);
        let extra = Extra::default();
        let preset = Preset::parse("ichos-preset 1\nname = Bright\nstate = AQI=\nichos-state 1\ncutoff = 5000\nremoved = 1\n").unwrap();
        preset.apply(&p, &DirectHost, Some(&extra)).unwrap();
        assert_eq!(p.cutoff.value(), 5000.0);
        assert_eq!(
            p.voices.value(),
            8,
            "not in the preset: back to its default"
        );
        assert_eq!(*extra.0.lock().unwrap(), vec![1, 2]);
    }

    #[test]
    fn library_saves_loads_steps_and_deletes() {
        let dir = temp_dir("lib");
        let p = params();
        let factory = vec![
            Preset::parse("ichos-preset 1\nname = Init\nichos-state 1\n").unwrap(),
            Preset::parse(
                "ichos-preset 1\nname = Bright\ncategory = Leads\nichos-state 1\ncutoff = 9000\n",
            )
            .unwrap(),
        ];
        let mut lib = PresetLibrary::with_dir(Some(dir.clone()), factory);
        assert_eq!(lib.entries().len(), 2);
        // sorted by category: "" (Init) before "leads" (Bright)
        assert_eq!(lib.entries()[0].preset.name, "Init");

        lib.load(1, &p, &DirectHost, None).unwrap();
        assert_eq!(p.cutoff.value(), 9000.0);
        assert!(!lib.is_modified(&p));
        p.cutoff.set_plain(700.0);
        assert!(lib.is_modified(&p));

        lib.save("My: Sound", "Bass", &p, None).unwrap();
        assert_eq!(lib.current_name(), Some("My: Sound"));
        assert!(!lib.is_modified(&p));
        assert!(dir.join("My_ Sound.ichospreset").exists());
        assert_eq!(lib.entries().len(), 3);
        assert_eq!(
            lib.entries()[lib.current().unwrap()].source,
            PresetSource::User
        );
        // saving the same name replaces it
        lib.save("My: Sound", "Bass", &p, None).unwrap();
        assert_eq!(lib.entries().len(), 3);

        // a fresh library finds it on disk
        let mut other = PresetLibrary::with_dir(Some(dir.clone()), Vec::new());
        assert_eq!(other.entries().len(), 1);
        p.cutoff.set_plain(20.0);
        other.load(0, &p, &DirectHost, None).unwrap();
        assert!((p.cutoff.value() - 700.0).abs() < 1e-3);

        // stepping wraps around
        lib.load(0, &p, &DirectHost, None).unwrap();
        lib.step(-1, &p, &DirectHost, None).unwrap();
        assert_eq!(lib.current(), Some(2));
        lib.step(1, &p, &DirectHost, None).unwrap();
        assert_eq!(lib.current(), Some(0));

        assert!(matches!(lib.delete(0), Err(PresetError::Factory)));
        lib.delete(2).unwrap();
        assert_eq!(lib.entries().len(), 2);
        assert!(matches!(
            lib.save("  ", "", &p, None),
            Err(PresetError::EmptyName)
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn factory(presets: &[(&str, &str, &str, u32)]) -> Vec<Preset> {
        let preset = |&(name, category, tags, cutoff): &(_, _, _, u32)| {
            Preset::parse(&format!(
                "ichos-preset 1\nname = {name}\ncategory = {category}\ntags = {tags}\n\
                 ichos-state 1\ncutoff = {cutoff}\n"
            ))
        };
        presets.iter().map(|p| preset(p).unwrap()).collect()
    }

    #[test]
    fn searching_by_words_category_tags_and_favourites() {
        let dir = temp_dir("search");
        let presets = factory(&[
            ("Night Bass", "Bass", "dark, mono", 100),
            ("Rubber", "Bass", "bright", 200),
            ("Night Sky", "Pads", "Dark, slow", 300),
        ]);
        let mut lib = PresetLibrary::with_dir(Some(dir.clone()), presets.clone());
        let found = |lib: &PresetLibrary, filter: &PresetFilter| -> Vec<String> {
            let name = |i: usize| lib.entries()[i].preset.name.clone();
            lib.search(filter).into_iter().map(name).collect()
        };
        let mut filter = PresetFilter::default();
        assert!(filter.is_empty());
        assert_eq!(found(&lib, &filter).len(), 3);
        filter.text = " night  DARK ".into();
        assert_eq!(found(&lib, &filter), ["Night Bass", "Night Sky"]);
        filter.category = Some("pads".into());
        assert_eq!(found(&lib, &filter), ["Night Sky"]);
        let mut filter = PresetFilter::default();
        filter.toggle_tag("dark");
        filter.toggle_tag("mono");
        assert_eq!(found(&lib, &filter), ["Night Bass"]);
        filter.toggle_tag("Mono");
        assert_eq!(found(&lib, &filter).len(), 2);
        assert_eq!(lib.categories(), ["Bass", "Pads"]);
        assert_eq!(lib.tags(), ["bright", "dark", "mono", "slow"]);

        // the arrows stay among what was found
        let p = params();
        let list = lib.search(&filter);
        for want in ["Night Bass", "Night Sky", "Night Bass"] {
            lib.step_in(&list, 1, &p, &DirectHost, None).unwrap();
            assert_eq!(lib.current_name(), Some(want));
        }
        assert!(lib.step_in(&[], 1, &p, &DirectHost, None).is_err());

        // favourites are kept on disk, and both instances' count
        let mut other = PresetLibrary::with_dir(Some(dir.clone()), presets.clone());
        lib.set_favourite(1, true).unwrap();
        other.set_favourite(2, true).unwrap();
        lib.rescan();
        let favourites = PresetFilter {
            favourites: true,
            ..PresetFilter::default()
        };
        assert_eq!(found(&lib, &favourites), ["Rubber", "Night Sky"]);
        lib.set_favourite(1, false).unwrap();
        other.rescan();
        assert_eq!(found(&other, &favourites), ["Night Sky"]);

        // a user preset keeps its tags when it's saved again, unless told
        let tags = ["warm".to_string()];
        lib.save_tagged("Mine", "", Some(&tags), &p, None).unwrap();
        lib.save("Mine", "Bass", &p, None).unwrap();
        let mine = lib.current().unwrap();
        assert_eq!(lib.entries()[mine].preset.tags, tags);
        lib.set_favourite(mine, true).unwrap();
        lib.delete(mine).unwrap();
        lib.save_tagged("Mine", "", Some(&[]), &p, None).unwrap();
        let mine = lib.current().unwrap();
        assert!(lib.entries()[mine].preset.tags.is_empty());
        assert!(!lib.is_favourite(mine), "a new preset of that name isn't");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn comparing_two_sounds() {
        let p = params();
        let extra = Extra(Mutex::new(vec![1]));
        let presets = factory(&[("Low", "", "", 100), ("High", "", "", 9000)]);
        let mut lib = PresetLibrary::with_dir(None, presets);
        let high = 0;
        lib.load(high, &p, &DirectHost, None).unwrap();
        lib.compare_switch(&p, &DirectHost, Some(&extra)).unwrap();
        assert_eq!(lib.compare_slot(), CompareSlot::B);
        assert_eq!(p.cutoff.value(), 9000.0, "B starts as a copy of A");
        assert_eq!(lib.current_name(), Some("High"));

        lib.load(1, &p, &DirectHost, None).unwrap();
        p.voices.set_plain(2.0);
        *extra.0.lock().unwrap() = vec![2];
        lib.compare_switch(&p, &DirectHost, Some(&extra)).unwrap();
        assert_eq!(lib.compare_slot(), CompareSlot::A);
        assert_eq!((p.cutoff.value(), p.voices.value()), (9000.0, 8));
        assert_eq!(lib.current_name(), Some("High"));
        assert!(!lib.is_modified(&p));
        assert_eq!(*extra.0.lock().unwrap(), [1]);

        lib.compare_switch(&p, &DirectHost, Some(&extra)).unwrap();
        assert_eq!((p.cutoff.value(), p.voices.value()), (100.0, 2));
        assert_eq!(lib.current_name(), Some("Low"));
        assert!(lib.is_modified(&p), "with the edit made to it");
        assert_eq!(*extra.0.lock().unwrap(), [2]);

        // copy B over A: both the same
        lib.compare_copy(&p, Some(&extra));
        lib.compare_switch(&p, &DirectHost, Some(&extra)).unwrap();
        assert_eq!((p.cutoff.value(), p.voices.value()), (100.0, 2));
    }

    #[test]
    fn morphing_between_a_and_b() {
        let p = params();
        let host = crate::UndoHost::new(
            std::sync::Arc::new(DirectHost),
            std::sync::Arc::new(crate::UndoHistory::new()),
        );
        let mut lib = PresetLibrary::with_dir(None, Vec::new());
        p.cutoff.set_plain(20.0);
        assert_eq!(lib.morph_position(&p), None);
        lib.morph_to(0.5, &p, &host);
        assert_eq!(p.cutoff.value(), 20.0, "there's no B yet");

        lib.compare_switch(&p, &host, None).unwrap();
        p.cutoff.set_plain(20_000.0);
        p.voices.set_plain(16.0);
        assert_eq!(lib.morph_position(&p), Some(1.0));
        for t in [0.9, 0.4, 0.25] {
            lib.morph_to(t, &p, &host);
            assert_eq!(lib.morph_position(&p), Some(t));
        }
        lib.morph_end(&p, &host);
        assert!((p.cutoff.value() - 5015.0).abs() < 1.0);
        assert_eq!(p.voices.value(), 8, "a choice changes over halfway");
        // picked up again, it goes on between the same two
        lib.morph_to(0.5, &p, &host);
        lib.morph_end(&p, &host);
        assert!((p.cutoff.value() - 10_010.0).abs() < 1.0);
        // each move is one step
        assert_eq!(host.undo(&p).as_deref(), Some("Morph"));
        assert!((p.cutoff.value() - 5015.0).abs() < 1.0);
        assert_eq!(host.undo(&p).as_deref(), Some("Morph"));
        assert_eq!((p.cutoff.value(), p.voices.value()), (20_000.0, 16));

        // A wasn't touched, and B keeps where the morph left it
        lib.morph_to(0.5, &p, &host);
        lib.compare_switch(&p, &host, None).unwrap();
        assert_eq!(p.cutoff.value(), 20.0);
        lib.compare_switch(&p, &host, None).unwrap();
        assert!((p.cutoff.value() - 10_010.0).abs() < 1.0);
    }

    #[test]
    fn a_library_follows_presets_loaded_elsewhere() {
        let dir = temp_dir("sync");
        let p = params();
        let factory = vec![Preset::parse("ichos-preset 1\nname = Init\nichos-state 1\n").unwrap()];
        let mut lib = PresetLibrary::with_dir(Some(dir.clone()), factory);
        let sync = PresetSync::new();
        let mut seen = 0;
        assert_eq!(sync.changed_since(&mut seen), None);

        // the DAW loads the factory preset, then the sound is edited
        sync.set_current(Some(lib.entries()[0].key()));
        let key = sync.changed_since(&mut seen).unwrap();
        assert!(lib.select(key.as_ref(), &p));
        assert_eq!(lib.current_name(), Some("Init"));
        assert_eq!(sync.changed_since(&mut seen), None, "seen");
        p.cutoff.set_plain(300.0);
        assert!(lib.is_modified(&p));

        // another instance saves a user preset; the DAW loads it: found after a rescan
        let mut other = PresetLibrary::with_dir(Some(dir.clone()), Vec::new());
        other.save("Dark", "", &p, None).unwrap();
        let saved = other.entries()[0].key();
        assert_eq!(saved.source, PresetSource::User);
        assert!(lib.select(Some(&saved), &p));
        assert_eq!(lib.current_name(), Some("Dark"));
        assert!(!lib.is_modified(&p));

        // unknown or none: no preset
        let gone = PresetKey {
            source: PresetSource::Factory,
            name: "Gone".into(),
            path: None,
        };
        assert!(!lib.select(Some(&gone), &p));
        assert_eq!(lib.current(), None);

        assert!(!sync.take_list_changed());
        sync.mark_list_changed();
        assert!(sync.take_list_changed());
        assert!(!sync.take_list_changed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preset_folders_follow_platform_conventions() {
        let info = PluginInfo {
            name: "Synth/X",
            vendor: "Acme",
            ..PluginInfo::instrument()
        };
        let dir = user_preset_dir(&info).unwrap();
        let s = dir.to_string_lossy();
        assert!(s.contains("Acme") && s.contains("Synth_X"), "{s}");
        if cfg!(target_os = "macos") {
            assert!(s.contains("Library/Audio/Presets"));
        }
    }
}
