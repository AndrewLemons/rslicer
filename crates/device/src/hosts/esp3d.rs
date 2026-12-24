//! ESP3D Wi-Fi bridges in front of Marlin.

use std::time::Duration;

use async_trait::async_trait;

use super::{Site, not_started, prepare};
use crate::error::{Error, Result};
use crate::http::{Auth, Form, Request};
use crate::net::encode;
use crate::printer::{
    Capabilities, Command, Controls, DeviceInfo, HostKind, PrintOptions, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::status::Activity;
use crate::transfer::Transfer;

/// The bridge holds the serial line for a moment after writing to the card.
const SETTLE: Duration = Duration::from_millis(1500);

pub struct Esp3d {
    site: Site,
}

impl Esp3d {
    pub fn new(config: &PrinterConfig) -> Result<Self> {
        Ok(Self { site: Site::new(config, Auth::None)? })
    }

    async fn gcode(&self, line: &str) -> Result<()> {
        self.site.send(self.site.get(&format!("command?plain={}", encode(line)))?).await.map(drop)
    }
}

/// Marlin crashes on names longer than 8.3. Orca: ESP3D.cpp::get_short_name
fn short_name(name: &str) -> String {
    // The firmware counts bytes, so other characters are replaced instead of being cut in half.
    let clean = |text: &str, limit: usize| -> String {
        text.chars().map(|c| if c.is_ascii_graphic() { c } else { '_' }).take(limit).collect()
    };
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            format!("{}.{}", clean(&stem.replace('.', "_"), 8), clean(extension, 3))
        }
        _ => clean(name, 8),
    }
}

#[async_trait]
impl Printer for Esp3d {
    fn kind(&self) -> HostKind {
        HostKind::Esp3d
    }

    fn capabilities(&self) -> Capabilities {
        let controls = Controls { gcode: true, ..Controls::default() };
        Capabilities { print_after_upload: true, start_stored: true, controls, ..Capabilities::default() }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        self.gcode("M105").await?;
        Ok(DeviceInfo { name: "ESP3D".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let name = short_name(job.file_name());
        let body = Form::new().file("file", &name, file).body();
        let request = Request::post(self.site.url("upload_serial")?, body).header("connection", "keep-alive");
        self.site.send(request.transfer(transfer)).await?;
        if job.prints() {
            tokio::time::sleep(SETTLE).await;
            self.start(&name, None, &job.options).await.map_err(not_started)?;
        }
        Ok(Uploaded { path: name, started: job.prints(), ..Uploaded::default() })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        if path.chars().any(char::is_control) {
            return Err(Error::InvalidConfig("the file name contains control characters".into()));
        }
        self.gcode(&format!("M23 {path}")).await?;
        self.gcode("M24").await
    }

    async fn command(&self, command: Command) -> Result<()> {
        match command {
            Command::Gcode(ref text) => {
                // The bridge does not pass answers on, so it is never known whether a print is running.
                command.check(Activity::Unknown)?;
                for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                    self.gcode(line).await?;
                }
                Ok(())
            }
            _ => Err(Error::Unsupported("this command")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::short_name;

    #[test]
    fn names_fit_a_fat_directory() {
        assert_eq!(short_name("benchy.gcode"), "benchy.gco");
        assert_eq!(short_name("calibration cube.gcode"), "calibrat.gco");
        assert_eq!(short_name("a b.c.gcode"), "a_b_c.gco");
        assert_eq!(short_name("éclair"), "_clair");
        assert_eq!(short_name("no_extension"), "no_exten");
    }
}
