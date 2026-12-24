use std::sync::Arc;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::error::{Error, Result};

/// Bytes of a file sent so far. `total` is 0 until the transfer starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub sent: u64,
    pub total: u64,
}

impl Progress {
    pub fn percent(&self) -> u8 {
        if self.total == 0 { 0 } else { (self.sent.min(self.total) as u128 * 100 / self.total as u128) as u8 }
    }
}

/// Progress and cancellation of one upload. Clones refer to the same transfer.
#[derive(Debug, Clone)]
pub struct Transfer {
    progress: Arc<watch::Sender<Progress>>,
    cancel: CancellationToken,
}

impl Default for Transfer {
    fn default() -> Self {
        Self { progress: Arc::new(watch::Sender::new(Progress::default())), cancel: CancellationToken::new() }
    }
}

impl Transfer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Only the latest value is kept, so a slow reader costs nothing.
    pub fn progress(&self) -> watch::Receiver<Progress> {
        self.progress.subscribe()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub(crate) fn begin(&self, total: u64) {
        self.progress.send_replace(Progress { sent: 0, total });
    }

    pub(crate) fn sent(&self) -> u64 {
        self.progress.borrow().sent
    }

    pub(crate) fn rewind(&self, sent: u64) {
        self.progress.send_modify(|progress| progress.sent = sent);
    }

    pub(crate) fn advance(&self, bytes: u64) {
        self.progress.send_modify(|progress| progress.sent += bytes);
    }

    /// Runs `work` until it ends or the transfer is cancelled.
    pub(crate) async fn guard<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Error::Cancelled),
            outcome = work => outcome,
        }
    }
}
