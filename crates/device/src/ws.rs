//! WebSocket client with bounded messages and time limits on every step.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use url::Url;

use crate::error::{Error, Result};
use crate::net::{Pace, Stream};
use crate::secret::Secret;
use crate::tls::Tls;

const MAX_MESSAGE: usize = 4 << 20;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

pub(crate) struct Socket {
    inner: WebSocketStream<Box<dyn Stream>>,
    pace: Pace,
    host: String,
}

pub(crate) enum Incoming {
    Text(String),
    /// A ping, a pong or data this client does not use. It still proves that the peer is alive.
    Other,
    Closed,
}

impl Socket {
    /// `url` may start with `http`, `https`, `ws` or `wss`.
    pub async fn connect(
        url: &str,
        header: Option<(&'static str, &Secret)>,
        tls: &Tls,
        limit: Duration,
    ) -> Result<Self> {
        let invalid =
            |error: String| Error::InvalidConfig(format!("the printer's address is not valid: {error}"));
        let mut url = Url::parse(url).map_err(|error| invalid(error.to_string()))?;
        let secure = matches!(url.scheme(), "https" | "wss");
        let _ = url.set_scheme(if secure { "wss" } else { "ws" });
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_owned();
        let port = url.port_or_known_default().unwrap_or(80);
        // Only HTTP libraries send the login in an address by themselves.
        let login = crate::net::split_login(url.as_str());
        let url = login.as_ref().map_or(url.as_str(), |(address, ..)| address);
        let mut request = url.into_client_request().map_err(|error| invalid(error.to_string()))?;
        request.headers_mut().insert("user-agent", HeaderValue::from_static(crate::USER_AGENT));
        if let Some((_, user, password)) = &login {
            use base64::Engine;
            let login = Secret::new(format!("{user}:{}", password.expose()));
            let login = base64::engine::general_purpose::STANDARD.encode(login.expose());
            let mut value = HeaderValue::from_str(&format!("Basic {login}")).expect("base64 is ASCII");
            value.set_sensitive(true);
            request.headers_mut().insert("authorization", value);
        }
        if let Some((name, secret)) = header.filter(|(_, secret)| !secret.is_empty()) {
            let mut value = HeaderValue::from_str(secret.expose()).map_err(|_| {
                Error::InvalidConfig("the key contains characters that are not allowed".into())
            })?;
            value.set_sensitive(true);
            request.headers_mut().insert(HeaderName::from_static(name), value);
        }
        let opening = async {
            let stream = crate::net::connect(&host, port).await?;
            let stream: Box<dyn Stream> =
                if secure { Box::new(tls.connect(&host, stream).await?) } else { Box::new(stream) };
            let config = WebSocketConfig::default()
                .read_buffer_size(16 << 10)
                .write_buffer_size(0)
                .max_message_size(Some(MAX_MESSAGE))
                .max_frame_size(Some(MAX_MESSAGE));
            let opened = tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await;
            let (inner, _) = opened.map_err(|error| classify(&host, error))?;
            Ok(Self { inner, pace: Pace::new(), host: host.clone() })
        };
        timeout(limit, opening).await.map_err(|_| Error::Timeout(limit))?
    }

    /// Always a text frame: some firmware ignores binary ones.
    pub async fn send(&mut self, text: impl Into<String>) -> Result<()> {
        self.write(Message::text(text.into())).await
    }

    pub async fn ping(&mut self) -> Result<()> {
        self.write(Message::Ping(Default::default())).await
    }

    async fn write(&mut self, message: Message) -> Result<()> {
        let limit = crate::net::CONNECT_TIMEOUT;
        let sent = timeout(limit, self.inner.send(message)).await.map_err(|_| Error::Timeout(limit))?;
        sent.map_err(|error| classify(&self.host, error))
    }

    pub async fn next(&mut self) -> Result<Incoming> {
        self.pace.wait().await;
        let next = self.inner.next().await;
        if let Some(Ok(message)) = &next {
            self.pace.count(message.len());
        }
        match next {
            None | Some(Ok(Message::Close(_))) => Ok(Incoming::Closed),
            Some(Ok(Message::Text(text))) => Ok(Incoming::Text(text.as_str().to_owned())),
            Some(Ok(_)) => Ok(Incoming::Other),
            Some(Err(WsError::ConnectionClosed | WsError::AlreadyClosed)) => Ok(Incoming::Closed),
            Some(Err(error)) => Err(classify(&self.host, error)),
        }
    }

    /// The next text message, or `None` when the peer closed the connection.
    pub async fn text(&mut self) -> Result<Option<String>> {
        loop {
            match self.next().await? {
                Incoming::Text(text) => return Ok(Some(text)),
                Incoming::Other => {}
                Incoming::Closed => return Ok(None),
            }
        }
    }

    /// Printers often drop the connection instead of answering, so the outcome does not matter.
    pub async fn close(mut self) {
        let _ = timeout(CLOSE_TIMEOUT, self.inner.close(None)).await;
    }
}

fn classify(host: &str, error: WsError) -> Error {
    match error {
        WsError::Io(error) => Error::network(host, error),
        WsError::Http(response) => match response.status().as_u16() {
            status @ (401 | 403) => {
                Error::Unauthorized(format!("the connection was refused with HTTP {status}"))
            }
            status => Error::Http { status, message: "the connection was not accepted".into() },
        },
        WsError::Capacity(_) => Error::TooLarge { limit: MAX_MESSAGE },
        error => Error::Disconnected(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(start_paused = true)]
    async fn floods_of_messages_have_to_wait() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let mut printer = WebSocketStream::from_raw_socket(theirs, Role::Server, None).await;
        for _ in 0..2000 {
            printer.send(Message::text("{}")).await.unwrap();
        }
        let stream: Box<dyn Stream> = Box::new(ours);
        let inner = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
        let mut socket = Socket { inner, pace: Pace::new(), host: String::new() };
        let started = tokio::time::Instant::now();
        for _ in 0..2000 {
            assert!(matches!(socket.next().await, Ok(Incoming::Text(_))));
        }
        assert!((25..40).contains(&started.elapsed().as_secs()), "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_login_in_the_address_is_sent_as_a_header_only() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(b"HTTP/1.1 403 No\r\nContent-Length: 0\r\n\r\n").await.unwrap();
            String::from_utf8(head).unwrap().to_ascii_lowercase()
        });
        let url = format!("http://me:a%40b@{address}/websocket");
        let tls = Tls::new(&crate::Trust::default()).unwrap();
        assert!(Socket::connect(&url, None, &tls, Duration::from_secs(5)).await.is_err());
        let head = server.await.unwrap();
        // The Base64 text of `me:a@b`.
        assert!(head.contains("authorization: basic bwu6yubi\r\n"), "{head}");
        assert!(head.starts_with("get /websocket ") && head.contains(&format!("host: {address}\r\n")));
        assert!(!head.contains("me:a"));
    }
}
