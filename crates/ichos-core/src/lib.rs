//! Core types shared by every part of Ichos.
//!
//! A developer implements [`Plugin`] once. Wrappers (standalone app today;
//! CLAP, VST3, AU and LV2 next) turn that one implementation into each target.
//!
//! # Real-time rules
//!
//! [`Plugin::process`] runs on the audio thread. Inside it, never allocate,
//! lock a mutex, do file or network I/O, or wait on another thread. Do those
//! in [`Plugin::prepare`] or on another thread, and pass data in through
//! atomics or lock-free queues such as [`event_queue`]. To load files (or
//! build anything slow) for the audio thread, use a [`loader()`].

pub mod audio_thread;
mod buffer;
mod control_pages;
pub mod cpu;
pub mod crash;
mod editor;
mod event;
pub mod layout;
pub mod loader;
pub mod midi_map;
pub mod modulation;
mod modulators;
pub mod mpe;
pub mod mts;
mod note_names;
mod offline;
pub mod oversampling;
mod param_marks;
mod plugin;
pub mod preset;
pub mod tempo;
mod transport;
pub mod tuning;
pub mod ump;
pub mod undo;
mod vary;
pub mod voices;
#[doc(hidden)]
pub mod wrapper;

pub use buffer::{Buffer, MAX_CHANNELS, OwnedBuffer, Sample, convert};
pub use control_pages::ControlPage;
pub use cpu::{LoadStats, ProcessLoad, Profile};
pub use crash::{crash_report_dir, crash_reports};
pub use editor::{
    DirectHost, Editor, EditorError, EditorWindow, GuiHost, ParamEdit, ParentWindow, QueuedHost,
    clamp_editor_size, fit_editor_size,
};
pub use event::{
    Event, EventKind, EventOutput, EventReceiver, EventSender, NoteExpression, event_queue,
};
pub use layout::{ChannelLayout, Speaker};
pub use loader::{LoadReceiver, LoadStatus, Loader, loader};
pub use midi_map::{CcMapping, MidiMap};
pub use modulation::{ModMatrix, ModRoute, ModSource, ModSources};
pub use mpe::{MpeMode, MpeReader};
pub use note_names::{NoteName, NoteNames};
pub use offline::{OfflineRender, Rendered, render, render_offline};
pub use oversampling::Oversampling;
pub use param_marks::{Automation, HardwareLink, ParamMark, ParamMarks};
pub use plugin::{
    BYPASS_ID, Plugin, PluginInfo, PluginKind, PluginState, ProcessConfig, ProcessContext,
    ProcessStatus, Tail,
};
pub use preset::{
    CompareSlot, Preset, PresetError, PresetFilter, PresetKey, PresetLibrary, PresetSync,
    user_config_dir,
};
pub use transport::Transport;
pub use tuning::{KeyboardMap, Scale, Tuning, TuningError};
pub use undo::{UndoHistory, UndoHost};
pub use vary::{Morph, Randomize, randomize};
