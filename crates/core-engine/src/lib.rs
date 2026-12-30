//! UI-independent engine behind apex-launch.
//!
//! Nothing in this crate opens a window or draws. It turns text into typed
//! results; the UI crate decides how to show them, asks before anything
//! destructive, and calls `toolbox::Task::execute` or starts programs.

pub mod actions;
pub mod browse;
pub mod config;
pub mod convert;
pub mod desk;
#[cfg(feature = "tool-download")]
pub mod download;
pub mod filters;
pub mod folder;
#[cfg(any(feature = "tool-dupes", feature = "tool-download"))]
mod hash;
pub mod index;
pub mod keyboard;
pub mod math;
pub mod os;
#[cfg(feature = "tool-phone")]
pub mod phone;
pub mod rank;
#[cfg(feature = "tool-phone")]
pub mod remote;
pub mod router;
pub mod snippets;
#[cfg(feature = "tool-net-live")]
pub mod speed;
pub mod store;
pub mod toolbox;
pub mod tools;
pub mod windows;
