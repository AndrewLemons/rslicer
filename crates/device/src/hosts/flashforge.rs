//! Flashforge printers: the HTTP API of the 5M and AD5X series when serial number and check code are known,
//! otherwise the older G-code console on TCP.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::{Site, not_started, prepare, yes_no};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Body, FileSlice, Form, Request};
use crate::net::url_host;
use crate::printer::{
    Capabilities, DeviceInfo, HostKind, PrintOptions, PrintSwitches, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::safety;
use crate::secret::{Credentials, Secret};
use crate::status::{Activity, FilamentSlot, FilamentUnit, Nozzle, UnitKind, device_text, parse_color};
use crate::transfer::Transfer;

const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const CHUNK: usize = 4096;

pub struct Flashforge {
    site: Site,
    serial: String,
    check_code: Secret,
    api_port: u16,
    console_port: u16,
    /// Printers with Klipper inside use another command to open the connection.
    klipper: bool,
    /// The printer writes the received file before it accepts the end of the transfer.
    save_delay: Duration,
}

impl Flashforge {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let check_code =
            [credentials.access_code, credentials.api_key].into_iter().find(|code| !code.is_empty());
        let site = Site::new(config, Auth::None)?;
        if check_code.is_some() && crate::net::is_https(&config.address) {
            return Err(Error::InvalidConfig(
                "Flashforge printers do not offer https, so the check code would be sent unencrypted. Use an \
                 address without https:// if you trust your network"
                    .into(),
            ));
        }
        Ok(Self {
            site,
            serial: config.serial.trim().to_owned(),
            check_code: check_code.unwrap_or_default(),
            api_port: 8898,
            console_port: 8899,
            klipper: ["5M", "AD5X"].iter().any(|series| config.model.contains(series)),
            save_delay: Duration::from_secs(3),
        })
    }

    fn has_api(&self) -> bool {
        !self.serial.is_empty() && !self.check_code.is_empty()
    }

    fn api_url(&self, path: &str) -> Result<String> {
        Ok(format!("http://{}:{}/{path}", url_host(&self.site.host()?), self.api_port))
    }

    async fn detail(&self) -> Result<Value> {
        if !self.has_api() {
            return Err(Error::Unsupported("reading details without serial number and check code"));
        }
        let body = Body::json(&json!({"serialNumber": self.serial, "checkCode": self.check_code.expose()}));
        let answer = self.site.json(Request::post(self.api_url("detail")?, body)).await?;
        check(&answer)?;
        Ok(answer)
    }

    /// Refuses a start when the printer says that it is printing. What else it may say is not documented, so that counts
    /// as free.
    async fn check_start(&self) -> Result<()> {
        let answer = self.detail().await?;
        let status = answer.get("detail").unwrap_or(&answer).get("status").and_then(Value::as_str);
        let is_printing = matches!(status, Some("heating" | "printing" | "pausing" | "pause" | "paused"));
        safety::check_start(if is_printing { Activity::Printing } else { Activity::Idle })
    }

    async fn upload_api(&self, job: &UploadJob, file: FileSlice, transfer: &Transfer) -> Result<Uploaded> {
        let name = file_name(job, true);
        if job.prints() {
            transfer.guard(self.check_start()).await?;
        }
        let options = &job.options;
        let color = |[red, green, blue, _]: [u8; 4]| format!("#{red:02X}{green:02X}{blue:02X}");
        let spools: Vec<_> = options
            .spools
            .iter()
            .map(|spool| {
                json!({
                    "toolId": spool.tool,
                    "slotId": spool.slot.slot,
                    "materialName": spool.slot_material,
                    "toolMaterialColor": color(spool.color),
                    "slotMaterialColor": color(spool.slot_color),
                })
            })
            .collect();
        let mappings =
            base64::engine::general_purpose::STANDARD.encode(Value::from(spools.clone()).to_string());
        let request = Request::post(self.api_url("uploadGcode")?, Body::Empty)
            .header("serialnumber", &*self.serial)
            .secret_header("checkcode", &self.check_code)
            .header("filesize", file.total().to_string())
            .header("printnow", yes_no(job.prints()))
            .header("levelingbeforeprint", yes_no(options.level_bed))
            .header("flowcalibration", yes_no(options.calibrate_flow))
            .header("firstlayerinspection", "false")
            .header("timelapsevideo", yes_no(options.timelapse))
            .header("usematlstation", yes_no(!spools.is_empty()))
            .header("gcodetoolcnt", spools.len().to_string())
            .header("materialmappings", mappings)
            .body(Form::new().file("gcodeFile", &name, file).body());
        check(&self.site.json(request.transfer(transfer)).await?)?;
        Ok(Uploaded { path: name, started: job.prints(), ..Uploaded::default() })
    }

    async fn console(&self) -> Result<Console> {
        let host = self.site.host()?;
        let stream = crate::net::connect(&host, self.console_port).await?;
        Ok(Console { stream: BufReader::new(stream), host })
    }

    /// Orca: Flashforge.cpp::upload. All of it runs on one connection, because the transfer belongs to it.
    async fn upload_console(
        &self,
        job: &UploadJob,
        file: FileSlice,
        transfer: &Transfer,
    ) -> Result<Uploaded> {
        let name = file_name(job, false);
        let mut console = transfer.guard(self.console()).await?;
        transfer
            .guard(async {
                console.run("~M601 S1\r\n").await?;
                console.run("~M115").await?;
                console.run(if self.klipper { "~M640" } else { "~M650" }).await?;
                console.report("~M119", job.prints()).await?;
                console.run(&format!("~M28 {} 0:/user/{name}", file.total())).await?;
                let mut source = tokio::fs::File::open(&file.path).await.map_err(Error::File)?;
                let mut chunk = vec![0; CHUNK];
                let mut left = file.total();
                while left > 0 {
                    let read = source.read(&mut chunk).await.map_err(Error::File)?.min(left as usize);
                    if read == 0 {
                        let error = std::io::Error::other("the file became shorter while it was uploaded");
                        return Err(Error::File(error));
                    }
                    console.write(&chunk[..read]).await?;
                    left -= read as u64;
                    transfer.advance(read as u64);
                }
                tokio::time::sleep(self.save_delay).await;
                console.run("~M29\r\n").await
            })
            .await?;
        if job.prints() {
            console.run(&format!("~M23 0:/user/{name}")).await.map_err(not_started)?;
        }
        Ok(Uploaded { path: name, started: job.prints(), ..Uploaded::default() })
    }
}

struct Console {
    stream: BufReader<TcpStream>,
    host: String,
}

impl Console {
    async fn write(&mut self, data: &[u8]) -> Result<()> {
        let sent = tokio::time::timeout(ANSWER_TIMEOUT, self.stream.get_mut().write_all(data)).await;
        sent.map_err(|_| Error::Timeout(ANSWER_TIMEOUT))?.map_err(|error| Error::network(&self.host, error))
    }

    /// Reads the state, and refuses to go on if a print is to be started while there is one.
    async fn report(&mut self, command: &str, starts: bool) -> Result<()> {
        let is_printing = self.ask(command).await?;
        safety::check_start(if starts && is_printing { Activity::Printing } else { Activity::Idle })
    }

    async fn run(&mut self, command: &str) -> Result<()> {
        self.ask(command).await.map(drop)
    }

    /// Waits for the acknowledgement and returns whether the answer spoke of a running print, as that to M119 does.
    async fn ask(&mut self, command: &str) -> Result<bool> {
        let mut is_printing = false;
        self.write(format!("{command}\n").as_bytes()).await?;
        let acknowledged = async {
            loop {
                let mut line = Vec::new();
                let read = (&mut self.stream).take(1024).read_until(b'\n', &mut line).await;
                if read.map_err(|error| Error::network(&self.host, error))? == 0 {
                    return Err(Error::Disconnected("the console was closed".into()));
                }
                let line = String::from_utf8_lossy(&line).trim().to_ascii_lowercase();
                if line == "ok" {
                    return Ok(is_printing);
                }
                is_printing |= line.starts_with("machinestatus:")
                    && ["building_from_sd", "paused"].iter().any(|state| line.contains(state));
            }
        };
        tokio::time::timeout(ANSWER_TIMEOUT, acknowledged)
            .await
            .map_err(|_| Error::Timeout(ANSWER_TIMEOUT))?
    }
}

/// Orca: Flashforge.cpp::sanitize_flashforge_filename
fn file_name(job: &UploadJob, api: bool) -> String {
    let allowed = |c: char| {
        c.is_ascii_alphanumeric()
            || matches!(c, '.' | '_' | '-')
            || api
                && !c.is_control()
                && !matches!(c, '<' | '>' | '[' | ']' | ':' | '/' | '\\' | '|' | '?' | '*' | '"')
    };
    // The console counts bytes, so a character outside ASCII becomes one underscore per byte as in the reference.
    let replace =
        |c: char| if allowed(c) { c.to_string() } else { "_".repeat(if api { 1 } else { c.len_utf8() }) };
    job.file_name().chars().map(replace).collect()
}

/// Firmware sends numbers as numbers, text or booleans.
fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(*flag as i64),
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_i64(),
    }
}

/// Orca: Flashforge.cpp::validate_local_api_response
fn check(answer: &Value) -> Result<()> {
    if !answer.is_object() {
        return Err(Error::Malformed("the answer is not an object".into()));
    }
    let code = ["code", "err"].into_iter().find_map(|name| integer(answer.get(name)?)).unwrap_or(0);
    if code == 0 {
        return Ok(());
    }
    let message = ["message", "msg"].into_iter().find_map(|name| answer.get(name)?.as_str());
    Err(Error::Rejected(format!("{} ({code})", excerpt(message.unwrap_or("request failed")))))
}

/// Orca: Flashforge.cpp::parse_material_slots
fn parse_station(answer: &Value) -> Option<FilamentUnit> {
    let field = |value: &Value, name: &str| -> Option<Value> {
        let mut capital = name.to_owned();
        capital[..1].make_ascii_uppercase();
        value.get(name).or_else(|| value.get(&capital)).cloned()
    };
    let detail = answer.get("detail").unwrap_or(answer);
    let station = field(detail, "matlStationInfo").unwrap_or_default();
    let slots = field(&station, "slotInfos").and_then(|slots| slots.as_array().cloned()).unwrap_or_default();
    let flag = |value: &Value, name: &str| field(value, name).as_ref().and_then(integer).unwrap_or(0) > 0;
    if slots.is_empty() && !flag(detail, "hasMatlStation") && !flag(&station, "slotCnt") {
        return None;
    }
    let mut unit = FilamentUnit::new(0, UnitKind::MaterialStation);
    for slot in slots.iter().filter(|slot| slot.is_object()).take(32) {
        let next = unit.slots.len() as u8 + 1;
        let text = |name: &str| slot.get(name).and_then(Value::as_str).map(device_text).unwrap_or_default();
        unit.slots.push(FilamentSlot {
            // The printer counts from 1, and the print command wants the same number.
            index: slot.get("slotId").and_then(integer).and_then(|id| id.try_into().ok()).unwrap_or(next),
            loaded: slot.get("hasFilament").and_then(integer).unwrap_or(0) != 0,
            material: text("materialName"),
            colors: parse_color(&text("materialColor")).into_iter().collect(),
            ..FilamentSlot::default()
        });
    }
    Some(unit)
}

#[async_trait]
impl Printer for Flashforge {
    fn kind(&self) -> HostKind {
        HostKind::Flashforge
    }

    fn capabilities(&self) -> Capabilities {
        let api = self.has_api();
        Capabilities {
            print_after_upload: true,
            start_stored: !api,
            filaments: api,
            assign_spools: api,
            accepts_3mf: api,
            print_options: PrintSwitches {
                level_bed: api,
                calibrate_flow: api,
                timelapse: api,
                ..Default::default()
            },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        if !self.has_api() {
            self.console().await?.run("~M601 S1\r\n").await?;
            return Ok(DeviceInfo { name: "Flashforge".into(), ..DeviceInfo::default() });
        }
        let answer = self.detail().await?;
        let detail = answer.get("detail").unwrap_or(&answer);
        let text = |name: &str| detail.get(name).and_then(Value::as_str).map(device_text).unwrap_or_default();
        Ok(DeviceInfo {
            name: text("name"),
            model: text("model"),
            firmware: text("firmwareVersion"),
            serial: self.serial.clone(),
        })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        if self.has_api() {
            self.upload_api(job, file, transfer).await
        } else {
            self.upload_console(job, file, transfer).await
        }
    }

    async fn start(&self, path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        if self.has_api() {
            return Err(Error::Unsupported("starting a stored file"));
        }
        if path.chars().any(char::is_control) {
            return Err(Error::InvalidConfig("the file name contains control characters".into()));
        }
        let mut console = self.console().await?;
        console.report("~M119", true).await?;
        console.run(&format!("~M23 0:/user/{path}")).await
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        let answer = self.detail().await?;
        let name = answer.get("detail").unwrap_or(&answer).get("nozzleModel").and_then(Value::as_str);
        Ok(vec![name.map(Nozzle::of_name).unwrap_or_default()])
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        Ok(parse_station(&self.detail().await?).into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::net::TcpListener;

    use super::*;
    use crate::mock::{HttpMock, Reply, file_field, gcode_file};
    use crate::printer::{AfterUpload, SpoolChoice};
    use crate::status::SlotId;

    // The cases of the reference's tests/slic3rutils/test_printhost.cpp.
    #[test]
    fn material_slots_are_read_leniently() {
        let unit =
            parse_station(&json!({"detail": {"hasMatlStation": "1", "matlStationInfo": {"slotInfos": [
                {"slotId": "3", "hasFilament": 1, "materialName": "PLA", "materialColor": "#FF8000"},
                {"hasFilament": "false", "materialName": 7}, 5, null
            ]}}}))
            .unwrap();
        assert_eq!(unit.slots.len(), 2);
        assert!(unit.slots[0].loaded && !unit.slots[1].loaded);
        assert_eq!((unit.slots[0].index, unit.slots[1].index), (3, 2));
        assert!(parse_station(&json!({"detail": {"hasMatlStation": false}})).is_none());
        assert!(parse_station(&json!([1])).is_none());
        assert!(parse_station(&json!({"MatlStationInfo": {"SlotCnt": 4}})).unwrap().slots.is_empty());
    }

    #[test]
    fn answers_carry_a_code() {
        assert!(check(&json!({"code": 0})).is_ok());
        assert!(check(&json!({"err": "0"})).is_ok());
        assert!(
            matches!(check(&json!({"code": 1, "message": "bad code"})), Err(Error::Rejected(text)) if text == "bad code (1)")
        );
        assert!(check(&json!([])).is_err());
    }

    #[test]
    fn https_is_not_taken_for_granted() {
        let config =
            PrinterConfig { address: "https://p.lan".into(), serial: "S".into(), ..Default::default() };
        let credentials = Credentials { access_code: "1234".into(), ..Default::default() };
        assert!(matches!(Flashforge::new(&config, credentials), Err(Error::InvalidConfig(_))));
        assert!(Flashforge::new(&config, Credentials::default()).is_ok(), "nothing to protect");
    }

    #[tokio::test]
    async fn the_http_api_gets_settings_as_headers() {
        let http = HttpMock::start(Arc::new(|_| Reply::json(json!({"code": 0, "message": "Success"})))).await;
        let config =
            PrinterConfig { address: "127.0.0.1".into(), serial: "SN1".into(), ..Default::default() };
        let credentials = Credentials { access_code: "1234".into(), ..Default::default() };
        let printer = Flashforge { api_port: http.port(), ..Flashforge::new(&config, credentials).unwrap() };
        let file = gcode_file(b"G1\n");
        let spool = SpoolChoice {
            tool: 0,
            slot: SlotId { unit: 0, slot: 2 },
            material: "PLA".into(),
            color: [1, 2, 3, 255],
            slot_material: "PETG".into(),
            slot_color: [255, 0, 0, 255],
            slot_preset_id: String::new(),
        };
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "a b[1].gcode".into(),
            after: AfterUpload::Print,
            options: PrintOptions { level_bed: true, spools: vec![spool], ..Default::default() },
            ..Default::default()
        };
        printer.upload(&job, &Transfer::new()).await.unwrap();
        let request = &http.requests()[1];
        assert_eq!((request.method.as_str(), request.target.as_str()), ("POST", "/uploadGcode"));
        for (name, value) in [
            ("serialNumber", "SN1"),
            ("checkCode", "1234"),
            ("fileSize", "3"),
            ("printNow", "true"),
            ("levelingBeforePrint", "true"),
            ("flowCalibration", "false"),
            ("firstLayerInspection", "false"),
            ("timeLapseVideo", "false"),
            ("useMatlStation", "true"),
            ("gcodeToolCnt", "1"),
        ] {
            assert_eq!(request.header(name), Some(value), "{name}");
        }
        let mappings = base64::engine::general_purpose::STANDARD
            .decode(request.header("materialMappings").unwrap())
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&mappings).unwrap(),
            json!([{"toolId": 0, "slotId": 2, "materialName": "PETG", "toolMaterialColor": "#010203", "slotMaterialColor": "#FF0000"}])
        );
        assert_eq!(request.form(), [("gcodeFile", "a b_1_.gcode", "G1\n")].map(file_field));
    }

    #[tokio::test]
    async fn a_running_print_is_not_replaced() {
        let http = HttpMock::start(Arc::new(|_| {
            Reply::json(json!({"code": 0, "detail": {"status": "pause", "nozzleModel": "0.6mm"}}))
        }))
        .await;
        let config =
            PrinterConfig { address: "127.0.0.1".into(), serial: "SN1".into(), ..Default::default() };
        let credentials = Credentials { access_code: "1234".into(), ..Default::default() };
        let printer = Flashforge { api_port: http.port(), ..Flashforge::new(&config, credentials).unwrap() };
        assert_eq!(printer.nozzles().await.unwrap()[0].diameter, Some(0.6));
        let file = gcode_file(b"G1\n");
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "a.gcode".into(),
            after: AfterUpload::Print,
            ..Default::default()
        };
        assert!(matches!(printer.upload(&job, &Transfer::new()).await, Err(Error::Busy(_))));
        assert!(http.requests().iter().all(|request| request.target == "/detail"));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(line, "~M119\n");
            stream.get_mut().write_all(b"MachineStatus: BUILDING_FROM_SD\r\nok\r\n").await.unwrap();
            line.clear();
            assert_eq!(stream.read_line(&mut line).await.unwrap(), 0, "no start may follow");
        });
        let config = PrinterConfig { address: "127.0.0.1".into(), ..Default::default() };
        let printer =
            Flashforge { console_port: port, ..Flashforge::new(&config, Credentials::default()).unwrap() };
        assert!(matches!(
            printer.start("a.gcode", None, &PrintOptions::default()).await,
            Err(Error::Busy(_))
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn the_console_receives_the_file_in_one_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut commands = Vec::new();
            let mut data = Vec::new();
            loop {
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap() == 0 {
                    return (commands, data);
                }
                let line = line.trim().to_owned();
                if line.is_empty() {
                    continue;
                }
                stream.get_mut().write_all(b"CMD received.\r\nok\r\n").await.unwrap();
                if let Some(size) = line.strip_prefix("~M28 ").and_then(|rest| rest.split(' ').next()) {
                    data = vec![0; size.parse().unwrap()];
                    stream.read_exact(&mut data).await.unwrap();
                }
                commands.push(line);
            }
        });
        let config = PrinterConfig { address: "127.0.0.1".into(), ..Default::default() };
        let printer = Flashforge {
            console_port: port,
            save_delay: Duration::ZERO,
            ..Flashforge::new(&config, Credentials::default()).unwrap()
        };
        let content = b"G1 X1 Y1\n".repeat(1000);
        let file = gcode_file(&content);
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "a b.gcode".into(),
            after: AfterUpload::Print,
            ..Default::default()
        };
        let transfer = Transfer::new();
        printer.upload(&job, &transfer).await.unwrap();
        assert_eq!(transfer.progress().borrow().percent(), 100);
        let (commands, data) = server.await.unwrap();
        assert_eq!(
            commands,
            [
                "~M601 S1",
                "~M115",
                "~M650",
                "~M119",
                "~M28 9000 0:/user/a_b.gcode",
                "~M29",
                "~M23 0:/user/a_b.gcode"
            ]
        );
        assert_eq!(data, content);
    }
}
