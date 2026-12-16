/// User interface.
pub mod new_tui;

/// Utils
pub mod misc;

/// CLI arguments
pub mod args;

/// Event, keybind, and commands
pub mod handler;

/// App
pub mod new_app;

pub mod sql;

pub mod parsers;

pub mod iters;

pub mod net;

pub mod collections;

pub mod readers;

pub mod writers;

pub mod ctl;

pub type AppResult<T> = anyhow::Result<T>;
