//! Obico, self-hosted or as a service. The key is an OAuth token; see [`crate::login::obico_url`].

use async_trait::async_trait;
use serde_json::Value;

use super::{Site, prepare, text_of, yes_no};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Form};
use crate::printer::{
    Capabilities, Device, DeviceInfo, HostKind, Printer, PrinterConfig, UploadJob, Uploaded,
};
use crate::secret::Credentials;
use crate::transfer::Transfer;

pub struct Obico {
    site: Site,
    printer: String,
}

impl Obico {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        if credentials.api_key.is_empty() {
            return Err(Error::Unauthorized("log in to Obico first".into()));
        }
        // Profiles of the reference store the printer as "name [id]".
        let device = config.device.trim();
        let id = device.strip_suffix(']').and_then(|rest| rest.rsplit_once('[')).map_or(device, |(_, id)| id);
        Ok(Self { site: Site::new(config, Auth::Bearer(credentials.api_key))?, printer: id.to_owned() })
    }
}

#[async_trait]
impl Printer for Obico {
    fn kind(&self) -> HostKind {
        HostKind::Obico
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { print_after_upload: true, devices: true, ..Capabilities::default() }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        self.site.send(self.site.get("api/v1/version/")?).await?;
        Ok(DeviceInfo { name: "Obico".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        transfer.guard(self.test()).await?;
        let body = Form::new()
            .text("print", yes_no(job.prints()))
            .text("path", job.folder())
            .text("printer_id", &*self.printer)
            .text("filename", job.file_name())
            .file("file", job.file_name(), file)
            .body();
        self.site.send(self.site.post("api/v1/g_code_files/", body)?.transfer(transfer)).await?;
        Ok(Uploaded { path: job.remote_name.clone(), started: job.prints(), ..Uploaded::default() })
    }

    async fn devices(&self) -> Result<Vec<Device>> {
        let answer = self.site.json(self.site.get("api/v1/printers/")?).await?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(Error::Rejected(excerpt(error)));
        }
        let list = answer.as_array().ok_or_else(|| Error::Malformed("no printers in the answer".into()))?;
        let device = |entry: &Value| {
            Some(Device { id: text_of(entry.get("id")?)?, name: excerpt(entry.get("name")?.as_str()?) })
        };
        Ok(list.iter().take(1000).filter_map(device).collect())
    }
}
