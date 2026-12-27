//! Steps 1 to 4 of `docs/HARDWARE-TESTS.md` against a real printer. It only reads: no control command, no upload, no print.
//!
//! `BAMBU_HOST=… BAMBU_SERIAL=… BAMBU_CODE=… cargo run -p rslicer-device --example bambu-read-only -- <picture.jpg>`

use std::time::Duration;

use rslicer_device::{
    CameraFrame, Credentials, Error, HostKind, PrinterConfig, PrinterStatus, StatusSink, connect,
};
use tokio::time::{Instant, timeout};

const PATIENCE: Duration = Duration::from_secs(20);
const WATCH: Duration = Duration::from_secs(25);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let variable = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let serial = variable("BAMBU_SERIAL")?;
    let picture = std::env::args().nth(1).ok_or("where should the picture go?")?;
    let code = |text: &str| Credentials { access_code: text.trim().into(), ..Credentials::default() };
    let right = code(&variable("BAMBU_CODE")?);
    let mut config = PrinterConfig {
        kind: HostKind::BambuLan,
        address: variable("BAMBU_HOST")?,
        serial: serial.clone(),
        ..PrinterConfig::default()
    };

    // Until the certificate is known to be the printer's, nobody gets the access code: TLS fails before the login.
    println!("1. Trust");
    match timeout(PATIENCE, connect(&config, right.clone())?.test()).await? {
        Ok(_) => println!("   the certificate was trusted without a pin"),
        Err(Error::UntrustedCertificate(certificate)) => {
            let names_printer = certificate.subject.contains(&serial);
            println!("   refused as expected; names the given serial number: {names_printer}");
            println!("   valid from {} to {}", certificate.not_before, certificate.not_after);
            if !names_printer {
                return Err("this is not the expected printer".into());
            }
            config.trust.pins.push(certificate.fingerprint);
        }
        Err(error) => return Err(error.into()),
    }

    println!("2. Login");
    let printer = connect(&config, right)?;
    let info = timeout(PATIENCE, printer.test()).await??;
    println!("   {}, firmware {}, serial matches: {}", info.model, info.firmware, info.serial == serial);

    println!("3. Status, for {} s", WATCH.as_secs());
    let sink = StatusSink::default();
    let mut updates = sink.subscribe();
    let end = Instant::now() + WATCH;
    let mut count = 0;
    let watching = async {
        while tokio::time::timeout_at(end, updates.changed()).await.is_ok_and(|change| change.is_ok()) {
            count += 1;
            if count == 1 {
                show(&sink.latest());
            }
        }
    };
    tokio::select! {
        ended = printer.stream_status(&sink) => println!("   the connection ended early: {ended:?}"),
        () = watching => {}
    }
    println!("   {count} updates; the last one:");
    show(&sink.latest());

    println!("4. Camera");
    match timeout(PATIENCE, printer.camera()).await? {
        Err(error) => println!("   failed: {error}"),
        Ok(mut camera) => {
            let started = Instant::now();
            let mut frames = 0;
            while frames < 10 && started.elapsed() < WATCH {
                match timeout(PATIENCE, camera.next()).await {
                    Ok(Ok(CameraFrame::Jpeg(data))) => {
                        frames += 1;
                        if frames == 1 {
                            println!("   first picture: {} bytes", data.len());
                            std::fs::write(&picture, &data)?;
                        }
                    }
                    Ok(Ok(_)) => return Err("a P1S should send JPEG pictures".into()),
                    Ok(Err(error)) => {
                        println!("   failed: {error}");
                        break;
                    }
                    Err(_) => {
                        println!("   no picture within {} s", PATIENCE.as_secs());
                        break;
                    }
                }
            }
            println!("   {frames} pictures in {:.1} s", started.elapsed().as_secs_f32());
        }
    }

    println!("5. Wrong access code");
    match timeout(PATIENCE, connect(&config, code("00000000"))?.test()).await? {
        Ok(_) => println!("   accepted, which is wrong"),
        Err(error) => println!("   refused: {error}"),
    }
    Ok(())
}

fn show(status: &PrinterStatus) {
    println!("   {:?}, commands locked: {}", status.activity, status.commands_locked);
    println!("   installed nozzle {:?}", status.nozzle_info);
    println!("   nozzle {:?}, bed {:?}, chamber {:?}", status.nozzles, status.bed, status.chamber);
    println!(
        "   light {:?}, storage ready {:?}, wifi {:?} dBm, fans {:?}",
        status.chamber_light, status.storage_ready, status.wifi_dbm, status.fans
    );
    println!("   active slot {:?}, faults {:?}", status.active_slot, status.faults);
    for unit in &status.filaments {
        println!("   {:?} {}: humidity {:?}", unit.kind, unit.id, unit.humidity_percent);
        for slot in &unit.slots {
            println!(
                "     slot {}: loaded {}, {} {}, colors {:02X?}",
                slot.index, slot.loaded, slot.material, slot.brand, slot.colors
            );
        }
    }
}
