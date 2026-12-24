//! The whole connection against a printer made of loopback servers.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use super::*;
use crate::fleet::Monitor;
use crate::lock;
use crate::mock::{eventually, server_tls};
use crate::printer::AfterUpload;
use crate::status::{Activity, Link};
use crate::tls::Trust;

const SERIAL: &str = "01S00A000000000";
const CODE: &str = "12345678";

/// How the simulated printer behaves.
#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Good,
    /// Refuses unsigned commands with an answer.
    Signed,
    /// Reports that signatures are needed and stays silent.
    SignedSilent,
    /// Accepts the login and never reports anything.
    Mute,
    /// Drops the connection when a command arrives.
    Drops,
    Garbage,
    CardFull,
    /// Answers "success" to a job and leaves it at that.
    IgnoresPrints,
    /// Answers "success" to a job and then shows an error.
    PrintFails,
    Printing,
    Paused,
    /// Someone else starts a print after the first connection.
    GetsBusy,
    /// Stops reading in the middle of a file.
    Stalls,
}

#[derive(Default)]
struct Log {
    requests: Vec<Value>,
    logins: usize,
    ftp: Vec<String>,
    files: Vec<(String, Vec<u8>)>,
    resumed: Vec<bool>,
    versions: Vec<rustls::ProtocolVersion>,
}

struct Mock {
    ports: Ports,
    log: Arc<Mutex<Log>>,
    tasks: tokio::task::JoinSet<()>,
}

async fn mqtt_packet(stream: &mut (impl Stream + ?Sized)) -> Option<(u8, Vec<u8>)> {
    let kind = stream.read_u8().await.ok()?;
    let (mut length, mut shift) = (0, 0);
    loop {
        let byte = stream.read_u8().await.ok()? as usize;
        length |= (byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            break;
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.ok()?;
    Some((kind, body))
}

use crate::net::Stream;

async fn report(stream: &mut (impl Stream + ?Sized), value: &[u8]) {
    let topic = format!("device/{SERIAL}/report");
    let mut packet = vec![0x30];
    let mut length = 2 + topic.len() + value.len();
    while length > 0x7f {
        packet.push((length & 0x7f) as u8 | 0x80);
        length >>= 7;
    }
    packet.push(length as u8);
    packet.extend((topic.len() as u16).to_be_bytes());
    packet.extend(topic.as_bytes());
    packet.extend(value);
    let _ = stream.write_all(&packet).await;
}

async fn serve_mqtt(mut stream: impl Stream, mode: Mode, log: Arc<Mutex<Log>>) {
    while let Some((kind, body)) = mqtt_packet(&mut stream).await {
        match kind >> 4 {
            1 => {
                lock(&log).logins += 1;
                assert_eq!(&body[..8], b"\0\x04MQTT\x04\xc2");
                let accepted = body.ends_with(format!("\0\x04bblp\0\x08{CODE}").as_bytes());
                stream.write_all(&[0x20, 2, 0, if accepted { 0 } else { 5 }]).await.unwrap();
            }
            8 => {
                assert_eq!(&body[4..body.len() - 1], format!("device/{SERIAL}/report").as_bytes());
                stream.write_all(&[0x90, 3, body[0], body[1], 0]).await.unwrap();
            }
            3 => {
                let topic = u16::from_be_bytes([body[0], body[1]]) as usize;
                assert_eq!(&body[2..2 + topic], format!("device/{SERIAL}/request").as_bytes());
                stream.write_all(&[0x40, 2, body[2 + topic], body[3 + topic]]).await.unwrap();
                let request: Value = serde_json::from_slice(&body[4 + topic..]).unwrap();
                let (section, content) = request.as_object().unwrap().iter().next().unwrap();
                let (command, sequence) = (content["command"].as_str().unwrap(), &content["sequence_id"]);
                let answer = match (command, mode) {
                    (_, Mode::Mute) => continue,
                    ("pushall", Mode::Garbage) => {
                        report(&mut stream, b"{\"print\":").await;
                        report(&mut stream, b"[1,2]").await;
                        continue;
                    }
                    ("pushall", _) => {
                        // A partial report that was under way already.
                        report(
                            &mut stream,
                            br#"{"print":{"command":"push_status","msg":1,"gcode_state":"FINISH"}}"#,
                        )
                        .await;
                        let busy =
                            mode == Mode::Printing || (mode == Mode::GetsBusy && lock(&log).logins > 1);
                        let fun = if mode == Mode::SignedSilent { "20000000" } else { "0" };
                        json!({"print": {"command": "push_status", "sequence_id": "1", "msg": 0,
                            "gcode_state": if busy { "RUNNING" } else if mode == Mode::Paused { "PAUSE" } else { "IDLE" },
                            "subtask_name": "vase", "subtask_id": "7", "nozzle_diameter": "0.4",
                            "nozzle_temper": 25.0, "fun": fun,
                            "ams": {"ams_exist_bits": "1", "tray_exist_bits": "1", "ams": [
                                {"id": "0", "tray": [{"id": "0", "tray_type": "PLA"}]}]}}})
                    }
                    ("get_version", _) => json!({"info": {"command": "get_version", "sequence_id": sequence,
                        "module": [{"name": "ota", "sw_ver": "01.07.00.00"}]}}),
                    _ => {
                        lock(&log).requests.push(request.clone());
                        match mode {
                            Mode::Drops => return,
                            Mode::SignedSilent => continue,
                            Mode::Signed => json!({section: {"command": command, "sequence_id": sequence,
                                "result": "failed", "err_code": 84033547, "reason": "mqtt message verify failed"}}),
                            _ if command == "clean_print_error" => {
                                json!({section: {"command": command, "sequence_id": sequence,
                                "result": "fail", "reason": "nothing to dismiss"}})
                            }
                            _ => {
                                json!({section: {"command": command, "sequence_id": sequence, "result": "success"}})
                            }
                        }
                    }
                };
                report(&mut stream, answer.to_string().as_bytes()).await;
                let change = match (command, mode) {
                    ("project_file", Mode::Good) => json!({"gcode_state": "PREPARE"}),
                    ("project_file", Mode::PrintFails) => {
                        json!({"gcode_state": "FAILED", "print_error": 0x0500_4003})
                    }
                    _ => continue,
                };
                let mut change = json!({"print": change});
                change["print"]["command"] = "push_status".into();
                change["print"]["msg"] = 1.into();
                report(&mut stream, change.to_string().as_bytes()).await;
            }
            12 => stream.write_all(&[0xd0, 0]).await.unwrap(),
            _ => return,
        }
    }
}

async fn serve_ftp(stream: impl Stream, acceptor: TlsAcceptor, mode: Mode, log: Arc<Mutex<Log>>) {
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(read));
    write.write_all(b"220-Welcome\r\n220 ready\r\n").await.unwrap();
    let mut data: Option<TcpListener> = None;
    while let Ok(Some(line)) = lines.next_line().await {
        lock(&log).ftp.push(line.clone());
        let (command, argument) = line.split_once(' ').unwrap_or((&line, ""));
        let answer = match command {
            "USER" => "331 password".to_owned(),
            "PASS" if argument != CODE => "530 Login incorrect".into(),
            "PASS" => "230 ok".into(),
            "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                data = Some(listener);
                // The address is wrong on purpose.
                format!("227 Entering Passive Mode (203,0,113,1,{},{})", port >> 8, port & 0xff)
            }
            "STOR" => {
                let (stream, _) = data.take().unwrap().accept().await.unwrap();
                write.write_all(b"150 go\r\n").await.unwrap();
                let mut stream = acceptor.accept(stream).await.unwrap();
                let resumed = stream.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Resumed);
                lock(&log).resumed.push(resumed);
                if !resumed {
                    "522 SSL connection failed: session reuse required".into()
                } else if mode == Mode::Stalls {
                    let mut some = [0; 1000];
                    stream.read_exact(&mut some).await.unwrap();
                    // Until the client gives up and closes.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    "426 aborted".into()
                } else {
                    let mut content = Vec::new();
                    let _ = stream.read_to_end(&mut content).await;
                    lock(&log).files.push((argument.into(), content));
                    if mode == Mode::CardFull { "552 no space".into() } else { "226 done".into() }
                }
            }
            "QUIT" => return,
            "MKD" => "550 exists".into(),
            _ => "200 ok".into(),
        };
        if write.write_all(format!("{answer}\r\n").as_bytes()).await.is_err() {
            return;
        }
    }
}

impl Mock {
    async fn start(mode: Mode, identity: &str) -> Self {
        let log = Arc::new(Mutex::new(Log::default()));
        let mut tasks = tokio::task::JoinSet::new();
        let mut ports = [0; 3];
        for (index, port) in ports.iter_mut().enumerate() {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            *port = listener.local_addr().unwrap().port();
            // Every service of the printer remembers its own TLS sessions.
            let (acceptor, log) = (TlsAcceptor::from(server_tls(identity)), log.clone());
            tasks.spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let (acceptor, log) = (acceptor.clone(), log.clone());
                    tokio::spawn(async move {
                        let Ok(mut stream) = acceptor.accept(stream).await else { return };
                        lock(&log).versions.extend(stream.get_ref().1.protocol_version());
                        match index {
                            0 => serve_mqtt(stream, mode, log).await,
                            1 => serve_ftp(stream, acceptor, mode, log).await,
                            _ => {
                                let mut login = [0; 80];
                                stream.read_exact(&mut login).await.unwrap();
                                stream
                                    .write_all(b"\x04\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\xff\xd8\xff\xd9")
                                    .await
                                    .unwrap();
                                let _ = stream.read_u8().await;
                            }
                        }
                    });
                }
            });
        }
        Self { ports: Ports { mqtt: ports[0], ftps: ports[1], jpeg: ports[2], rtsp: ports[2] }, log, tasks }
    }

    fn untrusted(&self, serial: &str) -> Bambu {
        let config =
            PrinterConfig { address: "127.0.0.1".into(), serial: serial.into(), ..PrinterConfig::default() };
        self.connect(config, CODE)
    }

    fn connect(&self, config: PrinterConfig, code: &str) -> Bambu {
        let credentials = Credentials { access_code: code.into(), ..Credentials::default() };
        let mut printer = Bambu::new(&config, credentials).unwrap();
        printer.ports = self.ports.clone();
        printer.timing = Timing {
            first_report: Duration::from_secs(2),
            reply: Duration::from_millis(300),
            start: Duration::from_millis(300),
            idle: Duration::from_secs(10),
            publish: Duration::from_millis(10),
        };
        printer
    }

    /// Accepts the certificate like a user would.
    async fn trusted(&self, code: &str) -> Bambu {
        let Err(Error::UntrustedCertificate(info)) = self.untrusted("").test().await else {
            panic!("not refused")
        };
        assert!(info.subject.contains(SERIAL), "{info:?}");
        let trust = Trust { pins: vec![info.fingerprint], ca_file: None };
        let config = PrinterConfig { address: "127.0.0.1".into(), trust, ..PrinterConfig::default() };
        self.connect(config, code)
    }

    fn requests(&self) -> Vec<Value> {
        lock(&self.log).requests.clone()
    }
}

fn bundle() -> tempfile::NamedTempFile {
    let file = tempfile::Builder::new().suffix(".gcode.3mf").tempfile().unwrap();
    crate::plate::tests::write_bundle(file.path(), &[(2, "G28\n")]);
    file
}

fn job(file: &std::path::Path) -> UploadJob {
    UploadJob {
        file: file.into(),
        remote_name: "jobs/cube.gcode.3mf".into(),
        after: AfterUpload::Print,
        ..UploadJob::default()
    }
}

#[tokio::test]
async fn the_first_contact_needs_consent_and_reveals_the_serial_number() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = mock.trusted(CODE).await;
    let info = printer.test().await.unwrap();
    assert_eq!(
        (info.serial.as_str(), info.model.as_str(), info.firmware.as_str()),
        (SERIAL, "Bambu Lab P1P", "01.07.00.00")
    );
    assert_eq!(lock(&mock.log).logins, 1, "the code is not sent to a printer that is not trusted");
    let mut other = mock.trusted(CODE).await;
    other.serial = "01P00A000000001".into();
    assert!(matches!(other.test().await, Err(Error::WrongDevice { .. })));
    assert_eq!(lock(&mock.log).logins, 1);
}

#[tokio::test]
async fn a_changed_certificate_is_told_apart() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let pins = mock.trusted(CODE).await.tls;
    let replaced = Mock::start(Mode::Good, "v1").await;
    let mut printer = replaced.untrusted("");
    printer.tls = pins;
    assert!(matches!(printer.test().await, Err(Error::CertificateChanged(_))));
}

#[tokio::test]
async fn a_wrong_code_is_reported_by_every_service() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = mock.trusted("87654321").await;
    assert!(matches!(printer.test().await, Err(Error::Unauthorized(_))));
    let file = bundle();
    assert!(matches!(printer.upload(&job(file.path()), &Transfer::new()).await, Err(Error::Unauthorized(_))));
    assert!(lock(&mock.log).files.is_empty());
}

#[tokio::test]
async fn status_and_commands_share_a_connection() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = Arc::new(mock.trusted(CODE).await);
    let monitor = Monitor::start(printer.clone());
    let status =
        monitor.subscribe().wait_for(|status| status.activity == Activity::Idle).await.unwrap().clone();
    assert_eq!(status.link, Link::Online);
    assert_eq!(status.filaments[0].slots[0].material, "PLA");
    printer.command(Command::Pause).await.unwrap();
    assert!(
        matches!(printer.command(Command::DismissError).await, Err(Error::Rejected(reason)) if reason == "nothing to dismiss")
    );
    printer.command(Command::ChamberLight(true)).await.unwrap();
    let requests = mock.requests();
    assert_eq!(requests[0]["print"]["command"], "pause");
    assert_eq!(requests[2]["system"]["led_node"], "chamber_light2");
    assert_eq!(requests[3]["system"]["led_node"], "chamber_light");
    assert_eq!(lock(&mock.log).logins, 1);
    assert_eq!(printer.filaments().await.unwrap().len(), 1);
    assert_eq!(lock(&mock.log).logins, 1, "the live connection already knows the spools");
    drop(monitor);
    eventually(|| lock(&printer.live).is_none()).await;
    printer.command(Command::Stop).await.unwrap();
    assert_eq!(lock(&mock.log).logins, 2, "a command without a status stream connects by itself");
    assert_eq!(printer.filaments().await.unwrap().len(), 1);
}

#[tokio::test]
async fn firmware_that_wants_signatures_is_explained() {
    for mode in [Mode::Signed, Mode::SignedSilent] {
        let mock = Mock::start(mode, "printer").await;
        let printer = mock.trusted(CODE).await;
        let error = printer.command(Command::Pause).await.unwrap_err();
        assert!(matches!(error, Error::SignedCommandsRequired));
        assert!(error.to_string().contains("Developer Mode"));
        let file = bundle();
        let error = printer.upload(&job(file.path()), &Transfer::new()).await.unwrap_err();
        assert!(matches!(error, Error::NotStarted(inner) if matches!(*inner, Error::SignedCommandsRequired)));
        assert_eq!(lock(&mock.log).files.len(), 1);
    }
}

#[tokio::test]
async fn broken_connections_end_with_an_error() {
    for (mode, transient) in [(Mode::Mute, true), (Mode::Garbage, true)] {
        let mock = Mock::start(mode, "printer").await;
        let mut printer = mock.trusted(CODE).await;
        printer.timing.first_report = Duration::from_millis(100);
        let error = printer.stream_status(&StatusSink::default()).await.unwrap_err();
        assert!(matches!(error, Error::Timeout(_)) && error.is_transient() == transient);
    }
    let mock = Mock::start(Mode::Drops, "printer").await;
    let printer = mock.trusted(CODE).await;
    assert!(matches!(printer.command(Command::Pause).await, Err(Error::Disconnected(_))));
}

#[tokio::test]
async fn a_lost_connection_is_established_again() {
    let mock = Mock::start(Mode::Drops, "printer").await;
    let printer = Arc::new(mock.trusted(CODE).await);
    let monitor = Monitor::start(printer.clone());
    let mut status = monitor.subscribe();
    status.wait_for(|status| status.link == Link::Online).await.unwrap();
    assert!(printer.command(Command::Pause).await.is_err());
    status.wait_for(|status| matches!(status.link, Link::Offline(_))).await.unwrap();
    status.wait_for(|status| status.link == Link::Online).await.unwrap();
    assert_eq!(lock(&mock.log).logins, 2);
}

#[tokio::test]
async fn a_bundle_is_stored_and_printed() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = mock.trusted(CODE).await;
    let (file, transfer) = (bundle(), Transfer::new());
    let uploaded = printer.upload(&job(file.path()), &transfer).await.unwrap();
    assert_eq!((uploaded.path.as_str(), uploaded.started), ("/jobs/cube.gcode.3mf", true));
    assert_eq!(transfer.progress().borrow().percent(), 100);
    let log = lock(&mock.log);
    let sent = std::fs::read(file.path()).unwrap();
    assert_eq!(log.files, [("/jobs/cube.gcode.3mf".to_owned(), sent)]);
    assert_eq!(
        log.ftp,
        [
            "USER bblp",
            "PASS 12345678",
            "TYPE I",
            "PBSZ 0",
            "PROT P",
            "MKD /jobs",
            "PASV",
            "STOR /jobs/cube.gcode.3mf",
            "QUIT"
        ]
    );
    assert_eq!(log.resumed, [true], "some servers demand the session of the control connection");
    let print = &log.requests[0]["print"];
    assert_eq!(
        (&print["command"], &print["param"]),
        (&json!("project_file"), &json!("Metadata/plate_2.gcode"))
    );
    assert_eq!(print["url"], "file:///sdcard/jobs/cube.gcode.3mf");
}

#[tokio::test]
async fn failed_uploads_do_not_start_a_print() {
    let mock = Mock::start(Mode::CardFull, "printer").await;
    let printer = mock.trusted(CODE).await;
    let file = bundle();
    let error = printer.upload(&job(file.path()), &Transfer::new()).await.unwrap_err();
    assert!(matches!(error, Error::Rejected(reason) if reason.contains("full")));
    let mut plain = job(file.path());
    plain.remote_name = "cube.gcode".into();
    assert!(matches!(printer.upload(&plain, &Transfer::new()).await, Err(Error::Unsupported(_))));
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn cancelling_removes_the_incomplete_file() {
    let mock = Mock::start(Mode::Stalls, "printer").await;
    let printer = mock.trusted(CODE).await;
    let file = crate::mock::gcode_file(&vec![b'x'; 40 << 20]);
    let mut job = job(file.path());
    job.after = AfterUpload::Nothing;
    let transfer = Transfer::new();
    let (outcome, ()) = tokio::join!(printer.upload(&job, &transfer), async {
        eventually(|| transfer.sent() > 0).await;
        transfer.cancel();
    });
    assert!(matches!(outcome, Err(Error::Cancelled)));
    eventually(|| lock(&mock.log).ftp.iter().any(|line| line == "DELE /jobs/cube.gcode.3mf")).await;
}

#[tokio::test]
async fn the_camera_is_opened_like_everything_else() {
    let mut mock = Mock::start(Mode::Good, "printer").await;
    // Known by its address only, so the certificate has to tell that this is a P1.
    let printer = mock.trusted(CODE).await;
    let mut stream = printer.camera().await.unwrap();
    assert!(matches!(stream.next().await, Ok(crate::CameraFrame::Jpeg(_))));
    mock.tasks.shutdown().await;
    assert!(matches!(printer.camera().await, Err(Error::Connection { .. })));
}

#[tokio::test]
async fn a_print_counts_as_started_only_when_the_printer_begins() {
    for (mode, reason) in [
        (Mode::IgnoresPrints, "Developer Mode"),
        (Mode::PrintFails, "0500-4003"),
        (Mode::GetsBusy, "already printing"),
    ] {
        let mock = Mock::start(mode, "printer").await;
        let printer = mock.trusted(CODE).await;
        let file = bundle();
        let error = printer.upload(&job(file.path()), &Transfer::new()).await.unwrap_err();
        assert!(matches!(error, Error::NotStarted(_)) && error.to_string().contains(reason), "{error}");
        assert_eq!(mock.requests().is_empty(), mode == Mode::GetsBusy, "a busy printer gets no second job");
    }
}

#[tokio::test]
async fn a_busy_printer_takes_files_but_no_prints() {
    let mock = Mock::start(Mode::Printing, "printer").await;
    let printer = mock.trusted(CODE).await;
    let file = bundle();
    let mut job = job(file.path());
    let error = printer.upload(&job, &Transfer::new()).await.unwrap_err();
    assert!(matches!(error, Error::Busy(_)), "{error}");
    assert!(lock(&mock.log).ftp.is_empty(), "refused before the upload");
    job.after = AfterUpload::Nothing;
    assert!(!printer.upload(&job, &Transfer::new()).await.unwrap().started);
    assert_eq!(lock(&mock.log).files.len(), 1);
    assert!(mock.requests().is_empty());
}

#[tokio::test]
async fn a_paused_print_is_protected() {
    let mock = Mock::start(Mode::Paused, "printer").await;
    let printer = Arc::new(mock.trusted(CODE).await);
    assert_eq!(printer.nozzles().await.unwrap()[0].diameter, Some(0.4));
    let monitor = Monitor::start(printer.clone());
    let status =
        monitor.subscribe().wait_for(|status| status.activity == Activity::Paused).await.unwrap().clone();
    let print = status.job.as_ref().unwrap().id.clone().unwrap();
    let jog = Command::Jog { axis: crate::printer::Axis::X, mm: 1.0, mm_per_min: 600 };
    for command in [Command::Home, jog, Command::Gcode("G28".into())] {
        assert!(matches!(
            printer.command(command).await,
            Err(Error::NotNow { activity: Activity::Paused, .. })
        ));
    }
    let other = crate::PrintId { text: "other".into(), is_unique: true };
    let refused = printer.command_on(&other, Command::Stop).await;
    assert!(matches!(refused, Err(Error::OtherPrint { running: Some(name) }) if name == "vase"));
    assert!(mock.requests().is_empty(), "nothing of it reached the printer");
    printer.command(Command::UnloadFilament).await.unwrap();
    drop(monitor);
    eventually(|| lock(&printer.live).is_none()).await;
    printer.command_on(&print, Command::Stop).await.unwrap();
    assert_eq!(mock.requests()[1]["print"]["command"], "stop");
}

#[tokio::test]
async fn spools_of_the_ams_are_mapped() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = mock.trusted(CODE).await;
    let file = bundle();
    let mut job = job(file.path());
    let spool = |tool, slot| crate::printer::SpoolChoice {
        tool,
        slot: crate::SlotId { unit: 0, slot },
        material: "PLA".into(),
        color: [255; 4],
        slot_material: "PLA".into(),
        slot_color: [255; 4],
        slot_preset_id: String::new(),
    };
    job.options.spools = vec![spool(0, 3), spool(2, 1)];
    printer.upload(&job, &Transfer::new()).await.unwrap();
    let print = &mock.requests()[0]["print"];
    assert_eq!((&print["use_ams"], &print["ams_mapping"]), (&json!(true), &json!([3, -1, 1])));
}

#[tokio::test]
async fn the_file_channel_resumes_its_own_session() {
    let mock = Mock::start(Mode::Good, "printer").await;
    let printer = mock.trusted(CODE).await;
    let ftp = Ftps::connect(&printer.host, printer.ports.ftps, USER, &printer.code, &printer.tls).await;
    let mut ftp = ftp.unwrap();
    // Another service on the same address is used before the file is sent.
    printer.test().await.unwrap();
    let file = crate::mock::gcode_file(b"G28");
    let slice = crate::http::FileSlice::whole(file.path()).await.unwrap();
    ftp.store("/a.gcode", &slice, &Transfer::new()).await.unwrap();
    let log = lock(&mock.log);
    assert_eq!(log.resumed, [true]);
    assert!(
        log.versions.iter().all(|version| *version == rustls::ProtocolVersion::TLSv1_2),
        "{:?}",
        log.versions
    );
}

#[tokio::test]
async fn a_queued_upload_cleans_up_when_cancelled() {
    let mock = Mock::start(Mode::Stalls, "printer").await;
    let printer = Arc::new(mock.trusted(CODE).await);
    let file = crate::mock::gcode_file(&vec![b'x'; 40 << 20]);
    let queue = crate::UploadQueue::new();
    let job = UploadJob { after: AfterUpload::Nothing, ..job(file.path()) };
    let id = queue.add("p1s", printer, job);
    let progress = queue.progress(id).unwrap();
    eventually(|| progress.borrow().sent > 0).await;
    queue.cancel(id);
    eventually(|| lock(&mock.log).ftp.iter().any(|line| line == "DELE /jobs/cube.gcode.3mf")).await;
    eventually(|| matches!(queue.jobs()[0].state, crate::JobState::Cancelled)).await;
}
