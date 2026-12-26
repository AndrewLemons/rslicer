//! The border to OrcaSlicer and Bambu Studio. Everything else only knows the presets of `rslicer-presets`.
//!
//! - [`import`] turns their presets, bundles and whole installations into presets for the user's own library.
//! - [`open`] finds the presets of projects that they, or older versions of this program, wrote. [`open::load_files`] does
//!   that for preset files.
//! - [`describe`] says what they want to know about the presets of a project, so that they open it as we do.
//! - [`interop`] knows what they call the presets of the official library.
//! - [`bambu`] has the codes by which printers of Bambu Lab know filaments and themselves.
//!
//! With the feature `convert` there is also what made the official library: `profiles`, the vendor profiles of OrcaSlicer, and
//! `convert`, which turns them into the library and proves that it says the same.

pub mod bambu;
mod conf;
#[cfg(feature = "convert")]
pub mod convert;
pub mod describe;
pub mod import;
mod inherit;
pub mod interop;
mod kind;
mod make;
mod names;
pub mod open;
#[cfg(feature = "convert")]
pub mod profiles;
mod sheet;
mod vendor;

pub use kind::Kind;
