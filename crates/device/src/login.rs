//! Ways to obtain a key that the user cannot simply type in.

use std::time::Duration;

use serde_json::Value;
use url::Url;

use crate::error::{Error, Result};
use crate::hosts::{Site, threedprinteros::call};
use crate::http::{Auth, Form};
use crate::net::encode;
use crate::printer::PrinterConfig;
use crate::secret::Secret;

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
