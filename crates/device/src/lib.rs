//! Direct connections to printers: discovery, upload, control, live status and cameras.
//!
//! Start with [`PrinterConfig`] and [`open`], which give a [`Printer`]. [`Printer::capabilities`] tells what to offer.
//! [`Fleet`] watches many printers at once and [`UploadQueue`] sends files in the background. All of it runs on the
//! caller's tokio runtime.

mod bambu;
mod camera;
pub mod discovery;
mod error;
mod fleet;
mod hosts;
mod http;
pub mod login;
#[cfg(test)]
mod mock;
mod moonraker;
mod net;
mod plate;
mod printer;
mod queue;
mod rtsp;
mod safety;
mod secret;
mod simulated;
mod status;
mod tls;
mod transfer;
mod ws;

pub use camera::{CameraFrame, CameraStream};
pub use error::{Error, Result};
pub use fleet::{Fleet, Monitor};
pub use printer::*;
pub use queue::{JobId, JobState, QueuedJob, UploadQueue};
pub use secret::{Credentials, MemorySecretStore, Secret, SecretKind, SecretStore, SystemSecretStore};
pub use simulated::Simulated;
pub use status::{
    Activity, Fan, FanSpeed, Fault, FilamentSlot, FilamentUnit, Heater, Job, Link, Nozzle, NozzleMaterial,
    PrintId, PrinterStatus, Severity, SlotId, StatusSink, UnitKind,
};
pub use tls::{CertificateInfo, Fingerprint, Trust};
pub use transfer::{Progress, Transfer};

pub(crate) const USER_AGENT: &str = concat!("rslicer/", env!("CARGO_PKG_VERSION"));

/// Locks a mutex whose data stays valid even if another holder panicked.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
