//! Ways to obtain a key that the user cannot simply type in.

use std::time::Duration;

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::error::{Error, Result, excerpt};
use crate::hosts::{Site, threedprinteros::call};
use crate::http::{Auth, Form, Http, Request};
use crate::net::encode;
use crate::printer::PrinterConfig;
use crate::secret::Secret;
use crate::tls::{Tls, Trust};

/// The public OAuth client registered for the reference; the service offers no other for slicers.
pub(crate) const SIMPLYPRINT_CLIENT: &str = "simplyprintorcaslicer";
const SIMPLYPRINT_SCOPES: &str = "user.read files.temp_upload";
const CALLBACK_PORT: u16 = 21328;

/// The result of an OAuth login. Store as `ApiKey` and `RefreshToken`.
#[derive(Debug, Clone, Default)]
pub struct Tokens {
    pub access: Secret,
    pub refresh: Secret,
}

impl Tokens {
    /// Orca: OAuthJob.cpp::parse_token_response
    pub(crate) fn parse(answer: &Value) -> Result<Self> {
        let text = |name: &str| answer.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
        match (text("access_token"), text("refresh_token")) {
            (Some(access), Some(refresh)) => Ok(Self { access: access.into(), refresh: refresh.into() }),
            _ => {
                Err(Error::Unauthorized(excerpt(text("error_description").unwrap_or("no token was issued"))))
            }
        }
    }
}

/// A login that continues in the user's browser: open [`Self::url`], then await [`Self::finish`].
pub struct SimplyPrintLogin {
    /// The page to open.
    pub url: String,
    listener: TcpListener,
    state: String,
    verifier: Secret,
    home: String,
    api: String,
    callback: String,
}

/// Starts a SimplyPrint login. It fails when another login is already waiting on this computer.
pub async fn simplyprint() -> Result<SimplyPrintLogin> {
    let listener = TcpListener::bind(("127.0.0.1", CALLBACK_PORT)).await.map_err(|error| {
        Error::Connection { host: format!("localhost:{CALLBACK_PORT}"), detail: error.to_string() }
    })?;
    Ok(SimplyPrintLogin::new(listener, "https://simplyprint.io", "https://api.simplyprint.io"))
}

impl SimplyPrintLogin {
    fn new(listener: TcpListener, home: &str, api: &str) -> Self {
        // Two random UUIDs carry 244 random bits from the operating system.
        let random = || format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let (state, verifier) = (random(), random());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let callback = format!("http://localhost:{CALLBACK_PORT}/callback");
        let url = format!(
            "{home}/panel/oauth2/authorize?client_id={SIMPLYPRINT_CLIENT}&redirect_uri={}&scope={}&response_type=code\
             &state={state}&code_challenge={challenge}&code_challenge_method=S256",
            encode(&callback),
            encode(SIMPLYPRINT_SCOPES),
        );
        Self { url, listener, state, verifier: verifier.into(), home: home.into(), api: api.into(), callback }
    }

    /// Waits for the browser to come back. Drop the future to cancel.
    pub async fn finish(self) -> Result<Tokens> {
        loop {
            let (mut stream, _) =
                self.listener.accept().await.map_err(|error| Error::network("localhost", error))?;
            // Browsers also ask for an icon or open spare connections.
            let Some(url) = read_target(&mut stream).await else { continue };
            if url.path() != "/callback" {
                let _ = stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }
            let outcome = self.redeem(&url).await;
            let answer = format!(
                "HTTP/1.1 302 Found\r\nLocation: {}/login-success\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                self.home
            );
            let _ = stream.write_all(answer.as_bytes()).await;
            let _ = stream.shutdown().await;
            return outcome;
        }
    }

    async fn redeem(&self, url: &Url) -> Result<Tokens> {
        let parameter =
            |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
        if parameter("state").as_deref() != Some(&*self.state) {
            return Err(Error::Unauthorized("the login answer does not belong to this login".into()));
        }
        let Some(code) = parameter("code").filter(|code| !code.is_empty()) else {
            let denied = parameter("error_code").as_deref() == Some("user_denied");
            let reason = if denied { "access was not granted" } else { "the login failed; please try again" };
            return Err(Error::Unauthorized(reason.into()));
        };
        let form = Form::new()
            .text("client_id", SIMPLYPRINT_CLIENT)
            .text("redirect_uri", &*self.callback)
            .text("grant_type", "authorization_code")
            .text("code", code)
            .text("code_verifier", self.verifier.expose())
            .text("scope", SIMPLYPRINT_SCOPES);
        let request =
            Request::post(format!("{}/oauth2/Token", self.api), form.body()).timeout(Duration::from_secs(10));
        let answer = Http::new(Tls::new(&Trust::default())?)?.exchange(request).await?;
        Tokens::parse(&answer.json()?)
    }
}

/// The target of an HTTP request, or `None` when it is not one.
async fn read_target(stream: &mut TcpStream) -> Option<Url> {
    let mut head = Vec::new();
    let reading = async {
        let mut chunk = [0; 1024];
        while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 16 << 10 {
            match stream.read(&mut chunk).await {
                Ok(read) if read > 0 => head.extend_from_slice(&chunk[..read]),
                _ => break,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), reading).await.ok()?;
    let head = String::from_utf8_lossy(&head);
    let mut words = head.lines().next()?.split(' ');
    if words.next() != Some("GET") {
        return None;
    }
    Url::parse("http://localhost").ok()?.join(words.next()?).ok()
}

/// The page on which the user logs in to an Obico server. It ends on a page whose address carries the key, which an
/// embedded browser can read with [`obico_token`].
pub fn obico_url(config: &PrinterConfig) -> Result<String> {
    let query = "o/authorize?response_type=token&client_id=OrcaSlicer&hide_navbar=true";
    crate::net::join(&config.address, "http", query)
}

/// The key in the address the Obico login ends on.
pub fn obico_token(url: &str) -> Option<Secret> {
    let url = Url::parse(url).ok()?;
    let fragment = url.fragment().unwrap_or_default();
    let mut pairs = url::form_urlencoded::parse(fragment.as_bytes()).chain(url.query_pairs());
    pairs
        .find(|(name, _)| name == "access_token")
        .map(|(_, token)| Secret::new(token))
        .filter(|token| !token.is_empty())
}

/// Asks an UltiMaker printer for access. The result is the user name for [`PrinterConfig::user`] and the password.
/// They become valid when the user confirms on the printer's screen; until then the connection test says so.
pub async fn ultimaker_request(config: &PrinterConfig) -> Result<(String, Secret)> {
    let site = Site::new(config, Auth::None)?;
    let form = Form::new()
        .text("application", "OrcaSlicer")
        .text("user", "OrcaSlicer")
        .text("OrcaSlicer", "OrcaSlicer");
    let answer = site.json(site.post("api/v1/auth/request", form.body())?).await?;
    let text = |name: &str| answer.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
    match (text("id"), text("key")) {
        (Some(id), Some(key)) => Ok((id.to_owned(), key.into())),
        _ => Err(Error::Malformed("no access key in the answer".into())),
    }
}

/// A 3DPrinterOS login: open [`Self::url`], let the user log in, then call [`Self::finish`].
pub struct ThreeDPrinterOsLogin {
    pub url: String,
    site: Site,
    token: Secret,
    retry: Duration,
}

/// Starts a 3DPrinterOS login.
pub async fn threedprinteros(config: &PrinterConfig) -> Result<ThreeDPrinterOsLogin> {
    let site = Site::new(config, Auth::None)?.default_scheme("https");
    let fields = [("app_type", "plugin"), ("app_name", "OrcaSlicer")];
    let token = call(&site, "apiglobal/generate_login_token", &fields).await?;
    let token = token.as_str().ok_or_else(|| Error::Malformed("no login token in the answer".into()))?;
    let url = site.url(&format!("noauth/apiglobal_login_with_token/{}", encode(token)))?;
    Ok(ThreeDPrinterOsLogin { url, site, token: token.into(), retry: Duration::from_millis(500) })
}

impl ThreeDPrinterOsLogin {
    /// The user's e-mail address and the session, to be stored as `ApiKey`.
    pub async fn finish(&self) -> Result<(String, Secret)> {
        // The service answers "not yet" until the user has logged in, which takes a person a while.
        let mut attempts = 600;
        let answer = loop {
            attempts -= 1;
            match call(&self.site, "apiglobal/login_with_token", &[("token", self.token.expose())]).await {
                Err(Error::Rejected(_)) if attempts > 0 => tokio::time::sleep(self.retry).await,
                other => break other?,
            }
        };
        let text = |name: &str| answer.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
        let session = text("session").ok_or_else(|| Error::Malformed("no session in the answer".into()))?;
        Ok((text("email").unwrap_or_default().to_owned(), session.into()))
    }
}
