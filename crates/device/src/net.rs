//! Addresses and plain or encrypted byte streams.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::Instant;
use url::{Host, Url};

use crate::error::{Error, Result};
use crate::secret::Secret;

/// Orca: Http.cpp::DEFAULT_TIMEOUT_CONNECT
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Holds back a peer that sends far more than there is to say, because reading it all keeps a core busy. The connection then
/// fills up, and the peer has to wait.
pub(crate) struct Pace {
    /// How many messages may still be read at once.
    left: f64,
    since: Instant,
}

impl Pace {
    /// Lists of files and the first complete status come in bursts.
    const BURST: f64 = 500.0;
    /// Per second. Printers send up to about ten.
    const RATE: f64 = 50.0;
    /// Long messages count more.
    const PER_BYTE: f64 = 1.0 / (32 << 10) as f64;

    pub fn new() -> Self {
        Self { left: Self::BURST, since: Instant::now() }
    }

    /// Waits until another message may be read. Nothing is lost if this is cancelled.
    pub async fn wait(&self) {
        if self.left < 0.0 {
            tokio::time::sleep_until(self.since + Duration::from_secs_f64(-self.left / Self::RATE)).await;
        }
    }

    pub fn count(&mut self, bytes: usize) {
        let now = Instant::now();
        let earned = now.duration_since(self.since).as_secs_f64() * Self::RATE;
        self.left = (self.left + earned).min(Self::BURST) - 1.0 - bytes as f64 * Self::PER_BYTE;
        self.since = now;
    }
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub(crate) async fn connect(host: &str, port: u16) -> Result<TcpStream> {
    // Resolving separately keeps "wrong name" and "printer is off" apart.
    let connecting = async {
        let addresses: Vec<_> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|_| Error::Unresolved(host.to_owned()))?
            .collect();
        TcpStream::connect(addresses.as_slice()).await.map_err(|error| match Error::network(host, error) {
            // A reset during connecting means refused, not a lost connection.
            Error::Disconnected(detail) => Error::Connection { host: host.to_owned(), detail },
            other => other,
        })
    };
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, connecting)
        .await
        .map_err(|_| Error::Timeout(CONNECT_TIMEOUT))??;
    stream.set_nodelay(true).ok();
    Ok(stream)
}

/// The host of a user-supplied address, which may be a name, an IP or a URL.
/// Orca: many hosts reduce `print_host` this way before opening their own sockets.
pub(crate) fn host_name(address: &str) -> Result<String> {
    let address = address.trim();
    if let Ok(ip) = address.parse::<std::net::Ipv6Addr>() {
        return Ok(ip.to_string());
    }
    Ok(match parse(address, "http")?.host() {
        Some(Host::Domain(name)) => name.to_owned(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(Error::InvalidConfig("the printer has no address".into())),
    })
}

/// `host` as it is written inside a URL.
pub(crate) fn url_host(host: &str) -> String {
    if host.contains(':') { format!("[{host}]") } else { host.to_owned() }
}

/// Joins the user's address and a path; an address without a scheme gets `scheme`.
/// Orca: OctoPrint.cpp::make_url and its many copies.
pub(crate) fn join(address: &str, scheme: &str, path: &str) -> Result<String> {
    let address = address.trim();
    parse(address, scheme)?;
    let slash = if address.ends_with('/') { "" } else { "/" };
    let scheme = if has_scheme(address) { String::new() } else { format!("{scheme}://") };
    Ok(format!("{scheme}{address}{slash}{path}"))
}

fn has_scheme(address: &str) -> bool {
    let lower = address.get(..8).unwrap_or(address).to_ascii_lowercase();
    ["http://", "https://", "ws://", "wss://"].iter().any(|scheme| lower.starts_with(scheme))
}

pub(crate) fn is_https(address: &str) -> bool {
    address.trim().get(..8).is_some_and(|start| start.eq_ignore_ascii_case("https://"))
}

/// Takes `user:password@` out of an address.
pub(crate) fn split_login(address: &str) -> Option<(String, String, Secret)> {
    let address = address.trim();
    let start = if has_scheme(address) { address.find("://")? + 3 } else { 0 };
    let end = address[start..].find(['/', '?', '#']).map_or(address.len(), |end| start + end);
    let at = start + address[start..end].rfind('@')?;
    let (user, password) = address[start..at].split_once(':').unwrap_or((&address[start..at], ""));
    let rest = format!("{}{}", &address[..start], &address[at + 1..]);
    Some((rest, decode(user), Secret::new(decode(password))))
}

/// The address with a login, for connections that send it as HTTP does by itself.
pub(crate) fn with_login(address: &str, user: &str, password: &Secret) -> String {
    let address = address.trim();
    let start = if has_scheme(address) { address.find("://").map_or(0, |at| at + 3) } else { 0 };
    format!("{}{}:{}@{}", &address[..start], encode(user), encode(password.expose()), &address[start..])
}

/// Undoes [`encode`]. A percent sign that means nothing stays, since people type addresses.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| (*bytes.get(at)? as char).to_digit(16);
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse(address: &str, scheme: &str) -> Result<Url> {
    if address.is_empty() {
        return Err(Error::InvalidConfig("the printer has no address".into()));
    }
    let url =
        if has_scheme(address) { Url::parse(address) } else { Url::parse(&format!("{scheme}://{address}")) };
    // The address may contain a password, so it is not repeated in the message.
    url.map_err(|error| Error::InvalidConfig(format!("the printer's address is not valid: {error}")))
}

/// Percent-encodes everything except RFC 3986 unreserved characters. Orca: Http.cpp::url_encode
pub(crate) fn encode(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Encodes each element of a path but keeps the separators.
pub(crate) fn encode_path(path: &str) -> String {
    path.split('/').map(encode).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_become_urls_like_in_the_reference() {
        assert_eq!(join("10.0.0.5", "http", "api/version").unwrap(), "http://10.0.0.5/api/version");
        assert_eq!(
            join("https://p.lan/octo/", "http", "api/version").unwrap(),
            "https://p.lan/octo/api/version"
        );
        assert_eq!(join("https://p.lan:81", "http", "a").unwrap(), "https://p.lan:81/a");
        assert_eq!(join("cloud.example", "https", "a").unwrap(), "https://cloud.example/a");
        assert!(matches!(join(" ", "http", "a"), Err(Error::InvalidConfig(_))));
        let error = join("http://user:hunter2@[bad", "http", "a").unwrap_err().to_string();
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn logins_are_taken_out_of_addresses() {
        for (address, rest, user, password) in [
            ("https://me:p%40ss:w@p.lan:81/x@y", "https://p.lan:81/x@y", "me", "p@ss:w"),
            ("me@p.lan", "p.lan", "me", ""),
            ("me:100%@p.lan/a", "p.lan/a", "me", "100%"),
        ] {
            let (found, name, secret) = split_login(address).unwrap();
            assert_eq!((found.as_str(), name.as_str(), secret.expose()), (rest, user, password));
        }
        assert!(split_login("p.lan/a@b").is_none() && split_login("fe80::1").is_none());
        let address = with_login("https://p.lan/x", "m e", &"p@ss:w".into());
        let (rest, user, password) = split_login(&address).unwrap();
        assert_eq!((rest.as_str(), user.as_str(), password.expose()), ("https://p.lan/x", "m e", "p@ss:w"));
        assert!(is_https(" HTTPS://p.lan") && !is_https("http://p.lan") && !is_https("p.lan"));
    }

    #[test]
    fn host_names_are_extracted() {
        for (address, host) in [
            ("10.0.0.5", "10.0.0.5"),
            ("http://p.lan:7125/x", "p.lan"),
            ("fe80::1", "fe80::1"),
            ("https://[fe80::1]:8/", "fe80::1"),
        ] {
            assert_eq!(host_name(address).unwrap(), host);
        }
        assert_eq!(url_host("fe80::1"), "[fe80::1]");
    }

    #[test]
    fn encoding_matches_curl() {
        assert_eq!(encode("a b/ü~.-_"), "a%20b%2F%C3%BC~.-_");
        assert_eq!(encode_path("/usb/a b.gcode"), "/usb/a%20b.gcode");
    }
}
