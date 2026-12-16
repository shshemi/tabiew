/// User interface.
pub mod tui;

/// Utils
pub mod misc;

/// CLI arguments
pub mod args;

/// Event, keybind, and commands
pub mod handler;

/// App
pub mod app;

pub mod sql;

pub mod iters;

pub mod net;

pub mod collections;

pub mod ctl;

pub type AppResult<T> = anyhow::Result<T>;
