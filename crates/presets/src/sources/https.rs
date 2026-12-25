//! [`Fetch`] with the network.

use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use rustls::{ClientConfig, RootCertStore};
use url::Url;

use super::fetch::{Fetch, FetchError};

const CONNECT: Duration = Duration::from_secs(15);
/// Without any data.
const SILENCE: Duration = Duration::from_secs(30);
/// For one file, all redirects included.
const TOTAL: Duration = Duration::from_secs(300);
const MAX_REDIRECTS: usize = 5;

/// Fetches files over HTTPS, trusting the authorities that the computer trusts.
///
/// It works on a thread of its own, so any thread may call it, those of async runtimes included. It blocks until the file is
/// there.
#[derive(Debug)]
pub struct Https {
    config: ClientConfig,
    total: Duration,
}

impl Https {
    pub fn new() -> Result<Self, FetchError> {
        let loaded = rustls_native_certs::load_native_certs();
        for error in &loaded.errors {
            tracing::warn!(%error, "could not read some certificates of the system");
        }
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(loaded.certs);
        Self::with_roots(roots)
    }

    fn with_roots(roots: RootCertStore) -> Result<Self, FetchError> {
        // Graviola, because the other providers compile C.
        let config = ClientConfig::builder_with_provider(Arc::new(rustls_graviola::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| failed("the server", error))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self { config, total: TOTAL })
    }

    fn fetch(&self, address: &Url, limit: u64) -> Result<Vec<u8>, FetchError> {
        let host = address.host_str().unwrap_or_default();
        let deadline = Instant::now() + self.total;
        let redirects = Policy::custom(|attempt| {
            if !is_safe(attempt.url()) {
                attempt.error(Refused::Insecure)
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error(Refused::Endless)
            } else {
                attempt.follow()
            }
        });
        let client = Client::builder()
            .tls_backend_preconfigured(self.config.clone())
            .https_only(true)
            .referer(false)
            .user_agent(concat!("rslicer/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT)
            .timeout(SILENCE.min(self.total))
            .redirect(redirects)
            .build()
            .map_err(|error| failed(host, error))?;
        let mut response = client.get(address.clone()).send().map_err(|error| explain(host, &error))?;
        let status = response.status().as_u16();
        tracing::debug!(host, path = address.path(), status, "fetched");
        match status {
            200 => {}
            // GitLab and others ask for a password instead of saying that something does not exist.
            401 | 403 | 404 | 410 => return Err(FetchError::NotFound(address.clone())),
            _ => return Err(FetchError::Status { host: host.into(), status }),
        }
        let too_large = || FetchError::TooLarge { address: address.clone(), limit };
        if response.content_length().is_some_and(|length| length > limit) {
            return Err(too_large());
        }
        let mut data = Vec::new();
        let mut buffer = vec![0; 64 << 10];
        loop {
            let count = match response.read(&mut buffer) {
                Ok(0) => return Ok(data),
                Ok(count) => count,
                Err(error) => {
                    let inner = error.get_ref().and_then(|error| error.downcast_ref::<reqwest::Error>());
                    return Err(inner.map_or_else(|| failed(host, &error), |error| explain(host, error)));
                }
            };
            if (data.len() + count) as u64 > limit {
                return Err(too_large());
            }
            // Servers that send a byte now and then never are silent.
            if Instant::now() > deadline {
                return Err(FetchError::Timeout(host.into()));
            }
            data.extend_from_slice(&buffer[..count]);
        }
    }
}

impl Fetch for Https {
    fn get(&self, address: &Url, limit: u64) -> Result<Vec<u8>, FetchError> {
        let host = address.host_str().unwrap_or_default();
        if !is_safe(address) {
            return Err(FetchError::Insecure(host.into()));
        }
        // The blocking client has a runtime inside and panics on threads that belong to another one.
        std::thread::scope(|scope| {
            let result = scope.spawn(|| self.fetch(address, limit)).join();
            result.unwrap_or_else(|_| Err(failed(host, "the download stopped unexpectedly")))
        })
    }
}

fn is_safe(url: &Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
enum Refused {
    #[error("not encrypted")]
    Insecure,
    #[error("too many redirects")]
    Endless,
}

fn failed(host: &str, reason: impl std::fmt::Display) -> FetchError {
    FetchError::Failed { host: host.into(), reason: reason.to_string() }
}

fn explain(host: &str, error: &reqwest::Error) -> FetchError {
    let chain = || std::iter::successors(std::error::Error::source(error), |error| error.source());
    match chain().find_map(|error| error.downcast_ref()) {
        Some(Refused::Insecure) => return FetchError::Insecure(host.into()),
        Some(Refused::Endless) => return FetchError::TooManyRedirects(host.into()),
        None => {}
    }
    if error.is_timeout() {
        return FetchError::Timeout(host.into());
    }
    // The first ones only say that sending failed.
    failed(host, chain().last().map_or_else(|| error.to_string(), ToString::to_string))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::{ServerConfig, ServerConnection, StreamOwned};

    use super::*;

    fn fixture(name: &str) -> String {
        format!("{}/../device/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    /// Answers requests by their path.
    fn serve(answer: impl Fn(&str, &mut dyn Write) -> std::io::Result<()> + Send + Sync + 'static) -> Url {
        let certificate = CertificateDer::from_pem_file(fixture("signed.crt")).unwrap();
        let key = PrivateKeyDer::from_pem_file(fixture("signed.key")).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(rustls_graviola::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (config, answer) = (Arc::new(config), Arc::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (config, answer) = (config.clone(), answer.clone());
                std::thread::spawn(move || _ = reply(stream.unwrap(), config, &*answer));
            }
        });
        Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap()
    }

    fn reply(
        stream: TcpStream,
        config: Arc<ServerConfig>,
        answer: &dyn Fn(&str, &mut dyn Write) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut stream = BufReader::new(StreamOwned::new(connection, stream));
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
        while line.trim() != "" {
            line.clear();
            stream.read_line(&mut line)?;
        }
        let mut stream = stream.into_inner();
        answer(&path, &mut stream)?;
        stream.conn.send_close_notify();
        stream.flush()
    }

    fn https() -> Https {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(fixture("ca.crt")).unwrap()).unwrap();
        Https::with_roots(roots).unwrap()
    }

    const HEAD: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\n";

    #[test]
    fn files_are_fetched_with_limits() {
        let server = serve(|path, out| match path {
            "/file" => write!(out, "{HEAD}Content-Length: 5\r\n\r\nhello"),
            "/moved" => write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: /file\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            ),
            "/circle" => write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: /circle\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            ),
            "/plain" => {
                write!(
                    out,
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                )
            }
            "/login" => {
                write!(
                    out,
                    "HTTP/1.1 302 Found\r\nLocation: https://a:b@127.0.0.1/\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                )
            }
            "/large" => write!(out, "{HEAD}Content-Length: 99999999999\r\n\r\n"),
            // Without a length, so that only counting helps.
            "/endless" => {
                write!(out, "{HEAD}\r\n")?;
                loop {
                    out.write_all(&[b' '; 4096])?;
                }
            }
            "/cut" => write!(out, "{HEAD}Content-Length: 50\r\n\r\nhello"),
            "/broken" => write!(out, "HTTP/1.1 500 Oops\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
            _ => write!(out, "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
        });
        let https = https();
        let get = |path: &str| https.get(&server.join(path).unwrap(), 1000);
        assert_eq!(get("file"), Ok(b"hello".to_vec()));
        assert_eq!(get("moved"), Ok(b"hello".to_vec()));
        assert!(matches!(get("circle"), Err(FetchError::TooManyRedirects(_))));
        assert!(matches!(get("plain"), Err(FetchError::Insecure(_))));
        assert!(matches!(get("login"), Err(FetchError::Insecure(_))));
        assert!(matches!(get("large"), Err(FetchError::TooLarge { .. })));
        assert!(matches!(get("endless"), Err(FetchError::TooLarge { .. })));
        assert!(matches!(get("cut"), Err(FetchError::Failed { .. })));
        assert!(matches!(get("broken"), Err(FetchError::Status { status: 500, .. })));
        assert!(matches!(get("nothing"), Err(FetchError::NotFound(_))));
        let mut plain = server.clone();
        plain.set_scheme("http").unwrap();
        assert!(matches!(https.get(&plain, 1000), Err(FetchError::Insecure(_))));
    }

    #[test]
    fn slow_servers_do_not_hold_us() {
        let server = serve(|path, out| {
            write!(out, "{HEAD}\r\n")?;
            loop {
                if path == "/dripping" {
                    out.write_all(b" ")?;
                    out.flush()?;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let https = Https { total: Duration::from_millis(400), ..https() };
        for path in ["dripping", "silent"] {
            let result = https.get(&server.join(path).unwrap(), 1000);
            assert!(matches!(result, Err(FetchError::Timeout(_))), "{path}: {result:?}");
        }
    }

    #[test]
    fn servers_must_prove_who_they_are() {
        let server = serve(|_, out| write!(out, "{HEAD}\r\n"));
        let stranger = Https::with_roots(RootCertStore::empty()).unwrap();
        let result = stranger.get(&server, 1000);
        assert!(
            matches!(&result, Err(FetchError::Failed { reason, .. }) if reason.contains("certificate")),
            "{result:?}"
        );
    }
}
