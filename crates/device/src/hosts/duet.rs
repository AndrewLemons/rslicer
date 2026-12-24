//! Duet boards: RepRapFirmware's own web server (`rr_*`) and the Duet Software Framework (`machine/*`).

use async_trait::async_trait;

use super::{Site, check_err, not_started, prepare};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, Request, Response};
use crate::net::encode;
use crate::printer::{
    AfterUpload, Capabilities, DeviceInfo, HostKind, PrintOptions, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::safety;
use crate::secret::{Credentials, Secret};
use crate::status::Activity;
use crate::transfer::Transfer;

/// What libcurl labels a raw body with. The firmware ignores it, but some proxies in front of it do not.
const FORM: &str = "application/x-www-form-urlencoded";

pub struct Duet {
    site: Site,
    password: Secret,
}

#[derive(Clone, Copy, PartialEq)]
enum Firmware {
    RepRap,
    Framework,
}

impl Duet {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let password =
            [credentials.password, credentials.api_key].into_iter().find(|secret| !secret.is_empty());
        Ok(Self {
            site: Site::new(config, Auth::None)?,
            password: password.unwrap_or_else(|| "reprap".into()),
        })
    }

    async fn open(&self) -> Result<Firmware> {
        let path = format!("rr_connect?password={}&{}", encode(self.password.expose()), time());
        match self.site.send(self.site.get(&path)?).await {
            Ok(answer) => check_session(&answer).map(|()| Firmware::RepRap),
            // Not this firmware. Any other failure would repeat for the second request.
            Err(Error::Http { .. } | Error::Unauthorized(_)) => {
                self.site.send(self.site.get("machine/status")?).await.map(|_| Firmware::Framework)
            }
            Err(error) => Err(error),
        }
    }

    /// The board only has a few sessions; it would otherwise free this one after some seconds.
    async fn close(&self, firmware: Firmware) {
        if firmware == Firmware::RepRap
            && let Ok(request) = self.site.get("rr_disconnect")
        {
            let _ = self.site.send(request).await;
        }
    }

    /// Whether a print is running, paused prints included. `None` if the firmware is too old to tell; it then has to
    /// refuse a second print itself, but nobody would hear about it.
    async fn is_printing(&self, firmware: Firmware) -> Result<Option<bool>> {
        let (path, field) = match firmware {
            Firmware::Framework => ("machine/status", "/state/status"),
            Firmware::RepRap => ("rr_model?key=state.status", "/result"),
        };
        let answer = match self.site.send(self.site.get(path)?).await {
            Ok(answer) => answer.json().unwrap_or_default(),
            Err(Error::Http { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(answer.pointer(field).and_then(serde_json::Value::as_str).map(|status| {
            matches!(
                status,
                "processing"
                    | "simulating"
                    | "pausing"
                    | "paused"
                    | "resuming"
                    | "cancelling"
                    | "changingTool"
            )
        }))
    }

    async fn check_start(&self, firmware: Firmware) -> Result<()> {
        let is_printing = self.is_printing(firmware).await?.unwrap_or(false);
        safety::check_start(if is_printing { Activity::Printing } else { Activity::Idle })
    }

    async fn run(&self, firmware: Firmware, name: &str, simulate: bool) -> Result<()> {
        // A quotation mark inside a G-code string is written twice.
        let command = |name: &str| {
            if simulate { format!("M37 P\"0:/gcodes/{name}\"") } else { format!("M32 \"0:/gcodes/{name}\"") }
        };
        let request = match firmware {
            Firmware::Framework => self
                .site
                .post("machine/code", Body::Bytes(FORM, command(&name.replace('"', "\"\"")).into()))?,
            Firmware::RepRap => {
                let command = command(&encode(&name.replace('"', "\"\""))).replace(' ', "%20");
                self.site.get(&format!("rr_gcode?gcode={command}"))?
            }
        };
        self.site.send(request).await.map(drop)
    }

    async fn send(&self, firmware: Firmware, job: &UploadJob, transfer: &Transfer) -> Result<()> {
        let file = prepare(job, transfer).await?;
        let runs = matches!(job.after, AfterUpload::Print | AfterUpload::Simulate);
        if runs {
            transfer.guard(self.check_start(firmware)).await?;
        }
        let name = encode(&job.remote_name);
        match firmware {
            Firmware::Framework => {
                let url = self.site.url(&format!("machine/file/gcodes/{name}"))?;
                let answer =
                    self.site.send(Request::put(url, Body::File(None, file)).transfer(transfer)).await?;
                if answer.status != 201 {
                    return Err(Error::Rejected(excerpt(&answer.text())));
                }
            }
            Firmware::RepRap => {
                let url = self.site.url(&format!("rr_upload?name=0:/gcodes/{name}&{}", time()))?;
                let request = Request::post(url, Body::File(Some(FORM), file)).transfer(transfer);
                check_err(&self.site.send(request).await?)?;
            }
        }
        match job.after {
            AfterUpload::Print => self.run(firmware, &job.remote_name, false).await.map_err(not_started),
            AfterUpload::Simulate => self.run(firmware, &job.remote_name, true).await.map_err(not_started),
            AfterUpload::Nothing | AfterUpload::Queue => Ok(()),
        }
    }
}

fn check_session(answer: &Response) -> Result<()> {
    let code = answer.json()?.get("err").and_then(serde_json::Value::as_i64).unwrap_or(0);
    match code {
        0 => Ok(()),
        1 => Err(Error::Unauthorized("wrong password".into())),
        2 => Err(Error::Busy("too many open connections".into())),
        _ => Err(Error::Rejected(excerpt(&answer.text()))),
    }
}

fn time() -> String {
    chrono::Local::now().format("time=%Y-%m-%dT%H:%M:%S").to_string()
}

#[async_trait]
impl Printer for Duet {
    fn kind(&self) -> HostKind {
        HostKind::Duet
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            simulate_after_upload: true,
            start_stored: true,
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let firmware = self.open().await?;
        self.close(firmware).await;
        let name = if firmware == Firmware::RepRap { "RepRapFirmware" } else { "Duet Software Framework" };
        Ok(DeviceInfo { name: name.into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        job.validate()?;
        let firmware = transfer.guard(self.open()).await?;
        let outcome = self.send(firmware, job, transfer).await;
        self.close(firmware).await;
        outcome.map(|()| Uploaded {
            path: job.remote_name.clone(),
            started: job.prints(),
            ..Uploaded::default()
        })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        if path.chars().any(char::is_control) {
            return Err(Error::InvalidConfig("the file name contains control characters".into()));
        }
        let firmware = self.open().await?;
        let outcome = async {
            self.check_start(firmware).await?;
            self.run(firmware, path, false).await
        }
        .await;
        self.close(firmware).await;
        outcome
    }
}
