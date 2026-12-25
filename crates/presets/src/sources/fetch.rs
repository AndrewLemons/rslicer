//! Getting files from the web.

use url::Url;

/// Gets files over HTTPS. `Https` does it, with the feature `https`; tests and other programs can bring their own.
pub trait Fetch {
    /// Returns the whole file, or an error if it has more than `limit` bytes.
    ///
    /// It never goes on without encryption, whatever the server says.
    fn get(&self, address: &Url, limit: u64) -> Result<Vec<u8>, FetchError>;
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("there is nothing at {0}")]
    NotFound(Url),
    #[error("{host} answered with an error ({status})")]
    Status { host: String, status: u16 },
    #[error("{address} is larger than the {} MB that are allowed", limit >> 20)]
    TooLarge { address: Url, limit: u64 },
    #[error("{0} sends us on to an address without encryption or with a password")]
    Insecure(String),
    #[error("{0} sends us from one address to the next without an end")]
    TooManyRedirects(String),
    #[error("{0} took too long to answer")]
    Timeout(String),
    #[error("cannot reach {host}: {reason}")]
    Failed { host: String, reason: String },
}

/// Fetches nothing, for programs that must not go online.
#[derive(Clone, Copy, Debug, Default)]
pub struct Offline;

impl Fetch for Offline {
    fn get(&self, address: &Url, _: u64) -> Result<Vec<u8>, FetchError> {
        let host = address.host_str().unwrap_or_default().into();
        Err(FetchError::Failed { host, reason: "this program works offline".into() })
    }
}
