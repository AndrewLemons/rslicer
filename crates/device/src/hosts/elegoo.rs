//! Elegoo Centauri Carbon (SDCP), Centauri Carbon 2, and Elegoo printers behind OctoPrint-compatible software.

use std::time::Duration;

use async_trait::async_trait;
use md5::{Digest, Md5};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::time::{Instant, sleep, timeout_at};

use super::{Site, not_started, prepare};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, FileSlice, Form, Request};
use crate::net::{encode, url_host};
use crate::printer::{
    Capabilities, DeviceInfo, HostKind, PrintOptions, PrintSwitches, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::secret::{Credentials, Secret};
use crate::transfer::Transfer;
use crate::ws::Socket;

const CHUNK: u64 = 1 << 20;
const CMD_STATUS: u32 = 0;
const CMD_START: u32 = 128;
/// `CurrentStatus` while the printer still checks a received file.
const CHECKING_FILE: i64 = 8;

#[derive(Clone, Copy, PartialEq)]
enum Model {
    Centauri,
    Centauri2,
    /// A custom profile; found out by asking.
    Unknown,
}

pub struct Elegoo {
    site: Site,
    model: Model,
    token: Secret,
    control_port: u16,
    pause: Duration,
    check_limit: Duration,
    start_limit: Duration,
}

impl Elegoo {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let model = match config.model.trim() {
            model if !model.starts_with("Elegoo Centauri") => Model::Unknown,
            model if model.ends_with('2') => Model::Centauri2,
            _ => Model::Centauri,
        };
        let token =
            if credentials.api_key.is_empty() { "123456".into() } else { credentials.api_key.clone() };
        Ok(Self {
            site: Site::new(config, Auth::Header("x-api-key", credentials.api_key))?,
            model,
            token,
            control_port: 3030,
            pause: Duration::from_secs(1),
            check_limit: Duration::from_secs(60),
            start_limit: Duration::from_secs(30),
        })
    }

    async fn is_octoprint(&self) -> Result<()> {
        let answer = self.site.json(self.site.get("api/version")?).await?;
        answer.get("api").map(drop).ok_or_else(|| Error::Malformed("no API version in the answer".into()))
    }

    async fn is_sdcp(&self) -> Result<()> {
        let answer = self.site.send(self.site.get("")?).await?;
        if answer.text().to_ascii_uppercase().contains("ELEGOO") {
            return Ok(());
        }
        Err(Error::WrongDevice { expected: "an Elegoo printer", found: "another web page".into() })
    }

    /// The protocol to use; for unknown models the OctoPrint error is the more useful one.
    async fn detect(&self) -> Result<bool> {
        match self.model {
            Model::Centauri => self.is_sdcp().await.map(|()| false),
            _ => match self.is_octoprint().await {
                Ok(()) => Ok(true),
                Err(error) => self.is_sdcp().await.map(|()| false).map_err(|_| error),
            },
        }
    }

    async fn info2(&self) -> Result<DeviceInfo> {
        let url = self.site.url(&format!("system/info?X-Token={}", encode(self.token.expose())))?;
        let request =
            Request::get(url).secret_header("x-token", &self.token).header("accept", "application/json");
        let answer = self.site.json(request).await?;
        check2(&answer)?;
        let serial =
            answer.pointer("/system_info/sn").and_then(Value::as_str).filter(|serial| !serial.is_empty());
        let serial = serial.ok_or_else(|| Error::Malformed("no serial number in the answer".into()))?;
        Ok(DeviceInfo {
            name: "Elegoo Centauri Carbon 2".into(),
            serial: excerpt(serial),
            ..DeviceInfo::default()
        })
    }

    async fn upload2(&self, job: &UploadJob, file: FileSlice, transfer: &Transfer) -> Result<()> {
        transfer.guard(self.info2()).await?;
        if file.total() == 0 {
            return Err(Error::InvalidConfig("the file is empty".into()));
        }
        let md5 = transfer.guard(checksum(&file)).await?;
        let url = self.site.url("upload")?;
        for (offset, len) in chunks(file.total()) {
            let request = Request::new(Method::PUT, &*url)
                .header("accept", "application/json")
                .header("content-range", format!("bytes {offset}-{}/{}", offset + len - 1, file.total()))
                .header("x-file-name", job.file_name())
                .header("x-file-md5", &*md5)
                .secret_header("x-token", &self.token)
                .body(Body::File(Some("application/octet-stream"), file.part(offset, len)))
                .transfer(transfer);
            check2(&self.site.json(request).await?)?;
        }
        Ok(())
    }

    async fn upload_sdcp(&self, job: &UploadJob, file: FileSlice, transfer: &Transfer) -> Result<()> {
        let md5 = transfer.guard(checksum(&file)).await?;
        let upload = uuid::Uuid::new_v4().to_string();
        for (offset, len) in chunks(file.total()) {
            let body = Form::new()
                .text("Check", "1")
                .text("S-File-MD5", &*md5)
                .text("Offset", offset.to_string())
                .text("Uuid", &*upload)
                .text("TotalSize", file.total().to_string())
                .file("File", job.file_name(), file.part(offset, len))
                .body();
            let answer =
                self.site.json(self.site.post("uploadFile/upload", body)?.transfer(transfer)).await?;
            let code = answer.get("code").and_then(super::text_of).unwrap_or_default();
            if code != "000000" {
                let mut reasons = vec![format!("error code {code}")];
                for entry in answer.get("messages").and_then(Value::as_array).into_iter().flatten().take(8) {
                    let text = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or_default();
                    reasons.push(format!("{}: {}", text("field"), text("message")));
                }
                return Err(Error::Rejected(excerpt(&reasons.join(", "))));
            }
        }
        Ok(())
    }

    async fn start_sdcp(&self, name: &str, options: &PrintOptions) -> Result<()> {
        let url = format!("ws://{}:{}/websocket", url_host(&self.site.host()?), self.control_port);
        let mut socket =
            Socket::connect(&url, None, &self.site.http.tls, crate::net::CONNECT_TIMEOUT).await?;
        sleep(self.pause).await;

        let deadline = Instant::now() + self.check_limit;
        'ready: loop {
            socket.send(message(CMD_STATUS, json!({}))).await?;
            loop {
                let answer = read(&mut socket, deadline, self.check_limit).await?;
                let Some(status) = answer.get("Status") else { continue };
                let states = status.get("CurrentStatus").and_then(Value::as_array);
                if states
                    .is_some_and(|states| states.iter().any(|state| state.as_i64() == Some(CHECKING_FILE)))
                {
                    sleep(self.pause).await;
                    continue 'ready;
                }
                break 'ready;
            }
        }
        sleep(self.pause).await;

        let start = json!({
            "Filename": format!("/local/{name}"),
            "StartLayer": 0,
            "Calibration_switch": options.level_bed as u8,
            // 1 is the smooth side of the plate.
            "PrintPlatformType": (options.bed_type == "Cool Plate") as u8,
            "Tlp_Switch": options.timelapse as u8,
        });
        socket.send(message(CMD_START, start)).await?;
        let deadline = Instant::now() + self.start_limit;
        loop {
            let answer = read(&mut socket, deadline, self.start_limit).await?;
            if answer.pointer("/Data/Cmd").and_then(Value::as_u64) != Some(CMD_START as u64) {
                continue;
            }
            let code = answer.pointer("/Data/Data/Ack").and_then(Value::as_i64);
            socket.close().await;
            let rejected = |reason: &str| Err(Error::Rejected(reason.to_owned()));
            return match code {
                Some(0) => Ok(()),
                Some(1) => Err(Error::Busy("it is already printing".into())),
                Some(2) => rejected("the file is not on the printer"),
                Some(3) => rejected("the file was damaged on the way"),
                Some(4..=6) => rejected("the printer could not read the file"),
                Some(7) => rejected("the file was sliced for another printer"),
                Some(code) => rejected(&format!("unknown error {code}")),
                None => Err(Error::Malformed("no result in the answer".into())),
            };
        }
    }
}

fn message(command: u32, data: Value) -> String {
    json!({
        "Id": "",
        "Data": {
            "Cmd": command,
            "Data": data,
            "RequestID": uuid::Uuid::new_v4().to_string(),
            "MainboardID": "",
            "TimeStamp": chrono::Utc::now().timestamp_millis(),
            "From": 1,
        },
    })
    .to_string()
}

async fn read(socket: &mut Socket, deadline: Instant, limit: Duration) -> Result<Value> {
    let text = timeout_at(deadline, socket.text()).await.map_err(|_| Error::Timeout(limit))??;
    let text = text.ok_or_else(|| Error::Disconnected("the control connection closed".into()))?;
    // Other traffic such as "pong" is skipped by the callers.
    Ok(crate::http::read_json(text.as_bytes()).unwrap_or_default())
}

/// Orca: ElegooLink.cpp::parse_cc2_response
fn check2(answer: &Value) -> Result<()> {
    let code = answer.get("error_code").and_then(Value::as_i64).unwrap_or(-1);
    if code == 0 {
        return Ok(());
    }
    let message = answer.get("message").and_then(Value::as_str).filter(|text| !text.is_empty());
    Err(Error::Rejected(format!("{} ({code})", excerpt(message.unwrap_or("the printer returned an error")))))
}

fn chunks(total: u64) -> impl Iterator<Item = (u64, u64)> {
    (0..total.div_ceil(CHUNK)).map(move |index| (index * CHUNK, CHUNK.min(total - index * CHUNK)))
}

async fn checksum(file: &FileSlice) -> Result<String> {
    let mut source = tokio::fs::File::open(&file.path).await.map_err(Error::File)?;
    let mut hash = Md5::new();
    let mut buffer = vec![0; 256 << 10];
    loop {
        let read = source.read(&mut buffer).await.map_err(Error::File)?;
        if read == 0 {
            return Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect());
        }
        hash.update(&buffer[..read]);
    }
}

#[async_trait]
impl Printer for Elegoo {
    fn kind(&self) -> HostKind {
        HostKind::ElegooLink
    }

    fn capabilities(&self) -> Capabilities {
        let sdcp = self.model != Model::Centauri2;
        Capabilities {
            print_after_upload: sdcp,
            start_stored: sdcp,
            print_options: PrintSwitches { level_bed: sdcp, timelapse: sdcp, ..PrintSwitches::default() },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        if self.model == Model::Centauri2 {
            return self.info2().await;
        }
        let name = if self.detect().await? { "OctoPrint" } else { "Elegoo" };
        Ok(DeviceInfo { name: name.into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let name = job.file_name().to_owned();
        if self.model == Model::Centauri2 {
            self.upload2(job, file, transfer).await?;
            return Ok(Uploaded { path: name, ..Uploaded::default() });
        }
        if transfer.guard(self.detect()).await? {
            let body = Form::new()
                .text("print", super::yes_no(job.prints()))
                .text("path", job.folder())
                .maybe("plateindex", job.plate.map(|plate| plate.to_string()))
                .file("file", &name, file)
                .body();
            self.site.send(self.site.post("api/files/local", body)?.transfer(transfer)).await?;
        } else {
            self.upload_sdcp(job, file, transfer).await?;
            if job.prints() {
                transfer.guard(self.start_sdcp(&name, &job.options)).await.map_err(not_started)?;
            }
        }
        Ok(Uploaded { path: name, started: job.prints(), ..Uploaded::default() })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, options: &PrintOptions) -> Result<()> {
        if self.model == Model::Centauri2 {
            return Err(Error::Unsupported("starting a stored file"));
        }
        self.start_sdcp(path, options).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mock::{HttpMock, Reply, WsMock, gcode_file};
    use crate::printer::AfterUpload;

    fn printer(address: String, model: &str) -> Elegoo {
        let config = PrinterConfig { address, model: model.into(), ..PrinterConfig::default() };
        let printer = Elegoo::new(&config, Credentials::default()).unwrap();
        Elegoo { pause: Duration::ZERO, start_limit: Duration::from_millis(200), ..printer }
    }

    fn job(file: &tempfile::NamedTempFile, after: AfterUpload) -> UploadJob {
        UploadJob { file: file.path().into(), remote_name: "a.gcode".into(), after, ..Default::default() }
    }

    #[tokio::test]
    async fn sdcp_uploads_in_chunks_and_waits_for_the_file_check() {
        let http = HttpMock::start(Arc::new(|request| match request.target.as_str() {
            "/" => Reply::text("<title>elegoo</title>"),
            _ => Reply::json(json!({"code": "000000", "messages": null})),
        }))
        .await;
        let polls = std::sync::atomic::AtomicU32::new(0);
        let ws = WsMock::start(move |message| {
            let message: Value = serde_json::from_str(message).unwrap();
            if message["Data"]["Cmd"] == 0 {
                let state = if polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 { 8 } else { 0 };
                return vec!["pong".into(), json!({"Status": {"CurrentStatus": [state]}}).to_string()];
            }
            assert_eq!(message["Data"]["Data"]["Filename"], "/local/a.gcode");
            vec![json!({"Data": {"Cmd": 128, "Data": {"Ack": 0}}}).to_string()]
        })
        .await;
        let mut printer = printer(http.address(), "Elegoo Centauri Carbon");
        printer.control_port = ws.port();
        let file = gcode_file(&vec![b'x'; CHUNK as usize + 5]);
        let transfer = Transfer::new();
        printer.upload(&job(&file, AfterUpload::Print), &transfer).await.unwrap();
        assert_eq!(transfer.progress().borrow().sent, CHUNK + 5);
        assert_eq!(ws.received().len(), 3);
        let requests = http.requests();
        let last = requests.last().unwrap();
        let field = |name: &str| last.form().into_iter().find(|field| field.name == name).unwrap().value;
        assert_eq!(field("Offset"), CHUNK.to_string());
        assert_eq!(field("TotalSize"), (CHUNK + 5).to_string());
        assert_eq!(field("File"), "xxxxx");
        assert_eq!(field("Check"), "1");
        assert_eq!(field("S-File-MD5").len(), 32);
    }

    #[tokio::test]
    async fn a_busy_printer_keeps_the_file_but_does_not_start() {
        let http = HttpMock::start(Arc::new(|_| Reply::text(r#"{"code":"000000","x":"ELEGOO"}"#))).await;
        let ws = WsMock::start(|message| {
            let command = if message.contains("\"Cmd\":0") { 0 } else { 128 };
            vec![json!({"Status": {}, "Data": {"Cmd": command, "Data": {"Ack": 1}}}).to_string()]
        })
        .await;
        let mut printer = printer(http.address(), "Elegoo Centauri");
        printer.control_port = ws.port();
        let file = gcode_file(b"x");
        let error = printer.upload(&job(&file, AfterUpload::Print), &Transfer::new()).await.unwrap_err();
        assert!(matches!(error, Error::NotStarted(inner) if matches!(*inner, Error::Busy(_))));
    }

    #[tokio::test]
    async fn the_second_generation_uses_ranges_and_a_token() {
        let http =
            HttpMock::start(Arc::new(|_| Reply::json(json!({"error_code": 0, "system_info": {"sn": "S1"}}))))
                .await;
        let printer = printer(http.address(), "Elegoo Centauri Carbon 2");
        assert_eq!(printer.test().await.unwrap().serial, "S1");
        let file = gcode_file(&vec![b'x'; CHUNK as usize + 1]);
        printer.upload(&job(&file, AfterUpload::Nothing), &Transfer::new()).await.unwrap();
        let requests = http.requests();
        assert_eq!(requests[0].target, "/system/info?X-Token=123456");
        let last = requests.last().unwrap();
        assert_eq!((last.method.as_str(), last.target.as_str()), ("PUT", "/upload"));
        assert_eq!(last.header("content-range"), Some("bytes 1048576-1048576/1048577"));
        assert_eq!(last.header("x-token"), Some("123456"));
        assert_eq!(last.header("x-file-name"), Some("a.gcode"));
        assert_eq!(last.body, b"x");
    }

    #[tokio::test]
    async fn unknown_models_fall_back_from_octoprint_to_sdcp() {
        let http = HttpMock::start(Arc::new(|request| match request.target.as_str() {
            "/" => Reply::text("ELEGOO"),
            _ => Reply::status(404, ""),
        }))
        .await;
        assert_eq!(printer(http.address(), "Custom").test().await.unwrap().name, "Elegoo");
        let http = HttpMock::start(Arc::new(|_| Reply::status(404, ""))).await;
        assert!(matches!(
            printer(http.address(), "Custom").test().await,
            Err(Error::Http { status: 404, .. })
        ));
    }

    #[tokio::test]
    async fn checksums_are_lowercase_md5() {
        let file = gcode_file(b"abc");
        let slice = FileSlice::whole(file.path()).await.unwrap();
        assert_eq!(checksum(&slice).await.unwrap(), "900150983cd24fb0d6963f7d28e17f72");
    }
}
