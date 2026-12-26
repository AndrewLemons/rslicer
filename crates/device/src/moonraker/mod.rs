//! Klipper printers through Moonraker, including the variants Qidi and Snapmaker ship.

mod filament;
mod status;

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::error::{Error, Result, excerpt};
use crate::hosts::{Site, not_started, prepare, yes_no};
use crate::http::{Auth, Body, FileSlice, Form};
use crate::printer::{
    Capabilities, Command, Controls, DeviceInfo, HostKind, PrintOptions, Printer, PrinterConfig,
    SpeedControl, Storage, UploadJob, Uploaded,
};
use crate::safety;
use crate::secret::{Credentials, Secret};
use crate::status::{Fan, FilamentUnit, Nozzle, PrintId, StatusSink};
use crate::transfer::Transfer;

/// Klipper answers a script when it has run, and homing or heating takes a while.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);
/// Starting includes the printer's own preparation before Moonraker answers.
const START_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Moonraker {
    kind: HostKind,
    site: Site,
    key: Secret,
    model: String,
    accepts_3mf: bool,
    timing: status::Timing,
}

impl Moonraker {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let key = credentials.api_key;
        let auth = if key.is_empty() { Auth::None } else { Auth::Header("x-api-key", key.clone()) };
        Ok(Self {
            kind: config.kind,
            site: Site::new(config, auth)?,
            key,
            model: config.model.clone(),
            accepts_3mf: config.accepts_3mf,
            timing: status::Timing::default(),
        })
    }

    async fn result(&self, path: &str) -> Result<Value> {
        let mut answer = self.site.json(self.site.get(path)?).await?;
        Ok(match answer.get_mut("result") {
            Some(result) => result.take(),
            None => answer,
        })
    }

    async fn info(&self) -> Result<Value> {
        let info = self.result("server/info").await?;
        if info.get("klippy_state").is_none() {
            return Err(Error::WrongDevice { expected: "Moonraker", found: "another service".into() });
        }
        Ok(info)
    }

    async fn script(&self, script: &str) -> Result<()> {
        let request = self.site.post("printer/gcode/script", Body::json(&json!({"script": script})))?;
        self.site.send(request.timeout(SCRIPT_TIMEOUT)).await.map(drop)
    }

    async fn post(&self, path: &str) -> Result<()> {
        let request = self.site.post(path, Body::json(&json!({})))?;
        self.site.send(request.timeout(START_TIMEOUT)).await.map(drop)
    }

    /// Runs a command if the printer's state allows it. The state is asked for at that moment, as the live status may be a
    /// second old.
    async fn carry_out(&self, print: Option<&PrintId>, command: Command) -> Result<()> {
        match command {
            // Nothing is worth waiting for here, not even the state.
            Command::EmergencyStop => return self.post("printer/emergency_stop").await,
            Command::RestartFirmware => {
                // Klipper that has shut down, or never came up, prints nothing and does not say what it is doing. A restart
                // is what it needs then.
                if self.info().await?["klippy_state"] == "ready" {
                    command.check(self.now(false).await?.activity)?;
                }
                return self.post("printer/firmware_restart").await;
            }
            _ => {}
        }
        let script = gcode(&command)?;
        if print.is_some() || command.depends_on_state() {
            let status = self.now(print.is_some()).await?;
            print.map_or(Ok(()), |print| safety::check_print(print, &status))?;
            command.check(status.activity)?;
        }
        self.script(&script).await
    }

    /// Klipper refuses a second file while one is printing, but not while one is paused.
    async fn start_file(&self, path: &str, plate: Option<u32>) -> Result<()> {
        let mut request = json!({"filename": path});
        if let Some(plate) = plate {
            // Text, as the reference sends it.
            request["plateindex"] = (plate + 1).to_string().into();
        }
        safety::check_start(self.now(false).await?.activity)?;
        let request = self.site.post("printer/print/start", Body::json(&request))?;
        self.site.send(request.timeout(START_TIMEOUT)).await.map(drop)
    }
}

/// Orca: MoonrakerPrinterAgent.cpp::UploadFile::upload_name
fn upload_name(name: &str, bundle: bool) -> String {
    let ends = |name: &str, extension: &str| {
        name.len()
            .checked_sub(extension.len())
            .is_some_and(|at| name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(extension))
    };
    let mut stem = name;
    for extension in [".3mf", ".gcode"] {
        if ends(stem, extension) {
            stem = &stem[..stem.len() - extension.len()];
        }
    }
    // Klipper's print start cannot take # ; * or control characters.
    let replace = |c: char| if c.is_ascii_control() || "\"#;*/\\".contains(c) { '_' } else { c };
    let stem: String = stem.chars().map(replace).collect();
    // A leading dot hides the file, and a leading space may be trimmed from the stored name.
    let mut stem = stem.trim_start_matches(['.', ' ']).to_owned();
    // Printer file systems allow 255 bytes per name.
    let limit = stem.floor_char_boundary(255 - ".gcode.3mf".len());
    stem.truncate(limit);
    if stem.is_empty() {
        stem.push_str("print");
    }
    stem + if bundle { ".gcode.3mf" } else { ".gcode" }
}

/// The G-code for a command, for printers controlled by nothing else.
fn gcode(command: &Command) -> Result<String> {
    Ok(match command {
        Command::Pause => "PAUSE".into(),
        Command::Resume => "RESUME".into(),
        Command::Stop => "CANCEL_PRINT".into(),
        Command::Home => "G28".into(),
        Command::MotorsOff => "M84".into(),
        Command::Bed { celsius } => format!("SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET={celsius}"),
        Command::Nozzle { extruder, celsius } => {
            format!("SET_HEATER_TEMPERATURE HEATER={} TARGET={celsius}", extruder_name(*extruder))
        }
        Command::Fan { fan: Fan::Part, percent } => {
            format!("M106 S{}", (*percent).min(100) as u32 * 255 / 100)
        }
        Command::SpeedPercent(percent) => format!("M220 S{}", percent.clamp(&1, &1000)),
        Command::Jog { axis, mm, mm_per_min } => relative(axis.letter(), *mm, *mm_per_min)?,
        Command::Extrude { extruder, mm, mm_per_min } => {
            let select = if *extruder == 0 {
                String::new()
            } else {
                format!("ACTIVATE_EXTRUDER EXTRUDER=extruder{extruder}\n")
            };
            format!("{select}{}", relative('E', *mm, *mm_per_min)?)
        }
        Command::Gcode(text) => text.clone(),
        _ => return Err(Error::Unsupported("this command")),
    })
}

fn extruder_name(index: u8) -> String {
    if index == 0 { "extruder".into() } else { format!("extruder{index}") }
}

/// A move that leaves the positioning mode as it was, so it is safe during a pause.
fn relative(axis: char, mm: f32, mm_per_min: u32) -> Result<String> {
    if !mm.is_finite() || mm_per_min == 0 {
        return Err(Error::InvalidConfig("the distance or speed is not valid".into()));
    }
    Ok(format!(
        "SAVE_GCODE_STATE NAME=rslicer\nG91\nM83\nG1 {axis}{mm:.2} F{mm_per_min}\nRESTORE_GCODE_STATE NAME=rslicer"
    ))
}

#[async_trait]
impl Printer for Moonraker {
    fn kind(&self) -> HostKind {
        self.kind
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            start_stored: true,
            storages: true,
            filaments: true,
            assign_spools: self.kind == HostKind::Qidi,
            // Bundles for other printers are unpacked before the upload.
            accepts_3mf: true,
            status: true,
            controls: Controls {
                pause: true,
                stop: true,
                nozzle: true,
                bed: true,
                fans: vec![Fan::Part],
                jog: true,
                gcode: true,
                speed: SpeedControl::Percent,
                motors_off: true,
                restart_firmware: true,
                emergency_stop: true,
                ..Controls::default()
            },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let info = self.info().await?;
        let text =
            |name: &str| info.get(name).and_then(Value::as_str).map(excerpt).filter(|text| !text.is_empty());
        Ok(DeviceInfo {
            name: text("machine_name")
                .or_else(|| text("hostname"))
                .unwrap_or_else(|| self.kind.label().into()),
            model: text("machine_name").unwrap_or_default(),
            firmware: text("moonraker_version").unwrap_or_default(),
            serial: String::new(),
        })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let mut file = prepare(job, transfer).await?;
        transfer.guard(self.info()).await?;
        if job.prints() {
            // Moonraker may first have to switch the printer on, and then Klipper does not answer yet.
            match transfer.guard(self.now(false)).await {
                Ok(status) if status.activity.is_busy() => safety::check_start(status.activity)?,
                Ok(_) | Err(Error::Http { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        let is_3mf = job.file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("3mf"));
        let bundle = is_3mf && self.accepts_3mf;
        // Klipper reads any file as G-code. The extracted file is deleted when this goes out of scope.
        let extracted = if is_3mf && !bundle {
            let extracted = transfer.guard(crate::plate::extract(&job.file, job.plate, transfer)).await?;
            file = FileSlice::whole(extracted.path()).await?;
            transfer.begin(file.total());
            Some(extracted)
        } else {
            None
        };
        let name = upload_name(job.file_name(), bundle);
        let plate = if bundle { Some(job.plate.unwrap_or(0)) } else { None };
        // Qidi's slots have to be saved between the upload and the start.
        let slots =
            if self.kind == HostKind::Qidi { filament::qidi_slot_script(&job.options.spools) } else { None };
        let direct = job.prints() && slots.is_none();

        let mut form = Form::new().text("root", if job.storage.is_empty() { "gcodes" } else { &job.storage });
        if !job.folder().is_empty() {
            form = form.text("path", job.folder());
        }
        let body = form
            .maybe("plateindex", plate.map(|plate| (plate + 1).to_string()))
            .text("print", yes_no(direct))
            .file("file", &name, file)
            .body();
        let answer = self.site.send(self.site.post("server/files/upload", body)?.transfer(transfer)).await?;
        drop(extracted);

        // Not wrapped in "result", unlike every other answer. Slimmer servers leave parts of it out.
        let answer = answer.json().unwrap_or_default();
        let path =
            answer.pointer("/item/path").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| {
                if job.folder().is_empty() { name } else { format!("{}/{name}", job.folder()) }
            });
        // Queued counts as well: Moonraker may first have to switch the printer on.
        let flag = |name: &str| answer.get(name).and_then(Value::as_bool).unwrap_or(false);
        let mut started = flag("print_started") || flag("print_queued");
        if job.prints() && !started {
            let start = async {
                if let Some(script) = &slots {
                    self.script(script).await?;
                }
                self.start_file(&path, plate).await
            };
            transfer.guard(start).await.map_err(not_started)?;
            started = true;
        }
        Ok(Uploaded { path, started, ..Uploaded::default() })
    }

    async fn start(&self, path: &str, plate: Option<u32>, options: &PrintOptions) -> Result<()> {
        if self.kind == HostKind::Qidi
            && let Some(script) = filament::qidi_slot_script(&options.spools)
        {
            safety::check_start(self.now(false).await?.activity)?;
            self.script(&script).await?;
        }
        let bundle = path.to_ascii_lowercase().ends_with(".3mf");
        self.start_file(path, bundle.then(|| plate.unwrap_or(0))).await
    }

    async fn storages(&self) -> Result<Vec<Storage>> {
        let roots = match self.result("server/files/roots").await {
            // Older versions and look-alikes do not have it and use "gcodes".
            Err(Error::Http { status: 404 | 501, .. }) => {
                return Err(Error::Unsupported("choosing a storage"));
            }
            other => other?,
        };
        let writable = |root: &Value| {
            let name = root.get("name")?.as_str().filter(|name| !name.is_empty())?;
            let writable = root.get("permissions")?.as_str()?.contains('w');
            writable.then(|| Storage { path: excerpt(name), name: excerpt(name), free_bytes: None })
        };
        let roots =
            roots.as_array().ok_or_else(|| Error::Malformed("no storage list in the answer".into()))?;
        Ok(roots.iter().take(64).filter_map(writable).collect())
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        match self.kind {
            HostKind::Qidi => self.qidi_filaments().await,
            HostKind::Snapmaker => self.snapmaker_filaments().await,
            _ => self.klipper_filaments().await,
        }
    }

    async fn stream_status(&self, sink: &StatusSink) -> Result<()> {
        self.run_status(sink).await
    }

    async fn command(&self, command: Command) -> Result<()> {
        self.carry_out(None, command).await
    }

    async fn command_on(&self, print: &PrintId, command: Command) -> Result<()> {
        self.carry_out(Some(print), command).await
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        self.configured_nozzles().await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mock::{Field, HttpMock, Reply, gcode_file};
    use crate::printer::{AfterUpload, Axis, SpoolChoice};
    use crate::status::{Activity, SlotId};

    pub(super) fn printer(http: &HttpMock, kind: HostKind) -> Moonraker {
        let config = PrinterConfig { address: http.address(), kind, ..PrinterConfig::default() };
        Moonraker::new(&config, Credentials { api_key: "key".into(), ..Default::default() }).unwrap()
    }

    fn job(file: &std::path::Path, name: &str) -> UploadJob {
        UploadJob {
            file: file.into(),
            remote_name: name.into(),
            after: AfterUpload::Print,
            ..Default::default()
        }
    }

    const NOW: &str = "/printer/objects/query?print_stats";

    fn state(state: &str) -> Reply {
        Reply::json(
            json!({"result": {"status": {"print_stats": {"state": state, "filename": "sub/vase.gcode"}}}}),
        )
    }

    /// Answers `server/info` and an upload; everything else succeeds.
    async fn server(upload: Value) -> HttpMock {
        HttpMock::start(Arc::new(move |request| match request.target.as_str() {
            "/server/info" => Reply::json(json!({"result": {"klippy_state": "ready"}})),
            "/server/files/upload" => Reply::json(upload.clone()),
            NOW => state("standby"),
            _ => Reply::json(json!({"result": "ok"})),
        }))
        .await
    }

    // The list of the reference's tests/slic3rutils/test_moonraker_printer_agent.cpp.
    #[test]
    fn upload_names_are_safe_for_klipper() {
        for (name, expected) in [
            ("cube.gcode", "cube.gcode"),
            ("cube.gcode.3mf", "cube.gcode"),
            ("cube.3mf", "cube.gcode"),
            ("cube", "cube.gcode"),
            ("a#b;c*d\"e.gcode", "a_b_c_d_e.gcode"),
            ("..hidden.gcode", "hidden.gcode"),
            (" . x.gcode", "x.gcode"),
            (".gcode", "print.gcode"),
            ("Würfel 1.gcode", "Würfel 1.gcode"),
        ] {
            assert_eq!(upload_name(name, false), expected);
        }
        assert_eq!(upload_name("cube.GCODE.3MF", true), "cube.gcode.3mf");
        let long = upload_name(&"ü".repeat(200), true);
        assert!(long.len() <= 255 && long.ends_with("ü.gcode.3mf"));
    }

    #[tokio::test]
    async fn moonraker_starts_the_print_itself_when_it_can() {
        for flag in ["print_started", "print_queued"] {
            let http = server(json!({"item": {"path": "sub/a.gcode"}, flag: true})).await;
            let file = gcode_file(b"G1\n");
            let uploaded = printer(&http, HostKind::Moonraker)
                .upload(&job(file.path(), "a.gcode"), &Transfer::new())
                .await;
            assert_eq!(
                uploaded.unwrap(),
                Uploaded { path: "sub/a.gcode".into(), started: true, ..Default::default() }
            );
            let requests = http.requests();
            assert_eq!(requests.len(), 3);
            assert_eq!(requests[2].header("x-api-key"), Some("key"));
            assert_eq!(
                requests[2].form(),
                [
                    Field::text("root", "gcodes"),
                    Field::text("print", "true"),
                    crate::mock::file_field(("file", "a.gcode", "G1\n"))
                ]
            );
        }
    }

    #[tokio::test]
    async fn otherwise_the_stored_name_is_started() {
        let http = server(json!({"item": {"path": "renamed.gcode"}, "print_started": false})).await;
        let file = gcode_file(b"G1\n");
        printer(&http, HostKind::Moonraker)
            .upload(&job(file.path(), "a.gcode"), &Transfer::new())
            .await
            .unwrap();
        let last = http.requests().pop().unwrap();
        assert_eq!(last.target, "/printer/print/start");
        assert_eq!(last.header("content-type"), Some("application/json"));
        assert_eq!(last.body, br#"{"filename":"renamed.gcode"}"#);
    }

    #[tokio::test]
    async fn a_failed_start_says_that_the_file_arrived() {
        let http = HttpMock::start(Arc::new(|request| match request.target.as_str() {
            "/server/info" => Reply::json(json!({"result": {"klippy_state": "ready"}})),
            "/server/files/upload" => Reply::text("not json"),
            NOW => state("complete"),
            _ => Reply::status(400, "start rejected"),
        }))
        .await;
        let file = gcode_file(b"G1\n");
        let error =
            printer(&http, HostKind::Moonraker).upload(&job(file.path(), "a.gcode"), &Transfer::new()).await;
        let error = error.unwrap_err();
        assert!(
            matches!(&error, Error::NotStarted(inner) if inner.to_string() == "HTTP 400: start rejected"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn bundles_are_unpacked_unless_the_printer_takes_them() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.gcode.3mf");
        crate::plate::tests::write_bundle(&path, &[(2, "PLATE TWO")]);
        let http = server(json!({"print_started": true})).await;
        let mut printer = printer(&http, HostKind::Moonraker);
        let job = UploadJob { plate: Some(1), ..job(&path, "a.gcode.3mf") };
        printer.upload(&job, &Transfer::new()).await.unwrap();
        let form = http.requests().pop().unwrap().form();
        assert_eq!(form.last().unwrap(), &crate::mock::file_field(("file", "a.gcode", "PLATE TWO")));
        printer.accepts_3mf = true;
        printer.upload(&job, &Transfer::new()).await.unwrap();
        let form = http.requests().pop().unwrap().form();
        assert_eq!(form[1], Field::text("plateindex", "2"));
        assert_eq!(form.last().unwrap().file_name.as_deref(), Some("a.gcode.3mf"));
    }

    #[tokio::test]
    async fn qidi_slots_are_chosen_before_the_start() {
        let http = server(json!({"item": {"path": "a.gcode"}})).await;
        let file = gcode_file(b"G1\n");
        let spool = SpoolChoice {
            tool: 0,
            slot: SlotId { unit: 1, slot: 2 },
            material: String::new(),
            color: [0; 4],
            slot_material: String::new(),
            slot_color: [0; 4],
            slot_preset_id: String::new(),
        };
        let mut job = job(file.path(), "a.gcode");
        job.options.spools = vec![spool];
        printer(&http, HostKind::Qidi).upload(&job, &Transfer::new()).await.unwrap();
        let targets: Vec<_> = http.requests().iter().map(|request| request.target.clone()).collect();
        assert_eq!(
            targets,
            [
                "/server/info",
                NOW,
                "/server/files/upload",
                "/printer/gcode/script",
                NOW,
                "/printer/print/start"
            ]
        );
        assert_eq!(http.requests()[2].form()[1], Field::text("print", "false"));
        let script: Value = serde_json::from_slice(&http.requests()[3].body).unwrap();
        assert_eq!(
            script["script"],
            "SAVE_VARIABLE VARIABLE=enable_box VALUE=1\nSAVE_VARIABLE VARIABLE=value_t0 VALUE=\"'slot6'\""
        );
    }

    #[tokio::test]
    async fn commands_are_scripts() {
        let http = server(json!({})).await;
        let printer = printer(&http, HostKind::Moonraker);
        for (command, script) in [
            (Command::Pause, "PAUSE"),
            (Command::Stop, "CANCEL_PRINT"),
            (Command::Home, "G28"),
            (Command::MotorsOff, "M84"),
            (
                Command::Nozzle { extruder: 0, celsius: 210 },
                "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=210",
            ),
            (Command::Nozzle { extruder: 1, celsius: 0 }, "SET_HEATER_TEMPERATURE HEATER=extruder1 TARGET=0"),
            (Command::Bed { celsius: 60 }, "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=60"),
        ] {
            printer.command(command).await.unwrap();
            assert_eq!(http.requests().pop().unwrap().body, json!({"script": script}).to_string().as_bytes());
        }
        assert!(printer.command(Command::Jog { axis: Axis::X, mm: f32::NAN, mm_per_min: 1 }).await.is_err());
        assert!(matches!(printer.command(Command::DismissError).await, Err(Error::Unsupported(_))));
    }

    /// A printer in this state whose history knows the print as number 2B.
    async fn printing(now: &'static str) -> HttpMock {
        HttpMock::start(Arc::new(move |request| match request.target.as_str() {
            "/server/info" => Reply::json(json!({"result": {"klippy_state": "ready"}})),
            NOW => state(now),
            "/server/history/list?limit=1&order=desc" => Reply::json(json!({"result": {"jobs": [
                {"job_id": "00002B", "filename": "sub/vase.gcode", "status": "in_progress"}
            ]}})),
            _ => Reply::json(json!({"result": "ok"})),
        }))
        .await
    }

    #[tokio::test]
    async fn nothing_moves_through_a_running_print() {
        for (now, activity) in
            [("printing", Activity::Printing), ("paused", Activity::Paused), ("surprise", Activity::Unknown)]
        {
            let http = printing(now).await;
            let printer = printer(&http, HostKind::Moonraker);
            for command in [
                Command::Home,
                Command::Jog { axis: Axis::Z, mm: -1.0, mm_per_min: 600 },
                Command::Gcode("G28 Z".into()),
            ] {
                let refused = printer.command(command).await;
                assert!(matches!(refused, Err(Error::NotNow { activity: found, .. }) if found == activity));
            }
            assert!(printer.start("other.gcode", None, &PrintOptions::default()).await.is_err());
            assert!(http.requests().iter().all(|request| request.target == NOW), "{now}");
            // Pushing filament is part of changing it.
            let extrude = Command::Extrude { extruder: 0, mm: 5.0, mm_per_min: 300 };
            assert_eq!(printer.command(extrude).await.is_ok(), now == "paused");
        }
    }

    #[tokio::test]
    async fn the_firmware_restarts_unless_it_is_printing() {
        let http = printing("printing").await;
        let busy = printer(&http, HostKind::Moonraker);
        assert!(matches!(busy.command(Command::RestartFirmware).await, Err(Error::NotNow { .. })));
        assert!(http.requests().iter().all(|request| request.target != "/printer/firmware_restart"));
        busy.command(Command::EmergencyStop).await.unwrap();
        assert_eq!(http.requests().pop().unwrap().target, "/printer/emergency_stop");

        // After an emergency stop, Klipper does not answer questions about the print.
        let http = HttpMock::start(Arc::new(|request| match request.target.as_str() {
            "/server/info" => Reply::json(json!({"result": {"klippy_state": "shutdown"}})),
            "/printer/firmware_restart" => Reply::json(json!({"result": "ok"})),
            _ => Reply::status(503, ""),
        }))
        .await;
        printer(&http, HostKind::Moonraker).command(Command::RestartFirmware).await.unwrap();
        assert_eq!(http.requests().pop().unwrap().target, "/printer/firmware_restart");
    }

    #[tokio::test]
    async fn a_busy_printer_is_noticed_before_the_upload() {
        let http = printing("paused").await;
        let printer = printer(&http, HostKind::Moonraker);
        let file = gcode_file(b"G1\n");
        let job = job(file.path(), "a.gcode");
        assert!(matches!(printer.upload(&job, &Transfer::new()).await, Err(Error::Busy(_))));
        assert!(http.requests().iter().all(|request| request.target != "/server/files/upload"));
        let job = UploadJob { after: AfterUpload::Nothing, ..job };
        assert!(!printer.upload(&job, &Transfer::new()).await.unwrap().started);
    }

    #[tokio::test]
    async fn only_the_expected_print_is_stopped() {
        let http = printing("printing").await;
        let printer = printer(&http, HostKind::Moonraker);
        let refused = printer.command_on(&PrintId::unique("00002A"), Command::Stop).await;
        assert!(
            matches!(refused, Err(Error::OtherPrint { running: Some(name) }) if name == "sub/vase.gcode")
        );
        assert!(http.requests().iter().all(|request| request.target != "/printer/gcode/script"));
        printer.command_on(&PrintId::unique("00002B"), Command::Stop).await.unwrap();
        assert_eq!(http.requests().pop().unwrap().target, "/printer/gcode/script");
    }

    #[tokio::test]
    async fn only_writable_storages_are_offered() {
        let http = HttpMock::start(Arc::new(|_| {
            Reply::json(json!({"result": [
                {"name": "gcodes", "permissions": "rw"}, {"name": "logs", "permissions": "r"}, {"name": 1}
            ]}))
        }))
        .await;
        let storages = printer(&http, HostKind::Moonraker).storages().await.unwrap();
        assert_eq!(storages.iter().map(|storage| &*storage.path).collect::<Vec<_>>(), ["gcodes"]);
    }
}
