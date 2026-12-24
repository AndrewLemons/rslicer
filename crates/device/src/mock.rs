//! In-process servers for tests. Nothing here ever leaves the loopback interface.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::lock;
use crate::net::Stream;

/// A WebSocket handler returns this to stop answering while keeping the connection open.
pub const STALL: &str = "\0stall";

#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub target: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub file_name: Option<String>,
    pub value: String,
}

impl Field {
    pub fn text(name: &str, value: &str) -> Self {
        Self { name: name.into(), file_name: None, value: value.into() }
    }
}

pub fn file_field((name, file_name, value): (&str, &str, &str)) -> Field {
    Field { name: name.into(), file_name: Some(file_name.into()), value: value.into() }
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| &**value)
    }

    /// The names of the headers exactly as they were sent.
    pub fn header_names(&self) -> Vec<&str> {
        self.headers.iter().map(|(name, _)| &**name).collect()
    }

    /// The fields of a multipart form in the order they were sent.
    pub fn form(&self) -> Vec<Field> {
        let boundary =
            self.header("content-type").and_then(|value| value.split_once("boundary=")).expect("a form").1;
        let body = String::from_utf8_lossy(&self.body);
        let mut fields = Vec::new();
        for part in body.split(&format!("--{boundary}")).skip(1) {
            let Some(part) = part.strip_prefix("\r\n") else { break };
            let (head, value) = part.split_once("\r\n\r\n").expect("a part with headers");
            let attribute =
                |name: &str| Some(head.split_once(&format!("; {name}=\""))?.1.split_once('"')?.0.to_owned());
            assert_eq!(
                head.contains("Content-Type: application/octet-stream"),
                attribute("filename").is_some()
            );
            fields.push(Field {
                name: attribute("name").unwrap(),
                file_name: attribute("filename"),
                value: value.strip_suffix("\r\n").unwrap().to_owned(),
            });
        }
        fields
    }
}

#[derive(Debug, Clone)]
pub enum Reply {
    Answer {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// Bytes sent as they are.
    Raw(Vec<u8>),
    /// Never answers.
    Hang,
    /// Closes the connection without an answer.
    Drop,
}

impl Reply {
    pub fn status(status: u16, body: &str) -> Self {
        Self::Answer { status, headers: Vec::new(), body: body.into() }
    }

    pub fn text(body: &str) -> Self {
        Self::status(200, body)
    }

    pub fn json(body: Value) -> Self {
        Self::status(200, &body.to_string())
    }

    pub fn with(mut self, name: &str, value: &str) -> Self {
        if let Self::Answer { headers, .. } = &mut self {
            headers.push((name.into(), value.into()));
        }
        self
    }
}

type Respond = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;
type OnMessage = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

pub struct HttpMock {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for HttpMock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl HttpMock {
    pub async fn start(respond: Respond) -> Self {
        Self::run(respond, None, None).await
    }

    pub async fn start_with_ws(
        respond: Respond,
        on_message: impl Fn(&str) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        Self::run(respond, Some(Arc::new(on_message)), None).await
    }

    pub async fn start_tls(respond: Respond, identity: &str) -> Self {
        Self::run(respond, None, Some(server_tls(identity))).await
    }

    async fn run(respond: Respond, on_message: Option<OnMessage>, tls: Option<Arc<ServerConfig>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (respond, on_message, tls, log) =
                    (respond.clone(), on_message.clone(), tls.clone(), log.clone());
                tokio::spawn(async move {
                    let mut stream: Box<dyn Stream> = match tls {
                        Some(tls) => match tokio_rustls::TlsAcceptor::from(tls).accept(stream).await {
                            Ok(stream) => Box::new(stream),
                            Err(_) => return,
                        },
                        None => Box::new(stream),
                    };
                    let Some(request) = read_request(&mut stream).await else { return };
                    if let (Some(key), Some(on_message)) = (request.header("sec-websocket-key"), on_message) {
                        let accept =
                            tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
                        let answer = format!(
                            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                        );
                        stream.write_all(answer.as_bytes()).await.unwrap();
                        serve_ws(stream, &*on_message, |_| {}).await;
                        return;
                    }
                    lock(&log).push(request.clone());
                    let bytes = match respond(&request) {
                        Reply::Hang => return std::future::pending().await,
                        Reply::Drop => return,
                        Reply::Raw(bytes) => bytes,
                        Reply::Answer { status, headers, mut body } => {
                            let mut head = format!(
                                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                                body.len()
                            );
                            for (name, value) in headers {
                                head.push_str(&format!("{name}: {value}\r\n"));
                            }
                            let mut bytes = (head + "\r\n").into_bytes();
                            bytes.append(&mut body);
                            bytes
                        }
                    };
                    let _ = stream.write_all(&bytes).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { port, seen, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address())
    }

    pub fn requests(&self) -> Vec<Seen> {
        lock(&self.seen).clone()
    }
}

async fn read_request(stream: &mut (impl Stream + ?Sized)) -> Option<Seen> {
    let mut data = Vec::new();
    let end = loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if stream.read_buf(&mut data).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(data[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    let mut seen = Seen { method, target, headers, body: data[end + 4..].to_vec() };
    // Embedded servers do not understand chunked bodies, so the client must never send one.
    assert!(seen.header("transfer-encoding").is_none(), "a chunked request");
    let length = seen.header("content-length").map_or(0, |length| length.parse().unwrap());
    while seen.body.len() < length {
        if stream.read_buf(&mut seen.body).await.ok()? == 0 {
            return None;
        }
    }
    assert_eq!(seen.body.len(), length);
    Some(seen)
}

async fn serve_ws(
    stream: Box<dyn Stream>,
    on_message: &(dyn Fn(&str) -> Vec<String> + Send + Sync),
    log: impl Fn(&str),
) {
    let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            assert!(!matches!(message, Message::Binary(_)), "printers only read text frames");
            continue;
        };
        log(&text);
        for answer in on_message(&text) {
            if answer == STALL {
                std::future::pending::<()>().await;
            }
            if socket.send(Message::text(answer)).await.is_err() {
                return;
            }
        }
    }
}

/// A WebSocket server on its own port.
pub struct WsMock {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for WsMock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl WsMock {
    pub async fn start(on_message: impl Fn(&str) -> Vec<String> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, on_message) = (seen.clone(), Arc::new(on_message));
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, on_message) = (log.clone(), on_message.clone());
                tokio::spawn(async move {
                    let mut stream: Box<dyn Stream> = Box::new(stream);
                    let Some(request) = read_request(&mut stream).await else { return };
                    let key = request.header("sec-websocket-key").expect("a WebSocket request");
                    let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
                    let answer = format!(
                        "HTTP/1.1 101 X\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    );
                    stream.write_all(answer.as_bytes()).await.unwrap();
                    serve_ws(stream, &*on_message, |text| lock(&log).push(text.to_owned())).await;
                });
            }
        });
        Self { port, seen, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn received(&self) -> Vec<String> {
        lock(&self.seen).clone()
    }
}

/// `identity` names a pair of files in `tests/fixtures`, made with `tests/fixtures/make.sh`.
pub fn server_tls(identity: &str) -> Arc<ServerConfig> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let certificate = CertificateDer::from_pem_file(format!("{folder}/{identity}.crt")).unwrap();
    let key = PrivateKeyDer::from_pem_file(format!("{folder}/{identity}.key")).unwrap();
    let key = rustls_graviola::default_provider().key_provider.load_private_key(key).unwrap();
    // `with_single_cert` refuses X.509 v1, which is exactly what one of the identities is for.
    let certified = rustls::sign::CertifiedKey::new(vec![certificate], key);
    let config = ServerConfig::builder_with_provider(Arc::new(rustls_graviola::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(certified)));
    Arc::new(config)
}

pub fn gcode_file(content: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new().suffix(".gcode").tempfile().unwrap();
    std::io::Write::write_all(&mut file, content).unwrap();
    file
}

/// Waits until `ready` holds, for at most five seconds.
pub async fn eventually(mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it did not happen");
}
