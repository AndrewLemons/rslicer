//! A printer that exists only in memory, for working on the interface and for tests.

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use tokio::io::AsyncReadExt;
use tokio::time::Instant;

use crate::camera::{CameraFrame, CameraStream};
use crate::error::{Error, Result};
use crate::printer::{
    AfterUpload, Capabilities, Command, Controls, DeviceInfo, HostKind, PrintOptions, PrintSwitches, Printer,
    SpeedControl, Storage, UploadJob, Uploaded,
};
use crate::safety;
use crate::status::{
    Activity, Fan, FanSpeed, FilamentSlot, FilamentUnit, Heater, Job, Link, Nozzle, NozzleMaterial, PrintId,
    PrinterStatus, SlotId, StatusSink, UnitKind,
};
use crate::transfer::Transfer;

const TICK: Duration = Duration::from_millis(500);
const ROOM: f32 = 23.0;
/// Degrees per second.
const HEATING: f32 = 20.0;
const COOLING: f32 = 3.0;
const LAYERS: u32 = 200;
const PICTURE: &[u8] = include_bytes!("../assets/simulated-camera.jpg");

/// Behaves like a printer with one nozzle, a chamber and a four-spool changer.
///
/// A print takes two minutes. Time only passes while the status is watched or commands arrive, but then by the
/// real clock, so nothing has to run in the background.
pub struct Simulated {
    state: Mutex<State>,
    print_time: Duration,
    layers: u32,
    head_start: f32,
    haste: f32,
}

struct State {
    status: PrinterStatus,
    printed: Duration,
    stored: Vec<String>,
    prints: u32,
    updated: Instant,
}

impl Default for Simulated {
    fn default() -> Self {
        Self::new()
    }
}

impl Simulated {
    pub fn new() -> Self {
        let spool = |index, material: &str, brand: &str, color, remaining| FilamentSlot {
            index,
            loaded: true,
            material: material.into(),
            brand: brand.into(),
            colors: vec![color],
            nozzle_range: Some((190, 260)),
            remaining_percent: Some(remaining),
            full_grams: Some(1000),
            ..FilamentSlot::default()
        };
        let mut unit = FilamentUnit::new(0, UnitKind::Mmu);
        unit.humidity_percent = Some(24);
        unit.celsius = Some(ROOM);
        unit.slots = vec![
            spool(0, "PLA", "Generic", [0xf5, 0xf5, 0xf5, 255], 82),
            spool(1, "PLA", "Generic", [0xe8, 0x4a, 0x27, 255], 45),
            spool(2, "PETG", "Generic", [0x20, 0x62, 0xc4, 255], 9),
            FilamentSlot { index: 3, ..FilamentSlot::default() },
        ];
        let cold = Heater { current: ROOM, target: 0.0 };
        let status = PrinterStatus {
            link: Link::Online,
            activity: Activity::Idle,
            nozzles: vec![cold],
            nozzle_info: vec![Nozzle {
                diameter: Some(0.4),
                material: Some(NozzleMaterial::HardenedSteel),
                high_flow: Some(false),
            }],
            bed: Some(cold),
            chamber: Some(cold),
            fans: [Fan::Part, Fan::Auxiliary, Fan::Chamber].map(|fan| FanSpeed { fan, percent: 0 }).into(),
            chamber_light: Some(true),
            speed_percent: Some(100),
            position: Some([0.0; 3]),
            filaments: vec![unit],
            storage_ready: Some(true),
            firmware: Some("1.0.0".into()),
            wifi_dbm: Some(-52),
            ..PrinterStatus::default()
        };
        let state =
            State { status, printed: Duration::ZERO, stored: Vec::new(), prints: 0, updated: Instant::now() };
        Self {
            state: Mutex::new(state),
            print_time: Duration::from_secs(120),
            layers: LAYERS,
            head_start: 0.0,
            haste: 1.0,
        }
    }

    /// Heats, cools and reports this many times faster. Prints take as long as before.
    pub fn with_haste(mut self, haste: f32) -> Self {
        self.haste = haste;
        self
    }

    /// Starts with other spools, faults, or whatever else a printer can report.
    pub fn with_status(self, change: impl FnOnce(&mut PrinterStatus)) -> Self {
        change(&mut crate::lock(&self.state).status);
        self
    }

    /// Is in the middle of a print that takes `whole` in all. `job` says the rest, such as how much of it is done.
    pub fn with_print(mut self, job: Job, whole: Duration) -> Self {
        self.print_time = whole;
        let mut state = crate::lock(&self.state);
        state.printed = whole.mul_f32(job.percent / 100.0);
        state.prints = 1;
        let status = &mut state.status;
        for (heater, celsius) in
            status.nozzles.iter_mut().zip([220.0]).chain(status.bed.iter_mut().zip([60.0]))
        {
            *heater = Heater { current: celsius, target: celsius };
        }
        status.fans.iter_mut().filter(|fan| fan.fan == Fan::Part).for_each(|fan| fan.percent = 80);
        status.activity = Activity::Printing;
        status.job = Some(Job { id: Some(PrintId::unique("1")), ..job });
        drop(state);
        self
    }

    /// Prints that are started have this many layers and take `whole`. `done` of it is over at once, with everything hot.
    pub fn with_head_start(mut self, layers: u32, whole: Duration, done: f32) -> Self {
        self.print_time = whole;
        self.layers = layers;
        self.head_start = done;
        self
    }

    /// Fits another nozzle, or one of unknown size.
    pub fn with_nozzle(self, diameter: Option<f32>) -> Self {
        crate::lock(&self.state).status.nozzle_info = vec![Nozzle { diameter, ..Nozzle::default() }];
        self
    }

    /// Advances the simulation to now and applies `change`.
    fn with<T>(&self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = crate::lock(&self.state);
        state.advance(self.print_time, self.haste);
        change(&mut state)
    }

    fn begin(&self, path: &str) -> Result<()> {
        self.with(|state| {
            safety::check_start(state.status.activity)?;
            if !state.stored.iter().any(|stored| stored == path) {
                return Err(Error::Rejected(format!("there is no file {path}")));
            }
            state.printed = self.print_time.mul_f32(self.head_start);
            state.status.activity = Activity::Preparing;
            state.prints += 1;
            state.status.job = Some(Job {
                name: path.to_owned(),
                id: Some(PrintId::unique(state.prints.to_string())),
                layers: Some(self.layers),
                ..Job::default()
            });
            state.status.nozzles[0].target = 220.0;
            state.status.bed.get_or_insert_default().target = 60.0;
            state.status.active_slot = Some(SlotId { unit: 0, slot: 0 });
            if self.head_start > 0.0 {
                state.heaters().for_each(|heater| heater.current = heater.target.max(ROOM));
            }
            Ok(())
        })
    }
}

impl State {
    fn heaters(&mut self) -> impl Iterator<Item = &mut Heater> {
        let status = &mut self.status;
        status.nozzles.iter_mut().chain(&mut status.bed).chain(&mut status.chamber)
    }

    fn advance(&mut self, print_time: Duration, haste: f32) {
        let now = Instant::now();
        let elapsed = now - self.updated;
        self.updated = now;
        let status = &mut self.status;
        let heaters = status.nozzles.iter_mut().chain(&mut status.bed).chain(&mut status.chamber);
        let mut ready = true;
        for heater in heaters {
            let goal = heater.target.max(ROOM);
            let step = haste * elapsed.as_secs_f32() * if goal > heater.current { HEATING } else { COOLING };
            heater.current += (goal - heater.current).clamp(-step, step);
            ready &= heater.current >= heater.target;
        }
        if status.activity == Activity::Preparing && ready {
            status.activity = Activity::Printing;
            return;
        }
        if status.activity == Activity::Printing {
            self.printed += elapsed.mul_f32(status.speed_percent.unwrap_or(100) as f32 / 100.0);
            let done = (self.printed.as_secs_f32() / print_time.as_secs_f32()).min(1.0);
            if let Some(job) = &mut status.job {
                job.percent = done * 100.0;
                job.layer = job.layers.map(|layers| (done * layers as f32) as u32);
                job.elapsed = Some(Duration::from_secs(self.printed.as_secs()));
                job.remaining = Some(Duration::from_secs(print_time.saturating_sub(self.printed).as_secs()));
            }
            if done >= 1.0 {
                self.end(Activity::Finished);
            }
        }
    }

    fn end(&mut self, activity: Activity) {
        self.status.activity = activity;
        self.heaters().for_each(|heater| heater.target = 0.0);
        self.status.fans.iter_mut().for_each(|fan| fan.percent = 0);
    }

    fn slot(&mut self, id: SlotId) -> Result<&mut FilamentSlot> {
        let unit = self.status.filaments.iter_mut().find(|unit| unit.id == id.unit);
        let slot = unit.and_then(|unit| unit.slots.iter_mut().find(|slot| slot.index == id.slot));
        slot.ok_or_else(|| Error::Rejected("there is no such slot".into()))
    }

    fn run(&mut self, command: Command) -> Result<()> {
        let activity = self.status.activity;
        command.check(activity)?;
        let refuse = |reason: &str| Err(Error::Rejected(reason.into()));
        match command {
            Command::Pause if activity == Activity::Printing => self.status.activity = Activity::Paused,
            Command::Resume => {
                self.status.activity = Activity::Printing;
                self.status.faults.clear();
            }
            Command::Stop if activity.is_busy() => self.end(Activity::Failed),
            Command::Pause | Command::Stop => return refuse("this is not possible now"),
            Command::Nozzle { extruder, celsius } => match self.status.nozzles.get_mut(extruder as usize) {
                Some(nozzle) => nozzle.target = celsius.min(300) as f32,
                None => return refuse("there is no such extruder"),
            },
            Command::Bed { celsius } => {
                self.status.bed.get_or_insert_default().target = celsius.min(120) as f32
            }
            Command::Chamber { celsius } => {
                self.status.chamber.get_or_insert_default().target = celsius.min(65) as f32
            }
            Command::Fan { fan, percent } => {
                for speed in self.status.fans.iter_mut().filter(|speed| speed.fan == fan) {
                    speed.percent = percent.min(100);
                }
            }
            Command::ChamberLight(on) => self.status.chamber_light = Some(on),
            Command::Home => self.status.position = Some([0.0; 3]),
            Command::Jog { axis, mm, .. } => {
                let position = self.status.position.get_or_insert_default();
                let value = &mut position[axis as usize];
                *value = (*value + mm).clamp(0.0, 250.0);
            }
            Command::Extrude { .. } => {}
            Command::SpeedPercent(percent) => self.status.speed_percent = Some(percent.clamp(10, 500)),
            Command::LoadFilament { slot, .. } => {
                if !self.slot(slot)?.loaded {
                    return refuse("the slot is empty");
                }
                self.status.active_slot = Some(slot);
                self.status.faults.clear();
            }
            Command::UnloadFilament => self.status.active_slot = None,
            Command::SkipObjects(objects) => match &mut self.status.job {
                Some(job) => job.skipped.extend(objects),
                None => return refuse("it is not printing"),
            },
            Command::EditSlot { slot, filament } => {
                let slot = self.slot(slot)?;
                slot.loaded = true;
                slot.material = filament.material;
                slot.colors = vec![filament.color];
                slot.preset_id = filament.preset_id;
                slot.nozzle_range = Some(filament.nozzle_range);
            }
            Command::MotorsOff | Command::RestartFirmware => self.status.position = None,
            Command::Calibrate { .. } => self.status.position = Some([0.0; 3]),
            Command::EmergencyStop => self.end(Activity::Failed),
            _ => return Err(Error::Unsupported("this command")),
        }
        Ok(())
    }
}

#[async_trait]
impl Printer for Simulated {
    fn kind(&self) -> HostKind {
        HostKind::Simulated
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            start_stored: true,
            storages: true,
            filaments: true,
            assign_spools: true,
            accepts_3mf: true,
            status: true,
            camera: true,
            controls: Controls {
                pause: true,
                stop: true,
                nozzle: true,
                bed: true,
                chamber: true,
                fans: vec![Fan::Part, Fan::Auxiliary, Fan::Chamber],
                light: true,
                jog: true,
                speed: SpeedControl::Percent,
                change_filament: true,
                edit_slots: true,
                skip_objects: true,
                motors_off: true,
                calibrate: true,
                restart_firmware: true,
                emergency_stop: true,
                ..Controls::default()
            },
            print_options: PrintSwitches { level_bed: true, timelapse: true, ..PrintSwitches::default() },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            name: "Simulated printer".into(),
            model: "Simulated".into(),
            firmware: "1.0.0".into(),
            serial: "SIM0001".into(),
        })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        job.validate()?;
        let mut file = tokio::fs::File::open(&job.file).await.map_err(Error::File)?;
        let total = file.metadata().await.map_err(Error::File)?.len();
        transfer.begin(total);
        // Twenty steps, so that a progress bar has something to show.
        let mut buffer = vec![0; (total / 20).clamp(1, 1 << 20) as usize];
        let sending = async {
            loop {
                let read = file.read(&mut buffer).await.map_err(Error::File)?;
                if read == 0 {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                transfer.advance(read as u64);
            }
        };
        transfer.guard(sending).await?;
        self.with(|state| {
            state.stored.retain(|stored| *stored != job.remote_name);
            state.stored.push(job.remote_name.clone());
            Ok(())
        })?;
        let started = job.after == AfterUpload::Print;
        if started {
            self.begin(&job.remote_name).map_err(|error| Error::NotStarted(Box::new(error)))?;
        }
        Ok(Uploaded { path: job.remote_name.clone(), started, ..Uploaded::default() })
    }

    async fn start(&self, path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        self.begin(path)
    }

    async fn storages(&self) -> Result<Vec<Storage>> {
        Ok(vec![Storage { path: "memory".into(), name: "Memory".into(), free_bytes: Some(8 << 30) }])
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        self.with(|state| Ok(state.status.filaments.clone()))
    }

    async fn stream_status(&self, sink: &StatusSink) -> Result<()> {
        loop {
            sink.publish(self.with(|state| Ok(state.status.clone()))?);
            tokio::time::sleep(TICK.div_f32(self.haste)).await;
        }
    }

    async fn command(&self, command: Command) -> Result<()> {
        self.with(|state| state.run(command))
    }

    async fn command_on(&self, print: &PrintId, command: Command) -> Result<()> {
        self.with(|state| {
            safety::check_print(print, &state.status)?;
            state.run(command)
        })
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        self.with(|state| Ok(state.status.nozzle_info.clone()))
    }

    async fn camera(&self) -> Result<CameraStream> {
        Ok(CameraStream::spawn(|sink| async move {
            loop {
                sink.push(CameraFrame::Jpeg(Bytes::from_static(PICTURE)));
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fleet::Monitor;
    use crate::printer::Axis;

    #[tokio::test(start_paused = true)]
    async fn a_print_runs_from_upload_to_the_end() {
        let printer = Arc::new(Simulated::new());
        let monitor = Monitor::start(printer.clone());
        let mut status = monitor.subscribe();
        let file = crate::mock::gcode_file(&[b'x'; 1000]);
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "a.gcode".into(),
            after: AfterUpload::Print,
            ..UploadJob::default()
        };
        let transfer = Transfer::new();
        assert!(printer.upload(&job, &transfer).await.unwrap().started);
        assert_eq!(transfer.progress().borrow().percent(), 100);
        assert!(matches!(printer.upload(&job, &transfer).await, Err(Error::NotStarted(_))));
        for activity in [Activity::Preparing, Activity::Printing] {
            status.wait_for(|status| status.activity == activity).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
        printer.command(Command::Pause).await.unwrap();
        let percent = printer.with(|state| Ok(state.status.job.clone().unwrap().percent)).unwrap();
        tokio::time::sleep(Duration::from_secs(600)).await;
        assert_eq!(printer.with(|state| Ok(state.status.job.clone().unwrap().percent)).unwrap(), percent);
        assert!((40.0..60.0).contains(&percent), "{percent}");
        printer.command(Command::Resume).await.unwrap();
        let end = status.wait_for(|status| status.activity == Activity::Finished).await.unwrap().clone();
        assert_eq!(end.job.as_ref().unwrap().layer, Some(LAYERS));
        assert!(matches!(printer.command(Command::Pause).await, Err(Error::Rejected(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_only_reaches_the_print_it_was_meant_for() {
        let printer = Simulated::new().with_nozzle(Some(0.6));
        assert_eq!(printer.nozzles().await.unwrap()[0].diameter, Some(0.6));
        let file = crate::mock::gcode_file(b"G28");
        let job = UploadJob {
            file: file.path().into(),
            remote_name: "a.gcode".into(),
            after: AfterUpload::Print,
            ..UploadJob::default()
        };
        let id = || printer.with(|state| Ok(state.status.job.clone().unwrap().id.unwrap())).unwrap();
        printer.upload(&job, &Transfer::new()).await.unwrap();
        let first = id();
        assert!(first.is_unique);
        printer.command_on(&first, Command::SkipObjects(vec![1])).await.unwrap();
        printer.command_on(&first, Command::Stop).await.unwrap();
        assert!(matches!(
            printer.command_on(&first, Command::Stop).await,
            Err(Error::OtherPrint { running: None })
        ));
        // The same file again is another print.
        printer.start("a.gcode", None, &PrintOptions::default()).await.unwrap();
        for command in [Command::Stop, Command::SkipObjects(vec![1])] {
            let refused = printer.command_on(&first, command).await;
            assert!(matches!(refused, Err(Error::OtherPrint { running: Some(name) }) if name == "a.gcode"));
        }
        assert!(printer.with(|state| Ok(state.status.job.clone().unwrap().skipped.is_empty())).unwrap());
        assert!(matches!(printer.command(Command::Home).await, Err(Error::NotNow { .. })));
        printer.command_on(&id(), Command::Stop).await.unwrap();
        printer.command(Command::Home).await.unwrap();
    }

    #[tokio::test]
    async fn commands_change_the_status() {
        let printer = Simulated::new();
        let slot = SlotId { unit: 0, slot: 3 };
        assert!(printer.command(Command::LoadFilament { slot, celsius: 220 }).await.is_err());
        printer.command(Command::Jog { axis: Axis::Y, mm: 10.0, mm_per_min: 3000 }).await.unwrap();
        printer.command(Command::Fan { fan: Fan::Chamber, percent: 30 }).await.unwrap();
        let status = printer.with(|state| Ok(state.status.clone())).unwrap();
        assert_eq!(status.position, Some([0.0, 10.0, 0.0]));
        assert_eq!(status.fans[2].percent, 30);
        let frame = printer.camera().await.unwrap().next().await.unwrap();
        assert!(matches!(frame, CameraFrame::Jpeg(data) if data.starts_with(&[0xff, 0xd8])));
    }
}
