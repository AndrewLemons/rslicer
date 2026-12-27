//! Step 9 of `docs/HARDWARE-TESTS.md`: prints a file that is already on a Bambu Lab printer, from the AMS slot given, and
//! watches it to the end. Only with someone at the printer. Stops the print by itself on a serious fault or when a
//! temperature leaves the range this small PLA print needs. Losing the connection does NOT stop the print.
//!
//! `BAMBU_HOST=… BAMBU_SERIAL=… BAMBU_CODE=… cargo run -p rslicer-device --example bambu-print -- /name.gcode.3mf 3`

use std::time::{Duration, Instant};

use rslicer_device::{
    Activity, Command, Credentials, Error, HostKind, PrintOptions, PrinterConfig, Severity, SlotId,
    SpoolChoice, StatusSink, connect,
};
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(20);
const LONGEST: Duration = Duration::from_secs(40 * 60);
/// The start G-code flushes at 250 °C, plus some overshoot.
const HOTTEST_NOZZLE: f32 = 265.0;
const HOTTEST_BED: f32 = 70.0;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let variable = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let mut arguments = std::env::args().skip(1);
    let path = arguments.next().ok_or("which file on the printer?")?;
    let slot: u8 = arguments.next().ok_or("which AMS slot, from 1 to 4?")?.parse()?;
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
        if status.activity.is_busy() {
            return Err("the printer is busy".into());
        }
        let spool = status
            .filaments
            .iter()
            .find(|unit| unit.id == 0)
            .and_then(|unit| unit.slots.iter().find(|spool| spool.index + 1 == slot))
            .filter(|spool| spool.loaded && spool.material == "PLA")
            .ok_or("this slot has no PLA")?;
        let color = spool.colors.first().copied().unwrap_or_default();
        println!("slot {slot}: {} {color:02X?}, id {}", spool.material, spool.preset_id);
        let options = PrintOptions {
            level_bed: true,
            bed_type: "Textured PEI Plate".into(),
            spools: vec![SpoolChoice {
                tool: 0,
                slot: SlotId { unit: 0, slot: spool.index },
                material: "PLA".into(),
                color,
                slot_material: spool.material.clone(),
                slot_color: color,
                slot_preset_id: spool.preset_id.clone(),
            }],
            ..PrintOptions::default()
        };
        let started = Instant::now();
        printer.start(&path, None, &options).await?;
        println!("started after {:.1} s", started.elapsed().as_secs_f32());

        let mut shown = String::new();
        while started.elapsed() < LONGEST {
            timeout(Duration::from_secs(120), updates.changed()).await??;
            let status = sink.latest();
            let nozzle = status.nozzles.first().copied().unwrap_or_default();
            let bed = status.bed.unwrap_or_default();
            let job = status.job.clone().unwrap_or_default();
            let line = format!(
                "{:?} {:.0}%, layer {:?}/{:?}, nozzle target {:.0}, bed target {:.0}, slot {:?}, faults {:?}",
                status.activity,
                job.percent,
                job.layer,
                job.layers,
                nozzle.target,
                bed.target,
                status.active_slot,
                status.faults
            );
            if line != shown {
                println!(
                    "{:>4} s: {line} (now {:.0}/{:.0} °C)",
                    started.elapsed().as_secs(),
                    nozzle.current,
                    bed.current
                );
                shown = line;
            }
            let hot = nozzle.current.max(nozzle.target) > HOTTEST_NOZZLE
                || bed.current.max(bed.target) > HOTTEST_BED;
            if hot || status.faults.iter().any(|fault| fault.severity >= Severity::Serious) {
                println!("stopping: {:?}", timeout(PATIENCE, printer.command(Command::Stop)).await);
                return Err("stopped because of a fault or a temperature".into());
            }
            match status.activity {
                Activity::Finished => return Ok(()),
                Activity::Failed => return Err("the print failed or was stopped".into()),
                _ => {}
            }
        }
        Err("it takes longer than expected; the print goes on".into())
    };
    tokio::select! {
        ended = printer.stream_status(&sink) => {
            Err(format!("the connection ended, the print may go on: {ended:?}").into())
        }
        result = work => result,
    }
}
