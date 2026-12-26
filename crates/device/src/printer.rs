//! The interface every connection implements, and the types it speaks.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::camera::CameraStream;
use crate::error::{Error, Result};
use crate::secret::{Credentials, SecretStore};
use crate::status::{Fan, FilamentUnit, Nozzle, PrintId, SlotId, StatusSink};
use crate::tls::Trust;
use crate::transfer::Transfer;

/// The protocol a printer is reached with. [`from_profile`](Self::from_profile) has the words of presets for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostKind {
    PrusaLink,
    PrusaConnect,
    /// Prusa SL1 resin printers.
    Sl1,
    OctoPrint,
    /// OctoPrint-compatible upload and Klipper's own status and control.
    Moonraker,
    Duet,
    FlashAir,
    AstroBox,
    Repetier,
    Mks,
    Esp3d,
    CrealityPrint,
    Obico,
    Flashforge,
    ElegooLink,
    ThreeDPrinterOs,
    UltiMaker,
    /// Moonraker with Qidi's filament box.
    Qidi,
    /// Moonraker with Snapmaker's tool heads.
    Snapmaker,
    /// A Bambu Lab printer reached directly on the local network.
    BambuLan,
    /// Not a device: behaves like a printer for the interface and tests.
    Simulated,
}

impl HostKind {
    pub const ALL: [Self; 21] = [
        Self::PrusaLink,
        Self::PrusaConnect,
        Self::Sl1,
        Self::OctoPrint,
        Self::Moonraker,
        Self::Duet,
        Self::FlashAir,
        Self::AstroBox,
        Self::Repetier,
        Self::Mks,
        Self::Esp3d,
        Self::CrealityPrint,
        Self::Obico,
        Self::Flashforge,
        Self::ElegooLink,
        Self::ThreeDPrinterOs,
        Self::UltiMaker,
        Self::Qidi,
        Self::Snapmaker,
        Self::BambuLan,
        Self::Simulated,
    ];

    /// The protocol a profile names in `host_type`. Services that rslicer leaves out are an
    /// [`Error::UnsupportedHost`], so that the profile itself can still be used.
    pub fn from_profile(host_type: &str) -> Result<Self> {
        Ok(match host_type {
            "prusalink" => Self::PrusaLink,
            "prusaconnect" => Self::PrusaConnect,
            "octoprint" => Self::OctoPrint,
            "duet" => Self::Duet,
            "ultimaker" => Self::UltiMaker,
            "flashair" => Self::FlashAir,
            "astrobox" => Self::AstroBox,
            "repetier" => Self::Repetier,
            "mks" => Self::Mks,
            "esp3d" => Self::Esp3d,
            "crealityprint" => Self::CrealityPrint,
            "obico" => Self::Obico,
            "flashforge" => Self::Flashforge,
            "elegoolink" => Self::ElegooLink,
            "3dprinteros" => Self::ThreeDPrinterOs,
            "moonraker" => Self::Moonraker,
            "qidi" => Self::Qidi,
            "snapmaker" => Self::Snapmaker,
            "bambu" => Self::BambuLan,
            "simplyprint" => return Err(Error::UnsupportedHost("SimplyPrint".into())),
            other => return Err(Error::UnsupportedHost(crate::error::excerpt(other))),
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PrusaLink => "PrusaLink",
            Self::PrusaConnect => "PrusaConnect",
            Self::Sl1 => "Prusa SL1",
            Self::OctoPrint => "OctoPrint",
            Self::Moonraker => "Klipper (Moonraker)",
            Self::Duet => "Duet",
            Self::FlashAir => "FlashAir",
            Self::AstroBox => "AstroBox",
            Self::Repetier => "Repetier-Server",
            Self::Mks => "MKS",
            Self::Esp3d => "ESP3D",
            Self::CrealityPrint => "Creality",
            Self::Obico => "Obico",
            Self::Flashforge => "Flashforge",
            Self::ElegooLink => "Elegoo Link",
            Self::ThreeDPrinterOs => "3DPrinterOS",
            Self::UltiMaker => "UltiMaker",
            Self::Qidi => "Qidi",
            Self::Snapmaker => "Snapmaker",
            Self::BambuLan => "Bambu Lab (LAN)",
            Self::Simulated => "Simulated printer",
        }
    }

    /// Which settings the user has to fill in.
    pub fn fields(self) -> Fields {
        let mut fields = Fields { address: true, ..Fields::default() };
        match self {
            Self::PrusaLink => (fields.api_key, fields.user_password) = (true, true),
            Self::OctoPrint
            | Self::Moonraker
            | Self::Sl1
            | Self::PrusaConnect
            | Self::AstroBox
            | Self::CrealityPrint
            | Self::ElegooLink
            | Self::Qidi
            | Self::Snapmaker => fields.api_key = true,
            Self::Repetier | Self::Obico => (fields.api_key, fields.device) = (true, true),
            Self::Duet => fields.password = true,
            Self::UltiMaker => fields.login = true,
            Self::Flashforge => (fields.serial, fields.access_code) = (true, true),
            Self::BambuLan => (fields.serial, fields.access_code) = (true, true),
            Self::ThreeDPrinterOs => fields.login = true,
            Self::Simulated => fields.address = false,
            Self::FlashAir | Self::Mks | Self::Esp3d => {}
        }
        fields
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fields {
    pub address: bool,
    pub api_key: bool,
    /// User name and password instead of a key.
    pub user_password: bool,
    pub password: bool,
    pub access_code: bool,
    pub serial: bool,
    /// One of several printers behind the address; see [`Printer::devices`].
    pub device: bool,
    /// The key is obtained by a login flow in [`crate::login`].
    pub login: bool,
}

/// Everything about a connection that may be stored in plain text. Credentials are kept in a [`SecretStore`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrinterConfig {
    /// Stable and unique; also the key of the credentials.
    pub id: String,
    pub name: String,
    pub kind: HostKind,
    /// Host name, IP address or URL (Orca: `print_host`). A login in it belongs elsewhere: see [`Self::split_login`].
    pub address: String,
    pub user: String,
    /// Which printer behind the address (Orca: `printhost_port`).
    pub device: String,
    pub serial: String,
    /// Printer model as named by the presets, or the model code of a Bambu printer.
    pub model: String,
    /// The printer unpacks `.gcode.3mf` itself (Orca: `use_3mf`). Others get the plate's plain G-code.
    pub accepts_3mf: bool,
    pub trust: Trust,
}

impl Default for PrinterConfig {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: String::new(),
            kind: HostKind::OctoPrint,
            address: String::new(),
            user: String::new(),
            device: String::new(),
            serial: String::new(),
            model: String::new(),
            accepts_3mf: false,
            trust: Trust::default(),
        }
    }
}

impl PrinterConfig {
    /// Moves `user:password@` from the address to [`Self::user`] and `credentials`. To be called on what the user typed and
    /// on what earlier versions stored, before storing it: a config is plain text.
    pub fn split_login(&mut self, credentials: &mut Credentials) -> Result<()> {
        let Some((address, user, password)) = crate::net::split_login(&self.address) else { return Ok(()) };
        let clashes = !self.user.is_empty() && self.user != user
            || !credentials.password.is_empty() && credentials.password != password;
        if clashes {
            let text = "there is one login in the address and another in the fields; remove one of them";
            return Err(Error::InvalidConfig(text.into()));
        }
        (self.address, self.user, credentials.password) = (address, user, password);
        Ok(())
    }

    /// Whether the credentials cross the network so that others in it can read them. Say so where the user enters them.
    pub fn sends_credentials_in_clear(&self, credentials: &Credentials) -> bool {
        let Credentials { api_key, password, access_code } = credentials;
        let is_encrypted = crate::net::is_https(&self.address);
        match self.kind {
            HostKind::BambuLan | HostKind::Simulated => false,
            HostKind::FlashAir | HostKind::Mks | HostKind::Esp3d => false,
            // It has no other way, whatever the address says.
            HostKind::Flashforge => !access_code.is_empty() || !api_key.is_empty(),
            HostKind::ThreeDPrinterOs => {
                !api_key.is_empty() && self.address.trim().to_ascii_lowercase().starts_with("http://")
            }
            // Passwords only leave as hashes.
            HostKind::PrusaLink => !is_encrypted && !api_key.is_empty(),
            HostKind::UltiMaker => false,
            _ => !is_encrypted && !(api_key.is_empty() && password.is_empty()),
        }
    }

    /// Printers behind a web server that asks for a login of its own get it with every request.
    fn with_login(&self, credentials: &Credentials) -> Self {
        let is_own = matches!(
            self.kind,
            HostKind::PrusaLink
                | HostKind::UltiMaker
                | HostKind::ThreeDPrinterOs
                | HostKind::Flashforge
                | HostKind::BambuLan
                | HostKind::Simulated
        );
        let mut config = self.clone();
        if !is_own
            && !self.user.is_empty()
            && !credentials.password.is_empty()
            && crate::net::split_login(&self.address).is_none()
        {
            config.address = crate::net::with_login(&self.address, &self.user, &credentials.password);
        }
        config
    }
}

/// What a connection can do. The interface shows only what is set here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Capabilities {
    pub print_after_upload: bool,
    pub simulate_after_upload: bool,
    pub queue_after_upload: bool,
    /// [`Printer::start`] works on files that are already there.
    pub start_stored: bool,
    pub storages: bool,
    pub groups: bool,
    pub devices: bool,
    pub filaments: bool,
    /// The print can choose which spool feeds which tool ([`PrintOptions::spools`]).
    pub assign_spools: bool,
    /// Accepts `.gcode.3mf`; otherwise only plain G-code.
    pub accepts_3mf: bool,
    pub status: bool,
    pub camera: bool,
    pub controls: Controls,
    pub print_options: PrintSwitches,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Controls {
    pub pause: bool,
    pub stop: bool,
    pub nozzle: bool,
    pub bed: bool,
    pub chamber: bool,
    pub fans: Vec<Fan>,
    pub light: bool,
    pub jog: bool,
    pub gcode: bool,
    pub speed: SpeedControl,
    pub change_filament: bool,
    pub edit_slots: bool,
    pub drying: bool,
    pub skip_objects: bool,
    /// Lets go of the axes, so that they can be moved by hand.
    pub motors_off: bool,
    /// The printer can measure its bed and its vibrations by itself, see [`Command::Calibrate`].
    pub calibrate: bool,
    pub restart_firmware: bool,
    pub emergency_stop: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SpeedControl {
    #[default]
    None,
    Percent,
    /// Only [`SpeedLevel`]s.
    Levels,
}

/// Which switches of [`PrintOptions`] have an effect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrintSwitches {
    pub level_bed: bool,
    pub calibrate_flow: bool,
    pub calibrate_vibration: bool,
    pub inspect_first_layer: bool,
    pub timelapse: bool,
    pub self_test: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AfterUpload {
    #[default]
    Nothing,
    Print,
    Simulate,
    Queue,
}

#[derive(Debug, Clone, Default)]
pub struct UploadJob {
    /// The sliced file on this computer.
    pub file: PathBuf,
    /// Name on the printer, optionally with folders separated by `/`.
    pub remote_name: String,
    pub after: AfterUpload,
    /// From [`Printer::storages`]; empty for the default.
    pub storage: String,
    /// From [`Printer::groups`].
    pub group: String,
    /// Plate to print, from 0, when the file holds several.
    pub plate: Option<u32>,
    pub options: PrintOptions,
}

impl UploadJob {
    pub(crate) fn file_name(&self) -> &str {
        self.remote_name.rsplit('/').next().unwrap_or_default()
    }

    pub(crate) fn folder(&self) -> &str {
        self.remote_name.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    /// Names end up in headers, URLs and shell-like G-code, so they are checked once for every host.
    pub(crate) fn validate(&self) -> Result<()> {
        let invalid = |reason: &str| Err(Error::InvalidConfig(format!("the name on the printer {reason}")));
        if self.file_name().is_empty() {
            return invalid("is empty");
        }
        if self.remote_name.chars().any(char::is_control) {
            return invalid("contains control characters");
        }
        if self.remote_name.split('/').any(|part| part == "..") {
            return invalid("leaves the upload folder");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrintOptions {
    pub level_bed: bool,
    pub calibrate_flow: bool,
    pub calibrate_vibration: bool,
    pub inspect_first_layer: bool,
    pub timelapse: bool,
    pub self_test: bool,
    /// Bed surface in the reference's spelling (`Textured PEI Plate`); empty for the printer's default.
    pub bed_type: String,
    /// Which spool feeds which tool of the G-code. Empty prints from the external spool.
    pub spools: Vec<SpoolChoice>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpoolChoice {
    /// Filament number in the G-code, from 0.
    pub tool: u8,
    pub slot: SlotId,
    pub material: String,
    pub color: [u8; 4],
    /// What the chosen spool holds, for printers that check it.
    pub slot_material: String,
    pub slot_color: [u8; 4],
    /// The printer's identifier of the spool's filament, from [`crate::FilamentSlot::preset_id`].
    pub slot_preset_id: String,
}

/// Where a file ended up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uploaded {
    pub path: String,
    /// The printer started or queued the print by itself.
    pub started: bool,
    /// Something the user should read, in the words of the service.
    pub message: Option<String>,
    /// A web page that continues the job, for services that need one.
    pub open_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    pub model: String,
    pub firmware: String,
    pub serial: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storage {
    /// Pass this as [`UploadJob::storage`].
    pub path: String,
    pub name: String,
    pub free_bytes: Option<u64>,
}

/// One of several printers behind an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Store this as [`PrinterConfig::device`].
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Pause,
    Resume,
    Stop,
    Nozzle {
        extruder: u8,
        celsius: u16,
    },
    Bed {
        celsius: u16,
    },
    Chamber {
        celsius: u16,
    },
    Fan {
        fan: Fan,
        percent: u8,
    },
    ChamberLight(bool),
    /// All axes.
    Home,
    Jog {
        axis: Axis,
        mm: f32,
        mm_per_min: u32,
    },
    Extrude {
        extruder: u8,
        mm: f32,
        mm_per_min: u32,
    },
    SpeedPercent(u16),
    SpeedLevel(SpeedLevel),
    /// One or more lines, run as they are.
    Gcode(String),
    LoadFilament {
        slot: SlotId,
        celsius: u16,
    },
    UnloadFilament,
    /// Continue after the user dealt with a filament problem.
    RetryFilament,
    EditSlot {
        slot: SlotId,
        filament: SlotFilament,
    },
    /// Read the tag of the spool again.
    ReadSlot(SlotId),
    StartDrying {
        unit: u8,
        celsius: u16,
        hours: u8,
        rotate: bool,
    },
    StopDrying {
        unit: u8,
    },
    SkipObjects(Vec<u32>),
    DismissError,
    MotorsOff,
    /// Runs the printer's own calibrations. Takes minutes, during which it counts as printing.
    Calibrate {
        bed: bool,
        vibration: bool,
    },
    /// Needed after an emergency stop, and after changes of its configuration.
    RestartFirmware,
    /// Cuts motors and heaters off at once. Nothing works after it before the firmware is restarted.
    EmergencyStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub(crate) fn letter(self) -> char {
        match self {
            Self::X => 'X',
            Self::Y => 'Y',
            Self::Z => 'Z',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedLevel {
    Silent,
    Standard,
    Sport,
    Ludicrous,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlotFilament {
    pub material: String,
    pub color: [u8; 4],
    pub preset_id: String,
    pub setting_id: String,
    pub nozzle_range: (u16, u16),
}

/// A connection to one printer.
///
/// Methods a host cannot provide return [`Error::Unsupported`]; [`Printer::capabilities`] says so in advance.
/// All methods may be called at the same time and are cancelled by dropping their future.
#[async_trait]
pub trait Printer: Send + Sync {
    fn kind(&self) -> HostKind;

    fn capabilities(&self) -> Capabilities;

    /// Checks address, credentials and that the device is what it is supposed to be.
    async fn test(&self) -> Result<DeviceInfo>;

    /// Sends a file and, if asked, starts the print. [`Error::NotStarted`] means the file did arrive.
    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded>;

    /// Prints a file that is already on the printer.
    async fn start(&self, _path: &str, _plate: Option<u32>, _options: &PrintOptions) -> Result<()> {
        Err(Error::Unsupported("starting a stored file"))
    }

    async fn storages(&self) -> Result<Vec<Storage>> {
        Err(Error::Unsupported("choosing a storage"))
    }

    async fn groups(&self) -> Result<Vec<String>> {
        Err(Error::Unsupported("choosing a group"))
    }

    /// The printers behind this address.
    async fn devices(&self) -> Result<Vec<Device>> {
        Err(Error::Unsupported("choosing a printer"))
    }

    async fn filaments(&self) -> Result<Vec<FilamentUnit>> {
        Err(Error::Unsupported("reading filament slots"))
    }

    /// Reports the status until the connection ends. Reconnecting is the job of [`crate::Monitor`].
    async fn stream_status(&self, _sink: &StatusSink) -> Result<()> {
        Err(Error::Unsupported("live status"))
    }

    /// Refuses with [`Error::NotNow`] what would do damage in the printer's present state; see [`Command::check`].
    async fn command(&self, _command: Command) -> Result<()> {
        Err(Error::Unsupported("remote control"))
    }

    /// Like [`Self::command`], but refuses with [`Error::OtherPrint`] unless this print is still running. For everything
    /// that was decided while looking at a certain print, above all stopping it and skipping its objects.
    async fn command_on(&self, _print: &PrintId, _command: Command) -> Result<()> {
        Err(Error::Unsupported("remote control"))
    }

    /// The installed nozzles, by extruder. A live status has them as well.
    async fn nozzles(&self) -> Result<Vec<Nozzle>> {
        Err(Error::Unsupported("reading the nozzle size"))
    }

    async fn camera(&self) -> Result<CameraStream> {
        Err(Error::Unsupported("the camera"))
    }
}

/// Creates the connection for a stored printer. Nothing is sent yet.
pub fn connect(config: &PrinterConfig, credentials: Credentials) -> Result<Arc<dyn Printer>> {
    use crate::{bambu, hosts, moonraker, simulated};
    let config = &config.with_login(&credentials);
    Ok(match config.kind {
        HostKind::PrusaLink
        | HostKind::PrusaConnect
        | HostKind::Sl1
        | HostKind::OctoPrint
        | HostKind::AstroBox => Arc::new(hosts::octoprint::OctoPrint::new(config, credentials)?),
        HostKind::Duet => Arc::new(hosts::duet::Duet::new(config, credentials)?),
        HostKind::FlashAir => Arc::new(hosts::flashair::FlashAir::new(config)?),
        HostKind::Repetier => Arc::new(hosts::repetier::Repetier::new(config, credentials)?),
        HostKind::Mks => Arc::new(hosts::mks::Mks::new(config)?),
        HostKind::Esp3d => Arc::new(hosts::esp3d::Esp3d::new(config)?),
        HostKind::CrealityPrint => Arc::new(hosts::creality::Creality::new(config, credentials)?),
        HostKind::Obico => Arc::new(hosts::obico::Obico::new(config, credentials)?),
        HostKind::Flashforge => Arc::new(hosts::flashforge::Flashforge::new(config, credentials)?),
        HostKind::ElegooLink => Arc::new(hosts::elegoo::Elegoo::new(config, credentials)?),
        HostKind::ThreeDPrinterOs => {
            Arc::new(hosts::threedprinteros::ThreeDPrinterOs::new(config, credentials)?)
        }
        HostKind::UltiMaker => Arc::new(hosts::ultimaker::UltiMaker::new(config, credentials)?),
        HostKind::Moonraker | HostKind::Qidi | HostKind::Snapmaker => {
            Arc::new(moonraker::Moonraker::new(config, credentials)?)
        }
        HostKind::BambuLan => Arc::new(bambu::Bambu::new(config, credentials)?),
        HostKind::Simulated => Arc::new(simulated::Simulated::new()),
    })
}

/// [`connect`] with the credentials taken from a store.
pub async fn open(config: &PrinterConfig, store: &dyn SecretStore) -> Result<Arc<dyn Printer>> {
    connect(config, Credentials::load(store, &config.id).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_do_not_stay_in_the_address() {
        let config = |address: &str| PrinterConfig { address: address.into(), ..PrinterConfig::default() };
        let (mut one, mut credentials) = (config("https://me:hunter2@p.lan/octo"), Credentials::default());
        one.split_login(&mut credentials).unwrap();
        assert_eq!((one.address.as_str(), one.user.as_str()), ("https://p.lan/octo", "me"));
        assert_eq!(credentials.password.expose(), "hunter2");
        assert!(!serde_json::to_string(&one).unwrap().contains("hunter2"));
        assert_eq!(one.with_login(&credentials).address, "https://me:hunter2@p.lan/octo");
        assert!(config("https://me:other@p.lan").split_login(&mut credentials).is_err());
    }

    #[test]
    fn unencrypted_credentials_are_known() {
        let key = Credentials { api_key: "key".into(), ..Credentials::default() };
        let is_clear = |kind, address: &str, credentials: &Credentials| {
            let config = PrinterConfig { kind, address: address.into(), ..PrinterConfig::default() };
            config.sends_credentials_in_clear(credentials)
        };
        assert!(is_clear(HostKind::OctoPrint, "p.lan", &key));
        assert!(!is_clear(HostKind::OctoPrint, "https://p.lan", &key));
        assert!(!is_clear(HostKind::OctoPrint, "p.lan", &Credentials::default()));
        let code = Credentials { access_code: "code".into(), ..Credentials::default() };
        assert!(
            is_clear(HostKind::Flashforge, "p.lan", &code) && !is_clear(HostKind::BambuLan, "p.lan", &code)
        );
        assert!(!is_clear(HostKind::ThreeDPrinterOs, "cloud.example", &key));
    }

    #[test]
    fn profiles_name_their_protocol() {
        assert_eq!(HostKind::from_profile("crealityprint").unwrap(), HostKind::CrealityPrint);
        assert_eq!(HostKind::from_profile("3dprinteros").unwrap(), HostKind::ThreeDPrinterOs);
        assert_eq!(HostKind::from_profile("qidi").unwrap(), HostKind::Qidi);
        assert_eq!(HostKind::from_profile("snapmaker").unwrap(), HostKind::Snapmaker);
        assert_eq!(HostKind::from_profile("bambu").unwrap(), HostKind::BambuLan);
        let error = HostKind::from_profile("simplyprint").unwrap_err();
        assert!(matches!(&error, Error::UnsupportedHost(name) if name == "SimplyPrint"));
        assert_eq!(error.to_string(), "rslicer does not support connections to SimplyPrint");
        assert!(matches!(HostKind::from_profile("new"), Err(Error::UnsupportedHost(_))));
    }
}
