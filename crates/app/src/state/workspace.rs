//! The open project and everything that happens to it. Views read this and call [`Workspace::run`] or a method; they never
//! change the document themselves.

mod calibrating;
mod connections;
mod ears;
mod files;
mod heights;
mod inspection;
mod knife;
mod lettering;
mod matching;
mod objects;
mod own_settings;
mod painting;
mod presets;
pub(crate) mod risks;
mod scripts;
mod sending;
mod session;
mod shaping;
mod spreading;
mod updates;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use glam::{DAffine3, DMat3, DQuat, DVec2, DVec3, Vec2, Vec3};
use image::RgbaImage;

use rslicer_config::validate::Reason;
use rslicer_config::{DynamicConfig, Lookup, OptionId, keys, parse_thumbnails};
use rslicer_device::PrintId;
use rslicer_formats::threemf;
use rslicer_model::{
    BuildVolume, Document, History, Instance, InstanceId, Object, ObjectId, PartId, PlateGrid, PlateId,
    Shared, Thumbnails, Unit, edit,
};
use rslicer_presets::{Favorites, Kind, Library, LibraryId, PresetKey};
use rslicer_render::{Aabb, GizmoDrag, View};

use super::adding::Adding;
use super::calibrating::CalibrationView;
use super::catalog::{self, Catalog, Scope};
use super::command::{Command, Group, Shortcuts};
use super::connecting::ConnectionForm;
use super::hints::thousands;
use super::layers::Layers;
use super::library::{LibraryView, Mistake};
use super::measuring::Ruler;
use super::placing::Typing;
use super::preferences::{PreferencesPage, PreferencesView};
use super::prefs::Prefs;
use super::project;
use super::questions::Questions;
use super::recording::Recording;
use super::resolved::Resolved;
use super::result::{Basis as Made, Summary};
use super::section::Section;
use super::sending::Sending;
use super::settings_list::{self, Editor, Target};
use super::settings_view::{SettingsView, Tier};
use super::shelf::{Imported, Reading, Shelf, Task, Told};
use super::skipping::Skipping;
use super::stage::{InspectorPage, LibraryTab, Place, PrinterPage, Sheet, Side, Stage, Surface};
use super::tree::{Renamed, Tree};
use super::units::Clock;
use crate::engine::{
    self, Calibration, Engine, EngineError, Opened, Problem, Severity, Shape, SliceRequest, Sliced,
};
use crate::jobs::{JobKey, Jobs, Progress};
use files::{Arrival, Origin};
use session::Session;
use shaping::Shaped;

pub use super::prefs::{Sent, SentObject};
pub use calibrating::piece_text;
pub use connections::{
    Again, Crowd, FreePrinter, PrinterEntry, Transfer, TransferState, among, connection_kinds, is_known,
    transfers,
};
pub use ears::EarWork;
pub use files::{Details, Size};
pub use heights::{Ladder, Pull};
pub use inspection::{Inspected, Look};
pub use knife::{Joint, Keep, Knife};
pub use lettering::{Lettering, Motif, Recipe, Sketch};
pub use matching::{MOST_COLORS, Matching};
pub use objects::{Grab, HELPERS, angles, kind_label};
pub use own_settings::{OwnSetting, OwnSettings, Owner, short};
pub use painting::{Area, Brush, Easel, Medium, Sight, Tip, Touch, brush_band};
pub use presets::{Named, NozzleChange, Offered, plate_label, printer_detail};
pub use risks::in_words;
pub use risks::{Risk, RiskQuestion, Safe, is_risky};
pub use scripts::{ScriptAnswer, ScriptQuestion};
pub use sending::{Finished, Order, Parcel};
pub use session::Found;
pub use shaping::{Draft, Fusion, Thinning};
pub use spreading::Spread;
pub use updates::REPOSITORY;
use updates::{Release, report_page};

/// Plates stand in rows of this many, so adding one never moves the others.
const COLUMNS: usize = 3;
const AUTO_SLICE_DELAY: Duration = Duration::from_millis(600);

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Selection {
    pub copies: BTreeSet<InstanceId>,
    /// A part of the one selected object.
    pub part: Option<PartId>,
    /// A height range of that object, by position.
    pub range: Option<usize>,
    /// Nobody chose it: it was just added. The settings on show are still those of the whole print.
    pub is_new: bool,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }
}

/// What dragging in the viewport does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tool {
    #[default]
    Select,
    Move,
    Rotate,
    Scale,
    PlaceOnFace,
    /// Places everything on the plate, with a say in how.
    Arrange,
    /// Turns objects to their best side.
    Orient,
    Measure,
    Layers,
    Ears,
    Emboss,
    Cut,
    Combine,
    Simplify,
    Paint(Medium),
}

impl Tool {
    /// Does one thing when asked to, and is left by a cross. With the others every change is there at once, and one is done.
    pub fn is_one_shot(self) -> bool {
        matches!(
            self,
            Self::PlaceOnFace | Self::Arrange | Self::Orient | Self::Cut | Self::Combine | Self::Simplify
        )
    }
}

/// A message for the user.
#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
    pub action: Option<NoteAction>,
    pub moment: Moment,
}

/// A state of a project. No two of them are the same while the application runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Moment {
    project: u64,
    state: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteKind {
    Info,
    Success,
    Error,
}

#[derive(Clone, PartialEq, Debug)]
pub enum NoteAction {
    /// Take back what the message is about.
    Undo,
    Reveal(PathBuf),
    /// Drop the changes that were carried over to this preset.
    DiscardChanges(Scope, usize, PresetKey),
    /// Take the numbers in the meshes of these objects as another unit.
    Rescale(Vec<ObjectId>, Unit),
    Explain(Details),
    /// Go on with a printer of this model.
    UsePrinter(PresetKey),
    /// Look at this printer.
    Watch(String),
    /// Send a file to this printer again that did not arrive.
    SendAgain(String, rslicer_device::JobId),
    /// Import what is in this folder.
    TakeOver(PathBuf),
    /// Show this page.
    Browse(String),
}

impl NoteAction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Reveal(_) => "Show file",
            Self::DiscardChanges(..) => "Discard them",
            Self::Rescale(_, Unit::Inch) => "Use inches",
            Self::Rescale(_, Unit::Meter) => "Use meters",
            Self::Rescale(..) => "Use millimeters",
            Self::Explain(_) => "Details",
            Self::UsePrinter(_) => "Use its presets",
            Self::Watch(_) => "Watch",
            Self::SendAgain(..) => "Try again",
            Self::TakeOver(_) => "Take them over",
            Self::Browse(_) => "See what is new",
        }
    }
}

/// Something only the shell can do.
#[derive(Clone, PartialEq, Debug)]
pub enum Request {
    PickOpen,
    PickImport,
    PickProject,
    PickGcode,
    /// A file to print.
    PickPrint,
    PickDrawing,
    /// Begins a text where the user looks.
    Letter,
    /// The same with the drawing in this file.
    Draw(PathBuf),
    /// In the browser.
    OpenPage(String),
    Palette,
    FindSetting,
    Frame(Aabb),
    /// Goes closer to something that is worked on, unless it is well in sight already.
    Approach(Aabb),
    View(View),
    /// Looks at something from below, and with `None` as before again.
    Beneath(Option<Aabb>),
    Minimize,
    FullScreen,
    /// Nothing is lost by it any more.
    Quit,
}

/// What waits for an answer of the user, usually because of unsaved changes.
#[derive(Clone, PartialEq, Debug)]
pub enum Pending {
    New,
    /// The project that was read and waits to replace this one.
    Open,
    /// What was read is so large that it could bring the computer to a halt.
    Large {
        name: String,
        size: Size,
    },
    Quit,
    StopPrint {
        printer: String,
        name: String,
        job: String,
        print: Option<PrintId>,
    },
    /// An order that brings the nozzle down to the bed, where the last print may still be.
    ClearPlate {
        printer: String,
        order: rslicer_device::Command,
    },
    /// Sending what was printed last once more, although that may still be on the bed.
    PrintAgain {
        printer: String,
    },
    RemovePrinter {
        id: String,
        name: String,
    },
}

pub struct Outcome {
    pub fingerprint: u64,
    pub sliced: Arc<Sliced>,
    /// The state of the project that it is of.
    pub(super) basis: Made,
}

/// Draws plates for files.
pub trait Photographer: Send + Sync {
    /// Pictures of what is printed on a plate, without a background. Called on workers.
    fn shoot(&self, document: &Document, plate: PlateId, view: View, sizes: &[[u32; 2]]) -> Vec<RgbaImage>;
}

/// A G-code file on show. It takes the place of the project until it is closed.
struct Viewing {
    path: PathBuf,
    name: String,
    outcome: Outcome,
    volume: Option<Arc<BuildVolume>>,
    colors: Vec<[u8; 3]>,
    package: Option<engine::open::Sheaf>,
}

enum Done {
    Opened(Origin, Option<(PlateId, DVec2)>, Result<Opened, EngineError>),
    /// Another plate of this G-code file.
    Viewed(PathBuf, Result<engine::View, EngineError>),
    /// For this printer.
    Inspected([String; 3], Result<Inspected, EngineError>),
    Recolored(Result<engine::Coloring, EngineError>),
    /// A copy for after a crash, of this state.
    Kept(u64, Result<(), EngineError>),
    /// With a copy of the file that was there, if one was needed.
    Saved(PathBuf, Moment, Option<String>, Result<Option<PathBuf>, EngineError>),
    /// A plate as it was when the user asked for it.
    Exported(Finished, Result<PathBuf, EngineError>),
    Shaped(Shaped),
    Lettered(lettering::Lettered),
    Checked(PlateId, u64, Vec<Problem>),
    Sliced(PlateId, u64, Made, Result<Sliced, EngineError>),
    // These come with what they were computed from.
    Arranged(SliceRequest, Result<Vec<(InstanceId, DAffine3)>, EngineError>),
    Filled(SliceRequest, InstanceId, Result<Vec<DAffine3>, EngineError>),
    Oriented(SliceRequest, Result<Vec<(InstanceId, DQuat)>, EngineError>),
    Packed(Result<Parcel, EngineError>),
    /// With how many changes of the user's own presets there had been at the start.
    Libraries(u64, Result<Told, String>, Option<Box<Reading>>),
    /// In this version of the presets.
    Mistakes(u64, Vec<Mistake>),
    /// The newer version of the app, and whether the user asked for it.
    Newest(bool, Result<Option<Release>, String>),
    /// With what went wrong for the user.
    Marked(Box<Favorites>, Vec<String>),
}

/// What the presets of a project depend on: the version of the setup, the library that came with it, and those here.
type Basis = (Option<u64>, Option<*const Library>, u64);

pub struct Workspace {
    pub engine: Arc<Engine>,
    /// Absent until the graphics card is ready, and in tests without one.
    pub photographer: Option<Arc<dyn Photographer>>,
    /// The presets on this computer.
    pub shelf: Shelf,
    pub catalog: &'static Catalog,
    pub prefs: Prefs,
    pub shortcuts: Shortcuts,
    pub selection: Selection,
    pub tool: Tool,
    pub easel: Easel,
    /// Which place is on show, and what is open there.
    pub(super) stage: Stage,
    /// Nobody can see the window: it is in the Dock, or behind others.
    pub is_hidden: bool,
    pub clock: Clock,
    pub file: Option<PathBuf>,
    /// What the project is called for as long as there is no file.
    title: Option<String>,
    /// A project file that has more in it than was understood.
    partly_read: Option<PathBuf>,
    pub notes: Vec<Note>,
    pub requests: Vec<Request>,
    /// Which nozzle's values the settings show where they can differ, counted from zero.
    pub(super) nozzle: usize,
    pub settings: SettingsView,
    pub tree: Tree,
    pub preferences: PreferencesView,
    /// The printer that is being added.
    pub adding: Adding,
    /// What is on show in the library.
    pub library: LibraryView,
    /// What was chosen about test prints.
    pub calibrating: CalibrationView,
    /// The command that is getting new keys.
    pub(super) recording: Option<Recording>,
    /// What was last run from the palette, the latest first.
    pub(super) last_run: Vec<Command>,
    history: History<Document>,
    /// Changes of the user's presets, by the state of the project after them. Taking back the step takes them back.
    library_steps: HashMap<u64, Vec<rslicer_presets::Change>>,
    /// How many there were.
    own_changes: u64,
    /// Presets that were used, or marked as favorites or not, which has yet to be written down.
    marks: Vec<(Kind, PresetKey, Option<bool>)>,
    /// What is being done about libraries, and what comes after it.
    task: Option<Task>,
    tasks: VecDeque<Task>,
    /// How many there were when the project last changed.
    filaments_before: usize,
    /// Tells the open project from those that were open before.
    number: u64,
    pub(super) resolved: Arc<Resolved>,
    /// What another printer than that of the project can print on, for which presets and which printer.
    pub(super) other_volume: Option<(Weak<Resolved>, PresetKey, Option<Arc<BuildVolume>>)>,
    basis: Basis,
    offers: presets::Cached,
    plate: PlateId,
    jobs: Jobs<Done>,
    /// Ends when the last save does. They wait for each other, so that the latest one is what stays in the file.
    last_save: Option<Receiver<()>>,
    /// The version of each plate that is being sliced.
    slicing: HashMap<PlateId, u64>,
    results: HashMap<PlateId, Outcome>,
    /// The version last sliced without being asked. If that was stopped or failed, it is not started again.
    auto_sliced: Option<(PlateId, u64)>,
    /// Of the result that was last looked at.
    pub(super) summary: Option<(Arc<Sliced>, Arc<Summary>)>,
    problems: HashMap<PlateId, (u64, Vec<Problem>)>,
    /// Bounds of every copy on its plate, with what they were computed from.
    bounds: HashMap<InstanceId, (Arc<Object>, DAffine3, Aabb)>,
    fingerprints: (u64, HashMap<PlateId, u64>),
    changed_at: Instant,
    clipboard: Vec<(Arc<Object>, Vec<DAffine3>)>,
    pasted: u32,
    viewing: Option<Viewing>,
    /// What the file on show would do to the printer that it may be sent to.
    inspection: Option<inspection::Inspection>,
    /// What was read and is not taken in yet, one after the other.
    arrivals: VecDeque<Arrival>,
    /// The one that the user is being asked about.
    waiting: Option<Arrival>,
    /// The colors of what was just added are being given filaments.
    pub matching: Option<Matching>,
    pub session: Session,
    /// The object whose layer heights are being changed.
    pub ladder: Option<Ladder>,
    /// The object that is getting brim ears.
    pub ears: Option<EarWork>,
    /// The text or drawing being changed.
    pub lettering: Option<Lettering>,
    typefaces: lettering::Typefaces,
    /// What the cut tool is about to do.
    pub knife: Option<Knife>,
    /// How the last cut was made, while there is nothing to cut.
    last_knife: Option<Knife>,
    pub draft: Option<Draft>,
    /// The connection that is being set up or changed.
    pub connecting: Option<Box<ConnectionForm>>,
    /// What was chosen on the page that sends a print.
    pub(super) sending: Sending,
    /// Objects of a running print that are being given up.
    pub(super) skipping: Option<Skipping>,
    /// Files that wait to be sent.
    pub parcels: Vec<Parcel>,
    /// Files to be sent once more.
    pub(super) retries: Vec<rslicer_device::JobId>,
    /// The file that was opened to be printed.
    prints: Option<PathBuf>,
    pub(super) questions: Questions,
    pub(super) layers: Layers,
    pub(super) section: Option<Section>,
    shows_overhangs: bool,
    /// Scaling along one axis leaves the others alone.
    pub(super) scales_freely: bool,
    pub(super) typing: Option<Typing>,
    pub(super) ruler: Ruler,
    /// How plates are arranged and objects turned.
    spread: Spread,
    /// What to do with the selected objects, and which of them comes first.
    pub(super) fusion: Fusion,
    /// Commands that wait for the user's approval.
    pub script_question: Option<ScriptQuestion>,
    /// How many questions with a number there were.
    asked: u64,
    /// What the project that was just opened does to the printer.
    pub risk_question: Option<RiskQuestion>,
    caution: risks::Caution,
    /// What plates and objects have set for themselves, of a state of the project.
    own_settings: Option<((u64, u64, PlateId), Arc<OwnSettings>)>,
}

impl Workspace {
    /// `wake` asks for a redraw and may be called from any thread.
    pub fn new(shelf: Shelf, prefs: Prefs, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let document = presets::fresh(&shelf.libraries, &prefs);
        let mut workspace = Self {
            engine: Arc::default(),
            photographer: None,
            is_hidden: false,
            clock: Clock::default(),
            shelf,
            catalog: catalog::catalog(),
            shortcuts: Shortcuts::new(prefs.shortcuts.clone()),
            prefs,
            selection: Selection::default(),
            tool: Tool::default(),
            easel: Easel::default(),
            stage: Stage::default(),
            file: None,
            partly_read: None,
            title: None,
            notes: Vec::new(),
            requests: Vec::new(),
            nozzle: 0,
            settings: SettingsView::default(),
            tree: Tree::default(),
            preferences: PreferencesView::default(),
            adding: Adding::default(),
            library: LibraryView::default(),
            calibrating: CalibrationView::default(),
            recording: None,
            last_run: Vec::new(),
            resolved: Arc::new(Resolved::new(&Document::default(), &Default::default())),
            other_volume: None,
            basis: Basis::default(),
            offers: presets::Cached::default(),
            plate: document.plates[0].id,
            history: History::new(document),
            library_steps: HashMap::new(),
            own_changes: 0,
            marks: Vec::new(),
            task: None,
            tasks: VecDeque::new(),
            filaments_before: 0,
            number: 0,
            jobs: Jobs::new(wake),
            last_save: None,
            slicing: HashMap::new(),
            results: HashMap::new(),
            auto_sliced: None,
            summary: None,
            problems: HashMap::new(),
            bounds: HashMap::new(),
            fingerprints: (u64::MAX, HashMap::new()),
            changed_at: Instant::now(),
            clipboard: Vec::new(),
            pasted: 0,
            viewing: None,
            inspection: None,
            arrivals: VecDeque::new(),
            waiting: None,
            matching: None,
            session: Session::default(),
            knife: None,
            last_knife: None,
            ladder: None,
            ears: None,
            lettering: None,
            typefaces: Default::default(),
            draft: None,
            connecting: None,
            sending: Sending::default(),
            skipping: None,
            parcels: Vec::new(),
            retries: Vec::new(),
            prints: None,
            questions: Questions::default(),
            layers: Layers::default(),
            section: None,
            shows_overhangs: false,
            scales_freely: false,
            typing: None,
            ruler: Ruler::default(),
            spread: Spread::default(),
            fusion: Fusion::default(),
            script_question: None,
            asked: 0,
            risk_question: None,
            caution: Default::default(),
            own_settings: None,
        };
        workspace.refresh();
        if workspace.needs_printer() {
            workspace.show(Surface::Sheet(Sheet::FirstRun));
        }
        workspace
    }

    // ---- Reading ----

    pub fn document(&self) -> &Arc<Document> {
        self.history.present()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_labels().next()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_labels().next()
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified()
    }

    /// Whether something would be lost with the project.
    pub fn has_unsaved_work(&self) -> bool {
        self.is_modified() && !self.document().objects.is_empty()
    }

    /// Of what is on show.
    pub fn name(&self) -> String {
        match &self.viewing {
            Some(viewing) => viewing.name.clone(),
            None => self.project_name(),
        }
    }

    pub fn project_name(&self) -> String {
        match &self.file {
            Some(path) => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => self.title.clone().unwrap_or_else(|| "Untitled".into()),
        }
    }

    /// Identifies what the user has before them, for things that are decided now and done later.
    pub fn moment(&self) -> Moment {
        Moment { project: self.number, state: self.history.state() }
    }

    /// Whether the project of that moment is still open.
    pub fn is_open(&self, moment: Moment) -> bool {
        moment.project == self.number
    }

    /// A G-code file is on show instead of the project.
    pub fn is_viewing(&self) -> bool {
        self.viewing.is_some()
    }

    /// Returns from a G-code file to the project.
    pub fn close_view(&mut self) {
        if self.viewing.take().is_some() {
            self.forget_inspection();
            self.stage.go(Place::Prepare);
            self.requests.push(Request::Frame(self.filled_bounds(self.plate)));
        }
    }

    /// The colors of the filaments behind the toolpaths on show.
    pub fn filament_colors(&self) -> Vec<[u8; 3]> {
        match &self.viewing {
            Some(viewing) if !viewing.colors.is_empty() => viewing.colors.clone(),
            _ => (0..self.document().filament_count())
                .map(|slot| project::color(self.document(), slot))
                .collect(),
        }
    }

    pub fn plate(&self) -> PlateId {
        self.plate
    }

    pub fn set_plate(&mut self, id: PlateId) {
        if self.plate != id && self.document().plate(id).is_some() {
            self.plate = id;
            self.selection = Selection::default();
        }
    }

    pub fn volume(&self) -> &BuildVolume {
        self.viewing.as_ref().and_then(|v| v.volume.as_deref()).unwrap_or(&self.resolved.volume)
    }

    /// Every setting, from all presets together.
    pub fn config(&self) -> &Shared<DynamicConfig> {
        &self.resolved.config
    }

    /// Why the value of a setting cannot be used, if so.
    pub fn invalid(&self, id: OptionId) -> Option<&str> {
        self.resolved.invalid.get(&id).map(String::as_str)
    }

    /// The printable space, in the coordinates of a plate. Their origin is not always a corner.
    pub fn bed(&self) -> Aabb {
        let bounds = self.volume().bounds();
        Aabb::new(bounds.min.as_vec3(), bounds.max.as_vec3())
    }

    fn grid(&self) -> PlateGrid {
        PlateGrid { bed: self.volume().size(), columns: COLUMNS }
    }

    /// Where the origin of a plate is in the viewport's world.
    pub fn plate_origin(&self, plate: PlateId) -> Vec3 {
        let index = self.document().plates.index_of(plate).unwrap_or(0);
        self.grid().origin(index).as_vec3()
    }

    /// The plate under a point of the world, and the point on it.
    pub fn plate_under(&self, at: Vec2) -> Option<(PlateId, DVec2)> {
        let outline = self.volume().outline.bounds();
        self.document().plates.iter().find_map(|plate| {
            let on_it = at.as_dvec2() - self.plate_origin(plate.id).truncate().as_dvec2();
            outline.contains(on_it).then_some((plate.id, on_it))
        })
    }

    /// From an object to the viewport's world.
    pub fn placement(&self, copy: &Instance) -> DAffine3 {
        // Parked copies are placed relative to the first plate.
        let origin = copy.plate.map_or(Vec3::ZERO, |plate| self.plate_origin(plate));
        DAffine3::from_translation(origin.as_dvec3()) * copy.transform
    }

    /// Bounds of a copy in the viewport's world.
    pub fn world_bounds(&self, copy: &Instance) -> Aabb {
        let offset = copy.plate.map_or(Vec3::ZERO, |plate| self.plate_origin(plate));
        match self.bounds.get(&copy.id) {
            Some((_, _, b)) if !b.is_empty() => Aabb::new(b.min + offset, b.max + offset),
            _ => Aabb::EMPTY,
        }
    }

    pub fn selection_bounds(&self) -> Aabb {
        let document = self.document();
        if let Some((_, part, copy)) = self.selected_part() {
            return boxed(part.mesh.extent(&(self.placement(copy) * part.transform)));
        }
        self.selected().fold(Aabb::EMPTY, |b, id| match document.instance(id) {
            Some((_, copy)) => b.union(self.world_bounds(copy)),
            None => b,
        })
    }

    /// The selected part, with its object and the copy that shows where it is.
    pub fn selected_part(&self) -> Option<(&Arc<Object>, &Arc<rslicer_model::Part>, &Arc<Instance>)> {
        let (object, part) = self.document().part(self.selection.part?)?;
        let here = object.instances.iter().find(|c| c.plate == Some(self.plate));
        Some((object, part, here.or(object.instances.first())?))
    }

    pub fn plate_bounds(&self, plate: PlateId) -> Aabb {
        let (origin, bed) = (self.plate_origin(plate), self.bed());
        Aabb::new(origin + bed.min, origin + bed.max.with_z(bed.min.z))
    }

    /// The plate and everything on it.
    pub fn filled_bounds(&self, plate: PlateId) -> Aabb {
        let things = self.document().on_plate(plate).map(|(_, copy)| self.world_bounds(copy));
        things.fold(self.plate_bounds(plate), Aabb::union)
    }

    pub fn selected(&self) -> impl Iterator<Item = InstanceId> + '_ {
        self.selection.copies.iter().copied()
    }

    /// Objects with a selected copy, in document order.
    pub fn selected_objects(&self) -> Vec<ObjectId> {
        let chosen = |o: &&Arc<Object>| o.instances.iter().any(|c| self.selection.copies.contains(&c.id));
        self.document().objects.iter().filter(chosen).map(|o| o.id).collect()
    }

    /// Which nozzle's values the settings show, counted from zero.
    pub fn nozzle(&self) -> usize {
        self.nozzle
    }

    pub fn editor(&self) -> Editor<'_> {
        Editor {
            document: self.document(),
            presets: &self.resolved,
            tool: self.nozzle,
            catalog: self.catalog,
        }
    }

    /// A setting of a preset in use as a number, or 0.
    pub fn number(&self, scope: Scope, slot: usize, id: impl Into<OptionId>) -> f64 {
        let id = id.into();
        let target = match scope {
            Scope::Print => Target::Print,
            Scope::Filament => Target::Filament(slot),
            Scope::Printer => Target::Printer,
        };
        let editor = self.editor();
        let text = catalog::read(id.def(), editor.value(&target, id), editor.variant(&target));
        catalog::number(&text).unwrap_or(0.0)
    }

    pub fn result(&self, plate: PlateId) -> Option<&Outcome> {
        match &self.viewing {
            Some(viewing) => Some(&viewing.outcome),
            None => self.results.get(&plate),
        }
    }

    /// See [`Document::fingerprint`]; current as of the last [`Workspace::tick`] or edit.
    pub fn fingerprint(&self, plate: PlateId) -> u64 {
        self.fingerprints.1.get(&plate).copied().unwrap_or_default()
    }

    /// The document changed since the plate was sliced.
    pub fn is_stale(&self, plate: PlateId) -> bool {
        self.viewing.is_none()
            && self
                .results
                .get(&plate)
                .is_some_and(|r| Some(&r.fingerprint) != self.fingerprints.1.get(&plate))
    }

    pub fn is_sliced(&self, plate: PlateId) -> bool {
        self.result(plate).is_some() && !self.is_stale(plate)
    }

    pub fn is_slicing(&self, plate: PlateId) -> bool {
        self.jobs.get(JobKey::Slice(plate.0)).is_some()
    }

    pub fn has_printable(&self, plate: PlateId) -> bool {
        self.document().on_plate(plate).any(|(_, c)| c.printable)
    }

    /// Problems of a plate: live checks first, then what slicing found.
    pub fn problems(&self, plate: PlateId) -> impl Iterator<Item = &Problem> {
        let sliced = self.result(plate).filter(|_| !self.is_stale(plate));
        let sliced = sliced.map(|r| r.sliced.problems.as_slice()).unwrap_or_default();
        let found = self.problems.get(&plate).filter(|_| self.viewing.is_none());
        let found = found.map(|(_, p)| p.as_slice()).unwrap_or_default();
        // Slicing may confirm what a look at the models told before.
        let is_known = |p: &Problem| {
            p.setting.is_some() && found.iter().any(|f| (f.setting, f.object) == (p.setting, p.object))
        };
        found.iter().chain(sliced.iter().filter(move |p| !is_known(p)))
    }

    pub fn is_blocked(&self, plate: PlateId) -> bool {
        self.problems(plate).any(|p| p.severity == Severity::Error)
    }

    /// Whether the plate has problems that need not keep anyone from slicing it.
    fn can_pass(&self, plate: PlateId) -> bool {
        let mut errors = self.problems(plate).filter(|p| p.severity == Severity::Error).peekable();
        errors.peek().is_some()
            && errors.all(|p| p.is_passable)
            && self.has_printable(plate)
            && !self.is_sliced(plate)
            && !self.is_slicing(plate)
    }

    /// How far the slicing of a plate is.
    pub fn slicing_progress(&self, plate: PlateId) -> Option<Progress> {
        self.jobs.get(JobKey::Slice(plate.0)).map(|job| job.progress())
    }

    /// Jobs worth showing.
    pub fn activity(&self) -> impl Iterator<Item = &crate::jobs::Job> {
        let is_look = matches!(self.task, Some(Task::Look));
        self.jobs.running().iter().filter(move |job| match job.key {
            JobKey::Check
            | JobKey::Keep
            | JobKey::Letter
            | JobKey::Favorites
            | JobKey::Mistakes
            | JobKey::Updates => false,
            JobKey::Libraries => !is_look,
            _ => true,
        })
    }

    /// The latest job that has no other place to be seen, for the pill at the top. Slicing the plate on show is in the primary
    /// button.
    pub fn job_on_show(&self) -> Option<JobOnShow> {
        let is_in_button = |key: JobKey| !self.is_viewing() && key == JobKey::Slice(self.plate.0);
        let mut jobs: Vec<_> = self.activity().filter(|job| !is_in_button(job.key)).collect();
        let latest = jobs.pop()?;
        let text = match jobs.len() {
            0 => latest.label.clone(),
            more => format!("{} (and {more} more)", latest.label),
        };
        Some(JobOnShow { id: latest.id(), text, fraction: latest.progress().fraction })
    }

    pub fn stop_job(&mut self, id: u64) {
        self.jobs.stop(|job| job.id() == id);
    }

    /// Whether a file that the user asked for is being written.
    pub fn is_writing(&self) -> bool {
        self.jobs.get(JobKey::Write).is_some()
    }

    pub fn is_idle(&self) -> bool {
        self.jobs.running().is_empty()
    }

    pub(super) fn job(&self, plate: PlateId) -> SliceRequest {
        SliceRequest::new(self.document().clone(), plate, self.resolved.clone())
    }

    /// Whether everything on the plate stands where it did, so that what was computed for it can be used.
    fn is_as_before(&self, job: &SliceRequest) -> bool {
        let (old, new) = (job.document.on_plate(job.plate), self.document().on_plate(job.plate));
        let (old, new) = (old.collect::<Vec<_>>(), new.collect::<Vec<_>>());
        self.document().plate(job.plate).is_some_and(|plate| !plate.locked)
            && job.volume.bounds() == self.resolved.volume.bounds()
            && old.len() == new.len()
            && old.iter().zip(&new).all(|(old, new)| is_unmoved(*old, *new))
    }

    // ---- Time passing ----

    /// Collects finished jobs and starts the ones that changes call for. Returns when to call again even if nothing happens.
    pub fn tick(&mut self) -> Option<Duration> {
        while let Some(done) = self.jobs.take() {
            match done {
                Ok(done) => self.finish(done),
                Err(crashed) => self.fail(crashed.to_string()),
            }
        }
        self.refresh();
        self.sync_easel();
        self.sync_matching();
        self.sync_draft();
        self.sync_knife();
        self.sync_ruler();
        self.sync_typing();
        self.sync_ladder();
        self.sync_ears();
        if *self.stage.page() != InspectorPage::Send {
            self.end_sending();
        }
        if self.stage.place() != Place::Printers {
            self.skipping = None;
        }
        if self.stage.place() != Place::Printers || *self.stage.printer() != PrinterPage::Connection {
            self.connecting = None;
        }
        self.sync_lettering();
        let plate = self.plate;
        let fingerprint = self.fingerprints.1.get(&plate).copied().unwrap_or_default();
        let checked = self.problems.get(&plate).is_some_and(|(f, _)| *f == fingerprint);
        // A check in flight finishes first; its result asks for the next one if it is already outdated.
        if !checked && self.jobs.get(JobKey::Check).is_none() {
            let (engine, job) = (self.engine.clone(), self.job(plate));
            self.jobs.start(JobKey::Check, "Checking", move |_| {
                Done::Checked(plate, fingerprint, engine.check(&job))
            });
        }
        let wanted = self.prefs.auto_slice
            && checked
            && self.viewing.is_none()
            && !self.is_sliced(plate)
            && self.auto_sliced != Some((plate, fingerprint))
            && !self.is_slicing(plate);
        if wanted && self.has_printable(plate) && !self.is_blocked(plate) && !self.is_heavy(plate) {
            let waited = self.changed_at.elapsed();
            if waited < AUTO_SLICE_DELAY {
                self.keep();
                return Some(AUTO_SLICE_DELAY - waited);
            }
            self.auto_sliced = Some((plate, fingerprint));
            self.slice(plate);
        }
        self.keep()
    }

    /// Brings everything derived from the document up to date.
    fn refresh(&mut self) {
        let revision = self.history.revision();
        let document = &self.document().clone();
        let setup = document.setup.as_ref().map(Shared::version);
        let basis = (setup, document.library.as_ref().map(Arc::as_ptr), self.shelf.version());
        if self.fingerprints.0 == revision && self.basis == basis {
            return;
        }
        if document.plate(self.plate).is_none() {
            self.plate = document.plates[0].id;
        }
        if self.basis != basis {
            self.resolved = Arc::new(Resolved::after(Some(&self.resolved), document, &self.shelf.libraries));
            self.basis = basis;
        }
        let config = &self.resolved.config;
        let of_plates = document.plates.iter().map(|p| (p.id, document.fingerprint(config, p.id)));
        self.fingerprints = (revision, of_plates.collect());
        self.results.retain(|plate, _| document.plate(*plate).is_some());
        self.problems.retain(|plate, _| document.plate(*plate).is_some());
        self.changed_at = Instant::now();

        let mut old = std::mem::take(&mut self.bounds);
        for (object, copy) in document.instances() {
            let known = old
                .remove(&copy.id)
                .filter(|(o, transform, _)| Arc::ptr_eq(o, object) && *transform == copy.transform);
            let known = known
                .unwrap_or_else(|| (object.clone(), copy.transform, boxed(object.bounds(&copy.transform))));
            self.bounds.insert(copy.id, known);
        }
        self.selection.copies.retain(|id| document.instance(*id).is_some());
        self.selection.part = self.selection.part.filter(|id| document.part(*id).is_some());
        self.selection.range = self.selected_range().map(|(_, index)| index);
        let filaments = document.filament_count();
        let (brush, last) = (&mut self.easel.brush, u8::try_from(filaments).unwrap_or(u8::MAX));
        if brush.state(Medium::Color) > last {
            brush.load(Medium::Color, last);
        } else if filaments > 1 && self.filaments_before == 1 {
            // Painting with the first filament would seldom change a thing.
            brush.load(Medium::Color, 2);
        }
        self.filaments_before = filaments;
        if self.nozzle >= self.resolved.tool_count() {
            self.nozzle = 0;
        }
    }

    fn finish(&mut self, done: Done) {
        match done {
            Done::Opened(origin, at, Ok(opened)) => self.arrive(origin, at, opened),
            Done::Opened(Origin { recovered: Some(found), .. }, _, Err(error)) => {
                let text =
                    format!("Could not bring “{}” back, but the copy of it is kept. {error}", found.name);
                self.note(NoteKind::Error, text, Some(NoteAction::Reveal(found.slot.project())));
            }
            Done::Viewed(path, Ok(view)) => {
                // Unless it was closed or replaced in the meantime.
                if self.viewing.as_ref().is_some_and(|v| v.path == path) {
                    self.view(path, view);
                }
            }
            Done::Shaped(shaped) => self.shaped(shaped),
            Done::Lettered(lettered) => self.lettered(lettered),
            Done::Recolored(Ok(coloring)) => self.recolored(coloring),
            Done::Kept(state, result) => self.session.kept(state, result),
            Done::Saved(path, moment, digest, Ok(backup)) => {
                digest.iter().for_each(|digest| self.prefs.add_known_file(digest));
                // Otherwise the file belongs to a project that was closed in the meantime.
                let is_open = self.is_open(moment);
                if is_open {
                    self.history.mark_saved(moment.state);
                }
                self.prefs.add_recent(&path);
                let (mut text, mut action) = (format!("Saved {}", file_name(&path)), None);
                if let Some(backup) = backup {
                    if is_open {
                        self.partly_read = None;
                    }
                    text += &format!(". The old file is kept as {}", file_name(&backup));
                    action = Some(NoteAction::Reveal(backup));
                }
                self.note(NoteKind::Success, text, action);
                if is_open {
                    self.file = Some(path);
                }
            }
            Done::Exported(finished, Ok(path)) => {
                let mut text = format!("Exported {}", file_name(&path));
                if self.is_open(finished.moment) && !self.is_current(&finished) {
                    text += ", without what you changed since";
                }
                self.note(NoteKind::Success, text, Some(NoteAction::Reveal(path)));
            }
            Done::Checked(plate, fingerprint, problems) => {
                self.problems.insert(plate, (fingerprint, problems));
            }
            Done::Sliced(plate, fingerprint, basis, Ok(sliced)) => {
                self.results.insert(plate, Outcome { fingerprint, sliced: Arc::new(sliced), basis });
            }
            Done::Arranged(job, Ok(_)) | Done::Filled(job, _, Ok(_)) if !self.is_as_before(&job) => {
                let text = "The plate changed in the meantime, so everything stayed where it is. Try again.";
                self.note(NoteKind::Info, text, None);
            }
            Done::Arranged(job, Ok(places)) => self.arranged(job.plate, &places),
            Done::Filled(_, like, Ok(places)) => self.put_copies(like, places),
            Done::Oriented(job, Ok(turns)) => self.oriented(&job.document, turns),
            Done::Inspected(of, result) => self.inspected(of, result),
            Done::Packed(Ok(parcel)) => self.parcels.push(parcel),
            Done::Libraries(changes, result, reading) => {
                self.libraries_done(changes, result, reading.map(|reading| *reading));
            }
            Done::Mistakes(version, found) => self.library.mistakes = Some((version, found.into())),
            Done::Newest(asked, found) => self.found_newest(asked, found),
            Done::Marked(favorites, failures) => self.marked(*favorites, failures),
            Done::Opened(_, _, Err(e))
            | Done::Saved(_, _, _, Err(e))
            | Done::Exported(_, Err(e))
            | Done::Packed(Err(e))
            | Done::Sliced(.., Err(e))
            | Done::Arranged(_, Err(e))
            | Done::Filled(_, _, Err(e))
            | Done::Viewed(_, Err(e))
            | Done::Recolored(Err(e))
            | Done::Oriented(_, Err(e)) => match e.of_file() {
                _ if matches!(e, EngineError::Canceled(_)) => {}
                Some((what, path, reason)) => self.fail_with(what, path, reason),
                None => self.fail(e.to_string()),
            },
        }
    }

    pub fn note(&mut self, kind: NoteKind, text: impl Into<String>, action: Option<NoteAction>) {
        self.notes.push(Note { kind, text: text.into(), action, moment: self.moment() });
    }

    pub fn fail(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Error, sentence(text), None);
    }

    /// That something could not be done with a file: "Could not open “Bracket.3mf”". Where the file is and what went wrong
    /// takes more words than a message has, so that is behind *Details*.
    pub fn fail_with(&mut self, what: &str, file: &Path, reason: impl Into<String>) {
        let sections = vec![
            ("What went wrong".to_owned(), vec![sentence(reason)]),
            ("File".into(), vec![file.display().to_string()]),
        ];
        let title = format!("Could not {what} the file");
        let text = format!("Could not {what} “{}”", in_short(&file_name(file), LONG_NAME));
        self.note(NoteKind::Error, text, Some(NoteAction::Explain(Details { title, sections })));
    }

    // ---- Changing the document ----

    /// Every change goes through here, so every change can be undone. See [`History::edit`] for `tag`.
    pub fn edit<R>(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut Document) -> R) -> R {
        // Only files bring presets that nobody here knows.
        let before = self.caution.is_on().then(|| self.document().clone());
        let result = self.history.edit(label, tag, change);
        self.refresh();
        if let Some(before) = before {
            self.look_at_new_presets(&before);
        }
        result
    }

    /// Ends a run of edits with the same tag.
    pub fn seal(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) {
        if let Some(label) = self.undo_label().map(str::to_owned) {
            self.step_back();
            self.note(NoteKind::Info, format!("Undid “{label}”"), None);
        }
    }

    fn step_back(&mut self) {
        let state = self.history.state();
        if self.history.undo() {
            self.follow_step(state);
            self.refresh();
            self.look_again();
        }
    }

    pub fn redo(&mut self) {
        if let Some(label) = self.redo_label().map(str::to_owned) {
            self.history.redo();
            self.follow_step(self.history.state());
            self.refresh();
            self.look_again();
            self.note(NoteKind::Info, format!("Redid “{label}”"), None);
        }
    }

    pub(super) fn look_at(&mut self, objects: &[ObjectId]) {
        self.stage.go(Place::Prepare);
        self.select_objects(objects);
        self.requests.push(Request::Frame(self.selection_bounds()));
    }

    // ---- Jobs ----

    pub fn slice(&mut self, plate: PlateId) {
        self.refresh();
        let fingerprint = self.fingerprint(plate);
        // An older version that is being sliced makes room.
        let is_on_it = self.is_slicing(plate) && self.slicing.get(&plate) == Some(&fingerprint);
        if !self.has_printable(plate) || self.is_sliced(plate) || is_on_it {
            return;
        }
        self.slicing.insert(plate, fingerprint);
        let (engine, job) = (self.engine.clone(), self.job(plate));
        let basis = Made::of(self.document(), &self.resolved, plate, self.setup_in_short());
        let label = format!("Slicing {}", self.document().plate_name(plate));
        self.jobs.start(JobKey::Slice(plate.0), label, move |ctx| {
            Done::Sliced(plate, fingerprint, basis, engine.slice(&job, ctx))
        });
    }

    /// Whether the action of a message still means what it says there.
    pub fn applies(&self, moment: Moment, action: &NoteAction) -> bool {
        match action {
            NoteAction::Reveal(_)
            | NoteAction::Explain(_)
            | NoteAction::Watch(_)
            | NoteAction::SendAgain(..)
            | NoteAction::TakeOver(_)
            | NoteAction::Browse(_) => true,
            NoteAction::Undo => moment == self.moment(),
            NoteAction::Rescale(..) | NoteAction::UsePrinter(_) => self.is_open(moment),
            NoteAction::DiscardChanges(scope, slot, preset) => {
                self.is_open(moment) && self.key(*scope, *slot) == Some(preset)
            }
        }
    }

    pub fn act(&mut self, moment: Moment, action: NoteAction) {
        if !self.applies(moment, &action) {
            return;
        }
        match action {
            NoteAction::Undo => self.step_back(),
            NoteAction::DiscardChanges(scope, slot, _) => {
                let target = match scope {
                    Scope::Print => Target::Print,
                    Scope::Filament => Target::Filament(slot),
                    Scope::Printer => Target::Printer,
                };
                self.revert_target("Discard changes", &target);
            }
            NoteAction::Reveal(path) => reveal(&path),
            NoteAction::Rescale(objects, unit) => self.rescale(&objects, unit),
            NoteAction::UsePrinter(model) => {
                if let Some(model) = self.shelf.models().get(&model).cloned() {
                    self.use_model(&model);
                }
            }
            NoteAction::Watch(printer) => self.show(Surface::Printer(PrinterPage::One(printer))),
            // It is tried from there, where the outcome shows.
            NoteAction::SendAgain(printer, job) => {
                self.retries.push(job);
                self.show(Surface::Printer(PrinterPage::One(printer)));
            }
            NoteAction::TakeOver(folder) => self.import_installation(&folder),
            NoteAction::Browse(page) => self.requests.push(Request::OpenPage(page)),
            NoteAction::Explain(details) => self.explain(details),
        }
    }

    // ---- Commands ----

    /// Whether a command would do something now.
    pub fn can(&self, command: Command) -> bool {
        use Command::*;
        let selected = !self.selection.is_empty();
        let plate = self.plate;
        if !self.stage.place().is_of_project() && is_about_plate(command) {
            return false;
        }
        if self.viewing.is_some() {
            // There is nothing to change about a finished file.
            return matches!(
                command,
                New | Open
                    | Import
                    | Preferences
                    | Palette
                    | Frame
                    | ViewDefault
                    | ViewTop
                    | ViewBottom
                    | ViewFront
                    | ViewBack
                    | ViewLeft
                    | ViewRight
                    | Orthographic
                    | Section
                    | GcodeText
                    | LeftPanel
                    | RightPanel
                    | Prepare
                    | Preview
                    | Printers
                    | Focus
                    | Print
                    | SendFile
                    | AddPrinter
                    | Calibrate
                    | Library
                    | Libraries
                    | Shortcuts
                    | About
                    | CloseFile
                    | DefaultLines
                    | Minimize
                    | FullScreen
                    | Quit
            );
        }
        match command {
            Undo => self.undo_label().is_some(),
            Redo => self.redo_label().is_some(),
            Copy | Duplicate | Delete | Deselect | DropToPlate | MirrorX | MirrorY | MirrorZ
            | ResetTransform | Inches | Meters | TogglePrintable => selected,
            Split => self.selected_objects().len() == 1,
            Merge => self.selected_objects().len() > 1,
            Combine => self.combinable().len() > 1,
            Carve => self
                .selected_objects()
                .iter()
                .filter_map(|id| self.document().object(*id))
                .any(|o| o.parts.iter().any(|p| p.kind == rslicer_model::PartKind::Negative)),
            FillPlate => {
                let mut copies = self.selected().filter_map(|id| self.document().instance(id));
                self.selection.copies.len() == 1 && copies.any(|(_, copy)| copy.plate == Some(plate))
            }
            SplitParts => self.selected_objects().len() == 1,
            MakeIndependent => {
                self.selection.copies.len() == 1
                    && self
                        .selected()
                        .next()
                        .and_then(|id| self.document().instance(id))
                        .is_some_and(|(o, _)| o.instances.len() > 1)
            }
            Paste => !self.clipboard.is_empty(),
            // Tools that need an object ask for it.
            SelectAll | Move | Rotate | Scale | Cut | Simplify | Arrange | Orient | Repair | PlaceOnFace
            | Measure | LayerHeights | BrimEars | PaintSupports | PaintSeam | PaintColor | PaintFuzzy => {
                self.document().on_plate(plate).next().is_some()
            }
            NextPlate | PreviousPlate | DeletePlate => self.document().plates.len() > 1,
            PlateLeft => self.document().plates.index_of(plate).is_some_and(|at| at > 0),
            PlateRight => self.document().plates.last().is_some_and(|last| last.id != plate),
            MoveUp | MoveDown => self.can_step_objects(command == MoveUp),
            Rename => self.to_rename().is_some(),
            OwnSettings => selected,
            AddRange => self.selected_objects().len() == 1,
            EditLettering => self.selected_lettering().is_some(),
            Reveal => self.file.is_some(),
            CloseFile => false,
            DefaultLines => !self.shows_usual_lines(),
            Slice => self.has_printable(plate) && !self.is_blocked(plate) && !self.is_sliced(plate),
            SliceAnyway => self.can_pass(plate),
            StopSlicing => self.is_slicing(plate),
            Print | SendFile | ExportGcode => self.is_sliced(plate),
            GcodeText => self.results.contains_key(&plate),
            _ => true,
        }
    }

    // ---- Preferences ----

    /// Takes over preferences that the user has changed.
    pub fn set_prefs(&mut self, mut prefs: Prefs) {
        prefs.mend();
        self.prefs = prefs;
    }

    pub fn show_tier(&mut self, tier: Tier) {
        self.prefs.tier = tier;
    }

    /// Whether what a command switches is on: a tool, a way of looking, a panel.
    pub fn is_on(&self, command: Command) -> bool {
        use Command as C;
        match command {
            C::Orthographic => self.prefs.orthographic,
            C::AutoSlice => self.prefs.auto_slice,
            C::Overhangs => self.shows_overhangs,
            C::Section => self.section.is_some(),
            C::GcodeText => self.layers.shows_gcode,
            C::LeftPanel => self.panel(Side::Left).is_some(),
            C::RightPanel => self.panel(Side::Inspector).is_some(),
            C::Focus => self.stage.is_focused(),
            C::Prepare => self.stage.place() == Place::Prepare,
            C::Preview => self.stage.place() == Place::Preview,
            C::Printers => self.stage.place() == Place::Printers,
            C::TogglePrintable => {
                let mut copies = self.selected().filter_map(|id| self.document().instance(id)).peekable();
                copies.peek().is_some() && copies.all(|(_, copy)| copy.printable)
            }
            C::LockPlate => self.document().plate(self.plate).is_some_and(|plate| plate.locked),
            C::Select => self.tool == Tool::Select && self.matching.is_none(),
            C::Move => self.tool == Tool::Move,
            C::Rotate => self.tool == Tool::Rotate,
            C::Scale => self.tool == Tool::Scale,
            C::PlaceOnFace => self.tool == Tool::PlaceOnFace,
            C::Arrange => self.tool == Tool::Arrange,
            C::Orient => self.tool == Tool::Orient,
            C::Measure => self.tool == Tool::Measure,
            C::LayerHeights => self.tool == Tool::Layers,
            C::BrimEars => self.tool == Tool::Ears,
            C::Cut => self.tool == Tool::Cut,
            C::Combine => self.tool == Tool::Combine,
            C::Simplify => self.tool == Tool::Simplify,
            _ => self.medium().is_some_and(|medium| medium.command() == command),
        }
    }

    pub fn run(&mut self, command: Command) {
        if !self.can(command) {
            return;
        }
        use Command as C;
        match command {
            C::New if self.has_unsaved_work() => {
                self.ask(Pending::New);
            }
            C::New => self.start_new(),
            C::Reveal => {
                if let Some(path) = &self.file {
                    reveal(path);
                }
            }
            C::CloseFile => self.close_view(),
            C::Quit => self.ask(Pending::Quit),
            C::Minimize => self.requests.push(Request::Minimize),
            C::FullScreen => self.requests.push(Request::FullScreen),
            C::About => {
                self.show_preferences(PreferencesPage::About);
            }
            C::CheckUpdates => self.ask_for_newest(true),
            C::Report => self.requests.push(Request::OpenPage(report_page())),
            C::Website => self.requests.push(Request::OpenPage(REPOSITORY.into())),
            C::DefaultLines => self.show_usual_lines(),
            C::Rename => {
                if let Some(what) = self.to_rename() {
                    self.begin_renaming(what);
                }
            }
            C::EditLettering => {
                if let Some(part) = self.selected_lettering() {
                    self.edit_lettering(part);
                }
            }
            C::OwnSettings => self.show_own_settings(),
            C::AddRange => {
                if let Some(object) = self.selected_objects().first().copied() {
                    self.add_range(object);
                }
            }
            C::MoveUp | C::MoveDown => self.step_objects(command == C::MoveUp),
            C::RenamePlate => self.begin_renaming(Renamed::Plate(self.plate)),
            C::PlateLeft | C::PlateRight => {
                let at = self.document().plates.index_of(self.plate).unwrap_or(0);
                self.put_plate(
                    self.plate,
                    if command == C::PlateLeft { at.saturating_sub(1) } else { at + 1 },
                );
            }
            C::Open => self.requests.push(Request::PickOpen),
            C::Import => self.requests.push(Request::PickImport),
            C::Save => self.save_project(),
            C::SaveAs => self.requests.push(Request::PickProject),
            C::Preferences => self.toggle_sheet(Sheet::Preferences),
            C::Undo => self.undo(),
            C::Redo => self.redo(),
            C::Copy => self.copy(),
            C::Paste => self.paste(),
            C::Duplicate => self.duplicate(),
            C::Delete => match self.selected_range() {
                Some((object, index)) => self.remove_range(object, index),
                None => self.delete(),
            },
            C::SelectAll => {
                let all: Vec<_> = self.document().on_plate(self.plate).map(|(_, c)| c.id).collect();
                self.select(all, false);
            }
            C::Deselect => self.selection = Selection::default(),
            C::Palette => self.requests.push(Request::Palette),
            C::FindSetting => {
                self.show(Surface::Page(InspectorPage::Settings));
                self.requests.push(Request::FindSetting);
            }
            C::Prepare => self.show(Surface::Place(Place::Prepare)),
            C::Preview => self.show(Surface::Place(Place::Preview)),
            C::Printers => self.show(Surface::Place(Place::Printers)),
            C::Focus => self.toggle_focus(),
            C::Frame => {
                let bounds = self.selection_bounds();
                let bounds = if bounds.is_empty() { self.plate_bounds(self.plate) } else { bounds };
                self.requests.push(Request::Frame(bounds));
            }
            C::ViewDefault => self.requests.push(Request::View(View::Default)),
            C::ViewTop => self.requests.push(Request::View(View::Top)),
            C::ViewBottom => self.requests.push(Request::View(View::Bottom)),
            C::ViewFront => self.requests.push(Request::View(View::Front)),
            C::ViewBack => self.requests.push(Request::View(View::Back)),
            C::ViewLeft => self.requests.push(Request::View(View::Left)),
            C::ViewRight => self.requests.push(Request::View(View::Right)),
            C::Orthographic => self.prefs.orthographic = !self.prefs.orthographic,
            C::Overhangs => {
                self.shows_overhangs = !self.shows_overhangs;
                let copies = self.document().on_plate(self.plate).map(|(_, copy)| self.world_bounds(copy));
                let all = copies.fold(Aabb::EMPTY, Aabb::union);
                self.requests.push(Request::Beneath(self.shows_overhangs.then_some(all)));
            }
            C::Section => self.section = self.section.is_none().then(Section::default),
            C::GcodeText => self.layers.shows_gcode = !self.layers.shows_gcode,
            C::LeftPanel => self.toggle_panel(Side::Left),
            C::RightPanel => self.toggle_panel(Side::Inspector),
            C::Select => self.put_tool_away(),
            C::Move => {
                self.select_only();
                self.pick_tool(Tool::Move);
            }
            C::Rotate => {
                self.select_only();
                self.pick_tool(Tool::Rotate);
            }
            C::Scale => {
                self.select_only();
                self.pick_tool(Tool::Scale);
            }
            C::PlaceOnFace => self.pick_tool(Tool::PlaceOnFace),
            C::Measure => self.pick_tool(Tool::Measure),
            C::AddText => self.requests.push(Request::Letter),
            C::AddDrawing => self.requests.push(Request::PickDrawing),
            C::BrimEars => {
                self.select_only();
                self.pick_tool(Tool::Ears);
                if self.tool == Tool::Ears {
                    /// Ears of the usual size reach this far over the edge, in mm.
                    const AROUND: glam::Vec3 = glam::vec3(8.0, 8.0, 0.0);
                    let Aabb { min, max } = self.selection_bounds();
                    self.requests.push(Request::Approach(Aabb { min: min - AROUND, max: max + AROUND }));
                }
            }
            C::LayerHeights => {
                self.select_only();
                self.pick_tool(Tool::Layers);
                if self.tool == Tool::Layers {
                    self.requests.push(Request::Approach(self.selection_bounds()));
                }
            }
            C::Cut => {
                self.select_only();
                self.pick_tool(Tool::Cut);
                if self.tool == Tool::Cut && !self.draw_knife() {
                    self.put_knife_down();
                } else if self.tool == Tool::Cut {
                    self.requests.push(Request::Approach(self.selection_bounds()));
                }
            }
            C::Simplify => {
                self.select_only();
                self.pick_tool(Tool::Simplify);
                if self.tool == Tool::Simplify {
                    self.start_draft();
                }
            }
            C::Combine => {
                self.fusion = Fusion::default();
                self.pick_tool(Tool::Combine);
            }
            C::Carve => self.carve(),
            C::Repair => self.repair(),
            C::PaintSupports => self.open_brush(Medium::Supports),
            C::PaintSeam => self.open_brush(Medium::Seam),
            C::PaintColor => self.open_brush(Medium::Color),
            C::PaintFuzzy => self.open_brush(Medium::Fuzzy),
            C::Arrange => self.open_spread(Tool::Arrange),
            C::FillPlate => self.fill_plate(),
            C::Orient => self.open_spread(Tool::Orient),
            C::DropToPlate => {
                self.transform_selection("Drop to plate", None, true, |placed| placed.transform)
            }
            C::MirrorX => self.mirror(DVec3::new(-1.0, 1.0, 1.0)),
            C::MirrorY => self.mirror(DVec3::new(1.0, -1.0, 1.0)),
            C::MirrorZ => self.mirror(DVec3::new(1.0, 1.0, -1.0)),
            C::ResetTransform => self.reset_transform(),
            C::Inches => self.rescale(&self.selected_objects(), Unit::Inch),
            C::Meters => self.rescale(&self.selected_objects(), Unit::Meter),
            C::Split => self.split(),
            C::SplitParts => self.split_parts(),
            C::Merge => self.merge(),
            C::MakeIndependent => self.make_independent(),
            C::TogglePrintable => {
                let ids: Vec<_> = self.selected().collect();
                let document = self.document();
                let on = !ids.iter().filter_map(|id| document.instance(*id)).all(|(_, c)| c.printable);
                self.edit(if on { "Print object" } else { "Skip object" }, None, |d| {
                    d.edit_instances(&ids, |_, copy| copy.printable = on);
                });
            }
            C::AddCube => self.add_shape(Shape::Cube),
            C::AddCylinder => self.add_shape(Shape::Cylinder),
            C::AddSphere => self.add_shape(Shape::Sphere),
            C::AddCone => self.add_shape(Shape::Cone),
            C::AddTorus => self.add_shape(Shape::Torus),
            C::AddDisc => self.add_shape(Shape::Disc),
            C::NextPlate => self.step_plate(1),
            C::PreviousPlate => self.step_plate(-1),
            C::NewPlate => {
                let id = self.edit("Add plate", None, Document::add_plate);
                self.set_plate(id);
                self.requests.push(Request::Frame(self.plate_bounds(id)));
            }
            C::DuplicatePlate => self.duplicate_plate(),
            C::DeletePlate => {
                let (plate, name) = (self.plate, self.document().plate_name(self.plate));
                if self.document().plate(plate).is_some_and(|p| p.locked) {
                    return self.fail("This plate is locked.");
                }
                self.edit("Delete plate", None, |d| d.remove_plate(plate));
                self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
                self.note(NoteKind::Info, format!("Deleted {name}"), Some(NoteAction::Undo));
            }
            C::LockPlate => {
                let plate = self.plate;
                let label = if self.is_on(command) { "Unlock plate" } else { "Lock plate" };
                self.edit(label, None, |d| {
                    if let Some(plate) = d.plates.get_mut(plate) {
                        plate.locked = !plate.locked;
                    }
                });
            }
            C::Slice | C::SliceAnyway => {
                self.slice(self.plate);
                self.stage.go(Place::Preview);
            }
            C::SliceAll => {
                let plates: Vec<_> = self.document().plates.iter().map(|p| p.id).collect();
                plates.into_iter().for_each(|p| self.slice(p));
                self.stage.go(Place::Preview);
            }
            C::AutoSlice => self.prefs.auto_slice = !self.prefs.auto_slice,
            C::StopSlicing => self.jobs.cancel(JobKey::Slice(self.plate.0)),
            C::Print | C::SendFile => {
                self.show(Surface::Page(InspectorPage::Send));
                self.sending.is_file_only = command == C::SendFile;
            }
            C::AddPrinter => self.show(Surface::Printer(PrinterPage::Adding)),
            C::ExportGcode => self.requests.push(Request::PickGcode),
            C::Calibrate => self.toggle_sheet(Sheet::Calibrate),
            C::Library => self.toggle_sheet(Sheet::Library(LibraryTab::Printers)),
            C::Libraries => self.toggle_sheet(Sheet::Library(LibraryTab::Libraries)),
            C::Shortcuts => {
                let is_on = self.preferences.page == PreferencesPage::Shortcuts
                    && self.stage.sheet() == Some(Sheet::Preferences);
                if is_on {
                    self.close_sheet();
                } else {
                    self.show_preferences(PreferencesPage::Shortcuts);
                }
            }
        }
    }

    /// Choosing the active tool again puts it away.
    fn pick_tool(&mut self, tool: Tool) {
        self.matching = None;
        self.tool = if self.tool == tool { Tool::Select } else { tool };
        self.stage.go(Place::Prepare);
    }

    /// From now on, clicks select.
    pub fn put_tool_away(&mut self) {
        self.tool = Tool::Select;
    }

    /// Goes closer to what is selected; without a selection every object can be painted, and the camera stays.
    fn open_brush(&mut self, medium: Medium) {
        self.pick_tool(Tool::Paint(medium));
        let bounds = self.selection_bounds();
        if self.tool == Tool::Paint(medium) && !bounds.is_empty() {
            self.requests.push(Request::Approach(bounds));
        }
    }

    /// The way out of a tool: what one that does a thing when asked to has only tried is undone.
    pub fn leave_tool(&mut self) {
        match self.tool {
            Tool::Select => self.matching = None,
            Tool::Emboss => self.run(Command::Deselect),
            Tool::Simplify => self.drop_draft(),
            _ => self.put_tool_away(),
        }
    }

    /// Whether a sheet lies over what the command is about, so that no key may do it unseen.
    pub fn is_covered(&self, command: Command) -> bool {
        self.stage.sheet().is_some() && is_about_plate(command)
    }

    /// What a command from the keyboard means where the focus is: on a plate, *Delete* does not mean the objects. Unless some
    /// were selected since: they are what was dealt with last.
    pub fn meant(&self, command: Command) -> Command {
        if !self.tree.is_on_plates || !self.selection.is_empty() {
            return command;
        }
        match command {
            Command::Delete => Command::DeletePlate,
            Command::Rename => Command::RenamePlate,
            Command::Duplicate => Command::DuplicatePlate,
            command => command,
        }
    }

    /// Closes or cancels the most local thing.
    pub fn escape(&mut self) {
        let is_done =
            self.close_sheet() || self.forget_numbers() || self.back() || self.matching.take().is_some();
        if is_done {
        } else if self.stage.is_focused() {
            self.toggle_focus();
        } else if matches!(self.stage.printer(), PrinterPage::Adding | PrinterPage::Connection)
            && !self.stage.place().is_of_project()
        {
            self.leave_adding();
        } else if !self.stage.place().is_of_project() {
            self.show(Surface::Printer(PrinterPage::Overview));
        } else if self.tool != Tool::Select {
            self.leave_tool();
        } else {
            self.run(Command::Deselect);
        }
    }

    fn step_plate(&mut self, by: isize) {
        let plates = &self.document().plates;
        let index = self.document().plates.index_of(self.plate).unwrap_or(0) as isize + by;
        let id = plates[index.rem_euclid(plates.len() as isize) as usize].id;
        self.set_plate(id);
        self.requests.push(Request::Frame(self.plate_bounds(id)));
    }
}

/// A job, as the pill at the top tells of it.
#[derive(Clone, PartialEq, Debug)]
pub struct JobOnShow {
    /// For [`Workspace::stop_job`].
    pub id: u64,
    pub text: String,
    pub fraction: Option<f32>,
}

/// Whether a command changes or shows what is on the plate, which must be in view for that.
fn is_about_plate(command: Command) -> bool {
    use Command::*;
    // These bring it into view.
    let shows_it = matches!(
        command,
        AddCube
            | AddCylinder
            | AddSphere
            | AddCone
            | AddText
            | AddDrawing
            | AddTorus
            | AddDisc
            | Prepare
            | Preview
    );
    let is_view = command.group() == Group::View && !matches!(command, Printers | LeftPanel | RightPanel);
    let changes_it = matches!(command, Copy | Paste | Duplicate | Delete | SelectAll | Deselect);
    // What has been sliced goes to a printer from anywhere.
    let is_step =
        matches!(command, Slice | SliceAnyway | SliceAll | StopSlicing | AutoSlice | Print | SendFile);
    let is_of_plate = matches!(command.group(), Group::Object | Group::Plate) && !is_step;
    !shows_it && (is_view || changes_it || is_of_plate)
}

/// Errors of libraries are written to follow a colon.
pub(crate) fn sentence(text: impl Into<String>) -> String {
    let mut text = quoted(&text.into());
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// For a name in the middle of a sentence.
pub(crate) fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        // "X-Y hole compensation" and "G-code" keep their capital.
        Some(c) if chars.clone().next().is_some_and(char::is_lowercase) => {
            c.to_lowercase().chain(chars).collect()
        }
        _ => text.to_owned(),
    }
}

/// Names in errors of libraries stand between backticks, which only programmers read as quotes.
pub(crate) fn quoted(text: &str) -> String {
    let mut is_open = false;
    text.chars()
        .map(|c| match c {
            '`' => {
                is_open = !is_open;
                if is_open { '“' } else { '”' }
            }
            c => c,
        })
        .collect()
}

/// `a, b and c`.
pub(crate) fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What is wrong with a value, for the row that shows it.
pub(crate) fn plainly(reason: &Reason) -> String {
    match reason {
        Reason::Value(value) if value.trim_matches(['0', '.', '%']).is_empty() => {
            "Must be more than 0".into()
        }
        Reason::Value(value) => format!("{value} does not work here"),
        Reason::OutOfRange { min: Some(min), max: Some(max), .. } => format!("Must be from {min} to {max}"),
        Reason::OutOfRange { min: Some(min), .. } => format!("Must be at least {min}"),
        Reason::OutOfRange { max: Some(max), .. } => format!("Must be at most {max}"),
        Reason::LineTooWide(_) => "Too wide for this nozzle".into(),
        other => sentence(other.to_string()),
    }
}

/// The same as a sentence about the setting.
pub(crate) fn unusable(title: &str, reason: &Reason) -> String {
    let told = plainly(reason);
    match reason {
        Reason::Value(value) if !told.starts_with("Must") => format!("{title} cannot be {value}."),
        Reason::Value(_) | Reason::OutOfRange { .. } => format!("{title} {}.", lower_first(&told)),
        Reason::LineTooWide(_) => format!("{title} is {}.", lower_first(&told)),
        _ => format!("{title}: {told}"),
    }
}

/// Whether a copy has the same shape in the same place.
fn is_unmoved(old: (&Arc<Object>, &Arc<Instance>), new: (&Arc<Object>, &Arc<Instance>)) -> bool {
    let shape = |object: &Object| {
        object.parts.iter().map(|p| (p.mesh.version(), p.transform, p.kind)).collect::<Vec<_>>()
    };
    let place = |copy: &Instance| (copy.id, copy.plate, copy.transform, copy.printable);
    place(old.1) == place(new.1) && (Arc::ptr_eq(old.0, new.0) || shape(old.0) == shape(new.0))
}

/// The path with this ending, if it lacks it. What the user typed stays, also if there is a dot in it.
fn with_ending(path: &Path, ending: &str) -> PathBuf {
    if path.extension().is_some_and(|own| own.eq_ignore_ascii_case(ending)) {
        return path.into();
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(ending);
    path.with_file_name(name)
}

fn boxed(bounds: rslicer_geometry::Aabb<DVec3>) -> Aabb {
    if bounds.is_empty() { Aabb::EMPTY } else { Aabb::new(bounds.min.as_vec3(), bounds.max.as_vec3()) }
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{} {noun}s", thousands(count)) }
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Letters of the name of a file in a message of two lines.
const LONG_NAME: usize = 40;

/// A name without its middle if it has more letters than `most`: its end tells versions and kinds of files apart.
fn in_short(name: &str, most: usize) -> String {
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= most {
        return name.to_owned();
    }
    let end = most / 3;
    let part = |letters: &[char]| letters.iter().collect::<String>();
    let (start, end) = (part(&letters[..most - end - 1]), part(&letters[letters.len() - end..]));
    format!("{}…{}", start.trim_end(), end.trim_start())
}

/// Shows a file or folder in the file manager.
pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let command = std::process::Command::new("open").arg("-R").arg(path).spawn();
    #[cfg(windows)]
    let command = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(not(any(target_os = "macos", windows)))]
    let command = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    if let Err(error) = command {
        tracing::warn!(%error, "could not open the file manager");
    }
}

/// Opens a file in the editor for text.
pub fn open_text(path: &Path) {
    // Few computers know a program for files that end in `toml`. This one is asked for the usual editor instead.
    #[cfg(target_os = "macos")]
    let command = std::process::Command::new("open").arg("-t").arg(path).spawn();
    #[cfg(windows)]
    let command = std::process::Command::new("notepad").arg(path).spawn();
    #[cfg(not(any(target_os = "macos", windows)))]
    let command = std::process::Command::new("xdg-open").arg(path).spawn();
    if let Err(error) = command {
        tracing::warn!(%error, "could not open the editor");
    }
}

#[cfg(test)]
mod arranging;
#[cfg(test)]
mod hostile;
#[cfg(test)]
mod late;
#[cfg(test)]
pub(crate) mod tests;
