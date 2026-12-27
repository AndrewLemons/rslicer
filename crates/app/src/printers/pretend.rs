//! Printers that exist only in memory, for tests and screenshots. They behave like a Bambu Lab P1S with an AMS as far as the
//! interface can tell: an unknown certificate, an access code, no humidity, orders that take a moment. What they are ordered
//! shows in what they report. Only those with "camera" in their address have one, and those with "layers-160" are over half
//! through a print of that many layers as soon as they get it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rslicer_device::discovery::Found;
use rslicer_device::{
    Activity, CameraStream, Capabilities, CertificateInfo, Command, Controls, Credentials, DeviceInfo, Error,
    Fault, FilamentSlot, FilamentUnit, Fingerprint, HostKind, Job, Nozzle, PrintId, PrintOptions,
    PrintSwitches, Printer, PrinterConfig, Severity, Simulated, SlotId, SpeedControl, SpeedLevel, StatusSink,
    Transfer, UnitKind, UploadJob, Uploaded,
};

use super::Network;

pub const ACCESS_CODE: &str = "12345678";
pub const SERIAL: &str = "01P00A000000000";
const FIRMWARE: &str = "01.06.30.01";
const FINGERPRINT: &str =
    "5F:1C:0B:77:3E:A2:90:4D:18:C6:2B:FE:61:09:D3:8A:44:97:BC:05:EE:31:7A:C0:52:86:DD:1B:9E:F4:28:63";

/// Finds two printers and connects to [`Simulated`] ones.
pub struct Pretend;

/// A printer that is already set up, for tests and screenshots of what comes afterward.
pub fn config(id: &str, name: &str) -> PrinterConfig {
    let mut config = PrinterConfig {
        id: id.into(),
        name: name.into(),
        kind: HostKind::BambuLan,
        address: format!("{id}.example"),
        serial: SERIAL.into(),
        model: "C12".into(),
        ..PrinterConfig::default()
    };
    config.trust.pins.extend(FINGERPRINT.parse::<Fingerprint>());
    config
}

#[async_trait]
impl Network for Pretend {
    fn connect(&self, config: &PrinterConfig, credentials: Credentials) -> Result<Arc<dyn Printer>, Error> {
        Ok(Arc::new(Pretended { inner: simulated(config), config: config.clone(), credentials }))
    }

    async fn search(&self, report: &(dyn Fn(Found) + Send + Sync)) {
        let found = |name: &str, address: &str, model: &str, lan_only| Found {
            kind: HostKind::BambuLan,
            name: name.into(),
            address: address.into(),
            serial: SERIAL.into(),
            model: model.into(),
            firmware: FIRMWARE.into(),
            lan_only: Some(lan_only),
        };
        report(found("Workshop P1S", "p1s.example", "C12", true));
        report(Found {
            kind: HostKind::Moonraker,
            serial: String::new(),
            lan_only: None,
            ..found("Voron", "voron.example", "", false)
        });
    }
}

struct Pretended {
    inner: Simulated,
    config: PrinterConfig,
    credentials: Credentials,
}

/// What a printer with this address is like. Parts of the address say what is special about it.
fn simulated(config: &PrinterConfig) -> Simulated {
    let is = |what: &str| config.address.contains(what);
    // Nobody waits here to see how a nozzle gets warm.
    let inner = Simulated::new().with_haste(20.0);
    let inner = if is("nozzle") { inner.with_nozzle(Some(0.6)) } else { inner };
    let layers = config.address.split_once("layers-").map(|(_, rest)| {
        let digits = rest.find(|one: char| !one.is_ascii_digit()).unwrap_or(rest.len());
        rest[..digits].parse().expect("a number of layers")
    });
    let inner = match layers {
        Some(layers) => inner.with_head_start(layers, Duration::from_secs(9700), 0.62),
        None => inner,
    };
    if config.kind != HostKind::BambuLan {
        return inner;
    }
    let inner =
        if is("busy") { inner.with_print(lamp_shade(config), Duration::from_secs(9700)) } else { inner };
    inner.with_status(|status| {
        status.filaments = spools(if is("fault") {
            0
        } else if is("low") {
            4
        } else {
            78
        });
        status.chamber = None;
        status.firmware = Some(FIRMWARE.into());
        status.commands_locked = is("locked");
        if is("busy") {
            status.active_slot = Some(SlotId { unit: 0, slot: if is("fault") { 0 } else { 1 } });
        }
        if is("paused") {
            status.activity = Activity::Paused;
        }
        if is("holder") {
            status.active_slot = Some(SlotId::EXTERNAL);
        }
        if is("fault") {
            status.faults.push(Fault {
                code: "0700-2000-0002-0001".into(),
                message: Some("The filament in slot 1 has run out. Insert a new one.".into()),
                severity: Severity::Serious,
            });
        }
    })
}

/// A print that is under way. How far it is depends on the number at the end of the address of the printer, if it has one.
fn lamp_shade(config: &PrinterConfig) -> Job {
    let number = config.id.rsplit('-').next().and_then(|number| number.parse::<u32>().ok()).unwrap_or(0);
    let percent = (43 + 23 * number) % 97;
    let left = |all: u32| all * (100 - percent) / 100;
    Job {
        name: "Lamp shade - Plate 2.gcode.3mf".into(),
        percent: percent as f32 + 0.1,
        remaining: Some(Duration::from_secs(left(9690).into())),
        elapsed: Some(Duration::from_secs((9690 - left(9690)).into())),
        layer: Some(260 - left(260)),
        layers: Some(260),
        skipped: vec![3],
        ..Job::default()
    }
}

/// An AMS with a spool that has a tag, two that the user named, and an empty place.
fn spools(percent_left: u8) -> Vec<FilamentUnit> {
    let spool = |index, material: &str, color, nozzle_range| FilamentSlot {
        index,
        loaded: true,
        material: material.into(),
        colors: vec![color],
        nozzle_range: Some(nozzle_range),
        ..FilamentSlot::default()
    };
    let unit = |id, kind, slots| FilamentUnit {
        id,
        kind,
        extruder: None,
        humidity_percent: None,
        celsius: None,
        drying_left: None,
        slots,
    };
    let tagged = FilamentSlot {
        brand: "PLA Basic".into(),
        remaining_percent: Some(percent_left),
        full_grams: Some(1000),
        ..spool(0, "PLA", [0x2b, 0x8c, 0x5a, 255], (190, 230))
    };
    let slots = vec![
        tagged,
        spool(1, "PLA", [0xe8, 0x4a, 0x27, 255], (190, 230)),
        spool(2, "PETG", [0x30, 0x34, 0x3a, 255], (230, 270)),
        FilamentSlot { index: 3, ..FilamentSlot::default() },
    ];
    vec![unit(0, UnitKind::Ams, slots), unit(255, UnitKind::ExternalSpool, vec![FilamentSlot::default()])]
}

impl Pretended {
    fn is_bambu(&self) -> bool {
        self.config.kind == HostKind::BambuLan
    }

    fn admit(&self) -> Result<(), Error> {
        if self.config.address.starts_with("away") {
            return Err(Error::Timeout(Duration::from_secs(10)));
        }
        if !self.is_bambu() {
            return Ok(());
        }
        if self.config.trust.pins.is_empty() {
            let day = |year| format!("Mon, 01 Jan {year} 00:00:00 +0000");
            return Err(Error::UntrustedCertificate(Box::new(CertificateInfo {
                host: self.config.address.clone(),
                fingerprint: FINGERPRINT.parse()?,
                subject: format!("CN={SERIAL}"),
                issuer: "C=CN, O=BBL Technologies Co., Ltd, CN=BBL CA".into(),
                not_before: day(2024),
                not_after: day(2034),
            })));
        }
        let code = self.credentials.access_code.expose();
        // A printer that was set up by `config` has no stored code.
        if !code.is_empty() && code != ACCESS_CODE {
            return Err(Error::Unauthorized("the access code is wrong".into()));
        }
        Ok(())
    }

    /// Like a printer of Bambu Lab: after a moment, with levels for the speed, and not without Developer Mode.
    async fn receive(&self, command: Command) -> Result<Command, Error> {
        if self.config.address.contains("locked") {
            return Err(Error::SignedCommandsRequired);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        Ok(match command {
            Command::SpeedLevel(level) => Command::SpeedPercent(match level {
                SpeedLevel::Silent => 50,
                SpeedLevel::Standard => 100,
                SpeedLevel::Sport => 124,
                SpeedLevel::Ludicrous => 166,
            }),
            command => command,
        })
    }
}

#[async_trait]
impl Printer for Pretended {
    fn kind(&self) -> HostKind {
        self.config.kind
    }

    fn capabilities(&self) -> Capabilities {
        let simulated = self.inner.capabilities();
        let camera = self.config.address.contains("camera");
        if !self.is_bambu() {
            return Capabilities { camera, ..simulated };
        }
        Capabilities {
            storages: false,
            controls: Controls {
                chamber: false,
                speed: SpeedControl::Levels,
                motors_off: false,
                restart_firmware: false,
                emergency_stop: false,
                ..simulated.controls.clone()
            },
            camera,
            print_options: PrintSwitches {
                level_bed: true,
                calibrate_vibration: true,
                timelapse: true,
                ..PrintSwitches::default()
            },
            ..simulated
        }
    }

    async fn test(&self) -> Result<DeviceInfo, Error> {
        self.admit()?;
        let bambu = DeviceInfo {
            name: "Bambu Lab P1S".into(),
            model: "Bambu Lab P1S".into(),
            firmware: FIRMWARE.into(),
            serial: SERIAL.into(),
        };
        if self.is_bambu() { Ok(bambu) } else { self.inner.test().await }
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded, Error> {
        self.admit()?;
        self.inner.upload(job, transfer).await
    }

    async fn start(&self, path: &str, plate: Option<u32>, options: &PrintOptions) -> Result<(), Error> {
        self.inner.start(path, plate, options).await
    }

    async fn storages(&self) -> Result<Vec<rslicer_device::Storage>, Error> {
        self.inner.storages().await
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>, Error> {
        self.inner.filaments().await
    }

    async fn stream_status(&self, sink: &StatusSink) -> Result<(), Error> {
        self.admit()?;
        self.inner.stream_status(sink).await
    }

    async fn command(&self, command: Command) -> Result<(), Error> {
        self.inner.command(self.receive(command).await?).await
    }

    async fn command_on(&self, print: &PrintId, command: Command) -> Result<(), Error> {
        self.inner.command_on(print, self.receive(command).await?).await
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>, Error> {
        self.inner.nozzles().await
    }

    async fn camera(&self) -> Result<CameraStream, Error> {
        self.inner.camera().await
    }
}
