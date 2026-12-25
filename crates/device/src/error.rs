use std::time::Duration;

use crate::status::{Activity, turns_text};
use crate::tls::CertificateInfo;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong while talking to a printer.
///
/// The variants are the cases an interface has to treat differently; anything else is carried as text the
/// user can act on. No variant ever holds a credential.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the printer connection is not set up correctly: {0}")]
    InvalidConfig(String),
    #[error("could not read or write a local file: {0}")]
    File(#[source] std::io::Error),
    #[error("the address {0} could not be found")]
    Unresolved(String),
    #[error("could not connect to {host}: {detail}")]
    Connection { host: String, detail: String },
    #[error("the connection was closed by the printer: {0}")]
    Disconnected(String),
    #[error("no answer from the printer within {} s", .0.as_secs())]
    Timeout(Duration),
    #[error("secure connection failed: {0}")]
    Tls(String),
    /// First contact with a device whose certificate no authority vouches for. Show the fingerprint, and on
    /// acceptance add it to [`crate::Trust::pins`].
    #[error("{} uses a certificate that is not trusted yet (SHA-256 {})", .0.host, .0.fingerprint)]
    UntrustedCertificate(Box<CertificateInfo>),
    /// The device is pinned, but presented a different certificate.
    #[error("the certificate of {} changed (now SHA-256 {}); this can mean someone is intercepting the connection",
        .0.host, .0.fingerprint)]
    CertificateChanged(Box<CertificateInfo>),
    #[error("the printer refused the credentials: {0}")]
    Unauthorized(String),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("the printer sent an answer that could not be understood: {0}")]
    Malformed(String),
    #[error("the answer is larger than the {limit} bytes allowed")]
    TooLarge { limit: usize },
    #[error("this is not {expected}, but {found}")]
    WrongDevice { expected: &'static str, found: String },
    #[error("the printer reported an error: {0}")]
    Rejected(String),
    #[error("the printer is busy: {0}")]
    Busy(String),
    /// The command would do damage in this state; see [`crate::Command::check`].
    #[error("{what} is not possible while {}", describe(*.activity))]
    NotNow { what: &'static str, activity: Activity },
    /// The print that a command was meant for is over.
    #[error("the printer is no longer working on that print{}", .running.as_ref().map(|name| format!(", but on {name}")).unwrap_or_default())]
    OtherPrint { running: Option<String> },
    /// Bambu firmware with authorization control only runs commands signed by Bambu's own software unless
    /// Developer Mode is switched on at the printer.
    #[error(
        "the printer only accepts commands signed by Bambu Lab software. To let rslicer control it, enable \
         \"LAN Only Mode\" and then \"Developer Mode\" in the network settings on the printer's screen"
    )]
    SignedCommandsRequired,
    /// The file reached the printer, but the print could not be started.
    #[error("the file was uploaded, but the print was not started: {0}")]
    NotStarted(#[source] Box<Error>),
    #[error("{0} is not supported by this printer")]
    Unsupported(&'static str),
    /// A profile names a kind of connection that rslicer does not have.
    #[error("rslicer does not support connections to {0}")]
    UnsupportedHost(String),
    #[error("cancelled")]
    Cancelled,
    #[error("the system credential store failed: {0}")]
    SecretStore(String),
}

impl Error {
    /// Whether trying again without changing anything has a chance to succeed.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Connection { .. }
            | Self::Unresolved(_)
            | Self::Disconnected(_)
            | Self::Timeout(_)
            | Self::Busy(_)
            | Self::NotNow { .. }
            | Self::Malformed(_) => true,
            Self::Http { status, .. } => *status >= 500 || matches!(status, 408 | 429),
            _ => false,
        }
    }

    pub(crate) fn malformed(what: impl std::fmt::Display) -> Self {
        Self::Malformed(what.to_string())
    }

    /// Classifies an I/O error of a network stream.
    pub(crate) fn network(host: &str, error: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match error.kind() {
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe | NotConnected => {
                Self::Disconnected(error.to_string())
            }
            TimedOut => Self::Timeout(crate::net::CONNECT_TIMEOUT),
            _ => Self::Connection { host: host.to_owned(), detail: error.to_string() },
        }
    }
}

fn describe(activity: Activity) -> &'static str {
    match activity {
        Activity::Unknown => "the printer does not say what it is doing",
        Activity::Preparing => "the printer is preparing a print",
        Activity::Printing => "the printer is printing",
        Activity::Paused => "a print is paused",
        Activity::Idle | Activity::Finished | Activity::Failed => "nothing is being printed",
    }
}

/// Shortens and cleans text received from a device before it reaches an error message or a log.
pub(crate) fn excerpt(text: &str) -> String {
    const LIMIT: usize = 300;
    let mut out: String = text
        .trim()
        .chars()
        .filter(|c| !turns_text(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LIMIT)
        .collect();
    if text.trim().chars().nth(LIMIT).is_some() {
        out.push('…');
    }
    out
}
