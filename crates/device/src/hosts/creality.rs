//! Creality printers with the vendor's own firmware: upload over HTTP, everything else over a WebSocket.
//!
//! The firmware also runs a Moonraker that answers status requests, which provides the live status.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout_at};

use super::{Site, not_started, prepare};
use crate::error::{Error, Result, excerpt};
use crate::http::{Auth, Form};
use crate::moonraker::Moonraker;
use crate::net::{encode, url_host};
use crate::printer::{
    Capabilities, DeviceInfo, HostKind, PrintOptions, PrintSwitches, Printer, PrinterConfig, UploadJob,
    Uploaded,
};
use crate::secret::Credentials;
use crate::status::{FilamentSlot, FilamentUnit, StatusSink, UnitKind, device_text, parse_color};
use crate::transfer::Transfer;
use crate::ws::Socket;

/// Models that can have a CFS, by the name `/info` gives. Orca: CrealityPrint.cpp::cfs_capable_models
const CFS_MODELS: [(&str, &str); 13] = [
    ("F008", "K2 Plus"),
    ("F012", "K2 Pro"),
    ("F016", "K2 SE"),
    ("F021", "K2"),
    ("F022", "SPARKX i7"),
    ("K1", "K1"),
    ("K1 Max", "K1 Max"),
    ("K1 Max_CFS-C", "K1 Max_CFS-C"),
    ("K1 SE", "K1 SE"),
    ("K1 SE_CFS-C", "K1 SE_CFS-C"),
    ("K1C", "K1C"),
    ("K1C_CFS-C", "K1C_CFS-C"),
    ("K1_CFS-C", "K1_CFS-C"),
];

/// Models whose firmware keeps G-code under `/usr/data` instead of `/mnt/UDISK`.
const USR_DATA_MODELS: [&str; 15] = [
    "F001",
    "F002",
    "F003",
    "F004",
    "F005",
    "F016",
    "Ender-3 V2 Neo",
    "K1",
    "K1 Max",
    "K1 Max_CFS-C",
    "K1 SE",
    "K1 SE_CFS-C",
    "K1C",
    "K1C_CFS-C",
    "K1_CFS-C",
];

#[derive(Clone)]
struct Limits {
    connect: Duration,
    reply: Duration,
    /// Slot query, extended to `reply` once the printer reports a CFS and cut to `no_cfs` when it reports none.
    slots: Duration,
    no_cfs: Duration,
    files: Duration,
    files_retry: Duration,
}

const LIMITS: Limits = Limits {
    connect: Duration::from_secs(5),
    reply: Duration::from_secs(10),
    slots: Duration::from_secs(5),
    no_cfs: Duration::from_secs(2),
    files: Duration::from_secs(3),
    files_retry: Duration::from_millis(500),
};

pub struct Creality {
    site: Site,
    control_port: u16,
    limits: Limits,
    moonraker: Moonraker,
}

/// The marketing name of a model that can print from a CFS.
pub(crate) fn cfs_model_name(model: &str) -> Option<&'static str> {
    CFS_MODELS.iter().find(|(code, _)| *code == model).map(|(_, name)| *name)
}

impl Creality {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let site = Site::new(config, Auth::Bearer(credentials.api_key.clone()))?;
        Ok(Self { site, control_port: 9999, limits: LIMITS, moonraker: Moonraker::new(config, credentials)? })
    }

    async fn model(&self) -> Result<String> {
        let answer = self.site.send(self.site.get("info")?.timeout(Duration::from_secs(5))).await?;
        // Older firmware answers with a page instead of JSON; that is still this printer.
        let info = answer.json().unwrap_or_default();
        Ok(info.get("model").and_then(Value::as_str).map(device_text).unwrap_or_default())
    }

    async fn control(&self) -> Result<Socket> {
        let url = format!("ws://{}:{}/", url_host(&self.site.host()?), self.control_port);
        Socket::connect(&url, None, &self.site.http.tls, self.limits.connect).await
    }

    /// Reads until a message contains `key`. `other` sees every other message and may move the deadline.
    async fn await_reply(
        &self,
        socket: &mut Socket,
        mut deadline: Instant,
        key: &str,
        mut other: impl FnMut(&str, &mut Instant),
    ) -> Result<Option<Value>> {
        loop {
            let Ok(message) = timeout_at(deadline, socket.text()).await else { return Ok(None) };
            let Some(message) = message? else {
                return Err(Error::Disconnected("the control connection closed".into()));
            };
            if message.contains("heart_beat") {
                // K1 firmware drops clients that do not acknowledge.
                socket.send("ok").await?;
            } else if message.contains(key) {
                return crate::http::read_json(message.as_bytes()).map(Some).map_err(Error::malformed);
            } else {
                other(&message, &mut deadline);
            }
        }
    }

    /// The spools of all connected CFS boxes and the spool holder.
    async fn slots(&self) -> Result<Vec<FilamentUnit>> {
        let mut socket = self.control().await?;
        let sent = Instant::now();
        socket.send(json!({"method": "get", "params": {"boxsInfo": 1}}).to_string()).await?;
        let limits = &self.limits;
        let mut no_cfs = false;
        let reply = self
            .await_reply(&mut socket, sent + limits.slots, "boxsInfo", |message, deadline| {
                let status = if message.contains("cfsConnect") {
                    crate::http::read_json(message.as_bytes()).ok()
                } else {
                    None
                };
                match status.as_ref().and_then(|status: &Value| status.get("cfsConnect")?.as_i64()) {
                    // Some printers report no CFS and still send the slots, but soon or not at all.
                    Some(0) if !no_cfs => {
                        no_cfs = true;
                        *deadline = (*deadline).min(Instant::now() + limits.no_cfs);
                    }
                    Some(1) => {
                        no_cfs = false;
                        *deadline = sent + limits.slots.max(limits.reply);
                    }
                    _ => {}
                }
            })
            .await?;
        socket.close().await;
        match reply {
            Some(reply) => parse_boxes(&reply),
            None if no_cfs => Ok(Vec::new()),
            None => Err(Error::Timeout(sent.elapsed())),
        }
    }

    /// The full path under which the printer lists an upload, if it does.
    async fn listed_path(&self, remote: &str) -> Result<Option<String>> {
        // A connection of its own, since the K1 SE closes it after one reply.
        let mut socket = self.control().await?;
        let deadline = Instant::now() + self.limits.files;
        let mut found = None;
        loop {
            let request = json!({"method": "get", "params": {"reqGcodeFile": 1}}).to_string();
            if socket.send(request).await.is_err() {
                return Ok(None);
            }
            let reply = self.await_reply(&mut socket, deadline, "retGcodeFileInfo", |_, _| {}).await;
            // Without a list, the model decides on the folder.
            let Ok(Some(reply)) = reply else { return Ok(None) };
            match find_listed(&reply, remote) {
                Listing::Found(path) => found = Some(path),
                Listing::Unreadable => {}
                // A printer can answer before it has indexed the new file.
                Listing::Missing if Instant::now() + self.limits.files_retry < deadline => {
                    sleep(self.limits.files_retry).await;
                    continue;
                }
                Listing::Missing => {}
            }
            socket.close().await;
            return Ok(found);
        }
    }
}

enum Listing {
    Found(String),
    Missing,
    Unreadable,
}

/// K2 firmware lists objects with a path, K1 firmware one text of `folder:name:size:…;` entries.
/// Orca: CrealityPrint.cpp::listed_gcode_path
fn find_listed(reply: &Value, remote: &str) -> Listing {
    let suffix = format!("/printer_data/gcodes/{remote}");
    if let Some(files) = reply.get("retGcodeFileInfo2").and_then(Value::as_array) {
        let mut paths = files.iter().filter_map(|file| file.get("path")?.as_str());
        return paths
            .find(|path| path.ends_with(&suffix))
            .map_or(Listing::Missing, |path| Listing::Found(path.into()));
    }
    let Some(info) = reply.pointer("/retGcodeFileInfo/fileInfo").and_then(Value::as_str) else {
        return Listing::Unreadable;
    };
    // Searching for the name keeps names that contain a separator intact.
    let name = remote.rsplit('/').next().unwrap_or(remote);
    let field = format!(":{name}:");
    for (at, _) in info.match_indices(&field) {
        let start = info[..at].rfind(';').map_or(0, |separator| separator + 1);
        let path = format!("{}/{name}", &info[start..at]);
        if path.ends_with(&suffix) {
            return Listing::Found(path);
        }
    }
    Listing::Missing
}

/// Orca: CrealityPrintAgent.cpp::parse_cfs_response
fn parse_boxes(reply: &Value) -> Result<Vec<FilamentUnit>> {
    let boxes = reply.pointer("/boxsInfo/materialBoxs").and_then(Value::as_array);
    let boxes = boxes.ok_or_else(|| Error::Malformed("no material boxes in the answer".into()))?;
    let number = |value: &Value, name: &str| value.get(name).and_then(Value::as_i64).unwrap_or(0);
    let text = |value: &Value, name: &str| {
        value.get(name).and_then(Value::as_str).map(device_text).unwrap_or_default()
    };
    let mut units = Vec::new();
    for entry in boxes.iter().take(16) {
        let spool_holder = number(entry, "type") != 0;
        if !spool_holder && number(entry, "state") != 1 {
            continue;
        }
        let Ok(id) = u8::try_from(number(entry, "id")) else { continue };
        let mut unit =
            FilamentUnit::new(id, if spool_holder { UnitKind::ExternalSpool } else { UnitKind::Cfs });
        for spool in entry.get("materials").and_then(Value::as_array).into_iter().flatten().take(16) {
            let Ok(index) = u8::try_from(number(spool, "id")) else { continue };
            let (vendor, name, material) = (text(spool, "vendor"), text(spool, "name"), text(spool, "type"));
            // The colour is "#0RRGGBB".
            let color = text(spool, "color");
            let color = if color.len() == 8 { color.get(2..).unwrap_or_default() } else { &color };
            unit.slots.push(FilamentSlot {
                index,
                // 1 and 2 both mean loaded; firmware versions differ on which marks the active spool.
                loaded: number(spool, "state") != 0 && !(vendor.is_empty() && material.is_empty()),
                brand: [vendor, name]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                material,
                colors: parse_color(color).into_iter().collect(),
                ..FilamentSlot::default()
            });
        }
        units.push(unit);
    }
    Ok(units)
}

/// Orca: CrealityPrint.cpp::start_print_commands
fn start_commands(multi_color: bool, path: &str, options: &PrintOptions) -> Vec<String> {
    let self_test = options.self_test as u8;
    let set = |params: Value| json!({"method": "set", "params": params}).to_string();
    // Box 0 is the spool holder. An empty mapping would make the firmware report missing material.
    let from_cfs =
        multi_color && !options.spools.is_empty() && options.spools.iter().all(|spool| spool.slot.unit != 0);
    if !from_cfs {
        let mut params = json!({"opGcodeFile": format!("printprt:{path}")});
        if multi_color {
            params["enableSelfTest"] = self_test.into();
        }
        return vec![set(params)];
    }
    let list: Vec<_> = options
        .spools
        .iter()
        .map(|spool| {
            let [red, green, blue, _] = spool.slot_color;
            json!({
                // The tool in the G-code, not the slot: the firmware numbers tools T1A, T1B, …
                "id": format!("T1{}", (b'A' + spool.tool.min(25)) as char),
                "type": spool.slot_material,
                "color": format!("#{red:02X}{green:02X}{blue:02X}"),
                "boxId": spool.slot.unit,
                "materialId": spool.slot.slot,
            })
        })
        .collect();
    vec![
        set(json!({"colorMatch": {"path": path, "list": list}})),
        set(json!({"multiColorPrint": {"gcode": path, "enableSelfTest": self_test}})),
    ]
}

#[async_trait]
impl Printer for Creality {
    fn kind(&self) -> HostKind {
        HostKind::CrealityPrint
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            start_stored: true,
            filaments: true,
            assign_spools: true,
            status: true,
            print_options: PrintSwitches { self_test: true, ..PrintSwitches::default() },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let model = self.model().await?;
        let name = cfs_model_name(&model).unwrap_or(&model).to_owned();
        Ok(DeviceInfo { name, model, ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let model = transfer.guard(self.model()).await?;
        let multi_color = cfs_model_name(&model).is_some();
        let name = job.file_name().replace(' ', "_");
        let mut form = Form::new();
        // Printers with a CFS ignore folders.
        let path = if multi_color || job.folder().is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", job.folder())
        };
        if !multi_color {
            form = form.text("path", job.folder());
        }
        let body = form.file("file", &name, file).body();
        self.site
            .send(self.site.post(&format!("upload/{}", encode(&name)), body)?.transfer(transfer))
            .await?;
        if job.prints() {
            transfer.guard(self.start(&path, job.plate, &job.options)).await.map_err(not_started)?;
        }
        Ok(Uploaded { path, started: job.prints(), ..Uploaded::default() })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, options: &PrintOptions) -> Result<()> {
        let model = self.model().await?;
        let full = match self.listed_path(path).await? {
            Some(path) => path,
            None => {
                let root = if USR_DATA_MODELS.contains(&&*model) { "/usr/data" } else { "/mnt/UDISK" };
                format!("{root}/printer_data/gcodes/{}", path.rsplit('/').next().unwrap_or(path))
            }
        };
        let commands = start_commands(cfs_model_name(&model).is_some(), &full, options);
        let mut socket = self.control().await?;
        let plain = commands.len() == 1;
        for command in commands {
            socket.send(command).await?;
        }
        if plain {
            // K1 firmware closes the connection when it accepts the command. Waiting for that also keeps the
            // close frame from arriving together with the command.
            let _ = tokio::time::timeout(self.limits.reply, socket.text()).await;
        }
        socket.close().await;
        Ok(())
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        self.slots().await
    }

    async fn stream_status(&self, sink: &StatusSink) -> Result<()> {
        match self.moonraker.stream_status(sink).await {
            Err(Error::Http { status: 404 | 501, message }) => {
                tracing::debug!(message = excerpt(&message), "this Creality firmware has no status service");
                Err(Error::Unsupported("live status"))
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mock::{HttpMock, Reply, WsMock};
    use crate::printer::{AfterUpload, SpoolChoice};
    use crate::status::SlotId;

    fn spool(tool: u8, unit: u8, slot: u8) -> SpoolChoice {
        SpoolChoice {
            tool,
            slot: SlotId { unit, slot },
            material: "PLA".into(),
            color: [0, 0, 0, 255],
            slot_material: "PLA".into(),
            slot_color: [255, 128, 0, 255],
            slot_preset_id: String::new(),
        }
    }

    async fn printer(model: &'static str, ws: &WsMock) -> (HttpMock, Creality) {
        let http = HttpMock::start(Arc::new(move |request| {
            assert_eq!(request.header("authorization"), Some("Bearer code"));
            Reply::json(json!({"model": model, "mac": "AA"}))
        }))
        .await;
        let config =
            PrinterConfig { address: http.address(), kind: HostKind::CrealityPrint, ..Default::default() };
        let credentials = Credentials { api_key: "code".into(), ..Default::default() };
        let mut printer = Creality::new(&config, credentials).unwrap();
        printer.control_port = ws.port();
        printer.limits = Limits {
            connect: Duration::from_secs(2),
            reply: Duration::from_millis(400),
            slots: Duration::from_millis(200),
            no_cfs: Duration::from_millis(80),
            files: Duration::from_millis(300),
            files_retry: Duration::from_millis(20),
        };
        (http, printer)
    }

    #[test]
    fn plain_starts_when_no_cfs_slot_is_mapped() {
        let commands = |multi, spools: Vec<_>| {
            start_commands(multi, "/p/a.gcode", &PrintOptions { spools, ..Default::default() })
        };
        let plain = json!({"method": "set", "params": {"opGcodeFile": "printprt:/p/a.gcode"}}).to_string();
        assert_eq!(commands(false, vec![spool(0, 1, 0)]), [plain]);
        let holder =
            json!({"method": "set", "params": {"opGcodeFile": "printprt:/p/a.gcode", "enableSelfTest": 0}})
                .to_string();
        assert_eq!(commands(true, vec![]), std::slice::from_ref(&holder));
        assert_eq!(commands(true, vec![spool(0, 1, 0), spool(1, 0, 0)]), [holder]);
    }

    #[test]
    fn cfs_starts_send_the_colour_match_first() {
        let options = PrintOptions {
            self_test: true,
            spools: vec![spool(0, 1, 2), spool(1, 2, 3)],
            ..Default::default()
        };
        let commands = start_commands(true, "/p/a.gcode", &options);
        let first: Value = serde_json::from_str(&commands[0]).unwrap();
        assert_eq!(
            first,
            json!({"method": "set", "params": {"colorMatch": {"path": "/p/a.gcode", "list": [
                {"id": "T1A", "type": "PLA", "color": "#FF8000", "boxId": 1, "materialId": 2},
                {"id": "T1B", "type": "PLA", "color": "#FF8000", "boxId": 2, "materialId": 3},
            ]}}})
        );
        let second = json!({"method": "set", "params": {"multiColorPrint": {"gcode": "/p/a.gcode", "enableSelfTest": 1}}});
        assert_eq!(commands[1], second.to_string());
    }

    #[test]
    fn uploads_are_found_in_both_list_formats() {
        let found = |reply: Value, name: &str| match find_listed(&reply, name) {
            Listing::Found(path) => Some(path),
            _ => None,
        };
        let new = json!({"retGcodeFileInfo2": [{"path": "/x/printer_data/gcodes/b.gcode"}, {"name": 1}]});
        assert_eq!(found(new.clone(), "b.gcode").unwrap(), "/x/printer_data/gcodes/b.gcode");
        assert!(found(new, "a.gcode").is_none());
        let old = json!({"retGcodeFileInfo": {"fileInfo":
            "/usr/data/printer_data/gcodes:a.gcode:12:1;/usr/data/printer_data/gcodes/sub:a;b.gcode:3:1;"}});
        assert_eq!(found(old.clone(), "a.gcode").unwrap(), "/usr/data/printer_data/gcodes/a.gcode");
        assert_eq!(found(old, "b.gcode"), None);
        assert!(matches!(find_listed(&json!({"retGcodeFileInfo": 1}), "a"), Listing::Unreadable));
    }

    #[test]
    fn slots_are_parsed_and_garbage_is_skipped() {
        let units = parse_boxes(&json!({"boxsInfo": {"materialBoxs": [
            {"id": 0, "state": 0, "type": 1, "materials": [{"id": 0, "state": 0, "color": "#0FFFFFF"}]},
            {"id": 1, "state": 1, "type": 0, "materials": [
                {"id": 0, "state": 2, "vendor": "Creality", "type": "PLA", "name": "Hyper PLA", "color": "#0FF8000"},
                {"id": 1, "state": 1, "vendor": "", "type": ""},
                {"id": "x"}, 7]},
            {"id": 2, "state": 0, "type": 0},
            {"id": 4000, "state": 1, "type": 0},
        ]}}))
        .unwrap();
        assert_eq!(units.iter().map(|unit| unit.id).collect::<Vec<_>>(), [0, 1]);
        let slot = &units[1].slots[0];
        assert!(slot.loaded && !units[1].slots[1].loaded);
        assert_eq!((slot.brand.as_str(), slot.colors[0]), ("Creality Hyper PLA", [255, 128, 0, 255]));
        assert!(parse_boxes(&json!({"boxsInfo": 3})).is_err());
    }

    #[tokio::test]
    async fn heartbeats_are_acknowledged_while_waiting_for_slots() {
        let ws = WsMock::start(|message| match message {
            "ok" => vec![r#"{"boxsInfo":{"materialBoxs":[]}}"#.into()],
            _ => vec![r#"{"ModeCode":"heart_beat"}"#.into(), r#"{"cfsConnect":1}"#.into()],
        })
        .await;
        let (_http, printer) = printer("F021", &ws).await;
        assert!(printer.filaments().await.unwrap().is_empty());
        assert_eq!(ws.received()[1], "ok");
    }

    #[tokio::test]
    async fn silent_printers_do_not_block() {
        let ws = WsMock::start(|_| vec![r#"{"cfsConnect":0}"#.into()]).await;
        let (_http, printer) = printer("F021", &ws).await;
        assert!(printer.filaments().await.unwrap().is_empty());
        let ws = WsMock::start(|_| vec![]).await;
        let (_http, printer) = super::tests::printer("F021", &ws).await;
        assert!(matches!(printer.filaments().await, Err(Error::Timeout(_))));
    }

    #[tokio::test]
    async fn an_upload_starts_at_the_path_the_printer_lists() {
        let ws = WsMock::start(|message| {
            if message.contains("reqGcodeFile") {
                vec![r#"{"retGcodeFileInfo2":[{"path":"/data/printer_data/gcodes/my_cube.gcode"}]}"#.into()]
            } else {
                vec!["{}".into()]
            }
        })
        .await;
        let (http, printer) = printer("F021", &ws).await;
        let file = crate::mock::gcode_file(b"G1 X1\n");
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "my cube.gcode".into(),
            after: AfterUpload::Print,
            ..Default::default()
        };
        let uploaded = printer.upload(&job, &Transfer::new()).await.unwrap();
        assert!(uploaded.started);
        let request = http.requests().into_iter().find(|request| request.method == "POST").unwrap();
        assert_eq!(request.target, "/upload/my_cube.gcode");
        assert_eq!(request.form(), [("file", "my_cube.gcode", "G1 X1\n")].map(crate::mock::file_field));
        assert!(ws.received().last().unwrap().contains("printprt:/data/printer_data/gcodes/my_cube.gcode"));
    }

    #[tokio::test]
    async fn unlisted_uploads_use_the_folder_of_the_model() {
        let ws = WsMock::start(|message| {
            if message.contains("reqGcodeFile") {
                vec![r#"{"retGcodeFileInfo2":[]}"#.into()]
            } else {
                vec!["{}".into()]
            }
        })
        .await;
        let (_http, printer) = printer("F001", &ws).await;
        printer.start("a.gcode", None, &PrintOptions::default()).await.unwrap();
        let received = ws.received();
        assert!(received.len() > 2, "the list is requested again");
        let expected = json!({"method": "set", "params": {"opGcodeFile": "printprt:/usr/data/printer_data/gcodes/a.gcode"}});
        assert_eq!(*received.last().unwrap(), expected.to_string());
    }
}
