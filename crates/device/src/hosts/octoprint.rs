//! OctoPrint and the services that speak its upload protocol: AstroBox, PrusaLink, Prusa Connect and the SL1.

use async_trait::async_trait;
use serde_json::Value;

use super::{Site, prepare, yes_no};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, Form, Request};
use crate::net::encode_path;
use crate::printer::{
    AfterUpload, Capabilities, DeviceInfo, HostKind, Printer, PrinterConfig, Storage, UploadJob, Uploaded,
};
use crate::secret::Credentials;
use crate::status::Nozzle;
use crate::transfer::Transfer;

const API_KEY: &str = "x-api-key";

pub struct OctoPrint {
    kind: HostKind,
    site: Site,
}

struct Version {
    info: DeviceInfo,
    /// PrusaLink's newer API takes the file as the body of a PUT.
    put: bool,
}

impl OctoPrint {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let login =
            config.kind == HostKind::PrusaLink && credentials.api_key.is_empty() && !config.user.is_empty();
        let auth = if login {
            Auth::Digest { user: config.user.clone(), password: credentials.password }
        } else {
            Auth::Header(API_KEY, credentials.api_key)
        };
        Ok(Self { kind: config.kind, site: Site::new(config, auth)? })
    }

    /// Orca: OctoPrint.cpp::validate_version_text and its overrides
    fn accepts(&self, text: Option<&str>) -> bool {
        let starts =
            |names: &[&str]| text.is_some_and(|text| names.iter().any(|name| text.starts_with(name)));
        match self.kind {
            HostKind::PrusaLink | HostKind::PrusaConnect => starts(&["PrusaLink", "OctoPrint"]),
            HostKind::Sl1 => starts(&["Prusa SLA"]),
            HostKind::AstroBox => text.is_none() || starts(&["AstroBox"]),
            _ => text.is_none() || starts(&["OctoPrint"]),
        }
    }

    async fn version(&self) -> Result<Version> {
        let answer = self.site.json(self.site.get("api/version")?).await?;
        if answer.get("api").is_none() {
            return Err(Error::Malformed("no API version in the answer".into()));
        }
        let text = answer.get("text").and_then(Value::as_str);
        if !self.accepts(text) {
            let found = excerpt(text.unwrap_or("OctoPrint"));
            return Err(Error::WrongDevice { expected: self.kind.label(), found });
        }
        let put = answer.pointer("/capabilities/upload-by-put").is_some_and(truthy);
        let firmware = answer.get("server").and_then(Value::as_str).map(excerpt).unwrap_or_default();
        let info = DeviceInfo { name: excerpt(text.unwrap_or_default()), firmware, ..DeviceInfo::default() };
        Ok(Version { info, put: put && matches!(self.kind, HostKind::PrusaLink | HostKind::PrusaConnect) })
    }
}

/// Firmware versions disagree on whether flags are JSON booleans or text.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::String(text) => matches!(text.as_str(), "true" | "1"),
        Value::Number(number) => number.as_i64() == Some(1),
        _ => false,
    }
}

#[async_trait]
impl Printer for OctoPrint {
    fn kind(&self) -> HostKind {
        self.kind
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: self.kind != HostKind::Sl1,
            queue_after_upload: self.kind == HostKind::PrusaConnect,
            storages: self.kind == HostKind::PrusaLink,
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        Ok(self.version().await?.info)
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        // OctoPrint's profiles have a size too, but nobody who does not need it changes it from 0.4.
        if self.kind != HostKind::PrusaLink {
            return Err(Error::Unsupported("reading the nozzle size"));
        }
        let info = self.site.json(self.site.get("api/v1/info")?).await?;
        Ok(vec![Nozzle::of_diameter(info.get("nozzle_diameter").and_then(Value::as_f64))])
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        // Asking first avoids sending a large file just to learn that the key is wrong.
        let version = transfer.guard(self.version()).await?;
        let path = job.remote_name.trim_start_matches('/').to_owned();
        let prusa = matches!(self.kind, HostKind::PrusaLink | HostKind::PrusaConnect | HostKind::Sl1);
        let storage = match job.storage.as_str() {
            "" => "/local".to_owned(),
            _ if !prusa => "/local".to_owned(),
            storage => format!("/{}", encode_path(storage.trim_start_matches('/'))),
        };

        let request = if version.put {
            let url = self.site.url(&format!("api/v1/files{storage}/{}", encode_path(&path)))?;
            let request = Request::put(url, Body::File(Some("text/x.gcode"), file)).header("overwrite", "?1");
            // RFC 8941 booleans; absent means no.
            if job.prints() { request.header("print-after-upload", "?1") } else { request }
        } else {
            let mut form = Form::new();
            match self.kind {
                HostKind::PrusaConnect => match job.after {
                    AfterUpload::Print => form = form.text("to_print", "True"),
                    AfterUpload::Queue => form = form.text("to_queue", "True"),
                    AfterUpload::Nothing | AfterUpload::Simulate => {}
                },
                _ => form = form.text("print", yes_no(job.prints())),
            }
            form = form.text("path", job.folder());
            if self.kind == HostKind::OctoPrint {
                form = form.maybe("plateindex", job.plate.map(|plate| plate.to_string()));
            }
            let request = Request::post(
                self.site.url(&format!("api/files{storage}"))?,
                form.file("file", job.file_name(), file).body(),
            );
            if self.kind == HostKind::PrusaConnect {
                request.header("accept-language", "en")
            } else {
                request
            }
        };
        let answer = self.site.send(request.auth(&self.site.auth).transfer(transfer)).await?;
        // Prusa Connect explains in the body what happens next, for example that the printer is offline.
        let message = (self.kind == HostKind::PrusaConnect)
            .then(|| excerpt(&answer.text()))
            .filter(|message| !message.is_empty());
        Ok(Uploaded { path, started: job.prints(), message, open_url: None })
    }

    async fn storages(&self) -> Result<Vec<Storage>> {
        if self.kind != HostKind::PrusaLink {
            return Err(Error::Unsupported("choosing a storage"));
        }
        let request = self.site.get("api/v1/storage")?.header("accept-language", "en");
        let answer = match self.site.json(request).await {
            // Older firmware has no storage API and always uses its default.
            Err(Error::Http { .. }) => return Err(Error::Unsupported("choosing a storage")),
            other => other?,
        };
        let list = answer.get("storage_list").and_then(Value::as_array);
        let list = list.ok_or_else(|| Error::Malformed("no storage list in the answer".into()))?;
        let mut usable = Vec::new();
        let mut unusable = Vec::new();
        for entry in list.iter().take(64) {
            let Some(path) = entry.get("path").and_then(Value::as_str) else { continue };
            if entry.get("available").is_some_and(|available| !truthy(available)) {
                continue;
            }
            // PrusaLink 0.7.0RC2 calls it "ro".
            let read_only = entry.get("read_only").or_else(|| entry.get("ro")).is_some_and(truthy);
            let free = entry
                .get("free_space")
                .and_then(|free| free.as_i64().or_else(|| free.as_str()?.parse().ok()));
            if read_only {
                unusable.push(format!("{} is read-only", excerpt(path)));
            } else if free.is_some_and(|free| free <= 0) {
                unusable.push(format!("{} has no free space", excerpt(path)));
            } else {
                usable.push(Storage {
                    path: excerpt(path),
                    name: entry.get("name").and_then(Value::as_str).map(excerpt).unwrap_or_default(),
                    free_bytes: free.map(|free| free as u64),
                });
            }
        }
        if usable.is_empty() && !unusable.is_empty() {
            return Err(Error::Rejected(format!("no suitable storage: {}", unusable.join(", "))));
        }
        Ok(usable)
    }
}
