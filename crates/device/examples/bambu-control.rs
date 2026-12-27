//! Steps 10 to 12 of `docs/HARDWARE-TESTS.md`: prints a file on a Bambu Lab printer from several AMS slots and controls the
//! print. Only with someone at the printer and the plate clear.
//!
//! - `pause`: during the print, another print is refused and a file without a print arrives; a pause meant for another
//!   print is refused; then the print is paused, resumed and watched to its end.
//! - `stop`: stops the print during its first layers and waits until the heaters are off.
//!
//! Stops by itself on a temperature that PLA does not need. The printer pauses for faults by itself.
//! Losing the connection does NOT stop the print. The slots are those for the filaments of the file in order, from 1 to 4.
//!
//! `BAMBU_HOST=… BAMBU_SERIAL=… BAMBU_CODE=… cargo run -p rslicer-device --example bambu-control -- pause file.gcode.3mf 10 2 3`

use std::time::{Duration, Instant};

use rslicer_device::{
    Activity, AfterUpload, Command, Credentials, Error, HostKind, PrintId, PrintOptions, Printer,
    PrinterConfig, PrinterStatus, SlotId, SpoolChoice, StatusSink, Transfer, UploadJob, connect,
};
use tokio::sync::watch::Receiver;
use tokio::time::{sleep, timeout};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

const PATIENCE: Duration = Duration::from_secs(20);
const LONGEST: Duration = Duration::from_secs(40 * 60);
/// The start G-code flushes at 250 °C, plus some overshoot.
const HOTTEST_NOZZLE: f32 = 265.0;
const HOTTEST_BED: f32 = 70.0;

struct Watch<'a, U> {
    printer: &'a dyn Printer,
    sink: &'a StatusSink,
    updates: Receiver<U>,
    started: Instant,
    shown: String,
}

impl<U> Watch<'_, U> {
    /// Follows the printer until it is as wanted. Stops the print if something looks dangerous.
    async fn until(
        &mut self,
        what: &str,
        is_reached: impl Fn(&PrinterStatus) -> bool,
    ) -> Outcome<PrinterStatus> {
        loop {
            let status = self.sink.latest();
            self.show(&status);
            let nozzle = status.nozzles.first().copied().unwrap_or_default();
            let bed = status.bed.unwrap_or_default();
            let is_hot = nozzle.current.max(nozzle.target) > HOTTEST_NOZZLE
                || bed.current.max(bed.target) > HOTTEST_BED;
            // Not on faults: the printer pauses for those by itself, someone is there to deal with them, and the report
            // stays for a while after the print goes on.
            if is_hot {
                let stopped = timeout(PATIENCE, self.printer.command(Command::Stop)).await;
                return Err(format!("too hot; stopping: {stopped:?}").into());
            }
            if is_reached(&status) {
                println!("{:>4} s: {what}", self.started.elapsed().as_secs());
                return Ok(PrinterStatus::clone(&status));
            }
            if self.started.elapsed() > LONGEST {
                return Err(format!("no {what} in time; the print goes on").into());
            }
            timeout(Duration::from_secs(120), self.updates.changed()).await??;
        }
    }

    fn show(&mut self, status: &PrinterStatus) {
        let job = status.job.clone().unwrap_or_default();
        let line = format!(
            "{:?}, layer {:?}/{:?}, nozzle target {:.0}, bed target {:.0}, slot {:?}, numbered {:?}, faults {:?}",
            status.activity,
            job.layer,
            job.layers,
            status.nozzles.first().copied().unwrap_or_default().target,
            status.bed.unwrap_or_default().target,
            status.active_slot.map(|slot| slot.slot + 1),
            job.id.map(|id| id.is_unique),
            status.faults
        );
        if line != self.shown {
            println!("{:>4} s: {line}", self.started.elapsed().as_secs());
            self.shown = line;
        }
    }
}

fn spools(status: &PrinterStatus, slots: &[u8]) -> Outcome<Vec<SpoolChoice>> {
    let unit = status.filaments.iter().find(|unit| unit.id == 0).ok_or("no AMS")?;
    (0..)
        .zip(slots)
        .map(|(tool, slot)| {
            let spool = unit
                .slots
                .iter()
                .find(|spool| spool.index + 1 == *slot && spool.loaded && spool.material == "PLA")
                .ok_or_else(|| format!("slot {slot} has no PLA"))?;
            let color = spool.colors.first().copied().unwrap_or_default();
            println!("filament {} from slot {slot}: {} {color:02X?}", tool + 1, spool.material);
            Ok(SpoolChoice {
                tool,
                slot: SlotId { unit: 0, slot: spool.index },
                material: "PLA".into(),
                color,
                slot_material: spool.material.clone(),
                slot_color: color,
                slot_preset_id: spool.preset_id.clone(),
            })
        })
        .collect()
}

#[tokio::main]
async fn main() -> Outcome<()> {
    let variable = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().filter(|mode| mode == "pause" || mode == "stop").ok_or("pause or stop?")?;
    let file = arguments.next().ok_or("which file?")?;
    let layers: u32 = arguments.next().ok_or("how many layers does it have?")?.parse()?;
    let slots = arguments.map(|slot| slot.parse()).collect::<Result<Vec<u8>, _>>()?;
    let serial = variable("BAMBU_SERIAL")?;
    let credentials =
        Credentials { access_code: variable("BAMBU_CODE")?.trim().into(), ..Credentials::default() };
    let mut config = PrinterConfig {
        kind: HostKind::BambuLan,
        address: variable("BAMBU_HOST")?,
        serial: serial.clone(),
        ..PrinterConfig::default()
    };
    match timeout(PATIENCE, connect(&config, credentials.clone())?.test()).await? {
        Err(Error::UntrustedCertificate(certificate)) if certificate.subject.contains(&serial) => {
            config.trust.pins.push(certificate.fingerprint);
        }
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }

    let printer = connect(&config, credentials)?;
    let sink = StatusSink::default();
    let mut updates = sink.subscribe();
    let work = async {
        timeout(PATIENCE, updates.changed()).await??;
        let status = sink.latest();
        if status.activity.is_busy() || status.activity == Activity::Unknown {
            return Err("the printer is not free".into());
        }
        // The printer would first try to pull this out, which failed with a broken piece inside.
        if status.active_slot.is_some_and(SlotId::is_external) {
            return Err("the printer still has filament in the extruder; unload it first".into());
        }
        let options = PrintOptions {
            level_bed: true,
            bed_type: "Textured PEI Plate".into(),
            spools: spools(&status, &slots)?,
            ..PrintOptions::default()
        };
        let job = |name: &str, after| UploadJob {
            file: file.clone().into(),
            remote_name: name.into(),
            after,
            options: options.clone(),
            ..UploadJob::default()
        };
        let started = Instant::now();
        let first = job("rslicer-control.gcode.3mf", AfterUpload::Print);
        let uploaded = timeout(4 * PATIENCE, printer.upload(&first, &Transfer::new())).await??;
        println!("sent and started: {}, after {:.1} s", uploaded.started, started.elapsed().as_secs_f32());

        let mut watch = Watch { printer: &*printer, sink: &sink, updates, started, shown: String::new() };
        // Until the job begins, the layers are still those of the last one.
        let from = if mode == "stop" { 1 } else { 2 };
        let status = watch
            .until("printing the first layers", |status| {
                status.activity == Activity::Printing
                    && status.job.as_ref().is_some_and(|job| {
                        job.layers == Some(layers)
                            && job.layer.is_some_and(|layer| (from..layers).contains(&layer))
                    })
            })
            .await?;
        let print = status.job.and_then(|job| job.id).ok_or("the print has no identity")?;

        if mode == "stop" {
            timeout(PATIENCE, printer.command_on(&print, Command::Stop)).await??;
            watch.until("stopped", |status| !status.activity.is_busy()).await?;
            watch
                .until("heaters off", |status| {
                    status.nozzles.iter().chain(&status.bed).all(|heater| heater.target == 0.0)
                })
                .await?;
            return Ok(());
        }

        let second = job("rslicer-second.gcode.3mf", AfterUpload::Print);
        match timeout(4 * PATIENCE, printer.upload(&second, &Transfer::new())).await? {
            Err(error) => println!("another print is refused: {error}"),
            Ok(sent) => return Err(format!("another print was accepted: {sent:?}").into()),
        }
        let only_file = job("rslicer-second.gcode.3mf", AfterUpload::Nothing);
        let sent = timeout(4 * PATIENCE, printer.upload(&only_file, &Transfer::new())).await??;
        println!("a file alone arrives, started: {}, now {:?}", sent.started, sink.latest().activity);
        // Pausing does no harm if this goes wrong.
        let other = PrintId { text: "another print".into(), is_unique: print.is_unique };
        match timeout(PATIENCE, printer.command_on(&other, Command::Pause)).await? {
            Err(Error::OtherPrint { .. }) => println!("a pause for another print is refused"),
            result => return Err(format!("a pause for another print gave {result:?}").into()),
        }

        timeout(PATIENCE, printer.command_on(&print, Command::Pause)).await??;
        watch.until("paused", |status| status.activity == Activity::Paused).await?;
        // Only asked, never sent: a mistake here would run the nozzle into the part.
        println!(
            "homing now: {:?}",
            Command::Home.check(sink.latest().activity).map_err(|error| error.to_string())
        );
        sleep(Duration::from_secs(15)).await;
        timeout(PATIENCE, printer.command_on(&print, Command::Resume)).await??;
        watch.until("printing again", |status| status.activity == Activity::Printing).await?;
        let end = watch.until("the end", |status| !status.activity.is_busy()).await?;
        if end.activity == Activity::Finished { Ok(()) } else { Err(format!("{:?}", end.activity).into()) }
    };
    tokio::select! {
        ended = printer.stream_status(&sink) => {
            Err(format!("the connection ended, the print may go on: {ended:?}").into())
        }
        result = work => result,
    }
}
