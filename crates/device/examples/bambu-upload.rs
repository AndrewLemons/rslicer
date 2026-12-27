//! Step 7 of `docs/HARDWARE-TESTS.md`: sends a `.gcode.3mf` to a Bambu Lab printer WITHOUT printing it, then checks that the
//! printer stays as it was. Refuses while the printer is busy.
//!
//! `BAMBU_HOST=… BAMBU_SERIAL=… BAMBU_CODE=… cargo run -p rslicer-device --example bambu-upload -- <file> <name>`

use std::time::{Duration, Instant};

use rslicer_device::{
    AfterUpload, Credentials, Error, HostKind, PrinterConfig, StatusSink, Transfer, UploadJob, connect,
};
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(20);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let variable = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let mut arguments = std::env::args().skip(1);
    let file = arguments.next().ok_or("which file?")?;
    let name = arguments.next().ok_or("which name on the printer?")?;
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
        let before = sink.latest();
        println!("before: {:?}, storage ready {:?}", before.activity, before.storage_ready);
        if before.activity.is_busy() {
            return Err("the printer is busy".into());
        }
        let job = UploadJob {
            file: file.into(),
            remote_name: name,
            after: AfterUpload::Nothing,
            ..UploadJob::default()
        };
        let started = Instant::now();
        let uploaded = timeout(3 * PATIENCE, printer.upload(&job, &Transfer::new())).await??;
        println!(
            "uploaded to {} in {:.1} s, print started: {}",
            uploaded.path,
            started.elapsed().as_secs_f32(),
            uploaded.started
        );
        sleep(Duration::from_secs(8)).await;
        let after = sink.latest();
        println!("after: {:?}, nozzle {:?}, bed {:?}", after.activity, after.nozzles, after.bed);
        println!("faults {:?}", after.faults);
        if after.activity == before.activity { Ok(()) } else { Err("the printer changed its state".into()) }
    };
    tokio::select! {
        ended = printer.stream_status(&sink) => Err(format!("the connection ended: {ended:?}").into()),
        result = work => result,
    }
}
