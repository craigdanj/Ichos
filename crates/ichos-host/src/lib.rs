//! Load and run third-party CLAP, VST3 and LV2 plugins, and Audio Units on
//! macOS.
//!
//! ```no_run
//! use ichos_host::{scan, load};
//!
//! for found in scan() {
//!     println!("{} ({:?}) by {}", found.name, found.format, found.vendor);
//! }
//! let found = scan().into_iter().next().expect("no plugins installed");
//! let mut plugin = load(&found).expect("load");
//! plugin.activate(48_000.0, 512).expect("activate");
//! ```
//!
//! # Threads
//!
//! A [`HostedPlugin`] is `Send` but not `Sync`. Call [`HostedPlugin::process`]
//! from one audio thread and everything else from the main thread, never at
//! the same time (wrap it the way your engine shares state, for example by
//! handing it to the audio thread while active). Editors must be opened and
//! closed on the main thread, and [`HostedPlugin::idle`] called there
//! regularly (about 30 times a second) while one is open.
//!
//! [`load`] runs plugins in this process: a crashing plugin crashes the
//! host. [`sandbox`] runs each in a helper process instead, so one that
//! crashes or hangs only goes silent. Scan with [`IsolatedScan`], and
//! plugins that crash or hang while loading are found in helper processes
//! and reported, before the host ever loads them.

#![allow(unsafe_code)] // Loading and calling plugin libraries.

#[cfg(target_os = "macos")]
mod au;
mod clap;
pub mod graph;
mod lv2;
pub mod sandbox;
mod scan;
mod vst3;

#[cfg(target_os = "macos")]
pub use au::audio_units;
pub use scan::{
    IsolatedScan, ScanFailure, ScanReport, plugin_files, scan, scan_helper_main, scan_paths,
    standard_paths,
};

use ichos_core::{EditorError, Event, ParentWindow, Transport};
use std::path::PathBuf;

/// Plugin formats the host can load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PluginFormat {
    Clap,
    Vst3,
    Lv2,
    /// An Audio Unit (macOS): found with `audio_units`, not on disk.
    Au,
}

/// A plugin found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDescription {
    pub format: PluginFormat,
    /// The `.clap` file, or the `.vst3` or `.lv2` bundle. Empty for Audio
    /// Units, which the system keeps track of.
    pub path: PathBuf,
    /// The CLAP ID, the VST3 class ID as 32 hex digits, the LV2 URI, or the
    /// Audio Unit's type, subtype and manufacturer codes (`aufx:dely:appl`).
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub instrument: bool,
}

/// One of a hosted plugin's parameters, with values normalized to `0.0..=1.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct HostParam {
    pub id: u32,
    pub name: String,
    pub default: f64,
    /// `0` for continuous parameters.
    pub steps: u32,
    pub automatable: bool,
    pub bypass: bool,
}

/// A parameter change the plugin made itself (usually from its editor).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamChange {
    Begin(u32),
    Set(u32, f64),
    End(u32),
}

/// Something went wrong loading or talking to a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostError(pub String);

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HostError {}

pub(crate) fn err(message: impl Into<String>) -> HostError {
    HostError(message.into())
}

/// Audio for one [`HostedPlugin::process`] call. Channel slices must all have
/// `frames` samples.
#[derive(Debug)]
pub struct ProcessBuffers<'a, 'b> {
    pub frames: usize,
    pub inputs: &'a [&'b [f32]],
    pub sidechain: &'a [&'b [f32]],
    pub outputs: &'a mut [&'b mut [f32]],
}

/// A loaded plugin instance, whatever its format.
pub trait HostedPlugin: Send {
    fn description(&self) -> &PluginDescription;
    /// `(main inputs, sidechain inputs, main outputs)` channel counts.
    fn channels(&self) -> (usize, usize, usize);
    fn params(&self) -> Vec<HostParam>;
    /// Normalized value.
    fn param(&self, id: u32) -> Option<f64>;
    /// Sets a normalized value. Takes effect at the next process call (or
    /// immediately, for plugins that apply it on the main thread).
    fn set_param(&mut self, id: u32, value: f64);
    fn param_text(&self, id: u32, value: f64) -> Option<String>;

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError>;
    fn deactivate(&mut self);
    fn latency(&self) -> u32;

    /// Processes one block. Events are timed within the block and must be in
    /// time order. Doesn't allocate for CLAP plugins.
    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError>;
    /// Events the plugin sent during the last [`HostedPlugin::process`].
    fn output_events(&self) -> &[Event];
    /// Parameter changes the plugin made since the last call (for automation
    /// recording and keeping your UI in sync).
    fn take_param_changes(&mut self) -> Vec<ParamChange>;

    fn save_state(&mut self) -> Result<Vec<u8>, HostError>;
    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError>;

    fn has_editor(&self) -> bool;
    /// Opens the editor inside `parent`. Returns its size in pixels.
    fn open_editor(&mut self, parent: ParentWindow) -> Result<(u32, u32), EditorError>;
    fn close_editor(&mut self);
    /// Whether the open editor can be resized.
    fn can_resize_editor(&self) -> bool;
    /// Resizes the open editor, letting the plugin adjust the size first.
    /// Returns the size it took, or `None` if it can't be resized (size the
    /// window to what [`HostedPlugin::open_editor`] returned instead).
    fn resize_editor(&mut self, width: u32, height: u32) -> Option<(u32, u32)>;
    /// Main-thread housekeeping (editor timers, deferred callbacks).
    fn idle(&mut self);
}

/// Loads a plugin found by [`scan`].
pub fn load(description: &PluginDescription) -> Result<Box<dyn HostedPlugin>, HostError> {
    match description.format {
        PluginFormat::Clap => clap::load(description).map(|p| Box::new(p) as Box<dyn HostedPlugin>),
        PluginFormat::Vst3 => vst3::load(description).map(|p| Box::new(p) as Box<dyn HostedPlugin>),
        PluginFormat::Lv2 => lv2::load(description).map(|p| Box::new(p) as Box<dyn HostedPlugin>),
        #[cfg(target_os = "macos")]
        PluginFormat::Au => au::load(description).map(|p| Box::new(p) as Box<dyn HostedPlugin>),
        #[cfg(not(target_os = "macos"))]
        PluginFormat::Au => Err(err("Audio Units only run on macOS")),
    }
}

/// Reads what's inside one `.clap` file or `.vst3` or `.lv2` bundle without
/// instantiating it. (LV2 bundles are read from their Turtle files alone.)
pub fn describe(path: impl Into<PathBuf>) -> Result<Vec<PluginDescription>, HostError> {
    let path = path.into();
    match path.extension().and_then(|e| e.to_str()) {
        Some("clap") => clap::describe(&path),
        Some("vst3") => vst3::describe(&path),
        Some("lv2") => lv2::describe(&path),
        _ => Err(err(format!(
            "{}: not a .clap, .vst3 or .lv2",
            path.display()
        ))),
    }
}
