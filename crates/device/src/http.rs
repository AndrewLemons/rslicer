//! The one HTTP client behind every host.
//!
//! It sends what libcurl sends for the reference (multipart layout, percent-encoding, digest handshake, repeated
//! POST after a redirect), but streams files from disk, bounds every answer, verifies TLS, and never forwards
//! credentials to another host or port.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use url::Url;

use crate::error::{Error, Result, excerpt};
use crate::secret::Secret;
use crate::tls::Tls;
use crate::transfer::Transfer;

/// Far above any status answer, far below what would hurt.
const MAX_ANSWER: usize = 8 << 20;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// An upload may take hours on a slow printer, but not stand still for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Printers copy or analyze a file before they answer the upload.
const PROCESSING_TIMEOUT: Duration = Duration::from_secs(600);
const READ_CHUNK: usize = 64 << 10;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    pub tls: Tls,
}

#[derive(Clone, Default)]
pub(crate) enum Auth {
    #[default]
    None,
    /// A header such as `X-Api-Key`.
    Header(&'static str, Secret),
    Bearer(Secret),
    Digest {
        user: String,
        password: Secret,
    },
}

/// Part of a file on disk, optionally with replaced leading bytes.
#[derive(Clone)]
pub(crate) struct FileSlice {
    pub path: PathBuf,
    pub prefix: Bytes,
    pub offset: u64,
    pub len: u64,
}

impl FileSlice {
    pub async fn whole(path: &std::path::Path) -> Result<Self> {
        let metadata = tokio::fs::metadata(path).await.map_err(Error::File)?;
        if !metadata.is_file() {
            return Err(Error::File(std::io::Error::other(format!("{} is not a file", path.display()))));
        }
        Ok(Self { path: path.to_owned(), prefix: Bytes::new(), offset: 0, len: metadata.len() })
    }

    pub fn part(&self, offset: u64, len: u64) -> Self {
        Self { path: self.path.clone(), prefix: Bytes::new(), offset: self.offset + offset, len }
    }

    pub fn total(&self) -> u64 {
        self.prefix.len() as u64 + self.len
    }
}

#[derive(Clone, Default)]
pub(crate) enum Body {
    #[default]
    Empty,
    Bytes(&'static str, Bytes),
    File(Option<&'static str>, FileSlice),
    Multipart(Vec<(String, Part)>),
}

#[derive(Clone)]
pub(crate) enum Part {
    Text(String),
    File { name: String, file: FileSlice },
}

impl Body {
    pub fn json(value: &Value) -> Self {
        Self::Bytes("application/json", value.to_string().into())
    }

    /// `application/x-www-form-urlencoded`
    pub fn form<'a>(fields: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let fields: Vec<_> =
            fields.into_iter().map(|(name, value)| format!("{name}={}", crate::net::encode(value))).collect();
        Self::Bytes("application/x-www-form-urlencoded", fields.join("&").into())
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// Builds a multipart form in the order the fields are added.
#[derive(Default)]
pub(crate) struct Form(Vec<(String, Part)>);

impl Form {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(mut self, name: &str, value: impl Into<String>) -> Self {
        self.0.push((name.to_owned(), Part::Text(value.into())));
        self
    }

    pub fn maybe(self, name: &str, value: Option<impl Into<String>>) -> Self {
        match value {
            Some(value) => self.text(name, value),
            None => self,
        }
    }

    pub fn file(mut self, name: &str, file_name: &str, file: FileSlice) -> Self {
        self.0.push((name.to_owned(), Part::File { name: file_name.to_owned(), file }));
        self
    }

    pub fn body(self) -> Body {
        Body::Multipart(self.0)
    }
}

pub(crate) struct Request {
    method: Method,
    url: String,
    headers: Vec<(&'static str, String)>,
    secret_headers: Vec<(&'static str, Secret)>,
    auth: Auth,
    body: Body,
    timeout: Duration,
    pub transfer: Option<Transfer>,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: Vec::new(),
            secret_headers: Vec::new(),
            auth: Auth::None,
            body: Body::Empty,
            timeout: ANSWER_TIMEOUT,
            transfer: None,
        }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::GET, url)
    }

    pub fn post(url: impl Into<String>, body: Body) -> Self {
        Self::new(Method::POST, url).body(body)
    }

    pub fn put(url: impl Into<String>, body: Body) -> Self {
        Self::new(Method::PUT, url).body(body)
    }

    pub fn body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }

    pub fn auth(mut self, auth: &Auth) -> Self {
        self.auth = auth.clone();
        self
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// A header that is kept out of logs and is not repeated to another host.
    pub fn secret_header(mut self, name: &'static str, value: &Secret) -> Self {
        self.secret_headers.push((name, value.clone()));
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Reports the file bytes of the body to `transfer` and replaces the overall time limit with one on progress.
    pub fn transfer(mut self, transfer: &Transfer) -> Self {
        self.transfer = Some(transfer.clone());
        self
    }
}

#[derive(Debug)]
pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Reads JSON of a device. Each value takes up to hundreds of bytes in memory but two or three in the text, so their number
/// is limited too. A list of thousands of files on a printer has fewer.
pub(crate) fn read_json(text: &[u8]) -> serde_json::Result<Value> {
    const MOST: usize = 300_000;
    let values = text.iter().filter(|byte| matches!(byte, b',' | b'[' | b'{')).count();
    if values > MOST {
        return Err(serde::de::Error::custom("it holds too many values"));
    }
    serde_json::from_slice(text)
}

impl Response {
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.body)
    }

    pub fn json(&self) -> Result<Value> {
        read_json(&self.body).map_err(|error| Error::Malformed(format!("{error}: {}", excerpt(&self.text()))))
    }

    /// 2xx and 304 count as success, as in the reference; everything else becomes an error carrying the reason
    /// the device gave.
    pub fn success(self) -> Result<Self> {
        if (200..300).contains(&self.status) || self.status == 304 {
            return Ok(self);
        }
        Err(error_of(self.status, &self.text()))
    }
}

pub(crate) fn error_of(status: u16, body: &str) -> Error {
    let json = read_json(body.as_bytes()).ok();
    if let Some(message) = json.as_ref().and_then(moonraker_reason) {
        // Moonraker uses 403 for "that file is being printed", which has nothing to do with credentials.
        return if status == 401 { Error::Unauthorized(message) } else { Error::Http { status, message } };
    }
    let message = reason(body, json.as_ref())
        .or_else(|| StatusCode::from_u16(status).ok()?.canonical_reason().map(str::to_owned))
        .unwrap_or_else(|| "unknown error".into());
    if matches!(status, 401 | 403) { Error::Unauthorized(message) } else { Error::Http { status, message } }
}

/// The human-readable part of an error answer.
fn reason(body: &str, json: Option<&Value>) -> Option<String> {
    let text = match json {
        Some(json) => {
            let named = |value: &Value| {
                ["message", "msg", "text", "detail", "title"].into_iter().find_map(|name| {
                    value.get(name)?.as_str().filter(|text| !text.is_empty()).map(str::to_owned)
                })
            };
            match json.get("error") {
                Some(Value::String(text)) if !text.is_empty() => text.clone(),
                Some(error) => named(error).unwrap_or_else(|| body.to_owned()),
                None => named(json).unwrap_or_else(|| body.to_owned()),
            }
        }
        // An HTML error page tells the user nothing that the status does not.
        None if body.trim_start().starts_with('<') => return None,
        None => body.to_owned(),
    };
    let text = excerpt(&text);
    (!text.is_empty()).then_some(text)
}

/// Moonraker often names the cause only in the Python traceback it sends along: `Forbidden (File is loaded, …)`.
/// Orca: PrintHost.cpp::moonraker_error_reason
fn moonraker_reason(json: &Value) -> Option<String> {
    let error = json.get("error")?;
    let message = error.get("message")?.as_str().filter(|text| !text.is_empty())?;
    let traceback = error.get("traceback")?.as_str()?.trim_end();
    if traceback.is_empty() {
        return Some(excerpt(message));
    }
    // Chained exceptions each start a new traceback; the one that failed the request is the last.
    let header = traceback.rfind("Traceback (most recent call last):");
    // Tornado renders an HTTPError as "HTTP <code>: <reason>[ (<detail>)]", and the detail may span lines.
    if let Some(code) = error.get("code").and_then(Value::as_i64) {
        let marker = format!("HTTP {code}: ");
        if let Some(at) = traceback.rfind(&marker).filter(|at| header.is_none_or(|header| *at > header)) {
            let reason = &traceback[at + marker.len()..];
            // An HTTPError whose detail equals its reason renders the phrase twice.
            let repeated = reason == format!("{message} ({message})");
            return Some(excerpt(if repeated { message } else { reason }));
        }
    }
    // Any other exception's type and message are everything from the first unindented line after its frames.
    let after_frames = header.and_then(|header| {
        traceback[header..]
            .match_indices('\n')
            .map(|(at, _)| header + at + 1)
            .find(|at| traceback[*at..].starts_with(|c| !matches!(c, ' ' | '\r' | '\n')))
    });
    let start = after_frames.or_else(|| traceback.rfind('\n').map(|at| at + 1)).unwrap_or(0);
    Some(excerpt(&format!("{message} ({})", &traceback[start..])))
}

impl Http {
    pub fn new(tls: Tls) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .connect_timeout(crate::net::CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            // A printer that was switched off leaves dead pooled connections behind.
            .pool_idle_timeout(Duration::from_secs(20))
            .pool_max_idle_per_host(2)
            .http1_only()
            // Names go out as `X-Api-Key`, not `x-api-key`: small firmware does not always ignore the case.
            .http1_title_case_headers()
            .tls_backend_preconfigured((*tls.config).clone())
            .build()
            .map_err(|error| Error::Tls(error.to_string()))?;
        Ok(Self { client, tls })
    }

    /// Sends the request and requires success.
    pub async fn send(&self, request: Request) -> Result<Response> {
        self.exchange(request).await?.success()
    }

    /// Sends the request and returns whatever the device answered.
    pub async fn exchange(&self, request: Request) -> Result<Response> {
        match request.transfer.clone() {
            None => {
                let limit = request.timeout;
                tokio::time::timeout(limit, self.follow(request)).await.map_err(|_| Error::Timeout(limit))?
            }
            Some(transfer) => {
                transfer.guard(async { watch_progress(&transfer, self.follow(request)).await }).await
            }
        }
    }

    async fn follow(&self, mut request: Request) -> Result<Response> {
        let mut url = Url::parse(&request.url)
            .map_err(|error| Error::InvalidConfig(format!("the printer's address is not valid: {error}")))?;
        let start = request.transfer.as_ref().map(Transfer::sent);
        let mut authorization = None;
        let mut challenged = false;
        // libcurl opens a digest exchange with an empty body, so the file is only sent once it will be accepted.
        let mut probe = matches!(request.auth, Auth::Digest { .. }) && !request.body.is_empty();
        let mut redirects = 0;
        loop {
            if let (Some(transfer), Some(start)) = (&request.transfer, start) {
                transfer.rewind(start);
            }
            let response = self.attempt(&request, &url, authorization.as_ref(), probe).await?;
            let status = response.status().as_u16();
            tracing::debug!(method = %request.method, host = url.host_str(), path = url.path(), status, "http");

            if let (401, false, Auth::Digest { user, password }) = (status, challenged, &request.auth) {
                challenged = true;
                if let Some(header) = answer_challenge(response.headers(), &request, &url, user, password)? {
                    authorization = Some(header);
                    probe = false;
                    continue;
                }
            } else if probe && !matches!(status, 300..=399) {
                probe = false;
                continue;
            }

            if matches!(status, 301 | 302 | 303 | 307 | 308) && redirects < MAX_REDIRECTS {
                let location = response.headers().get("location").and_then(|value| value.to_str().ok());
                if let Some(next) = location.and_then(|location| url.join(location).ok()) {
                    redirects += 1;
                    if !is_same_server(&url, &next) {
                        if !matches!(request.method, Method::GET) {
                            return Err(Error::Rejected(format!(
                                "the request was redirected to another server ({}:{})",
                                next.host_str().unwrap_or("unknown"),
                                next.port_or_known_default().unwrap_or_default()
                            )));
                        }
                        request.auth = Auth::None;
                        request.secret_headers.clear();
                        authorization = None;
                    }
                    url = next;
                    challenged = false;
                    continue;
                }
            }
            return read_bounded(response).await;
        }
    }

    async fn attempt(
        &self,
        request: &Request,
        url: &Url,
        authorization: Option<&HeaderValue>,
        probe: bool,
    ) -> Result<reqwest::Response> {
        let mut headers = HeaderMap::new();
        for (name, value) in &request.headers {
            headers.insert(HeaderName::from_static(name), header_value(value)?);
        }
        let mut secret = |name: HeaderName, value: &str| -> Result<()> {
            let mut value = header_value(value)?;
            value.set_sensitive(true);
            headers.insert(name, value);
            Ok(())
        };
        for (name, value) in &request.secret_headers {
            secret(HeaderName::from_static(name), value.expose())?;
        }
        match &request.auth {
            Auth::Header(name, key) => secret(HeaderName::from_static(name), key.expose())?,
            Auth::Bearer(token) => secret(AUTHORIZATION, &format!("Bearer {}", token.expose()))?,
            Auth::None | Auth::Digest { .. } => {}
        }
        if let Some(value) = authorization {
            headers.insert(AUTHORIZATION, value.clone());
        }
        let mut builder = self.client.request(request.method.clone(), url.clone());
        if probe {
            headers.insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
        } else {
            let transfer = request.transfer.clone();
            match &request.body {
                Body::Empty if request.method == Method::GET => {}
                Body::Empty => {
                    headers.insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
                }
                Body::Bytes(content_type, data) => {
                    headers.entry(CONTENT_TYPE).or_insert(HeaderValue::from_static(content_type));
                    builder = builder.body(data.clone());
                }
                Body::File(content_type, file) => {
                    if let Some(content_type) = content_type {
                        headers.entry(CONTENT_TYPE).or_insert(HeaderValue::from_static(content_type));
                    }
                    headers.insert(CONTENT_LENGTH, file.total().into());
                    let segments = VecDeque::from([Segment::File(file.clone())]);
                    builder = builder.body(reqwest::Body::wrap_stream(stream(segments, transfer)));
                }
                Body::Multipart(parts) => {
                    let boundary = format!(
                        "------------------------{}",
                        &uuid::Uuid::new_v4().simple().to_string()[..22]
                    );
                    let (segments, length) = multipart(parts, &boundary);
                    headers.insert(
                        CONTENT_TYPE,
                        header_value(&format!("multipart/form-data; boundary={boundary}"))?,
                    );
                    headers.insert(CONTENT_LENGTH, length.into());
                    builder = builder.body(reqwest::Body::wrap_stream(stream(segments, transfer)));
                }
            }
        }
        builder.headers(headers).send().await.map_err(|error| self.classify(url, error))
    }

    fn classify(&self, url: &Url, error: reqwest::Error) -> Error {
        if let Some(refusal) = self.tls.take_refusal() {
            return refusal;
        }
        let host = url.host_str().unwrap_or_default();
        let timed_out = error.is_timeout();
        let connecting = error.is_connect();
        let mut chain = Vec::new();
        let mut io = None;
        let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(&error);
        while let Some(cause) = source {
            chain.push(cause.to_string());
            if let Some(found) = cause.downcast_ref::<std::io::Error>() {
                if let Some(LocalFile(message)) = found.get_ref().and_then(|inner| inner.downcast_ref()) {
                    return Error::File(std::io::Error::other(message.clone()));
                }
                io = Some(found.kind());
            }
            if cause.is::<rustls::Error>() {
                return Error::Tls(cause.to_string());
            }
            source = cause.source();
        }
        let detail = chain.last().cloned().unwrap_or_else(|| "request failed".into());
        if timed_out || io == Some(std::io::ErrorKind::TimedOut) {
            Error::Timeout(crate::net::CONNECT_TIMEOUT)
        } else if chain.iter().any(|cause| cause.contains("dns error")) {
            Error::Unresolved(host.to_owned())
        } else if connecting {
            Error::Connection { host: host.to_owned(), detail }
        } else {
            Error::Disconnected(detail)
        }
    }
}

/// Whether credentials for one address may go to another, to which its server redirects. Another port can be another
/// program of another user. The step from HTTP to HTTPS is the exception that many servers need.
fn is_same_server(from: &Url, to: &Url) -> bool {
    let place = |url: &Url| (url.scheme().to_owned(), url.port_or_known_default());
    let (http, https) = (("http".into(), Some(80)), ("https".into(), Some(443)));
    from.host() == to.host() && (place(from) == place(to) || (place(from), place(to)) == (http, https))
}

/// Fails `work` when it neither sends nor finishes for too long.
async fn watch_progress<T>(transfer: &Transfer, work: impl Future<Output = Result<T>>) -> Result<T> {
    let mut progress = transfer.progress();
    let mut work = std::pin::pin!(work);
    loop {
        let now = *progress.borrow_and_update();
        let limit = if now.total > 0 && now.sent >= now.total { PROCESSING_TIMEOUT } else { STALL_TIMEOUT };
        tokio::select! {
            biased;
            outcome = &mut work => return outcome,
            changed = tokio::time::timeout(limit, progress.changed()) => {
                if changed.is_err() {
                    return Err(Error::Timeout(limit));
                }
            }
        }
    }
}

fn header_value(value: &str) -> Result<HeaderValue> {
    HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
        Error::InvalidConfig("a name or credential contains a line break or control character".into())
    })
}

fn answer_challenge(
    headers: &HeaderMap,
    request: &Request,
    url: &Url,
    user: &str,
    password: &Secret,
) -> Result<Option<HeaderValue>> {
    let challenge = headers
        .get_all("www-authenticate")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("digest")));
    let Some(challenge) = challenge else { return Ok(None) };
    let mut prompt =
        digest_auth::parse(challenge).map_err(|error| Error::malformed(format!("login: {error}")))?;
    let uri = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let method = match request.method {
        Method::POST => digest_auth::HttpMethod::POST,
        Method::PUT => digest_auth::HttpMethod::PUT,
        _ => digest_auth::HttpMethod::GET,
    };
    let context =
        digest_auth::AuthContext::new_with_method(user, password.expose(), uri, None::<&[u8]>, method);
    let answer = prompt.respond(&context).map_err(|error| Error::malformed(format!("login: {error}")))?;
    let mut value = header_value(&answer.to_header_string())?;
    value.set_sensitive(true);
    Ok(Some(value))
}

async fn read_bounded(response: reqwest::Response) -> Result<Response> {
    let status = response.status().as_u16();
    if response.content_length().is_some_and(|length| length > MAX_ANSWER as u64) {
        return Err(Error::TooLarge { limit: MAX_ANSWER });
    }
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|error| Error::Disconnected(error.without_url().to_string()))?;
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(Error::TooLarge { limit: MAX_ANSWER });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Response { status, body })
}

enum Segment {
    Memory(Bytes),
    File(FileSlice),
    Open(tokio::fs::File, u64),
}

/// Marks an I/O error as coming from the local file, not from the network.
#[derive(Debug)]
struct LocalFile(String);

impl std::fmt::Display for LocalFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocalFile {}

fn local(error: std::io::Error) -> std::io::Error {
    std::io::Error::other(LocalFile(error.to_string()))
}

/// Produces the body chunk by chunk, so memory use does not depend on the size of the file.
fn stream(
    segments: VecDeque<Segment>,
    transfer: Option<Transfer>,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    futures_util::stream::try_unfold((segments, transfer), |(mut segments, transfer)| async move {
        loop {
            match segments.pop_front() {
                None => return Ok(None),
                Some(Segment::Memory(data)) if data.is_empty() => {}
                Some(Segment::Memory(data)) => return Ok(Some((data, (segments, transfer)))),
                Some(Segment::File(slice)) => {
                    let mut file = tokio::fs::File::open(&slice.path).await.map_err(local)?;
                    if slice.offset > 0 {
                        file.seek(std::io::SeekFrom::Start(slice.offset)).await.map_err(local)?;
                    }
                    if let Some(transfer) = &transfer {
                        transfer.advance(slice.prefix.len() as u64);
                    }
                    segments.push_front(Segment::Open(file, slice.len));
                    segments.push_front(Segment::Memory(slice.prefix));
                }
                Some(Segment::Open(_, 0)) => {}
                Some(Segment::Open(mut file, left)) => {
                    let mut chunk = bytes::BytesMut::with_capacity(left.min(READ_CHUNK as u64) as usize);
                    let read = (&mut file)
                        .take(left.min(READ_CHUNK as u64))
                        .read_buf(&mut chunk)
                        .await
                        .map_err(local)?;
                    if read == 0 {
                        return Err(local(std::io::Error::other(
                            "the file became shorter while it was uploaded",
                        )));
                    }
                    if let Some(transfer) = &transfer {
                        transfer.advance(read as u64);
                    }
                    segments.push_front(Segment::Open(file, left - read as u64));
                    return Ok(Some((chunk.freeze(), (segments, transfer))));
                }
            }
        }
    })
}

/// Lays a form out exactly like libcurl.
fn multipart(parts: &[(String, Part)], boundary: &str) -> (VecDeque<Segment>, u64) {
    // libcurl writes non-ASCII names as they are, which is what the printers' firmware expects.
    let escape = |name: &str| name.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
    let mut segments = VecDeque::new();
    let mut length = 0;
    let mut pending = String::new();
    for (name, part) in parts {
        pending
            .push_str(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"", escape(name)));
        match part {
            Part::Text(value) => pending.push_str(&format!("\r\n\r\n{value}\r\n")),
            Part::File { name, file } => {
                pending.push_str(&format!(
                    "; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
                    escape(name)
                ));
                length += pending.len() as u64 + file.total();
                segments.push_back(Segment::Memory(std::mem::take(&mut pending).into()));
                segments.push_back(Segment::File(file.clone()));
                pending.push_str("\r\n");
            }
        }
    }
    pending.push_str(&format!("--{boundary}--\r\n"));
    length += pending.len() as u64;
    segments.push_back(Segment::Memory(pending.into()));
    (segments, length)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_has_a_limited_number_of_values() {
        let list = |count: usize| format!("[{}1]", "{\"a\":1},".repeat(count));
        assert_eq!(read_json(list(100_000).as_bytes()).unwrap().as_array().unwrap().len(), 100_001);
        assert!(read_json(list(900_000).as_bytes()).is_err());
        let answer = Response { status: 200, body: list(900_000).into() };
        assert!(matches!(answer.json(), Err(Error::Malformed(_))));
    }

    fn envelope(code: u16, message: &str, traceback: &str) -> String {
        json!({"error": {"code": code, "message": message, "traceback": traceback}}).to_string()
    }

    fn raised(code: u16, message: &str, detail: &str) -> String {
        let detail = if detail.is_empty() { String::new() } else { format!(" ({detail})") };
        let traceback = format!(
            "Traceback (most recent call last):\n  ...\ntornado.web.HTTPError: HTTP {code}: {message}{detail}\n"
        );
        envelope(code, message, &traceback)
    }

    fn text(status: u16, body: &str) -> String {
        match error_of(status, body) {
            Error::Http { message, .. } | Error::Unauthorized(message) => message,
            other => panic!("{other:?}"),
        }
    }

    // The cases of the reference's tests/slic3rutils/test_printhost.cpp.
    #[test]
    fn klipper_errors_show_the_cause_instead_of_a_traceback() {
        let busy = raised(403, "Forbidden", "File is loaded, upload not permitted");
        assert_eq!(text(403, &busy), "Forbidden (File is loaded, upload not permitted)");
        assert!(matches!(error_of(403, &busy), Error::Http { status: 403, .. }));
        let nested = "Directory does not exist (/home/pi/gcodes/plate (1).gcode)";
        assert_eq!(text(400, &raised(400, "Bad Request", nested)), format!("Bad Request ({nested})"));
        let repeated = raised(403, "Forbidden", "Forbidden zone: access denied");
        assert_eq!(text(403, &repeated), "Forbidden (Forbidden zone: access denied)");
        assert_eq!(text(401, &raised(401, "Unauthorized", "Unauthorized")), "Unauthorized");
        assert_eq!(text(503, &raised(503, "Klippy is not ready", "")), "Klippy is not ready");
        assert_eq!(
            text(507, &raised(507, "Insufficient Storage", "disk 100% full")),
            "Insufficient Storage (disk 100% full)"
        );
    }

    #[test]
    fn klipper_exceptions_show_type_and_message() {
        let frame =
            "Traceback (most recent call last):\n  File \"/a.py\", line 1, in write\n    self._write(data)\n";
        let full = "Internal Server Error (OSError: [Errno 28] No space left on device)";
        let plain = format!("{frame}OSError: [Errno 28] No space left on device\n");
        assert_eq!(text(500, &envelope(500, "Internal Server Error", &plain)), full);
        let chained = format!(
            "{frame}tornado.web.HTTPError: HTTP 500: Internal Server Error (Database locked)\n\nDuring handling:\n\n{plain}"
        );
        assert_eq!(text(500, &envelope(500, "Internal Server Error", &chained)), full);
        let bare = "OSError: [Errno 28] No space left on device";
        assert_eq!(text(500, &envelope(500, "Internal Server Error", bare)), full);
        assert_eq!(text(500, &envelope(500, "Internal Server Error", "\n \n")), "Internal Server Error");
    }

    #[test]
    fn other_errors_are_reduced_to_their_reason() {
        assert_eq!(text(404, r#"{"error": "File not found"}"#), "File not found");
        assert_eq!(
            text(409, r#"{"title": "Conflict", "message": "Printer is printing"}"#),
            "Printer is printing"
        );
        assert_eq!(text(502, "<html><head><title>502 Bad Gateway</title></head></html>"), "Bad Gateway");
        assert_eq!(text(500, ""), "Internal Server Error");
        assert_eq!(text(500, &"x".repeat(9999)).chars().count(), 301);
        assert!(matches!(error_of(403, "Invalid API key"), Error::Unauthorized(_)));
    }

    #[test]
    fn forms_have_the_announced_length() {
        let body = Form::new().text("print", "true").text("a\"b", "ü").body();
        let Body::Multipart(parts) = body else { unreachable!() };
        let (segments, length) = multipart(&parts, "B");
        let text: Vec<u8> = segments
            .into_iter()
            .flat_map(|segment| match segment {
                Segment::Memory(data) => data.to_vec(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(text.len() as u64, length);
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "--B\r\nContent-Disposition: form-data; name=\"print\"\r\n\r\ntrue\r\n\
             --B\r\nContent-Disposition: form-data; name=\"a%22b\"\r\n\r\nü\r\n--B--\r\n"
        );
    }

    #[test]
    fn credentials_stay_with_their_server() {
        let is_same =
            |from: &str, to: &str| is_same_server(&Url::parse(from).unwrap(), &Url::parse(to).unwrap());
        assert!(is_same("http://p.lan/a", "http://p.lan:80/b"));
        assert!(is_same("http://p.lan/a", "https://p.lan/a"));
        for (from, to) in [
            ("http://p.lan", "http://p.lan:8080"),
            ("http://p.lan", "https://p.lan:8443"),
            ("http://p.lan:5000", "https://p.lan"),
            ("https://p.lan", "http://p.lan"),
            ("https://p.lan:80", "http://p.lan"),
            ("http://p.lan", "http://q.lan"),
        ] {
            assert!(!is_same(from, to), "{from} {to}");
        }
    }
}
