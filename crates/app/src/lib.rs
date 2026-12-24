//! The rslicer desktop application.
//!
//! - [`engine`]: what the interface needs from a slicing engine, and a mock of it.
//! - [`state`]: the document, undo, selection, preferences; no egui, no GPU.
//! - [`jobs`]: background work.
//! - [`printers`]: printers on the network, simulated for now.
//! - [`view`]: the interface. [`app`] puts it in a window.

pub mod app;
pub mod engine;
pub mod jobs;
#[cfg(target_os = "macos")]
mod mac;
pub mod printers;
pub mod state;
pub mod view;
