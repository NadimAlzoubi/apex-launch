//! UI-independent engine behind apex-launch.
//!
//! Nothing in this crate opens a window, draws, or executes a command. It turns
//! text into typed results; the UI crate decides how to show and run them.

pub mod actions;
pub mod browse;
pub mod config;
pub mod convert;
pub mod filters;
pub mod index;
pub mod keyboard;
pub mod math;
pub mod rank;
pub mod router;
pub mod store;
pub mod tools;
