//! Preferences and window layout, kept between sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rslicer_device::PrinterConfig;
use rslicer_formats::StepOptions;
use rslicer_presets::{PresetKey, Reference};
use rslicer_render::{FeaturePalette, Ramp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::customizing::{Accent, Contrast, Density, Dock, Pins, SystemTaste};
use super::disk::{DiskError, back_up, write_atomically};
use super::guide::dials::Dial;
use super::navigation::Mouse;
use super::salvage::{Salvaged, salvage};
use super::settings_view::Tier;
use super::stage::Layout;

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

/// The presets last used with a printer.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LastUsed {
    /// Ids of presets, as [`parse_key`] reads them.
    pub process: String,
    /// Ids and colours.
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
    pub accent: Accent,
    pub contrast: Contrast,
    pub density: Density,
    pub scale: f32,
    pub motion: Motion,
    /// Panels let nothing of the plate through. The system can ask for it too.
    pub reduce_transparency: bool,
    pub mouse: Mouse,
    pub pins: Pins,
    pub dock: Dock,
    /// What goes with an amount of money, such as "$" or "kr".
    pub currency: String,
    pub orthographic: bool,
    pub classic_features: bool,
    pub ramp: RampChoice,
    pub auto_slice: bool,
    pub step: StepDetail,
    pub tier: Tier,
    /// Sections of the settings that are closed, by name.
    pub folded: BTreeSet<String>,
    /// Dials that show the settings behind them.
    pub open_dials: BTreeSet<Dial>,

    pub layout: Layout,
    /// How often the focus mode was entered, up to where nobody needs a hint any more.
    pub focus_hints: u32,
    pub window: Option<Window>,

    /// Id of the printer in use: one of the user's, or a model. Empty until the user has chosen one.
    pub printer: String,
    /// The printers on the network. What they are secured with is in the system's store for passwords.
    pub connections: Vec<PrinterConfig>,
    /// Id of the one that was last sent something.
    pub send_to: String,
    /// The last print sent to each connection, by its id.
    pub sent: BTreeMap<String, Sent>,
    /// The number in the name of the last print that was sent, see [`Prefs::next_print`].
    pub prints: u32,
    /// By id of the printer.
    pub last_used: BTreeMap<String, LastUsed>,
    pub recent: Vec<PathBuf>,
    /// What new texts start with: what was last used.
    pub text: Option<rslicer_emboss::Preset>,
    pub text_styles: Vec<rslicer_emboss::Preset>,
    /// The user was asked whether to take over the presets of an earlier version.
    pub asked_about_old_presets: bool,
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
    pub backup: Result<PathBuf, DiskError>,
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
        Self { position: None, size: [1440.0, 900.0], maximized: false }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: ThemeChoice::System,
            accent: Accent::default(),
            contrast: Contrast::default(),
            density: Density::default(),
            scale: 1.0,
            motion: Motion::System,
            reduce_transparency: false,
            mouse: Mouse::default(),
            pins: Pins::default(),
            dock: Dock::default(),
            currency: "$".into(),
            orthographic: false,
            classic_features: false,
            ramp: RampChoice::Viridis,
            auto_slice: false,
            step: StepDetail::default(),
            tier: Tier::default(),
            folded: BTreeSet::new(),
            open_dials: BTreeSet::new(),
            layout: Layout::default(),
            focus_hints: 0,
            window: None,
            printer: String::new(),
            connections: Vec::new(),
            send_to: String::new(),
            sent: BTreeMap::new(),
            prints: 0,
            last_used: BTreeMap::new(),
            recent: Vec::new(),
            text: None,
            text_styles: Vec::new(),
            asked_about_old_presets: false,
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
        let Salvaged { value: mut prefs, lost } = salvage::<Self>(&String::from_utf8_lossy(&text));
        prefs.version = prefs.version.max(VERSION);
        prefs.mend();
        prefs.forget_old();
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

    /// Brings what is out of range back into it.
    pub fn mend(&mut self) {
        self.scale = self.scale.clamp(*SCALES.start(), *SCALES.end());
        self.layout.mend();
    }

    pub fn save(&self, path: &Path) -> Result<(), DiskError> {
        let text = serde_json::to_vec_pretty(self).map_err(std::io::Error::from);
        write_atomically(path, &text.map_err(DiskError::at(path))?)
    }

    /// Versions before the libraries of presets kept names of presets here, which mean nothing any more.
    fn forget_old(&mut self) {
        if parse_key(&self.printer).is_none() {
            self.printer.clear();
        }
        self.last_used
            .retain(|printer, used| parse_key(printer).is_some() && parse_key(&used.process).is_some());
        let sizes = ["left_open", "right_open", "left_width", "right_width", "plates_height", "scroll_zooms"];
        for gone in ["printers", "filaments", "approved_scripts"].into_iter().chain(sizes) {
            self.others.remove(gone);
        }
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

    pub fn contrast(&self, system: &SystemTaste) -> Contrast {
        if system.increases_contrast { Contrast::Increased } else { self.contrast }
    }

    pub fn reduces_transparency(&self, system: &SystemTaste) -> bool {
        self.reduce_transparency || system.reduces_transparency
    }

    pub fn reduces_motion(&self, system: &SystemTaste) -> bool {
        match self.motion {
            Motion::System => system.reduces_motion,
            motion => motion == Motion::Reduced,
        }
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
}

/// Reads the id of a preset with that of its library: `rslicer:bambu/p1s`.
pub fn parse_key(text: &str) -> Option<PresetKey> {
    let Reference { library, id } = text.parse().ok()?;
    Some(PresetKey { library: library?, id })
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
        let mut prefs = Prefs { scale: 1.25, auto_slice: true, accent: Accent::Teal, ..Prefs::default() };
        prefs.mouse = Mouse::like(crate::state::navigation::Scheme::Blender);
        prefs.pins.toggle(crate::state::catalogue::catalogue().get("wall.loops").unwrap());
        prefs.dock.toggle(crate::state::customizing::DockItem::Paint);
        prefs.currency = "€".into();
        prefs.add_recent(Path::new("/a.stl"));
        prefs.printer = "my:workshop".into();
        let used = LastUsed { process: "rslicer:bambu/standard-0.20".into(), ..LastUsed::default() };
        prefs.last_used.insert(prefs.printer.clone(), used);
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

    /// As a version wrote it that had presets by name.
    const OLD: &str = r##"{
        "theme": "Dark", "scale": 1.25, "scroll_zooms": true, "left_width": 260.0,
        "window": {"position": [10.0, 20.0], "size": [1400.0, 900.0], "maximized": false},
        "printer": "Bambu Lab P1S 0.4 nozzle",
        "printers": [{"vendor": "BBL", "model": "Bambu Lab P1S", "nozzle": "0.4"}],
        "last_used": {"Bambu Lab P1S 0.4 nozzle": {
            "process": "0.20mm Standard @BBL X1C", "filaments": [["Bambu PLA Basic @BBL X1C", "#FFFFFF"]]
        }},
        "filaments": ["Generic PLA"], "approved_scripts": ["a"],
        "recent": ["/a.stl"], "shortcuts": {"arrange": "B"}
    }"##;

    #[test]
    fn names_of_presets_from_older_versions_are_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("preferences.json");
        std::fs::write(&path, OLD).unwrap();
        let Loaded { prefs, damage } = Prefs::load(&path);
        assert!(damage.is_none(), "{damage:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD, "reading writes nothing");
        assert!(prefs.printer.is_empty() && prefs.last_used.is_empty() && prefs.others.is_empty());
        assert_eq!((prefs.theme, prefs.scale), (ThemeChoice::Dark, 1.25));
        assert_eq!(prefs.shortcuts["arrange"], "B");
    }

    #[test]
    fn what_no_version_knows_keeps_nothing_from_loading() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("preferences.json");
        let text = r#"{"accent": "Beige", "mouse": {"scheme": "maya", "zooms_to_pointer": false}, "dock": ["cut", "gone"],
            "pins": ["Process/wall.loops", "Process/gone"], "layout": {"prepare": {"left": {"width": -4}}}}"#;
        std::fs::write(&path, text).unwrap();
        let Loaded { prefs, damage } = Prefs::load(&path);
        assert_eq!(damage.unwrap().lost, ["accent", "mouse"]);
        assert_eq!((prefs.accent, prefs.dock.items().count()), (Accent::Cobalt, 1));
        assert_eq!(prefs.pins.settings().count(), 1);
        assert_eq!(prefs.layout, Layout::default());
    }

    #[test]
    fn damaged_files_are_kept_and_read_as_far_as_possible() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep").join("preferences.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (text, recent, lost) in [
            (r#"{"theme": "Sepia", "recent": ["/a.stl", 3]}"#, 1, 2),
            (r#"{"recent": ["/a.stl", "/b.stl", "/c.s"#, 2, 1),
            ("", 0, 1),
        ] {
            _ = std::fs::remove_dir_all(path.parent().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            let loaded = Prefs::load(&path);
            assert_eq!(loaded.prefs.recent.len(), recent, "{text}");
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
