//! Live status over Moonraker's WebSocket.

use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout};

use super::Moonraker;
use crate::error::{Error, Result};
use crate::status::{
    Activity, Fan, FanSpeed, Heater, Job, Link, Nozzle, PrintId, PrinterStatus, StatusSink, device_text,
    number, percent, seconds,
};
use crate::ws::{Incoming, Socket};

#[derive(Clone)]
pub(super) struct Timing {
    pub handshake: Duration,
    /// Silence before giving up; a ping goes out after half of it.
    pub idle: Duration,
    /// Klipper reports four times a second, which is more than anyone reads.
    pub publish: Duration,
    pub storage: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(10),
            idle: Duration::from_secs(30),
            publish: Duration::from_secs(1),
            storage: Duration::from_secs(30),
        }
    }
}

const MAX_EXTRUDERS: usize = 16;

/// The parts of Klipper's state that are shown. Updates only contain what changed, so they are applied to this
/// instead of keeping a copy of the printer's JSON.
#[derive(Default)]
struct Klipper {
    state: String,
    file: String,
    message: String,
    print_seconds: f64,
    progress: Option<f64>,
    layer: Option<u32>,
    layers: Option<u32>,
    nozzles: Vec<Heater>,
    bed: Option<Heater>,
    fan: Option<u8>,
    speed: Option<f64>,
    position: Option<[f32; 3]>,
    /// The latest print in Moonraker's history if it is running: its number and file.
    running: Option<(String, String)>,
}

impl Klipper {
    fn apply(&mut self, objects: &Map<String, Value>) {
        for (name, value) in objects {
            let float = |field: &str| value.get(field).and_then(Value::as_f64);
            let text = |field: &str| value.get(field).and_then(Value::as_str);
            let heat = |heater: &mut Heater| {
                if let Some(current) = float("temperature") {
                    heater.current = number(current);
                }
                if let Some(target) = float("target") {
                    heater.target = number(target);
                }
            };
            match name.as_str() {
                "print_stats" => {
                    if let Some(state) = text("state") {
                        self.state = device_text(state);
                    }
                    if let Some(file) = text("filename") {
                        self.file = device_text(file);
                    }
                    if let Some(message) = text("message") {
                        self.message = device_text(message);
                    }
                    if let Some(seconds) = float("print_duration") {
                        self.print_seconds = seconds;
                    }
                    if let Some(info) = value.get("info") {
                        let layer = |field: &str| info.get(field)?.as_u64()?.try_into().ok();
                        self.layer = layer("current_layer").or(self.layer);
                        self.layers = layer("total_layer").or(self.layers);
                    }
                }
                "virtual_sdcard" => self.progress = float("progress").or(self.progress),
                "heater_bed" => heat(self.bed.get_or_insert_default()),
                "fan" => {
                    // Some forks report 0 to 255 instead of 0 to 1.
                    if let Some(speed) = float("speed").or_else(|| float("power")) {
                        let fraction = if speed <= 1.0 { speed } else { speed / 255.0 };
                        self.fan = Some(percent(fraction * 100.0).round() as u8);
                    }
                }
                "gcode_move" => self.speed = float("speed_factor").or(self.speed),
                "toolhead" => {
                    if let Some(position) = value.get("position").and_then(Value::as_array) {
                        let axis = |index: usize| position.get(index)?.as_f64().map(number);
                        if let (Some(x), Some(y), Some(z)) = (axis(0), axis(1), axis(2)) {
                            self.position = Some([x, y, z]);
                        }
                    }
                }
                name => {
                    if let Some(index) = extruder_index(name) {
                        if self.nozzles.len() <= index {
                            self.nozzles.resize(index + 1, Heater::default());
                        }
                        heat(&mut self.nozzles[index]);
                    }
                }
            }
        }
    }

    /// Orca: MoonrakerPrinterAgent.cpp::map_moonraker_state
    fn activity(&self) -> Activity {
        match self.state.as_str() {
            "standby" => Activity::Idle,
            "printing" => Activity::Printing,
            "paused" => Activity::Paused,
            "complete" => Activity::Finished,
            "error" | "cancelled" => Activity::Failed,
            _ => Activity::Unknown,
        }
    }

    /// The number changes with every print, but Moonraker only gives it with its history switched on.
    fn print(&self) -> PrintId {
        let number = self.running.as_ref().filter(|(_, file)| *file == self.file);
        number.map_or_else(|| PrintId::by_name(&self.file), |(number, _)| PrintId::unique(number))
    }

    fn write(&self, status: &mut PrinterStatus) {
        status.activity = self.activity();
        status.job = (!self.file.is_empty()).then(|| {
            let progress = self.progress.unwrap_or(0.0).clamp(0.0, 1.0);
            // The reference shows total minus print duration, which is the time spent heating. Extrapolating is
            // rough, so it waits until the first percent is done.
            let left = (progress >= 0.01 && status.activity.is_busy())
                .then(|| self.print_seconds * (1.0 / progress - 1.0));
            Job {
                name: self.file.clone(),
                id: status.activity.is_busy().then(|| self.print()),
                percent: percent(progress * 100.0),
                remaining: left.and_then(seconds),
                elapsed: seconds(self.print_seconds),
                layer: self.layer,
                layers: self.layers,
                skipped: Vec::new(),
            }
        });
        status.nozzles.clone_from(&self.nozzles);
        status.bed = self.bed;
        status.fans = self.fan.map(|percent| FanSpeed { fan: Fan::Part, percent }).into_iter().collect();
        status.speed_percent = self.speed.map(|speed| (speed * 100.0).round().clamp(0.0, 9999.0) as u16);
        status.position = self.position;
        status.faults.clear();
        if status.activity == Activity::Failed && !self.message.is_empty() {
            status.faults.push(crate::status::Fault {
                code: "Klipper".into(),
                message: Some(self.message.clone()),
                severity: crate::status::Severity::Serious,
            });
        }
    }
}

fn extruder_index(name: &str) -> Option<usize> {
    let number = name.strip_prefix("extruder")?;
    let index = if number.is_empty() { 0 } else { number.parse().ok()? };
    (index < MAX_EXTRUDERS).then_some(index)
}

impl Moonraker {
    /// Orca: MoonrakerPrinterAgent.cpp::run_status_stream
    pub(super) async fn run_status(&self, sink: &StatusSink) -> Result<()> {
        let info = self.info().await?;
        let firmware = info.get("moonraker_version").and_then(Value::as_str).map(device_text);
        let url = self.site.url("websocket")?;
        let key = Some(("x-api-key", &self.key));
        let mut socket = Socket::connect(&url, key, &self.site.http.tls, self.timing.handshake).await?;
        let identify = json!({
            "client_name": "rslicer",
            "version": env!("CARGO_PKG_VERSION"),
            "type": "agent",
            "url": "https://github.com",
        });
        socket.send(call(0, "server.connection.identify", identify)).await?;
        let objects: Map<String, Value> =
            self.objects().await.into_iter().map(|name| (name, Value::Null)).collect();
        socket.send(call(1, "printer.objects.subscribe", json!({"objects": objects}))).await?;

        let nozzles = self.configured_nozzles().await.unwrap_or_default();
        sink.update(|status| status.nozzle_info = nozzles);
        let mut klipper =
            Klipper { running: self.running_print().await.unwrap_or_default(), ..Klipper::default() };
        let mut storage_ready = self.has_space().await;
        let mut storage_checked = Instant::now();
        let mut published: Option<Instant> = None;
        let mut heard = Instant::now();
        let mut pending = false;
        loop {
            // Wakes up early when a throttled update still has to go out.
            let wait = match published {
                Some(at) if pending => self.timing.publish.saturating_sub(at.elapsed()),
                _ => self.timing.idle / 2,
            };
            let mut urgent = false;
            match timeout(wait, socket.next()).await {
                Err(_) if pending => urgent = true,
                Err(_) if heard.elapsed() >= self.timing.idle => {
                    return Err(Error::Timeout(self.timing.idle));
                }
                Err(_) => socket.ping().await?,
                Ok(incoming) => {
                    heard = Instant::now();
                    match incoming? {
                        Incoming::Closed => {
                            return Err(Error::Disconnected("the status connection closed".into()));
                        }
                        Incoming::Other => {}
                        Incoming::Text(text) => {
                            let before = klipper.state.clone();
                            match apply(&mut klipper, &text) {
                                Applied::Nothing => {}
                                Applied::Update => (pending, urgent) = (true, klipper.state != before),
                                Applied::Disconnected => {
                                    self.publish(sink, &klipper, &firmware, storage_ready);
                                    // Klipper restarts; the subscription has to be made again afterwards.
                                    return Err(Error::Disconnected("Klipper is restarting".into()));
                                }
                            }
                        }
                    }
                }
            }
            if storage_checked.elapsed() >= self.timing.storage {
                let ready = self.has_space().await;
                pending |= ready != storage_ready;
                (storage_ready, storage_checked) = (ready, Instant::now());
            }
            if pending && (urgent || published.is_none_or(|at| at.elapsed() >= self.timing.publish)) {
                self.publish(sink, &klipper, &firmware, storage_ready);
                (published, pending) = (Some(Instant::now()), false);
            }
        }
    }

    fn publish(
        &self,
        sink: &StatusSink,
        klipper: &Klipper,
        firmware: &Option<String>,
        storage_ready: Option<bool>,
    ) {
        sink.update(|status| {
            klipper.write(status);
            status.link = Link::Online;
            status.firmware.clone_from(firmware);
            status.storage_ready = storage_ready;
        });
    }

    /// What to subscribe to. Asking for an object that does not exist fails the whole subscription on some forks.
    async fn objects(&self) -> Vec<String> {
        let always = ["print_stats", "virtual_sdcard"];
        let optional = ["heater_bed", "fan", "toolhead", "gcode_move"];
        let mut names: Vec<String> = always.map(str::to_owned).to_vec();
        match self.result("printer/objects/list").await {
            Ok(list) => {
                let available = list
                    .get("objects")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str);
                names.extend(
                    available
                        .filter(|name| optional.contains(name) || extruder_index(name).is_some())
                        .map(str::to_owned),
                );
            }
            Err(error) => {
                tracing::debug!(%error, "no object list; subscribing to the usual ones");
                names.extend(["extruder", "heater_bed", "toolhead", "fan"].map(str::to_owned));
            }
        }
        names
    }

    /// What the printer is doing at this moment. Which print that is takes another question.
    pub(super) async fn now(&self, identify: bool) -> Result<PrinterStatus> {
        let answer = self.result("printer/objects/query?print_stats").await?;
        let mut klipper = Klipper::default();
        if let Some(objects) = answer.get("status").and_then(Value::as_object) {
            klipper.apply(objects);
        }
        if identify && klipper.activity().is_busy() {
            klipper.running = self.running_print().await?;
        }
        let mut status = PrinterStatus::default();
        klipper.write(&mut status);
        Ok(status)
    }

    async fn running_print(&self) -> Result<Option<(String, String)>> {
        match self.result("server/history/list?limit=1&order=desc").await {
            Ok(history) => Ok(history.pointer("/jobs/0").and_then(running)),
            // The history is optional.
            Err(Error::Http { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The nozzle sizes in Klipper's configuration, which its limits for extrusion are based on.
    pub(super) async fn configured_nozzles(&self) -> Result<Vec<Nozzle>> {
        let answer = self.result("printer/objects/query?configfile=settings").await?;
        let mut nozzles = Vec::new();
        let settings = answer.pointer("/status/configfile/settings").and_then(Value::as_object);
        for (name, section) in settings.into_iter().flatten() {
            let Some(index) = extruder_index(name) else { continue };
            if nozzles.len() <= index {
                nozzles.resize(index + 1, Nozzle::default());
            }
            nozzles[index] = Nozzle::of_diameter(section.get("nozzle_diameter").and_then(Value::as_f64));
        }
        Ok(nozzles)
    }

    async fn has_space(&self) -> Option<bool> {
        let folder = self.result("server/files/directory?path=gcodes").await.ok()?;
        Some(folder.pointer("/disk_usage/free")?.as_f64()? > 0.0)
    }
}

fn call(id: u32, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "method": method, "params": params, "id": id}).to_string()
}

/// Number and file of a print in the history if it is running.
fn running(print: &Value) -> Option<(String, String)> {
    let text = |name: &str| print.get(name)?.as_str().map(device_text);
    (text("status")? == "in_progress").then_some((text("job_id")?, text("filename")?))
}

enum Applied {
    Nothing,
    Update,
    Disconnected,
}

/// Orca: MoonrakerPrinterAgent.cpp::handle_ws_message
fn apply(klipper: &mut Klipper, text: &str) -> Applied {
    let Ok(message) = crate::http::read_json(text.as_bytes()) else { return Applied::Nothing };
    if let Some(status) = message.pointer("/result/status").and_then(Value::as_object) {
        klipper.apply(status);
        return Applied::Update;
    }
    match message.get("method").and_then(Value::as_str) {
        Some("notify_status_update") => match message.pointer("/params/0").and_then(Value::as_object) {
            Some(status) => klipper.apply(status),
            None => return Applied::Nothing,
        },
        Some("notify_history_changed") => {
            klipper.running = message.pointer("/params/0/job").and_then(running);
        }
        Some("notify_klippy_ready") => klipper.state = "standby".into(),
        Some("notify_klippy_shutdown") => klipper.state = "error".into(),
        Some("notify_klippy_disconnected") => {
            klipper.state = "error".into();
            return Applied::Disconnected;
        }
        _ => return Applied::Nothing,
    }
    Applied::Update
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::printer;
    use super::*;
    use crate::mock::{HttpMock, Reply};
    use crate::printer::{HostKind, Printer};

    #[test]
    fn updates_are_merged_and_garbage_is_ignored() {
        let mut klipper = Klipper::default();
        let first = json!({"result": {"status": {
            "print_stats": {"state": "printing", "filename": "a.gcode", "print_duration": 100.0,
                            "info": {"current_layer": 3, "total_layer": 10}},
            "virtual_sdcard": {"progress": 0.25},
            "extruder": {"temperature": 209.5, "target": 210.0}, "extruder1": {"temperature": 25},
            "heater_bed": {"temperature": 60}, "fan": {"speed": 0.5}, "extruder_stepper x": {"temperature": 1}
        }}});
        assert!(matches!(apply(&mut klipper, &first.to_string()), Applied::Update));
        let update =
            json!({"method": "notify_status_update", "params": [{"extruder": {"temperature": 211.0}}, 12.0]});
        apply(&mut klipper, &update.to_string());
        for garbage in
            ["", "[]", "{\"method\":\"notify_status_update\",\"params\":7}", "{\"result\":{\"status\":3}}"]
        {
            assert!(matches!(apply(&mut klipper, garbage), Applied::Nothing), "{garbage}");
        }
        let mut status = PrinterStatus::default();
        klipper.write(&mut status);
        assert_eq!(status.nozzles[0], Heater { current: 211.0, target: 210.0 });
        assert_eq!(status.nozzles.len(), 2);
        assert_eq!(status.fans[0].percent, 50);
        let job = status.job.unwrap();
        assert_eq!((job.percent, job.remaining, job.layer), (25.0, Some(Duration::from_secs(300)), Some(3)));
    }

    #[test]
    fn prints_have_the_number_of_the_history() {
        let mut klipper = Klipper::default();
        let id = |klipper: &Klipper| {
            let mut status = PrinterStatus::default();
            klipper.write(&mut status);
            status.job.unwrap().id
        };
        let stats = |state: &str| {
            json!({"method": "notify_status_update", "params": [{"print_stats": {"state": state, "filename": "a.gcode"}}]})
                .to_string()
        };
        let history = |action: &str, status: &str| {
            json!({"method": "notify_history_changed", "params": [{"action": action,
                "job": {"job_id": "0001", "filename": "a.gcode", "status": status}}]})
            .to_string()
        };
        apply(&mut klipper, &stats("printing"));
        assert_eq!(id(&klipper), Some(PrintId::by_name("a.gcode")));
        apply(&mut klipper, &history("added", "in_progress"));
        assert_eq!(id(&klipper), Some(PrintId::unique("0001")));
        apply(&mut klipper, &stats("complete"));
        apply(&mut klipper, &history("finished", "completed"));
        assert_eq!(id(&klipper), None);
        apply(&mut klipper, &stats("printing"));
        assert_eq!(
            id(&klipper),
            Some(PrintId::by_name("a.gcode")),
            "the old number is not taken for the new one"
        );
    }

    #[test]
    fn hostile_numbers_do_not_overflow() {
        let mut klipper = Klipper::default();
        let message = json!({"result": {"status": {
            "extruder99999": {"temperature": 1}, "extruder": {"temperature": 1e300}, "virtual_sdcard": {"progress": 1e-300},
            "print_stats": {"state": "printing", "filename": "a", "print_duration": 1e300}, "fan": {"speed": -5}
        }}});
        apply(&mut klipper, &message.to_string());
        let mut status = PrinterStatus::default();
        klipper.write(&mut status);
        assert_eq!((status.nozzles.len(), status.nozzles[0].current), (1, 1e6));
    }

    #[tokio::test]
    async fn the_stream_reports_until_the_connection_ends() {
        let http = HttpMock::start_with_ws(
            Arc::new(|request| match request.target.as_str() {
                "/server/info" => Reply::json(json!({"result": {"klippy_state": "ready", "moonraker_version": "v1"}})),
                "/printer/objects/query?configfile=settings" => Reply::json(json!({"result": {"status": {"configfile":
                    {"settings": {"extruder1": {"nozzle_diameter": 0.6}, "extruder": {"nozzle_diameter": 0.4}, "fan": {}}}}}})),
                "/printer/objects/list" => Reply::json(json!({"result": {"objects": ["extruder", "fan", "mcu"]}})),
                "/server/files/directory?path=gcodes" => Reply::json(json!({"result": {"disk_usage": {"free": 5}}})),
                _ => Reply::status(404, ""),
            }),
            |message| {
                let message: Value = serde_json::from_str(message).unwrap();
                if message["method"] != "printer.objects.subscribe" {
                    return vec![];
                }
                let objects = json!({"objects": {"print_stats": null, "virtual_sdcard": null, "extruder": null, "fan": null}});
                assert_eq!(message["params"], objects);
                vec![
                    json!({"result": {"status": {"print_stats": {"state": "printing", "filename": "a"}}}}).to_string(),
                    json!({"method": "notify_status_update", "params": [{"print_stats": {"state": "paused"}}]}).to_string(),
                    json!({"method": "notify_klippy_disconnected"}).to_string(),
                ]
            },
        )
        .await;
        let sink = StatusSink::default();
        let outcome = printer(&http, HostKind::Moonraker).stream_status(&sink).await;
        assert!(matches!(outcome, Err(Error::Disconnected(_))));
        let status = sink.latest();
        assert_eq!((status.activity, status.storage_ready), (Activity::Failed, Some(true)));
        assert_eq!(
            status.nozzle_info.iter().map(|nozzle| nozzle.diameter).collect::<Vec<_>>(),
            [Some(0.4), Some(0.6)]
        );
        assert_eq!(status.firmware.as_deref(), Some("v1"));
        assert_eq!(status.job.as_ref().unwrap().name, "a");
    }

    #[tokio::test]
    async fn a_silent_connection_is_given_up() {
        let http = HttpMock::start_with_ws(
            Arc::new(|_| Reply::json(json!({"result": {"klippy_state": "ready"}}))),
            |_| vec![crate::mock::STALL.into()],
        )
        .await;
        let mut printer = printer(&http, HostKind::Moonraker);
        printer.timing.idle = Duration::from_millis(100);
        assert!(matches!(printer.stream_status(&StatusSink::default()).await, Err(Error::Timeout(_))));
    }
}
