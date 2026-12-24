//! Repetier-Server.

use async_trait::async_trait;
use serde_json::Value;

use super::{Site, prepare};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Form};
use crate::net::encode;
use crate::printer::{
    Capabilities, Device, DeviceInfo, HostKind, Printer, PrinterConfig, UploadJob, Uploaded,
};
use crate::secret::Credentials;
use crate::transfer::Transfer;

/// How the server's unnamed group is shown.
const DEFAULT_GROUP: &str = "Default";

pub struct Repetier {
    site: Site,
    slug: String,
}

impl Repetier {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let auth = Auth::Header("x-api-key", credentials.api_key);
        Ok(Self { site: Site::new(config, auth)?, slug: config.device.trim().to_owned() })
    }

    fn slug(&self) -> Result<String> {
        if self.slug.is_empty() {
            return Err(Error::InvalidConfig("choose one of the server's printers".into()));
        }
        Ok(encode(&self.slug))
    }
}

#[async_trait]
impl Printer for Repetier {
    fn kind(&self) -> HostKind {
        HostKind::Repetier
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { print_after_upload: true, groups: true, devices: true, ..Capabilities::default() }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let answer = self.site.json(self.site.get("printer/info")?).await?;
        let text = |name: &str| answer.get(name).and_then(Value::as_str);
        let (name, software) = (text("name"), text("software"));
        // Versions before 0.90 do not report `software`. Orca: Repetier.cpp::validate_repetier
        let valid = match (software, name) {
            (Some(software), _) => software == "Repetier-Server",
            (None, Some(name)) => name.starts_with("Repetier"),
            (None, None) => true,
        };
        if !valid {
            let found = excerpt(software.or(name).unwrap_or_default());
            return Err(Error::WrongDevice { expected: "Repetier-Server", found });
        }
        Ok(DeviceInfo {
            name: excerpt(name.unwrap_or("Repetier-Server")),
            firmware: excerpt(text("version").unwrap_or_default()),
            ..DeviceInfo::default()
        })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let slug = self.slug()?;
        transfer.guard(self.test()).await?;
        let path = if job.prints() { format!("printer/job/{slug}") } else { format!("printer/model/{slug}") };
        let mut form = Form::new();
        if !job.group.is_empty() && job.group != DEFAULT_GROUP {
            form = form.text("group", &*job.group);
        }
        if job.prints() {
            form = form.text("name", job.file_name()).text("autostart", "true");
        }
        let body = form.text("a", "upload").file("filename", job.file_name(), file).body();
        self.site.send(self.site.post(&path, body)?.transfer(transfer)).await?;
        Ok(Uploaded { path: job.file_name().to_owned(), started: job.prints(), ..Uploaded::default() })
    }

    async fn groups(&self) -> Result<Vec<String>> {
        let body = Form::new().text("a", "listModelGroups").body();
        let answer = self.site.json(self.site.post(&format!("printer/api/{}", self.slug()?), body)?).await?;
        let names = answer.get("groupNames").and_then(Value::as_array);
        let names = names.ok_or_else(|| Error::Malformed("no groups in the answer".into()))?;
        let names = names.iter().filter_map(Value::as_str).take(1000);
        Ok(names.map(|name| if name == "#" { DEFAULT_GROUP.to_owned() } else { excerpt(name) }).collect())
    }

    async fn devices(&self) -> Result<Vec<Device>> {
        let answer = self.site.json(self.site.get("printer/list")?).await?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(Error::Rejected(excerpt(error)));
        }
        let list = answer.get("data").and_then(Value::as_array);
        let list = list.ok_or_else(|| Error::Malformed("no printers in the answer".into()))?;
        let device = |entry: &Value| {
            let id = excerpt(entry.get("slug")?.as_str()?);
            let name = entry.get("name").and_then(Value::as_str).map_or_else(|| id.clone(), excerpt);
            Some(Device { id, name })
        };
        Ok(list.iter().take(1000).filter_map(device).collect())
    }
}
