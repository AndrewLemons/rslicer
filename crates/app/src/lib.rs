//! The rslicer desktop application.
//!
//! - [`engine`]: what the interface needs from the crates that slice and read files.
//! - [`state`]: the document, undo, selection, preferences; no egui, no GPU.
//! - [`jobs`]: background work.
//! - [`printers`]: the user's printers on the network.
//! - [`view`]: the interface. [`app`] puts it in a window.

pub mod app;
pub mod engine;
pub mod jobs;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod printers;
pub mod state;
pub mod view;
