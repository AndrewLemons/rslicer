//! Toshiba FlashAir memory cards.

use async_trait::async_trait;
use chrono::{Datelike, Timelike};

use super::{Site, prepare};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Form, Request};
use crate::net::encode_path;
use crate::printer::{Capabilities, DeviceInfo, HostKind, Printer, PrinterConfig, UploadJob, Uploaded};
use crate::transfer::Transfer;

pub struct FlashAir {
    site: Site,
}

impl FlashAir {
    pub fn new(config: &PrinterConfig) -> Result<Self> {
        Ok(Self { site: Site::new(config, Auth::None)? })
    }

    /// The card answers every step with a page that contains the word SUCCESS, or not.
    async fn step(&self, request: Request) -> Result<()> {
        let answer = self.site.send(request).await?;
        if answer.text().to_ascii_uppercase().contains("SUCCESS") {
            return Ok(());
        }
        Err(Error::Rejected(excerpt(&answer.text())))
    }
}

/// Date and time packed like in a FAT directory entry.
fn fat_time(time: impl Datelike + Timelike) -> u32 {
    (time.year().clamp(1980, 2107) as u32 - 1980) << 25
        | time.month() << 21
        | time.day() << 16
        | time.hour() << 11
        | time.minute() << 5
        | time.second() >> 1
}

#[async_trait]
impl Printer for FlashAir {
    fn kind(&self) -> HostKind {
        HostKind::FlashAir
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let answer = self.site.send(self.site.get("command.cgi?op=118")?).await?;
        if !answer.text().starts_with('1') {
            return Err(Error::Rejected(
                "uploads are not enabled on the card; firmware 2.00.02 or newer is required".into(),
            ));
        }
        Ok(DeviceInfo { name: "FlashAir".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        transfer.guard(self.test()).await?;
        // The card keeps the time and blocks the printer's writes meanwhile, which protects its file system.
        let time = fat_time(chrono::Local::now());
        let folder = format!("/{}", job.folder().trim_start_matches('/'));
        transfer
            .guard(async {
                self.step(self.site.get(&format!("upload.cgi?WRITEPROTECT=ON&FTIME={time:#x}"))?).await?;
                self.step(self.site.get(&format!("upload.cgi?UPDIR={}", encode_path(&folder)))?).await
            })
            .await?;
        let body = Form::new().file("file", job.file_name(), file).body();
        self.step(self.site.post("upload.cgi", body)?.transfer(transfer)).await?;
        Ok(Uploaded { path: job.remote_name.clone(), ..Uploaded::default() })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fat_time_is_packed() {
        let time = chrono::NaiveDate::from_ymd_opt(2026, 3, 4).unwrap().and_hms_opt(5, 6, 8).unwrap();
        assert_eq!(super::fat_time(time), 46 << 25 | 3 << 21 | 4 << 16 | 5 << 11 | 6 << 5 | 4);
    }
}
