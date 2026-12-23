//! The Ichos rack: chains of CLAP, VST3, LV2 and AU plugins played live,
//! built on `ichos-host`'s graphs and sandboxing. The `ichos-rack` program
//! is its window; this library is the engine and the chain, usable on
//! their own.

pub mod engine;
pub mod rack;
pub mod setup;
pub mod slot;

pub use engine::{Core, Engine, Stats, device_names};
pub use rack::{Rack, Slot};
pub use setup::{LoadReport, SavedSlot, Setup};
