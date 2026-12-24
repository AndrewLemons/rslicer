//! Preferences and window layout, kept between sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rslicer_presets::{Enabled, EnabledPrinter};
use rslicer_render::{FeaturePalette, Navigation, Ramp};
use serde::{Deserialize, Serialize};

use super::catalogue::Level;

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
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct MyPrinter {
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
    pub theme: ThemeChoice,
    pub scale: f32,
    pub motion: Motion,
    pub scroll_zooms: bool,
    pub orthographic: bool,
    pub classic_features: bool,
    pub ramp: RampChoice,
    pub auto_slice: bool,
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
    /// By name of the printer preset.
    pub last_used: BTreeMap<String, LastUsed>,
    pub recent: Vec<PathBuf>,
    /// Command id to keys, where they differ from the defaults.
    pub shortcuts: BTreeMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum RampChoice {
    #[default]
    Viridis,
    Cividis,
    Classic,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Window {
    pub position: Option<[f32; 2]>,
    pub size: [f32; 2],
    pub maximized: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            scale: 1.0,
            motion: Motion::System,
            scroll_zooms: false,
            orthographic: false,
            classic_features: false,
            ramp: RampChoice::Viridis,
            auto_slice: false,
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
            last_used: BTreeMap::new(),
            recent: Vec::new(),
            shortcuts: BTreeMap::new(),
        }
    }
}

pub const SCALES: std::ops::RangeInclusive<f32> = 0.8..=2.0;
const RECENT: usize = 10;

impl Prefs {
    /// Reads preferences. A missing or damaged file gives the defaults: it must never keep the app from starting.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read(path) else { return Self::default() };
        let mut prefs: Self = serde_json::from_slice(&text).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "preferences are damaged; using defaults");
            Self::default()
        });
        prefs.scale = prefs.scale.clamp(*SCALES.start(), *SCALES.end());
        prefs
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let partial = path.with_extension("partial");
        std::fs::write(&partial, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(partial, path)
    }

    /// Where preferences live on this system.
    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("org", "rslicer", "rslicer")
            .map(|dirs| dirs.config_dir().join("preferences.json"))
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
    fn preferences_survive_a_round_trip_and_damage() {
        let dir = std::env::temp_dir().join(format!("rslicer-prefs-{}", std::process::id()));
        let path = dir.join("deep").join("preferences.json");
        let mut prefs = Prefs { scale: 1.25, auto_slice: true, ..Prefs::default() };
        prefs.add_recent(Path::new("/a.stl"));
        prefs.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), prefs);
        std::fs::write(&path, r#"{"scale": 9.0, "unknown": 1}"#).unwrap();
        let loaded = Prefs::load(&path);
        assert_eq!(loaded, Prefs { scale: 2.0, ..Prefs::default() });
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        std::fs::remove_dir_all(&dir).unwrap();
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
