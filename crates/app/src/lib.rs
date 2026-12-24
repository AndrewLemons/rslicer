//! The rslicer desktop application.
//!
//! - [`engine`]: what the interface needs from a slicing engine, and a mock of it.
//! - [`state`]: the document, undo, selection, preferences; no egui, no GPU.
//! - [`jobs`]: background work.

pub mod engine;
pub mod jobs;
pub mod state;
