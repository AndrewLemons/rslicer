//! Makerbase (MKS) Wi-Fi modules: HTTP for the file, a raw G-code console for everything else.

use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use super::{Site, check_err, not_started, prepare};
use crate::error::{Error, Result};
use crate::http::{Auth, Body, Request};
use crate::net::{encode, url_host};
use crate::printer::{
    Capabilities, Command, Controls, DeviceInfo, HostKind, PrintOptions, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::transfer::Transfer;

const CONSOLE_PORT: u16 = 8080;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// The firmware does not answer G-code right after an upload.
const SETTLE: Duration = Duration::from_millis(1500);

pub struct Mks {
    site: Site,
    console_port: u16,
}

impl Mks {
    pub fn new(config: &PrinterConfig) -> Result<Self> {
        Ok(Self { site: Site::new(config, Auth::None)?, console_port: CONSOLE_PORT })
    }

    /// Sends commands one at a time, each after the previous one was acknowledged with `ok`.
    /// Orca: TCPConsole.cpp::run_queue
    async fn console(&self, commands: &[&str]) -> Result<()> {
        let host = self.site.host()?;
        let stream = crate::net::connect(&host, self.console_port).await?;
        let mut stream = BufReader::new(stream);
        for command in commands {
            let network = |error| Error::network(&host, error);
            stream.get_mut().write_all(format!("{command}\n").as_bytes()).await.map_err(network)?;
            let acknowledged = async {
                loop {
                    let mut line = Vec::new();
                    // A device that never ends its line must not fill the memory.
                    let read =
                        (&mut stream).take(1024).read_until(b'\n', &mut line).await.map_err(network)?;
                    if read == 0 {
                        return Err(Error::Disconnected("the console was closed".into()));
                    }
                    let line = String::from_utf8_lossy(&line).trim().to_lowercase();
                    if line == "ok" || line.starts_with("ok ") {
                        return Ok(());
                    }
                }
            };
            tokio::time::timeout(ANSWER_TIMEOUT, acknowledged)
                .await
                .map_err(|_| Error::Timeout(ANSWER_TIMEOUT))??;
        }
        Ok(())
    }
}

#[async_trait]
impl Printer for Mks {
    fn kind(&self) -> HostKind {
        HostKind::Mks
    }

    fn capabilities(&self) -> Capabilities {
        let controls = Controls { gcode: true, ..Controls::default() };
        Capabilities { print_after_upload: true, start_stored: true, controls, ..Capabilities::default() }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        self.console(&["M105"]).await?;
        Ok(DeviceInfo { name: "MKS".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        // The module has no HTTPS and listens on the default port whatever the address says.
        let host = url_host(&self.site.host()?);
        let url = format!("http://{host}/upload?X-Filename={}", encode(&job.remote_name));
        let body = Body::File(Some("application/x-www-form-urlencoded"), file);
        check_err(&self.site.send(Request::post(url, body).transfer(transfer)).await?)?;
        if job.prints() {
            tokio::time::sleep(SETTLE).await;
            self.start(&job.remote_name, None, &job.options).await.map_err(not_started)?;
        }
        Ok(Uploaded { path: job.remote_name.clone(), started: job.prints(), ..Uploaded::default() })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        if path.chars().any(char::is_control) {
            return Err(Error::InvalidConfig("the file name contains control characters".into()));
        }
        self.console(&[&format!("M23 {path}"), "M24"]).await
    }

    async fn command(&self, command: Command) -> Result<()> {
        match command {
            Command::Gcode(text) => {
                let lines: Vec<_> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
                self.console(&lines).await
            }
            _ => Err(Error::Unsupported("this command")),
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    async fn printer(port: u16) -> Mks {
        let config =
            PrinterConfig { address: "127.0.0.1".into(), kind: HostKind::Mks, ..PrinterConfig::default() };
        Mks { console_port: port, ..Mks::new(&config).unwrap() }
    }

    #[tokio::test]
    async fn the_console_waits_for_every_ok() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mks = printer(listener.local_addr().unwrap().port()).await;
        let server = tokio::spawn(async move {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut seen = Vec::new();
            for answer in ["T:20 /0\r\nok\r\n", "OK\n"] {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                seen.push(line);
                stream.get_mut().write_all(answer.as_bytes()).await.unwrap();
            }
            seen
        });
        mks.start("a b.gcode", None, &PrintOptions::default()).await.unwrap();
        assert_eq!(server.await.unwrap(), ["M23 a b.gcode\n", "M24\n"]);
        assert!(mks.start("a\nM112", None, &PrintOptions::default()).await.is_err());
    }

    #[tokio::test]
    async fn a_closed_console_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mks = printer(listener.local_addr().unwrap().port()).await;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 16]).await;
        });
        assert!(matches!(mks.test().await, Err(Error::Disconnected(_))));
    }
}
