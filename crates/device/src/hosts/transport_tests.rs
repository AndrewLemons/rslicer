//! What every host does with the network, and the exact requests of the hosts whose protocol is a few HTTP calls.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::timeout;

use crate::error::{Error, Result};
use crate::mock::{Field, HttpMock, Reply, Seen, eventually, file_field, gcode_file};
use crate::printer::{AfterUpload, Command, Device, HostKind, Printer, PrinterConfig, UploadJob, connect};
use crate::secret::Credentials;
use crate::tls::Trust;
use crate::transfer::Transfer;

const VERSION: &str = r#"{"api": "0.1", "server": "1.10.2", "text": "OctoPrint 1.10.2"}"#;

fn config(kind: HostKind, address: String) -> PrinterConfig {
    PrinterConfig { kind, address, user: "maker".into(), device: "K 1".into(), ..PrinterConfig::default() }
}

fn credentials() -> Credentials {
    Credentials { api_key: "key".into(), password: "secret".into(), ..Credentials::default() }
}

fn printer(kind: HostKind, http: &HttpMock) -> Arc<dyn Printer> {
    connect(&config(kind, http.address()), credentials()).unwrap()
}

async fn server(respond: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> HttpMock {
    HttpMock::start(Arc::new(respond)).await
}

/// Uploads `sub/a b.gcode` with the content `G1`.
async fn upload(printer: &dyn Printer, after: AfterUpload) -> Result<crate::Uploaded> {
    let file = gcode_file(b"G1");
    let job = UploadJob {
        file: file.path().into(),
        remote_name: "sub/a b.gcode".into(),
        after,
        plate: Some(1),
        ..UploadJob::default()
    };
    let transfer = Transfer::new();
    let outcome = printer.upload(&job, &transfer).await;
    if outcome.is_ok() {
        assert_eq!(transfer.progress().borrow().percent(), 100);
    }
    outcome
}

fn targets(http: &HttpMock) -> Vec<String> {
    http.requests().iter().map(|request| format!("{} {}", request.method, request.target)).collect()
}

fn form(fields: &[(&str, &str)]) -> Vec<Field> {
    fields.iter().map(|(name, value)| Field::text(name, value)).collect()
}

fn file(name: &str) -> Field {
    file_field((name, "a b.gcode", "G1"))
}

#[tokio::test]
async fn octoprint_upload() {
    let http =
        server(|request| if request.method == "GET" { Reply::text(VERSION) } else { Reply::text("{}") })
            .await;
    let printer = printer(HostKind::OctoPrint, &http);
    assert!(upload(&*printer, AfterUpload::Print).await.unwrap().started);
    assert_eq!(targets(&http), ["GET /api/version", "POST /api/files/local"]);
    let request = &http.requests()[1];
    assert_eq!(request.header("x-api-key"), Some("key"));
    assert_eq!(request.header("user-agent"), Some(crate::USER_AGENT));
    assert!(request.header_names().contains(&"X-Api-Key"), "{:?}", request.header_names());
    let fields =
        [form(&[("print", "true"), ("path", "sub"), ("plateindex", "1")]), vec![file("file")]].concat();
    assert_eq!(request.form(), fields);
}

#[tokio::test]
async fn prusalink_logs_in_with_a_digest_and_sends_the_file_once() {
    let http = server(|request| {
        let accepted = request.header("authorization").is_some_and(|answer| {
            let mut prompt =
                digest_auth::parse(r#"Digest realm="Printer API", nonce="n", qop="auth""#).unwrap();
            let given = digest_auth::AuthorizationHeader::parse(answer).unwrap();
            let method = digest_auth::HttpMethod(request.method.clone().into());
            let mut context = digest_auth::AuthContext::new_with_method(
                "maker",
                "secret",
                &*request.target,
                None::<&[u8]>,
                method,
            );
            context.set_custom_cnonce(given.cnonce.clone().unwrap());
            prompt.respond(&context).unwrap().response == given.response
        });
        match request.target.as_str() {
            _ if !accepted => Reply::status(401, "")
                .with("WWW-Authenticate", r#"Digest realm="Printer API", nonce="n", qop="auth""#),
            "/api/version" => {
                Reply::json(json!({"api": "2", "text": "PrusaLink", "capabilities": {"upload-by-put": true}}))
            }
            _ => Reply::status(201, ""),
        }
    })
    .await;
    let config = config(HostKind::PrusaLink, http.address());
    let login = |password: &str| Credentials { password: password.into(), ..Credentials::default() };
    let printer = connect(&config, login("secret")).unwrap();
    upload(&*printer, AfterUpload::Print).await.unwrap();
    let requests = http.requests();
    let puts: Vec<_> = requests.iter().filter(|request| request.method == "PUT").collect();
    assert_eq!(puts.iter().map(|request| request.body.len()).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(puts[1].target, "/api/v1/files/local/sub/a%20b.gcode");
    assert_eq!(puts[1].header("print-after-upload"), Some("?1"));
    assert_eq!(puts[1].header("overwrite"), Some("?1"));
    assert_eq!(puts[1].header("content-type"), Some("text/x.gcode"));

    let printer = connect(&config, login("wrong")).unwrap();
    let before = http.requests().len();
    assert!(matches!(printer.test().await, Err(Error::Unauthorized(_))));
    assert_eq!(http.requests().len(), before + 2, "a refused login is not repeated");
}

#[tokio::test]
async fn prusa_storages() {
    let http = server(|_| {
        Reply::json(json!({"storage_list": [
            {"name": "USB", "path": "/usb", "read_only": false, "free_space": "1000", "available": true},
            {"path": "/local", "ro": "true"}, {"path": "/gone", "available": false}
        ]}))
    })
    .await;
    let storages = printer(HostKind::PrusaLink, &http).storages().await.unwrap();
    assert_eq!((storages.len(), storages[0].path.as_str(), storages[0].free_bytes), (1, "/usb", Some(1000)));
    let old = server(|_| Reply::status(404, "")).await;
    assert!(matches!(printer(HostKind::PrusaLink, &old).storages().await, Err(Error::Unsupported(_))));
}

#[tokio::test]
async fn prusa_connect_queues() {
    let http = server(|request| match request.method.as_str() {
        "GET" => Reply::json(json!({"api": "1", "text": "PrusaLink"})),
        _ => Reply::text("Printer is offline"),
    })
    .await;
    let uploaded = upload(&*printer(HostKind::PrusaConnect, &http), AfterUpload::Queue).await.unwrap();
    assert_eq!(uploaded.message.as_deref(), Some("Printer is offline"));
    let request = &http.requests()[1];
    assert_eq!(request.form(), [form(&[("to_queue", "True"), ("path", "sub")]), vec![file("file")]].concat());
}

#[tokio::test]
async fn repetier_upload_groups_and_printers() {
    let http = server(|request| match request.target.as_str() {
        "/printer/info" => {
            Reply::json(json!({"name": "Farm", "software": "Repetier-Server", "version": "1.4"}))
        }
        "/printer/list" => Reply::json(json!({"data": [{"name": "K one", "slug": "K 1"}, {"name": 1}]})),
        "/printer/api/K%201" => Reply::json(json!({"groupNames": ["#", "Parts"]})),
        _ => Reply::text("{}"),
    })
    .await;
    let printer = printer(HostKind::Repetier, &http);
    upload(&*printer, AfterUpload::Print).await.unwrap();
    upload(&*printer, AfterUpload::Nothing).await.unwrap();
    let requests = http.requests();
    assert_eq!(requests[1].target, "/printer/job/K%201");
    let fields = form(&[("name", "a b.gcode"), ("autostart", "true"), ("a", "upload")]);
    assert_eq!(requests[1].form(), [fields, vec![file("filename")]].concat());
    assert_eq!(requests[3].target, "/printer/model/K%201");
    assert_eq!(requests[3].form(), [form(&[("a", "upload")]), vec![file("filename")]].concat());
    assert_eq!(printer.groups().await.unwrap(), ["Default", "Parts"]);
    assert_eq!(printer.devices().await.unwrap(), [Device { id: "K 1".into(), name: "K one".into() }]);
}

#[tokio::test]
async fn duet_upload_with_both_firmwares() {
    let http = server(|_| Reply::json(json!({"err": 0}))).await;
    upload(&*printer(HostKind::Duet, &http), AfterUpload::Simulate).await.unwrap();
    let targets = targets(&http);
    assert!(targets[0].starts_with("GET /rr_connect?password=secret&time=20"), "{targets:?}");
    assert!(
        targets[2].starts_with("POST /rr_upload?name=0:/gcodes/sub%2Fa%20b.gcode&time=20"),
        "{targets:?}"
    );
    assert_eq!(
        targets[3..],
        ["GET /rr_gcode?gcode=M37%20P%220:/gcodes/sub%2Fa%20b.gcode%22", "GET /rr_disconnect"]
    );
    assert_eq!(
        (targets[1].as_str(), &*http.requests()[2].body),
        ("GET /rr_model?key=state.status", b"G1".as_slice())
    );

    let http = server(|request| match request.method.as_str() {
        _ if request.target.starts_with("/rr_") => Reply::status(404, ""),
        "PUT" => Reply::status(201, ""),
        _ => Reply::text("{}"),
    })
    .await;
    upload(&*printer(HostKind::Duet, &http), AfterUpload::Print).await.unwrap();
    let requests = http.requests();
    assert_eq!(requests[3].target, "/machine/file/gcodes/sub%2Fa%20b.gcode");
    assert_eq!(
        (requests[4].target.as_str(), requests[4].body.as_slice()),
        ("/machine/code", b"M32 \"0:/gcodes/sub/a b.gcode\"".as_slice())
    );

    for (path, answer) in [
        ("/rr_model?key=state.status", json!({"key": "state.status", "result": "paused"})),
        ("/machine/status", json!({"state": {"status": "processing"}})),
    ] {
        let http = server(move |request| match request.target.as_str() {
            target if target == path => Reply::json(answer.clone()),
            target if target.starts_with("/rr_connect") && !path.starts_with("/rr_") => {
                Reply::status(404, "")
            }
            _ => Reply::json(json!({"err": 0})),
        })
        .await;
        let printer = printer(HostKind::Duet, &http);
        assert!(matches!(upload(&*printer, AfterUpload::Print).await, Err(Error::Busy(_))));
        let started = printer.start("a.gcode", None, &Default::default()).await;
        assert!(matches!(started, Err(Error::Busy(_))));
        assert!(
            http.requests()
                .iter()
                .all(|request| request.method == "GET" && !request.target.contains("gcode"))
        );
    }

    let refusing = server(|_| Reply::json(json!({"err": 1}))).await;
    assert!(matches!(printer(HostKind::Duet, &refusing).test().await, Err(Error::Unauthorized(_))));
}

#[tokio::test]
async fn flashair_upload() {
    let http = server(|request| {
        Reply::text(if request.target.contains("op=118") { "1" } else { "<h1>Success</h1>" })
    })
    .await;
    let printer = printer(HostKind::FlashAir, &http);
    upload(&*printer, AfterUpload::Nothing).await.unwrap();
    let targets = targets(&http);
    assert!(targets[1].starts_with("GET /upload.cgi?WRITEPROTECT=ON&FTIME=0x"), "{targets:?}");
    assert_eq!(targets[2..], ["GET /upload.cgi?UPDIR=/sub", "POST /upload.cgi"]);
    assert_eq!(http.requests()[3].form(), [file("file")]);
}

#[tokio::test]
async fn esp3d_upload_and_gcode() {
    let http = server(|_| Reply::text("ok")).await;
    let printer = printer(HostKind::Esp3d, &http);
    let uploaded = upload(&*printer, AfterUpload::Print).await.unwrap();
    assert_eq!(uploaded.path, "a_b.gco");
    printer.command(Command::Gcode("M104 S200\n\nM107".into())).await.unwrap();
    let home = printer.command(Command::Gcode("G28".into())).await;
    assert!(matches!(home, Err(Error::NotNow { activity: crate::Activity::Unknown, .. })));
    assert_eq!(
        targets(&http),
        [
            "POST /upload_serial",
            "GET /command?plain=M23%20a_b.gco",
            "GET /command?plain=M24",
            "GET /command?plain=M104%20S200",
            "GET /command?plain=M107"
        ]
    );
}

#[tokio::test]
async fn obico_upload_and_printers() {
    let http = server(|request| match request.target.as_str() {
        "/api/v1/printers/" => Reply::json(json!([{"id": 7, "name": "Garage"}])),
        _ => Reply::text("{}"),
    })
    .await;
    let mut config = config(HostKind::Obico, http.address());
    config.device = "Garage [7]".into();
    let printer = connect(&config, credentials()).unwrap();
    upload(&*printer, AfterUpload::Print).await.unwrap();
    let request = &http.requests()[1];
    assert_eq!(
        (request.target.as_str(), request.header("authorization")),
        ("/api/v1/g_code_files/", Some("Bearer key"))
    );
    let fields = form(&[("print", "true"), ("path", "sub"), ("printer_id", "7"), ("filename", "a b.gcode")]);
    assert_eq!(request.form(), [fields, vec![file("file")]].concat());
    assert_eq!(printer.devices().await.unwrap(), [Device { id: "7".into(), name: "Garage".into() }]);
    assert!(matches!(connect(&config, Credentials::default()), Err(Error::Unauthorized(_))));
}

#[tokio::test]
async fn nozzle_sizes_are_read_where_the_host_knows_them() {
    let http = server(|request| match request.target.as_str() {
        "/api/v1/info" => Reply::json(json!({"nozzle_diameter": 0.6, "serial": "S"})),
        "/api/v1/printer/heads/0/extruders" => {
            Reply::json(json!([{"hotend": {"id": "AA 0.8"}}, {"hotend": {"id": ""}}]))
        }
        _ => Reply::status(404, ""),
    })
    .await;
    let sizes = async |kind| {
        let nozzles = printer(kind, &http).nozzles().await;
        nozzles.map(|nozzles| nozzles.iter().map(|nozzle| nozzle.diameter).collect::<Vec<_>>())
    };
    assert_eq!(sizes(HostKind::PrusaLink).await.unwrap(), [Some(0.6)]);
    assert_eq!(sizes(HostKind::UltiMaker).await.unwrap(), [Some(0.8), None]);
    assert!(matches!(sizes(HostKind::OctoPrint).await, Err(Error::Unsupported(_))));
}

#[tokio::test]
async fn ultimaker_waits_for_approval() {
    for (state, approved) in [("unknown", false), ("authorized", true)] {
        let http = server(move |request| match request.target.as_str() {
            "/api/v1/system/variant" => Reply::text("\"Ultimaker 3\""),
            "/api/v1/auth/check/maker" => Reply::json(json!({"message": state})),
            "/api/v1/auth/verify" => Reply::json(json!({"message": "ok"})),
            _ => Reply::text("\"idle\""),
        })
        .await;
        let printer = printer(HostKind::UltiMaker, &http);
        assert_eq!(printer.test().await.is_ok(), approved);
        upload(&*printer, AfterUpload::Print).await.unwrap();
        let request = http.requests().pop().unwrap();
        assert_eq!(request.target, "/api/v1/print_job");
        let expected = [Field::text("jobname", "sub/a b.gcode"), file_field(("file", "sub/a b.gcode", "G1"))];
        assert_eq!(request.form(), expected);
    }
}

#[tokio::test]
async fn threedprinteros_upload() {
    let http = server(|request| match request.target.as_str() {
        "/apiglobal/get_projects" => {
            Reply::json(json!({"result": true, "message": [{"id": 3, "name": "Work"}]}))
        }
        "/apiglobal/upload" => Reply::json(json!({"result": true, "message": {"file_id": 55}})),
        _ => Reply::json(json!({"result": true, "message": "ok"})),
    })
    .await;
    let config = config(HostKind::ThreeDPrinterOs, http.url());
    let printer = connect(&config, credentials()).unwrap();
    let uploaded = upload(&*printer, AfterUpload::Print).await.unwrap();
    assert_eq!(uploaded.open_url, Some(format!("{}/quickprint?file_id=55", http.url())));
    assert_eq!(printer.groups().await.unwrap(), ["Work"]);
    let requests = http.requests();
    assert_eq!(requests[0].body, b"session=key");
    let fields = form(&[
        ("session", "key"),
        ("upload_type_id", "7"),
        ("upload_soft_name", "OrcaSlicer"),
        ("zip", "false"),
    ]);
    assert_eq!(requests[1].form(), [fields, vec![file("file")]].concat());
    assert!(String::from_utf8_lossy(&requests[2].body).starts_with("session=key&updates[55][ptype]=K%201"));
    let expired = server(|_| Reply::json(json!({"result": false, "message": "expired"}))).await;
    let config = PrinterConfig { address: expired.url(), ..config };
    assert!(matches!(connect(&config, credentials()).unwrap().test().await, Err(Error::Unauthorized(_))));
}

#[tokio::test]
async fn failures_are_typed() {
    let outcome = async |reply: Reply| {
        let http = server(move |_| reply.clone()).await;
        printer(HostKind::OctoPrint, &http).test().await.unwrap_err()
    };
    assert!(matches!(outcome(Reply::status(403, "")).await, Error::Unauthorized(_)));
    assert!(matches!(outcome(Reply::status(500, "")).await, Error::Http { status: 500, .. }));
    assert!(matches!(outcome(Reply::text("<html>")).await, Error::Malformed(_)));
    assert!(matches!(outcome(Reply::text("{}")).await, Error::Malformed(_)));
    assert!(matches!(outcome(Reply::Drop).await, Error::Disconnected(_)));
    assert!(matches!(outcome(Reply::Raw(b"nonsense\r\n\r\n".to_vec())).await, Error::Disconnected(_)));
    let huge = b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n".to_vec();
    assert!(matches!(outcome(Reply::Raw(huge)).await, Error::TooLarge { .. }));
    let other = Reply::text(r#"{"api": "1", "text": "Something"}"#);
    assert!(matches!(outcome(other).await, Error::WrongDevice { .. }));

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let printer = connect(&config(HostKind::OctoPrint, closed), credentials()).unwrap();
    assert!(matches!(printer.test().await, Err(Error::Connection { .. })));
}

#[tokio::test]
async fn silence_ends_in_a_timeout_and_cancelling_does_not_wait_for_it() {
    let http =
        server(|request| if request.method == "GET" { Reply::text(VERSION) } else { Reply::Hang }).await;
    let printer = printer(HostKind::OctoPrint, &http);
    let (file, transfer) = (gcode_file(b"G1"), Transfer::new());
    let job = UploadJob { file: file.path().into(), remote_name: "a.gcode".into(), ..UploadJob::default() };
    let (outcome, ()) =
        tokio::join!(timeout(Duration::from_secs(5), printer.upload(&job, &transfer)), async {
            eventually(|| http.requests().len() == 2).await;
            transfer.cancel();
        });
    assert!(matches!(outcome, Ok(Err(Error::Cancelled))));

    let silent = server(|_| Reply::Hang).await;
    let http = crate::http::Http::new(crate::tls::Tls::new(&Trust::default()).unwrap()).unwrap();
    let request = crate::http::Request::get(silent.url()).timeout(Duration::from_millis(50));
    assert!(matches!(http.send(request).await, Err(Error::Timeout(_))));
}

#[tokio::test]
async fn redirects_never_carry_credentials_to_another_host() {
    let other = server(|_| Reply::text(VERSION)).await;
    // Another name for the same machine is another host.
    let elsewhere = ["localhost", "127.0.0.1"].map(|host| format!("http://{host}:{}/x", other.port()));
    for (count, elsewhere) in elsewhere.into_iter().enumerate() {
        let target = elsewhere.clone();
        let http = server(move |request| match request.target.as_str() {
            "/x" => Reply::text(VERSION),
            "/api/version" => Reply::status(302, "").with("Location", "/x"),
            _ => Reply::status(302, "").with("Location", &target),
        })
        .await;
        let one = printer(HostKind::OctoPrint, &http);
        one.test().await.unwrap();
        assert_eq!(http.requests()[1].header("x-api-key"), Some("key"));
        assert!(matches!(upload(&*one, AfterUpload::Nothing).await, Err(Error::Rejected(_))));
        assert_eq!(other.requests().len(), count);

        // Reading may go on elsewhere, but as nobody.
        let http = server(move |_| Reply::status(302, "").with("Location", &elsewhere)).await;
        printer(HostKind::OctoPrint, &http).test().await.unwrap();
        let request = &other.requests()[count];
        assert!(request.header("x-api-key").is_none() && request.header("authorization").is_none());
    }
}

#[tokio::test]
async fn certificates_are_pinned_on_first_use() {
    for identity in ["printer", "v1", "signed"] {
        let http = HttpMock::start_tls(Arc::new(|_| Reply::text(VERSION)), identity).await;
        let mut config = config(HostKind::OctoPrint, format!("https://{}", http.address()));
        let test = async |config: &PrinterConfig| connect(config, credentials()).unwrap().test().await;
        let Err(Error::UntrustedCertificate(info)) = test(&config).await else {
            panic!("{identity} was accepted")
        };
        assert!(http.requests().is_empty(), "nothing is sent before the user agrees");
        config.trust.pins.push(info.fingerprint);
        test(&config).await.unwrap();
        config.trust.pins = vec!["00".repeat(32).parse().unwrap()];
        assert!(
            matches!(test(&config).await, Err(Error::CertificateChanged(new)) if new.fingerprint == info.fingerprint)
        );
        config.trust.ca_file = Some(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ca.crt").into());
        assert!(matches!(test(&config).await, Err(Error::CertificateChanged(_))), "a pin beats an authority");
        config.trust = Trust {
            ca_file: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ca.crt").into()),
            ..Trust::default()
        };
        assert_eq!(
            test(&config).await.is_ok(),
            identity == "signed",
            "{identity} and the user's own authority"
        );
    }
}

#[tokio::test]
async fn login_flows() {
    use crate::login;
    let http = server(|request| match request.target.as_str() {
        "/api/v1/auth/request" => Reply::json(json!({"id": "ID", "key": "KEY"})),
        "/apiglobal/generate_login_token" => Reply::json(json!({"result": true, "message": "T/1"})),
        _ => Reply::json(json!({"result": true, "message": {"email": "m@example.com", "session": "S"}})),
    })
    .await;
    let (user, password) =
        login::ultimaker_request(&config(HostKind::UltiMaker, http.address())).await.unwrap();
    assert_eq!((user.as_str(), password.expose()), ("ID", "KEY"));
    let started = login::threedprinteros(&config(HostKind::ThreeDPrinterOs, http.url())).await.unwrap();
    assert!(started.url.ends_with("/noauth/apiglobal_login_with_token/T%2F1"));
    let (email, session) = started.finish().await.unwrap();
    assert_eq!((email.as_str(), session.expose()), ("m@example.com", "S"));

    let obico = config(HostKind::Obico, "obico.lan:3334".into());
    assert!(
        login::obico_url(&obico)
            .unwrap()
            .starts_with("http://obico.lan:3334/o/authorize?response_type=token")
    );
    let token = login::obico_token("http://obico.lan/done#access_token=a%2Bb&x=1").unwrap();
    assert_eq!(token.expose(), "a+b");
    assert!(login::obico_token("http://obico.lan/done").is_none());
}

#[test]
fn every_kind_can_be_created_and_is_honest_about_itself() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let credentials = || Credentials { access_code: "12345678".into(), ..credentials() };
    for kind in HostKind::ALL {
        let printer = connect(&config(kind, "10.255.255.1".into()), credentials()).unwrap();
        assert_eq!(printer.kind(), kind);
        assert!(!kind.label().is_empty());
        let stored: Value = serde_json::to_value(config(kind, String::new())).unwrap();
        assert_eq!(serde_json::from_value::<PrinterConfig>(stored).unwrap().kind, kind);
    }
}
