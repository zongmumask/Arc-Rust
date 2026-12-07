//! Lightweight leveled logging for the Arc PDF app.
//!
//! Mirrors ArcPDFKit's `Logger.swift`: debug/info/warn are compiled out in
//! release builds and carry file:line automatically; error is always emitted.
//! Debug builds echo to stdout and append to `.codebuddy/render-debug.log` so
//! the log can be inspected from outside the IDE. Release builds never write
//! that file and only emit errors to stderr.

mod logger;

pub use log::{debug, error, info, warn};
pub use logger::init;
