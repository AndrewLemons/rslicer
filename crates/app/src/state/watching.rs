//! What Printers shows of a printer: the print as it grows, what its camera sees, or its empty plate. Never something that
//! nobody knows: a print of others has no lines here, and a layer that the printer does not tell is not guessed.

use std::sync::{Arc, Weak};

use rslicer_device::{Link, PrinterStatus};
use rslicer_model::BuildVolume;
use rslicer_presets::PresetKey;
use rslicer_render::Toolpath;

use super::printer::{self, Mood};
use super::workspace::{PrinterEntry, Workspace};
use crate::printers::Printers;

/// The lines of a print that was sent, on their plate. They are kept while it is printed, whatever becomes of the project;
/// after that only for as long as the project has them, as they can take much memory.
#[derive(Clone)]
pub struct PrintLines {
    lines: Weak<Toolpath>,
    kept: Option<Arc<Toolpath>>,
    volume: Arc<BuildVolume>,
    /// Of the filaments, by their slots.
    colors: Arc<Vec<[u8; 3]>>,
}

impl PrintLines {
    pub fn new(lines: &Arc<Toolpath>, volume: &BuildVolume, colors: Vec<[u8; 3]>) -> Self {
        Self {
            lines: Arc::downgrade(lines),
            kept: Some(lines.clone()),
            volume: Arc::new(volume.clone()),
            colors: Arc::new(colors),
        }
    }

    pub fn let_go(&mut self) {
        self.kept = None;
    }

    /// `layers` of them are there.
    fn grown(&self, layers: impl FnOnce(usize) -> Option<usize>) -> Option<Growing> {
        let lines = self.lines.upgrade()?;
        let layers = layers(lines.layers().len())?;
        Some(Growing { lines, layers, volume: self.volume.clone(), colors: self.colors.clone() })
    }
}

/// A print as far as it has come.
#[derive(Clone)]
pub struct Growing {
    pub lines: Arc<Toolpath>,
    /// How many of them are there, with the one that is being printed.
    pub layers: usize,
    pub volume: Arc<BuildVolume>,
    pub colors: Arc<Vec<[u8; 3]>>,
}

/// The two ways to look at a print.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sight {
    #[default]
    Print,
    Camera,
}

impl Sight {
    pub const ALL: [Self; 2] = [Self::Print, Self::Camera];

    pub fn label(self) -> &'static str {
        match self {
            Self::Print => "Print",
            Self::Camera => "Camera",
        }
    }
}

/// What the stage of a printer shows.
#[derive(Clone)]
pub enum OnStage {
    Print(Growing),
    Camera,
    /// Nothing is being printed: its plate.
    Plate(Arc<BuildVolume>),
    /// There is no picture that would be true.
    Nothing,
}

impl OnStage {
    /// Whether it is drawn as a scene, like the plate of a project.
    pub fn is_scene(&self) -> bool {
        matches!(self, Self::Print(_) | Self::Plate(_))
    }
}

impl Workspace {
    /// The print that is running or was the last, as far as it has come.
    pub fn growing(&self, printers: &Printers, id: &str) -> Option<Growing> {
        let status = printers.status(id).filter(|status| status.link == Link::Online)?;
        let begun = printer::job(&status)?.begun?;
        printers.lines(id, &status.job.as_ref()?.name)?.grown(|count| begun.of(count))
    }

    /// What to show, and whether there is a choice. `is_off` is for a camera that the user switched off.
    pub fn on_stage(
        &mut self,
        printers: &Printers,
        entry: &PrinterEntry,
        wanted: Sight,
        is_off: bool,
    ) -> (OnStage, bool) {
        let id = entry.connection.as_deref();
        let growing = id.and_then(|id| self.growing(printers, id));
        let has_camera = id.is_some_and(|id| has_camera(printers, id));
        let is_choice = growing.is_some() && has_camera;
        let shown = match growing {
            Some(growing) if !has_camera || wanted == Sight::Print => OnStage::Print(growing),
            _ if has_camera && (is_choice || !is_off) => OnStage::Camera,
            // What is on the plate then is not known.
            _ if entry.job.is_some() || matches!(entry.mood, Mood::Finished | Mood::Stopped) => {
                OnStage::Nothing
            }
            _ => {
                let volume = entry.preset.as_ref().and_then(|preset| self.volume_of(preset));
                volume.map_or(OnStage::Nothing, OnStage::Plate)
            }
        };
        (shown, is_choice)
    }

    /// What a printer can print on.
    fn volume_of(&mut self, printer: &PresetKey) -> Option<Arc<BuildVolume>> {
        if self.setup()?.printer.preset == *printer {
            return Some(self.resolved.volume.clone()).filter(|volume| volume.size().min_element() > 0.0);
        }
        // It takes too long for every frame.
        let of = Arc::downgrade(&self.resolved);
        match &self.other_volume {
            Some((known, preset, volume)) if known.ptr_eq(&of) && preset == printer => volume.clone(),
            _ => {
                let volume = self.compose_volume(printer);
                self.other_volume = Some((of, printer.clone(), volume.clone()));
                volume
            }
        }
    }

    fn compose_volume(&self, printer: &PresetKey) -> Option<Arc<BuildVolume>> {
        let mut setup = self.setup()?.clone();
        setup.printer = printer.clone().into();
        // Its settings are for the other one.
        setup.project = Default::default();
        let volume = BuildVolume::of(&self.resolved.libraries.compose(&setup).ok()?.config);
        (volume.size().min_element() > 0.0).then(|| Arc::new(volume))
    }
}

/// Whether there is something to see through its camera now.
pub fn has_camera(printers: &Printers, id: &str) -> bool {
    let is_there = |status: Arc<PrinterStatus>| status.link == Link::Online;
    printers.status(id).is_some_and(is_there)
        && printers.printer(id).is_some_and(|printer| printer.capabilities().camera)
}
