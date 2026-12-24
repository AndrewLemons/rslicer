//! Addresses and plain or encrypted byte streams.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use url::{Host, Url};

use crate::error::{Error, Result};

/// Orca: Http.cpp::DEFAULT_TIMEOUT_CONNECT
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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
    lower.starts_with("http://") || lower.starts_with("https://")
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
