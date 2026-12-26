//! Printers that exist only in memory, for tests and screenshots. They behave like a Bambu Lab P1S with an AMS as far as the
//! interface can tell: an unknown certificate, an access code, no humidity, orders that take a moment.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use rslicer_device::discovery::Found;
use rslicer_device::{
    Activity, CameraStream, Capabilities, CertificateInfo, Command, Controls, Credentials, DeviceInfo, Error,
    Fault, FilamentSlot, FilamentUnit, Fingerprint, Heater, HostKind, Job, Nozzle, PrintId, PrintOptions,
    PrintSwitches, Printer, PrinterConfig, PrinterStatus, Severity, Simulated, SlotId, SpeedControl,
    SpeedLevel, StatusSink, Transfer, UnitKind, UploadJob, Uploaded,
};

use super::Network;

pub const ACCESS_CODE: &str = "12345678";
pub const SERIAL: &str = "01P00A000000000";
/// How often what the simulated printer does not know itself can change.
const REPORT: Duration = Duration::from_millis(250);
const FINGERPRINT: &str =
    "5F:1C:0B:77:3E:A2:90:4D:18:C6:2B:FE:61:09:D3:8A:44:97:BC:05:EE:31:7A:C0:52:86:DD:1B:9E:F4:28:63";

/// Finds two printers and connects to [`Simulated`] ones.
pub struct Pretend;

/// A printer that is already set up, for tests and screenshots of what comes afterwards.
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
        let mut inner = Simulated::new();
        if config.address.contains("nozzle") {
            inner = inner.with_nozzle(Some(0.6));
        }
        Ok(Arc::new(Pretended { inner, config: config.clone(), credentials, is_empty: false.into() }))
    }

    async fn search(&self, report: &(dyn Fn(Found) + Send + Sync)) {
        let found = |name: &str, address: &str, model: &str, lan_only| Found {
            kind: HostKind::BambuLan,
            name: name.into(),
            address: address.into(),
            serial: SERIAL.into(),
            model: model.into(),
            firmware: "01.06.30.01".into(),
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
    /// What was in the extruder at the start was taken out.
    is_empty: AtomicBool,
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
        tokio::time::sleep(Duration::from_millis(100)).await;
        if command == Command::UnloadFilament {
            self.is_empty.store(true, Ordering::Relaxed);
        }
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

    /// Makes the status of the simulated printer look like that of a P1S.
    fn disguise(&self, mut status: PrinterStatus) -> PrinterStatus {
        if !self.is_bambu() {
            return status;
        }
        let spool = |index, material: &str, brand: &str, color, remaining| FilamentSlot {
            index,
            loaded: true,
            material: material.into(),
            brand: brand.into(),
            colors: vec![color],
            nozzle_range: Some((190, 240)),
            remaining_percent: remaining,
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
        status.filaments = vec![
            unit(
                0,
                UnitKind::Ams,
                vec![
                    spool(0, "PLA", "Bambu Lab", [0x2b, 0x8c, 0x5a, 255], Some(78)),
                    spool(1, "PLA", "", [0xe8, 0x4a, 0x27, 255], None),
                    spool(2, "PETG", "", [0x30, 0x34, 0x3a, 255], None),
                    FilamentSlot { index: 3, ..FilamentSlot::default() },
                ],
            ),
            unit(255, UnitKind::ExternalSpool, vec![FilamentSlot::default()]),
        ];
        status.chamber = None;
        status.commands_locked = self.config.address.contains("locked");
        if self.config.address.starts_with("busy") {
            let is_paused = self.config.address.contains("paused");
            status.activity = if is_paused { Activity::Paused } else { Activity::Printing };
            status.job = Some(Job {
                name: "Lamp shade - Plate 2.gcode.3mf".into(),
                percent: 43.0,
                remaining: Some(Duration::from_secs(5520)),
                layer: Some(112),
                layers: Some(260),
                skipped: vec![3],
                id: Some(PrintId { text: "1".into(), is_unique: true }),
                ..Job::default()
            });
            status.nozzles = vec![Heater { current: 219.6, target: 220.0 }];
            status.bed = Some(Heater { current: 60.0, target: 60.0 });
            status.active_slot = Some(SlotId { unit: 0, slot: 1 });
        }
        if self.config.address.contains("holder") && !self.is_empty.load(Ordering::Relaxed) {
            status.active_slot = Some(SlotId::EXTERNAL);
        }
        if self.config.address.contains("fault") {
            status.faults.push(Fault {
                code: "0700-2000-0002-0001".into(),
                message: Some("The filament in slot 1 has run out. Insert a new one.".into()),
                severity: Severity::Serious,
            });
        }
        status
    }
}

#[async_trait]
impl Printer for Pretended {
    fn kind(&self) -> HostKind {
        self.config.kind
    }

    fn capabilities(&self) -> Capabilities {
        let simulated = self.inner.capabilities();
        if !self.is_bambu() {
            return simulated;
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
            camera: !self.config.address.contains("blind"),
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
            firmware: "01.06.30.01".into(),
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
        let own = StatusSink::default();
        let mut updates = own.subscribe();
        let forward = async {
            let mut change = updates.changed().await.map_err(|_| Error::Cancelled);
            while change.is_ok() {
                let status = PrinterStatus::clone(&updates.borrow_and_update());
                sink.publish(self.disguise(status));
                // Also without a change of the simulated printer, for what is only pretended.
                let next = tokio::time::timeout(REPORT, updates.changed()).await;
                change = next.unwrap_or(Ok(())).map_err(|_| Error::Cancelled);
            }
            Err(Error::Cancelled)
        };
        tokio::select! {
            ended = self.inner.stream_status(&own) => ended,
            ended = forward => ended,
        }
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
