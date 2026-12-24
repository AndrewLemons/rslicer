//! 3DPrinterOS. The session comes from [`crate::login::threedprinteros`].

use async_trait::async_trait;
use serde_json::Value;

use super::{Site, prepare, text_of};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, Form};
use crate::printer::{
    Capabilities, Device, DeviceInfo, HostKind, Printer, PrinterConfig, UploadJob, Uploaded,
};
use crate::secret::{Credentials, Secret};
use crate::transfer::Transfer;

const SOFTWARE: &str = "OrcaSlicer";

pub struct ThreeDPrinterOs {
    site: Site,
    session: Secret,
    model: String,
    printer_type: String,
}

/// Sends a form and unwraps `{"result": bool, "message": …}`. Orca: 3DPrinterOS.cpp::send_form
pub(crate) async fn call(site: &Site, path: &str, fields: &[(&str, &str)]) -> Result<Value> {
    unwrap(site.json(site.post(path, Body::form(fields.iter().copied()))?).await?)
}

fn unwrap(mut answer: Value) -> Result<Value> {
    let ok = match answer.get("result") {
        Some(Value::Bool(ok)) => *ok,
        Some(Value::String(text)) => text == "true",
        _ => return Err(Error::Malformed("no result in the answer".into())),
    };
    let message = answer.get_mut("message").map(Value::take).unwrap_or_default();
    if ok {
        Ok(message)
    } else {
        Err(Error::Rejected(excerpt(message.as_str().unwrap_or("the request failed"))))
    }
}

impl ThreeDPrinterOs {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        Ok(Self {
            site: Site::new(config, Auth::None)?.default_scheme("https"),
            session: credentials.api_key,
            model: config.model.clone(),
            printer_type: config.device.clone(),
        })
    }

    async fn check_session(&self) -> Result<()> {
        if self.session.is_empty() {
            return Err(Error::Unauthorized("log in to 3DPrinterOS first".into()));
        }
        match call(&self.site, "apiglobal/check_session", &[("session", self.session.expose())]).await {
            Err(Error::Rejected(reason)) => Err(Error::Unauthorized(reason)),
            other => other.map(drop),
        }
    }

    async fn projects(&self) -> Result<Vec<(String, String)>> {
        let list = call(&self.site, "apiglobal/get_projects", &[("session", self.session.expose())]).await?;
        Ok(entries(&list, "name"))
    }
}

/// `(id, label)` of every entry. The service sends lists as arrays or as objects with numbered keys.
fn entries(list: &Value, label: &str) -> Vec<(String, String)> {
    let entry = |value: &Value| Some((text_of(value.get("id")?)?, text_of(value.get(label)?)?));
    match list {
        Value::Array(list) => list.iter().take(5000).filter_map(entry).collect(),
        Value::Object(list) => list.values().take(5000).filter_map(entry).collect(),
        _ => Vec::new(),
    }
}

#[async_trait]
impl Printer for ThreeDPrinterOs {
    fn kind(&self) -> HostKind {
        HostKind::ThreeDPrinterOs
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            groups: true,
            devices: true,
            accepts_3mf: true,
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        self.check_session().await?;
        Ok(DeviceInfo { name: "3DPrinterOS".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        transfer.guard(self.check_session()).await?;
        if self.printer_type.is_empty() {
            return Err(Error::InvalidConfig("choose a printer type for 3DPrinterOS".into()));
        }
        let mut form = Form::new()
            .text("session", self.session.expose())
            .text("upload_type_id", "7")
            .text("upload_soft_name", SOFTWARE)
            .text("zip", "false")
            .file("file", job.file_name(), file);
        if !job.group.is_empty() {
            let projects = transfer.guard(self.projects()).await?;
            form = match projects.into_iter().find(|(_, name)| *name == job.group) {
                Some((id, _)) => form.text("project_id", id),
                None => form.text("project_name", &*job.group).text("project_color", "grey"),
            };
        }
        let answer =
            self.site.send(self.site.post("apiglobal/upload", form.body())?.transfer(transfer)).await?;
        let id = unwrap(answer.json()?)?.get("file_id").and_then(text_of);
        let id = id.ok_or_else(|| Error::Malformed("no file id in the answer".into()))?;

        // The file is usable without this, so a failure is only reported.
        let field = |name: &str| format!("updates[{id}][{name}]");
        let update = [
            ("session", self.session.expose()),
            (&*field("ptype"), &*self.printer_type),
            (&*field("gtype"), SOFTWARE),
            (&*field("zip"), "false"),
        ];
        let message =
            call(&self.site, "apiglobal/file_update", &update).await.err().map(|error| error.to_string());
        let three_mf = job.file_name().to_ascii_lowercase().ends_with(".3mf");
        let open_url = if job.prints() && !three_mf {
            Some(self.site.url(&format!("quickprint?file_id={}", crate::net::encode(&id)))?)
        } else {
            None
        };
        Ok(Uploaded { path: job.file_name().to_owned(), started: false, message, open_url })
    }

    async fn groups(&self) -> Result<Vec<String>> {
        Ok(self.projects().await?.into_iter().map(|(_, name)| name).collect())
    }

    /// The printer types of the account; the service assigns the job to an actual printer.
    async fn devices(&self) -> Result<Vec<Device>> {
        let mut fields = vec![("session", self.session.expose())];
        if !self.model.is_empty() {
            fields.extend([("description", &*self.model), ("software_version", SOFTWARE)]);
        }
        let list = call(&self.site, "apiglobal/get_printer_types", &fields).await?;
        Ok(entries(&list, "description").into_iter().map(|(id, name)| Device { id, name }).collect())
    }
}
