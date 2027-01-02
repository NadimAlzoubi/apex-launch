//! UI-independent engine behind RustyDash.
//!
//! Nothing in this crate opens a window or draws. It turns text into typed
//! results; the UI crate decides how to show them, asks before anything
//! destructive, and calls `toolbox::Task::execute` or starts programs.

pub mod actions;
pub mod before;
pub mod browse;
pub mod config;
pub mod convert;
pub mod desk;
#[cfg(feature = "tool-download")]
pub mod download;
pub mod filters;
pub mod folder;
#[cfg(any(feature = "tool-dupes", feature = "tool-download", feature = "tool-phone"))]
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
mod seal;
pub mod snippets;
#[cfg(feature = "tool-net-live")]
pub mod speed;
pub mod sqlite;
pub mod store;
pub mod toolbox;
pub mod tools;
#[cfg(feature = "tool-download")]
pub mod update;
pub mod windows;
