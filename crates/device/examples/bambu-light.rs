//! Step 5 of `docs/HARDWARE-TESTS.md`: switches the chamber light off and on again, and waits for the printer to report both.
//! Sends no other command, and none at all while the printer is busy.
//!
//! `BAMBU_HOST=… BAMBU_SERIAL=… BAMBU_CODE=… cargo run -p rslicer-device --example bambu-light`

use std::time::{Duration, Instant};

use rslicer_device::{Command, Credentials, Error, HostKind, PrinterConfig, StatusSink, connect};
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(20);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let variable = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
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
        println!("before: {:?}, light {:?}", status.activity, status.chamber_light);
        if status.activity.is_busy() {
            return Err("the printer is busy".into());
        }
        // On comes last whatever happens to off, so the light never stays dark because of this test.
        let mut worked = true;
        for on in [false, true] {
            let started = Instant::now();
            let sent = timeout(PATIENCE, printer.command(Command::ChamberLight(on))).await;
            println!("light {on}: {sent:?} after {:.1} s", started.elapsed().as_secs_f32());
            let reported = timeout(PATIENCE, async {
                while sink.latest().chamber_light != Some(on) {
                    updates.changed().await?;
                }
                Ok::<_, Box<dyn std::error::Error>>(())
            });
            let reported = matches!(reported.await, Ok(Ok(())));
            println!(
                "   reported by the printer: {reported}, after {:.1} s",
                started.elapsed().as_secs_f32()
            );
            worked &= reported;
            sleep(Duration::from_secs(3)).await;
        }
        if worked { Ok(()) } else { Err("the printer did not follow".into()) }
    };
    tokio::select! {
        ended = printer.stream_status(&sink) => Err(format!("the connection ended: {ended:?}").into()),
        result = work => result,
    }
}
