//! Preferences and window layout, kept between sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rslicer_device::PrinterConfig;
use rslicer_formats::StepOptions;
use rslicer_presets::{Enabled, EnabledPrinter, Library, StoreError, back_up, write_atomically};
use rslicer_render::{FeaturePalette, Navigation, Ramp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::catalogue::Level;
use super::salvage::{Salvaged, salvage};

/// Of the file. Raise it when a field changes its meaning, and convert the old one in [`Prefs::load`]. New fields only
/// need a default, in nested entries too.
const VERSION: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

/// Follow the operating system, or decide here.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Motion {
    #[default]
    System,
    Full,
    Reduced,
}

/// A printer of the library in the user's list.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MyPrinter {
    /// Empty in files from before version 1; see [`Prefs::complete`].
    pub vendor: String,
    pub model: String,
    pub nozzle: String,
}

/// The presets last used with a printer.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LastUsed {
    pub process: String,
    /// Names and colours.
    pub filaments: Vec<(String, String)>,
    /// The kind of build plate, if not the usual one.
    pub plate: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// 0 for files that do not say.
    #[serde(default)]
    pub version: u32,
    pub theme: ThemeChoice,
    pub scale: f32,
    pub motion: Motion,
    pub scroll_zooms: bool,
    pub orthographic: bool,
    pub classic_features: bool,
    pub ramp: RampChoice,
    pub auto_slice: bool,
    pub step: StepDetail,
    pub level: Level,

    pub left_open: bool,
    pub right_open: bool,
    pub left_width: f32,
    pub right_width: f32,
    pub plates_height: f32,
    pub window: Option<Window>,

    /// Name of the printer preset in use. Empty until the user has chosen one.
    pub printer: String,
    pub printers: BTreeSet<MyPrinter>,
    /// Names of the filament presets to offer; all if there are none.
    pub filaments: BTreeSet<String>,
    /// The printers on the network. What they are secured with is in the system's store for passwords.
    pub connections: Vec<PrinterConfig>,
    /// Id of the one that was last sent something.
    pub send_to: String,
    /// The last print sent to each connection, by its id.
    pub sent: BTreeMap<String, Sent>,
    /// The number in the name of the last print that was sent, see [`Prefs::next_print`].
    pub prints: u32,
    /// By name of the printer preset.
    pub last_used: BTreeMap<String, LastUsed>,
    pub recent: Vec<PathBuf>,
    /// What new texts start with: what was last used.
    pub text: Option<rslicer_emboss::Preset>,
    pub text_styles: Vec<rslicer_emboss::Preset>,
    /// Fingerprints of commands in settings that the user has allowed to run.
    pub approved_scripts: BTreeSet<String>,
    /// Stand for the content of project files that need no question about what they do to the printer, latest last: the user
    /// agreed to it, or saved it.
    pub known_files: Vec<String>,
    /// Command id to keys, where they differ from the defaults.
    pub shortcuts: BTreeMap<String, String>,
    /// Fields of other versions, which get them back.
    #[serde(flatten)]
    pub others: BTreeMap<String, Value>,
}

/// What can be skipped in a print that was sent, which printers do not tell.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    /// What the printer calls this print. The same file can be printed again, or another one of that name.
    pub print: String,
    /// Of the file on the printer.
    pub name: String,
    /// Left, front, right and back edge of the plate in mm.
    pub bed: [f32; 4],
    pub objects: Vec<SentObject>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SentObject {
    /// In the G-code.
    pub number: u32,
    pub name: String,
    /// Convex, on the plate, in mm.
    pub outline: Vec<[f32; 2]>,
}

impl Sent {
    /// Whether a printer means this file. Some leave out the extension.
    pub fn is_of(&self, job: &str) -> bool {
        fn stem(name: &str) -> &str {
            let name = name.rsplit('/').next().unwrap_or(name);
            let name = name.strip_suffix(".3mf").unwrap_or(name);
            name.strip_suffix(".gcode").unwrap_or(name)
        }
        !self.name.is_empty() && stem(&self.name) == stem(job)
    }
}

/// What [`Prefs::load`] found.
#[derive(Debug, Default)]
pub struct Loaded {
    pub prefs: Prefs,
    pub damage: Option<Damage>,
}

/// A preferences file that could not be read completely.
#[derive(Debug)]
pub struct Damage {
    /// The fields that lost something.
    pub lost: Vec<String>,
    /// The file as it was, or why there is no copy. Without one the file must not be written.
    pub backup: Result<PathBuf, StoreError>,
}

/// How to turn STEP files into triangles.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StepDetail {
    /// How far triangles may be from the exact shape, in mm.
    pub deviation: f64,
    /// How much neighbouring triangles may turn, in degrees.
    pub angle: f64,
    /// Whether each solid becomes a part, instead of each product.
    pub split: bool,
}

impl StepDetail {
    pub const DEVIATIONS: (f64, f64) = (0.001, 0.1);
    pub const ANGLES: (f64, f64) = (1.0, 57.0);

    /// Within what is allowed, also if the file with the preferences was edited.
    pub fn options(&self) -> StepOptions {
        let within = |value: f64, (min, max): (f64, f64), usual: f64| {
            if value.is_finite() { value.clamp(min, max) } else { usual }
        };
        let usual = StepOptions::default();
        StepOptions {
            deflection: within(self.deviation, Self::DEVIATIONS, usual.deflection),
            angle: within(self.angle, Self::ANGLES, usual.angle.to_degrees()).to_radians(),
            split: self.split,
        }
    }
}

impl Default for StepDetail {
    fn default() -> Self {
        let StepOptions { deflection, angle, split } = StepOptions::default();
        Self { deviation: deflection, angle: (angle.to_degrees() * 10.0).round() / 10.0, split }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum RampChoice {
    #[default]
    Viridis,
    Cividis,
    Classic,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub position: Option<[f32; 2]>,
    pub size: [f32; 2],
    pub maximized: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self { position: None, size: [1360.0, 860.0], maximized: false }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: ThemeChoice::System,
            scale: 1.0,
            motion: Motion::System,
            scroll_zooms: false,
            orthographic: false,
            classic_features: false,
            ramp: RampChoice::Viridis,
            auto_slice: false,
            step: StepDetail::default(),
            level: Level::Essentials,
            left_open: true,
            right_open: true,
            left_width: 252.0,
            right_width: 344.0,
            plates_height: 148.0,
            window: None,
            printer: String::new(),
            printers: BTreeSet::new(),
            filaments: BTreeSet::new(),
            connections: Vec::new(),
            send_to: String::new(),
            sent: BTreeMap::new(),
            prints: 0,
            last_used: BTreeMap::new(),
            recent: Vec::new(),
            text: None,
            text_styles: Vec::new(),
            approved_scripts: BTreeSet::new(),
            known_files: Vec::new(),
            shortcuts: BTreeMap::new(),
            others: BTreeMap::new(),
        }
    }
}

pub const SCALES: std::ops::RangeInclusive<f32> = 0.8..=2.0;
const RECENT: usize = 10;
const KNOWN: usize = 1000;
const MOST_PRINTS: u32 = 99;

impl Prefs {
    /// Reads preferences. Nothing about the file can keep the app from starting: what cannot be read is as in the
    /// defaults. Such a file is copied before the readable part takes its place.
    pub fn load(path: &Path) -> Loaded {
        let text = match std::fs::read(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::default(),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "cannot read the preferences");
                let damage = Damage { lost: vec!["everything".into()], backup: back_up(path, "json.bak") };
                return Loaded { prefs: Self::default(), damage: Some(damage) };
            }
        };
        let Salvaged { value: mut prefs, mut lost } = salvage::<Self>(&String::from_utf8_lossy(&text));
        prefs.version = prefs.version.max(VERSION);
        prefs.scale = prefs.scale.clamp(*SCALES.start(), *SCALES.end());
        let count = prefs.printers.len();
        prefs.printers.retain(|printer| !printer.model.is_empty() && !printer.nozzle.is_empty());
        let printers = "printers".to_owned();
        if prefs.printers.len() < count && !lost.contains(&printers) {
            lost.push(printers);
        }
        if lost.is_empty() {
            return Loaded { prefs, damage: None };
        }
        tracing::warn!(?lost, path = %path.display(), "could not read all preferences");
        let backup = back_up(path, "json.bak");
        if backup.is_ok()
            && let Err(error) = prefs.save(path)
        {
            tracing::warn!(%error, "could not save the readable part of the preferences");
        }
        Loaded { prefs, damage: Some(Damage { lost, backup }) }
    }

    pub fn save(&self, path: &Path) -> Result<(), StoreError> {
        let text = serde_json::to_vec_pretty(self).map_err(std::io::Error::from);
        write_atomically(path, &text.map_err(|source| StoreError::Io { path: path.to_owned(), source })?)
    }

    /// Fills in what files of older versions did not say: the vendors of printers, and which printer is in use.
    pub fn complete(&mut self, library: &Library) {
        if self.printers.iter().any(|printer| printer.vendor.is_empty()) {
            let vendor = |model: &str| {
                let has = |vendor: &rslicer_presets::Vendor| vendor.models().any(|m| m.name() == model);
                library.vendors().find(has).map(|vendor| vendor.id().to_owned())
            };
            let complete = |mut printer: MyPrinter| {
                if printer.vendor.is_empty() {
                    printer.vendor = vendor(&printer.model).unwrap_or_default();
                }
                printer
            };
            self.printers = std::mem::take(&mut self.printers).into_iter().map(complete).collect();
        }
        if self.printer.is_empty() {
            let preset = |mine: &MyPrinter| {
                let models = library.find_vendor(&mine.vendor)?.models();
                let model = models.into_iter().find(|model| model.name() == mine.model)?;
                let preset = model.printers().find(|preset| preset.variant() == mine.nozzle)?;
                Some(preset.name().to_owned())
            };
            self.printer = self.printers.iter().find_map(preset).unwrap_or_default();
        }
    }

    /// What the preset catalog offers.
    pub fn enabled(&self) -> Enabled {
        let printer = |p: &MyPrinter| EnabledPrinter {
            vendor: p.vendor.clone(),
            model: p.model.clone(),
            nozzle: p.nozzle.clone(),
        };
        Enabled { printers: self.printers.iter().map(printer).collect(), filaments: self.filaments.clone() }
    }

    /// The other way round, after the catalog enabled something.
    pub fn set_enabled(&mut self, enabled: &Enabled) {
        let printer = |p: &EnabledPrinter| MyPrinter {
            vendor: p.vendor.clone(),
            model: p.model.clone(),
            nozzle: p.nozzle.clone(),
        };
        self.printers = enabled.printers.iter().map(printer).collect();
        self.filaments = enabled.filaments.clone();
    }

    /// A number that tells a print from those before it. It starts over at some point, so that the files of one project do not
    /// fill up the memory card.
    pub fn next_print(&mut self) -> u32 {
        self.prints = self.prints % MOST_PRINTS + 1;
        self.prints
    }

    pub fn add_known_file(&mut self, digest: &str) {
        self.known_files.retain(|known| known != digest);
        self.known_files.push(digest.into());
        let excess = self.known_files.len().saturating_sub(KNOWN);
        self.known_files.drain(..excess);
    }

    pub fn add_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(RECENT);
    }

    pub fn feature_palette(&self) -> FeaturePalette {
        if self.classic_features { FeaturePalette::Classic } else { FeaturePalette::ColorBlindSafe }
    }

    pub fn ramp(&self) -> Ramp {
        match self.ramp {
            RampChoice::Viridis => Ramp::Viridis,
            RampChoice::Cividis => Ramp::Cividis,
            RampChoice::Classic => Ramp::Classic,
        }
    }

    pub fn navigation(&self) -> Navigation {
        if self.scroll_zooms { Navigation::ScrollZooms } else { Navigation::ScrollPans }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive_a_round_trip() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep").join("preferences.json");
        assert_eq!(Prefs::load(&path).prefs, Prefs::default());
        assert!(!path.exists(), "reading writes nothing");
        let mut prefs = Prefs { scale: 1.25, auto_slice: true, ..Prefs::default() };
        prefs.add_recent(Path::new("/a.stl"));
        prefs.printers.insert(MyPrinter { vendor: "V".into(), model: "M".into(), nozzle: "0.4".into() });
        prefs.window = Some(Window::default());
        prefs.save(&path).unwrap();
        let loaded = Prefs::load(&path);
        assert!(loaded.damage.is_none());
        assert_eq!(loaded.prefs, prefs);
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"version\": 1"));
        assert_eq!(files(&folder), 1);
    }

    fn files(folder: &tempfile::TempDir) -> usize {
        std::fs::read_dir(folder.path().join("deep")).unwrap().count()
    }

    /// As the version of 23 December 2026 wrote it, when printers had no vendor.
    const OLD: &str = r#"{
        "theme": "Dark", "scale": 1.25, "scroll_zooms": true, "left_width": 260.0,
        "window": {"position": [10.0, 20.0], "size": [1400.0, 900.0], "maximized": false},
        "printers": [
            {"model": "Bambu Lab P1S", "nozzle": "0.4"},
            {"model": "Voron 2.4 350", "nozzle": "0.6"}
        ],
        "quality": "0.20mm Standard", "filament": "Generic PLA", "qualities": [], "filaments": [],
        "recent": ["/a.stl"], "shortcuts": {"arrange": "B"}
    }"#;

    #[test]
    fn files_of_older_versions_keep_their_printers() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("preferences.json");
        std::fs::write(&path, OLD).unwrap();
        let Loaded { mut prefs, damage } = Prefs::load(&path);
        assert!(damage.is_none(), "{damage:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD, "reading writes nothing");
        prefs.complete(Library::embedded());
        let printer = |vendor: &str, model: &str, nozzle: &str| MyPrinter {
            vendor: vendor.into(),
            model: model.into(),
            nozzle: nozzle.into(),
        };
        let expected = [printer("BBL", "Bambu Lab P1S", "0.4"), printer("Voron", "Voron 2.4 350", "0.6")];
        assert_eq!(prefs.printers, BTreeSet::from(expected));
        assert_eq!(prefs.printer, "Bambu Lab P1S 0.4 nozzle");
        assert_eq!((prefs.theme, prefs.scale), (ThemeChoice::Dark, 1.25));
        assert_eq!(prefs.shortcuts["arrange"], "B");
        // What this version has no use for stays in the file.
        prefs.save(&path).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("0.20mm Standard"));
    }

    #[test]
    fn damaged_files_are_kept_and_read_as_far_as_possible() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep").join("preferences.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (text, printers, lost) in [
            (r#"{"theme": "Sepia", "printers": [{"model": "A", "nozzle": "0.4"}, 3]}"#, 1, 2),
            (r#"{"printers": [{"model": "A", "nozzle": "0.4"}, {"nozzle": "0.4"}], "scale": 1}"#, 1, 1),
            (
                r#"{"printers": [{"model": "A", "nozzle": "0.4"}, {"model": "B", "nozzle": "0.4"}, {"mod"#,
                2,
                2,
            ),
            ("", 0, 1),
        ] {
            _ = std::fs::remove_dir_all(path.parent().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            let loaded = Prefs::load(&path);
            assert_eq!(loaded.prefs.printers.len(), printers, "{text}");
            let damage = loaded.damage.expect("something is wrong with the file");
            assert_eq!(damage.lost.len(), lost, "{text}: {:?}", damage.lost);
            assert_eq!(std::fs::read_to_string(damage.backup.unwrap()).unwrap(), text);
            // The next start finds a file without damage and makes no more copies.
            let again = Prefs::load(&path);
            assert!(again.damage.is_none(), "{:?}", again.damage);
            assert_eq!(again.prefs, loaded.prefs);
            assert_eq!(files(&folder), 2);
        }
    }

    #[test]
    fn newer_versions_get_their_fields_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("preferences.json");
        std::fs::write(&path, r#"{"version": 7, "scale": 9.0, "from_the_future": [1]}"#).unwrap();
        let Loaded { prefs, damage } = Prefs::load(&path);
        assert!(damage.is_none());
        assert_eq!(prefs.scale, 2.0);
        prefs.save(&path).unwrap();
        let text: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((&text["version"], &text["from_the_future"][0]), (&Value::from(7), &Value::from(1)));
    }

    #[test]
    fn recent_files_are_unique_and_bounded() {
        let mut prefs = Prefs::default();
        for i in 0..20 {
            prefs.add_recent(Path::new(&format!("/{}.stl", i % 12)));
        }
        assert_eq!(prefs.recent.len(), RECENT);
        assert_eq!(prefs.recent[0], Path::new("/7.stl"));
    }
}
