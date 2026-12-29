//! UI-independent engine behind apex-launch.
//!
//! Nothing in this crate opens a window or draws. It turns text into typed
//! results; the UI crate decides how to show them, asks before anything
//! destructive, and calls `toolbox::Task::execute` or starts programs.

pub mod actions;
pub mod browse;
pub mod config;
pub mod convert;
pub mod filters;
pub mod folder;
pub mod index;
pub mod keyboard;
pub mod math;
pub mod os;
pub mod rank;
pub mod router;
pub mod snippets;
pub mod store;
pub mod toolbox;
pub mod tools;
