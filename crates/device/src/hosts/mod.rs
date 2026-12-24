//! Print hosts: devices and services that take a file and perhaps start it.
//!
//! Each module holds only what is particular to its protocol; everything they share is in [`Site`] and
//! [`crate::http`].

pub mod creality;
pub mod duet;
pub mod elegoo;
pub mod esp3d;
pub mod flashair;
pub mod flashforge;
pub mod mks;
pub mod obico;
pub mod octoprint;
pub mod repetier;
pub mod simplyprint;
pub mod threedprinteros;
pub mod ultimaker;

#[cfg(test)]
mod transport_tests;

use serde_json::Value;

use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, FileSlice, Http, Request, Response};
use crate::printer::{AfterUpload, PrinterConfig, UploadJob};
use crate::tls::Tls;
use crate::transfer::Transfer;

/// An HTTP server at a user-supplied address with one way to log in.
#[derive(Clone)]
pub(crate) struct Site {
    pub http: Http,
    address: String,
    scheme: &'static str,
    pub auth: Auth,
}

impl Site {
    pub fn new(config: &PrinterConfig, auth: Auth) -> Result<Self> {
        Self::at(&config.address, config, auth)
    }

    pub fn at(address: &str, config: &PrinterConfig, auth: Auth) -> Result<Self> {
        crate::net::join(address, "http", "")?;
        Ok(Self {
            http: Http::new(Tls::new(&config.trust)?)?,
            address: address.trim().to_owned(),
            scheme: "http",
            auth,
        })
    }

    /// For addresses without a scheme.
    pub fn default_scheme(mut self, scheme: &'static str) -> Self {
        self.scheme = scheme;
        self
    }

    pub fn url(&self, path: &str) -> Result<String> {
        crate::net::join(&self.address, self.scheme, path)
    }

    pub fn host(&self) -> Result<String> {
        crate::net::host_name(&self.address)
    }

    pub fn get(&self, path: &str) -> Result<Request> {
        Ok(Request::get(self.url(path)?).auth(&self.auth))
    }

    pub fn post(&self, path: &str, body: Body) -> Result<Request> {
        Ok(Request::post(self.url(path)?, body).auth(&self.auth))
    }

    pub async fn send(&self, request: Request) -> Result<Response> {
        self.http.send(request).await
    }

    pub async fn json(&self, request: Request) -> Result<Value> {
        self.send(request).await?.json()
    }
}

/// Checks the job and opens its file; every upload starts here.
pub(crate) async fn prepare(job: &UploadJob, transfer: &Transfer) -> Result<FileSlice> {
    job.validate()?;
    let file = FileSlice::whole(&job.file).await?;
    transfer.begin(file.total());
    if transfer.is_cancelled() { Err(Error::Cancelled) } else { Ok(file) }
}

/// Wraps the failure of a start that follows a successful upload.
pub(crate) fn not_started(error: Error) -> Error {
    match error {
        Error::Cancelled => Error::Cancelled,
        error => Error::NotStarted(Box::new(error)),
    }
}

pub(crate) fn yes_no(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

impl UploadJob {
    pub(crate) fn prints(&self) -> bool {
        self.after == AfterUpload::Print
    }
}

/// Answers of the form `{"err": 0}`. Orca: PrintHost.cpp::get_err_code_from_body
pub(crate) fn check_err(response: &Response) -> Result<()> {
    let code = match serde_json::from_slice::<Value>(&response.body) {
        Err(_) => return Err(Error::Malformed(excerpt(&response.text()))),
        Ok(body) => match body.get("err") {
            None => 0,
            Some(err) => err.as_i64().or_else(|| err.as_str()?.trim().parse().ok()).unwrap_or(0),
        },
    };
    if code == 0 { Ok(()) } else { Err(Error::Rejected(excerpt(&response.text()))) }
}

/// Text or number as text, since services disagree about the type of their identifiers.
pub(crate) fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(crate::status::device_text(text)),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn err_codes_are_read_leniently() {
        let check = |body: &str| check_err(&Response { status: 200, body: body.into() });
        assert!(check(r#"{"err":0}"#).is_ok());
        assert!(check(r#"{"status":"ok"}"#).is_ok());
        assert!(check(r#"[1,2]"#).is_ok());
        assert!(matches!(check(r#"{"err":2}"#), Err(Error::Rejected(_))));
        for body in ["<html><body>proxy login required</body></html>", "", "{\"err\":"] {
            assert!(matches!(check(body), Err(Error::Malformed(_))), "{body}");
        }
    }
}
