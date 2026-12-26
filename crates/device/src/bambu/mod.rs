//! Bambu Lab printers, reached directly on the local network with the access code shown on their display.
//!
//! Status and control use MQTT, uploads FTP and the camera RTSP or a stream of JPEG pictures, all of them inside
//! TLS. This is the interface the printers document for third parties and that other open projects use; nothing here
//! comes from Bambu's network plugin. Firmware with authorization control answers some commands with
//! [`Error::SignedCommandsRequired`] unless the owner enables Developer Mode.

mod camera;
mod command;
mod ftps;
mod model;
mod mqtt;
mod session;
mod state;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_rustls::client::TlsStream;
use x509_parser::prelude::{FromDer, X509Certificate};

use self::ftps::Ftps;
pub(crate) use self::model::Model;
use self::mqtt::Mqtt;
use self::session::{Order, Request, Session, TIMING, Timing, firmware};
use crate::camera::CameraStream;
use crate::error::{Error, Result};
use crate::hosts::{not_started, prepare};
use crate::printer::{
    Capabilities, Command, Controls, DeviceInfo, HostKind, PrintOptions, PrintSwitches, Printer,
    PrinterConfig, SpeedControl, UploadJob, Uploaded,
};
use crate::safety;
use crate::secret::{Credentials, Secret};
use crate::status::{Fan, FilamentUnit, Link, Nozzle, PrintId, PrinterStatus, StatusSink, device_text};
use crate::tls::Tls;
use crate::transfer::Transfer;

const USER: &str = "bblp";

#[derive(Debug, Clone)]
struct Ports {
    mqtt: u16,
    ftps: u16,
    jpeg: u16,
    rtsp: u16,
}

const PORTS: Ports = Ports { mqtt: 8883, ftps: 990, jpeg: camera::PORT, rtsp: 322 };

pub struct Bambu {
    host: String,
    serial: String,
    code: Secret,
    model: Model,
    tls: Tls,
    ports: Ports,
    timing: Timing,
    /// Takes orders for the connection that reports the status, while there is one. Printers allow few connections.
    live: Mutex<Option<Live>>,
}

impl Bambu {
    pub fn new(config: &PrinterConfig, credentials: Credentials) -> Result<Self> {
        let host = crate::net::host_name(&config.address)?;
        let code = credentials.access_code;
        if code.is_empty() {
            return Err(Error::InvalidConfig("the access code from the printer's display is missing".into()));
        }
        let serial = config.serial.trim().to_owned();
        if !serial.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Error::InvalidConfig("the serial number is not valid".into()));
        }
        Ok(Self {
            host,
            model: Model::new(&config.model).or_by_serial(&serial),
            serial,
            code,
            tls: Tls::tls12(&config.trust)?,
            ports: PORTS,
            timing: TIMING,
            live: Mutex::new(None),
        })
    }

    async fn open(&self, port: u16) -> Result<TlsStream<TcpStream>> {
        self.tls.connect(&self.host, crate::net::connect(&self.host, port).await?).await
    }

    /// Connects and returns the serial number along with the session.
    async fn session(&self) -> Result<(Session<TlsStream<TcpStream>>, String)> {
        let stream = self.open(self.ports.mqtt).await?;
        let serial = self.identify(certificate_name(&stream))?;
        let model = self.model.or_by_serial(&serial);
        let keep_alive = self.timing.idle.as_secs().clamp(10, 300) as u16;
        let mqtt = Mqtt::connect(stream, &self.host, USER, &self.code, keep_alive).await?;
        Ok((Session::start(mqtt, &serial, model, self.timing.clone()).await?, serial))
    }

    /// Printers put their serial number into their certificate. A different one means that the address now
    /// belongs to another printer, which must not get this one's jobs.
    fn identify(&self, name: Option<String>) -> Result<String> {
        let name = name.filter(|name| name.len() >= 10 && name.chars().all(|c| c.is_ascii_alphanumeric()));
        match name {
            Some(name) if self.serial.is_empty() || name.eq_ignore_ascii_case(&self.serial) => Ok(name),
            Some(name) => {
                Err(Error::WrongDevice { expected: "the printer with this serial number", found: name })
            }
            None if self.serial.is_empty() => {
                Err(Error::InvalidConfig("the serial number is missing".into()))
            }
            None => Ok(self.serial.clone()),
        }
    }

    /// The complete state, from the live connection if there is one.
    async fn status(&self) -> Result<Arc<PrinterStatus>> {
        let live = crate::lock(&self.live).clone();
        if let Some(status) =
            live.map(|live| live.status.latest()).filter(|status| status.link == Link::Online)
        {
            return Ok(status);
        }
        let (mut session, _) = self.session().await?;
        let sink = StatusSink::default();
        let mut status = sink.subscribe();
        let (_orders, mut none) = mpsc::channel(1);
        let latest = tokio::select! {
            ended = session.run(&sink, &mut none) => return Err(ended.err().unwrap_or(Error::Cancelled)),
            // The first change is the complete state. The sink lives as long as this function.
            _ = status.changed() => sink.latest(),
        };
        session.close().await;
        Ok(latest)
    }

    async fn order(&self, request: Request) -> Result<Value> {
        let live = crate::lock(&self.live).clone();
        if let Some(live) = live {
            let (reply, answer) = oneshot::channel();
            if live.orders.send(Order { request, reply }).await.is_ok() {
                return answer
                    .await
                    .unwrap_or_else(|_| Err(Error::Disconnected("the connection was lost".into())));
            }
            // Repeating it on a new connection could run it twice.
            return Err(Error::Disconnected("the connection was lost".into()));
        }
        session::once(self.session().await?.0, request).await
    }

    async fn print(&self, path: &str, member: String, options: &PrintOptions) -> Result<()> {
        self.order(Request::Print { path: path.to_owned(), member, options: options.clone() }).await.map(drop)
    }
}

/// The common name in the certificate of the other side.
fn certificate_name(stream: &TlsStream<TcpStream>) -> Option<String> {
    let certificate = stream.get_ref().1.peer_certificates()?.first()?;
    let (_, parsed) = X509Certificate::from_der(certificate).ok()?;
    let name = parsed.subject().iter_common_name().next()?.as_str().ok()?;
    Some(device_text(name))
}

#[derive(Clone)]
struct Live {
    orders: mpsc::Sender<Order>,
    status: StatusSink,
}

/// Removes the entry for the live connection however the status stream ends.
struct Connected<'a>(&'a Mutex<Option<Live>>);

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        *crate::lock(self.0) = None;
    }
}

fn is_bundle(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".3mf")
}

#[async_trait]
impl Printer for Bambu {
    fn kind(&self) -> HostKind {
        HostKind::BambuLan
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            print_after_upload: true,
            start_stored: true,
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
                chamber: self.model.chamber_max() > 0,
                fans: if self.model.extra_fans() {
                    vec![Fan::Part, Fan::Auxiliary, Fan::Chamber]
                } else {
                    vec![Fan::Part]
                },
                light: true,
                jog: true,
                gcode: true,
                speed: SpeedControl::Levels,
                change_filament: true,
                edit_slots: true,
                drying: true,
                skip_objects: true,
                calibrate: true,
                ..Controls::default()
            },
            print_options: PrintSwitches {
                level_bed: true,
                calibrate_flow: self.model.calibrates_flow(),
                calibrate_vibration: true,
                inspect_first_layer: self.model.lidar(),
                timelapse: true,
                self_test: false,
            },
            ..Capabilities::default()
        }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let (session, serial) = self.session().await?;
        let info = session::once(session, Request::Version).await?;
        let model = self.model.or_by_serial(&serial).name().to_owned();
        Ok(DeviceInfo { name: model.clone(), model, firmware: firmware(&info).unwrap_or_default(), serial })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let member = if !job.prints() {
            None
        } else if is_bundle(&job.remote_name) {
            Some(transfer.guard(crate::plate::member(&job.file, job.plate)).await?)
        } else {
            return Err(Error::Unsupported("printing a file other than .gcode.3mf"));
        };
        // Asked again when the print starts, but nobody should wait for an upload that is refused afterwards.
        if member.is_some() {
            safety::check_start(transfer.guard(self.status()).await?.activity)?;
        }
        let path = format!("/{}", job.remote_name.trim_start_matches('/'));
        let connecting = Ftps::connect(&self.host, self.ports.ftps, USER, &self.code, &self.tls);
        let mut ftp = transfer.guard(connecting).await?;
        ftp.store(&path, &file, transfer).await?;
        ftp.quit().await;
        let started = member.is_some();
        if let Some(member) = member {
            if transfer.is_cancelled() {
                return Err(Error::Cancelled);
            }
            // Not cancelled from here on: the printer may already be printing, which only a stop can end.
            self.print(&path, member, &job.options).await.map_err(not_started)?;
        }
        Ok(Uploaded { path, started, ..Uploaded::default() })
    }

    async fn start(&self, path: &str, plate: Option<u32>, options: &PrintOptions) -> Result<()> {
        if !is_bundle(path) {
            return Err(Error::Unsupported("printing a file other than .gcode.3mf"));
        }
        self.print(path, format!("Metadata/plate_{}.gcode", plate.unwrap_or(0) + 1), options).await
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        Ok(self.status().await?.filaments.clone())
    }

    async fn stream_status(&self, sink: &StatusSink) -> Result<()> {
        let (mut session, _) = self.session().await?;
        let (sender, mut orders) = mpsc::channel(16);
        // The sink may still hold the state from before a reconnect.
        sink.update(|status| status.link = Link::Connecting);
        *crate::lock(&self.live) = Some(Live { orders: sender, status: sink.clone() });
        let _connected = Connected(&self.live);
        session.run(sink, &mut orders).await
    }

    async fn command(&self, command: Command) -> Result<()> {
        self.order(Request::Command(command)).await.map(drop)
    }

    async fn command_on(&self, print: &PrintId, command: Command) -> Result<()> {
        self.order(Request::CommandOn(print.clone(), command)).await.map(drop)
    }

    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        Ok(self.status().await?.nozzle_info.clone())
    }

    async fn camera(&self) -> Result<CameraStream> {
        let (host, code) = (self.host.clone(), self.code.clone());
        let mut model = self.model.or_by_serial(&self.serial);
        if !model.is_known() {
            // Entered by address only. The certificate has the serial number, which tells the kind of camera.
            let stream = self.open(self.ports.mqtt).await?;
            model = model.or_by_serial(&certificate_name(&stream).unwrap_or_default());
        }
        if model.jpeg_camera() {
            let stream = self.open(self.ports.jpeg).await?;
            return Ok(CameraStream::spawn(|sink| async move {
                camera::run(stream, &host, USER, &code, sink).await
            }));
        }
        let stream = self.open(self.ports.rtsp).await?;
        let url = format!("rtsps://{}:{}/streaming/live/1", crate::net::url_host(&host), self.ports.rtsp);
        Ok(CameraStream::spawn(|sink| async move {
            crate::rtsp::run(stream, &host, &url, USER, &code, sink).await
        }))
    }
}
