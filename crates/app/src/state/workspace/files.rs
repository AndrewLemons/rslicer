//! Opening, saving and exporting.

use rslicer_config::LoadReport;
use rslicer_formats::{Problem as Flaw, ProblemKind as FlawKind};
use rslicer_model::Unit;
use sha2::{Digest, Sha256};

use super::*;

/// Showing more copies than this is slow.
pub(super) const MANY_COPIES: usize = 1000;

/// Where something that is being opened comes from.
#[derive(Debug)]
pub(super) struct Origin {
    pub path: PathBuf,
    /// It is what is left of a session that ended unexpectedly.
    pub recovered: Option<session::Found>,
    /// Stands for what is in the file, if it is a project.
    pub digest: Option<String>,
}

impl Origin {
    pub(super) fn of(path: &Path) -> Self {
        Self { path: path.into(), recovered: None, digest: None }
    }

    pub fn name(&self) -> String {
        self.recovered.as_ref().map_or_else(|| file_name(&self.path), |found| found.name.clone())
    }
}

/// What was read, until the user has said that it may come in.
pub(super) struct Arrival {
    origin: Origin,
    at: Option<(PlateId, DVec2)>,
    opened: Opened,
}

impl Arrival {
    fn size(&self) -> Size {
        match &self.opened {
            Opened::Models(models) => Size::of(models.objects.iter()),
            Opened::Project(project) => Size::of(project.document.objects.iter().map(|o| &**o)),
            Opened::Gcode(_) => Size::default(),
        }
    }
}

/// Stands for the content of a file. `None` if it cannot be read any more.
fn digest(path: &Path) -> Option<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).ok()?, &mut hash).ok()?;
    Some(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// How much there is to show and to slice.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Size {
    pub copies: usize,
    /// Of all copies together.
    pub triangles: usize,
}

impl Size {
    pub(super) fn of<'a>(objects: impl Iterator<Item = &'a Object>) -> Self {
        objects.fold(Self::default(), |sum, object| {
            // Models from files have no copies yet; one will be made.
            let copies = object.instances.len().max(1);
            let triangles: usize = object.parts.iter().map(|p| p.mesh.triangles().len()).sum();
            Self {
                copies: sum.copies + copies,
                triangles: sum.triangles.saturating_add(triangles.saturating_mul(copies)),
            }
        })
    }

    pub(super) fn is_large(self) -> bool {
        self.triangles > engine::check::MANY_TRIANGLES || self.copies > MANY_COPIES
    }
}

/// A list of things behind a message, under headings.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Details {
    pub title: String,
    pub sections: Vec<(String, Vec<String>)>,
}

/// What became of the settings of a file that are not as they were.
fn in_plain_words(report: &LoadReport) -> Option<(String, Details)> {
    let left_out = report.unknown.len() + report.invalid.len();
    let replaced = report.substituted.len();
    let were = |count: usize| if count == 1 { "was" } else { "were" };
    let text = match (left_out, replaced) {
        (0, 0) => return None,
        (0, n) => {
            format!("{} of this project {} replaced by something close", counted(n, "setting"), were(n))
        }
        (n, 0) => format!("{} of this project {} left out", counted(n, "setting"), were(n)),
        (n, m) => format!(
            "{} of this project {} left out, and {m} {} replaced by something close",
            counted(n, "setting"),
            were(n),
            were(m)
        ),
    };
    let named = |problems: &[rslicer_config::Problem]| {
        let line = |p: &rslicer_config::Problem| format!("{}: “{}”", p.id.def().title(), p.text);
        problems.iter().map(line).collect::<Vec<_>>()
    };
    let sections = [
        ("Not known to this version, left out", report.unknown.clone()),
        ("With a value that makes no sense, set to the default", named(&report.invalid)),
        ("Replaced by something close", named(&report.substituted)),
    ];
    let sections = sections.into_iter().filter(|(_, lines)| !lines.is_empty());
    let sections = sections.map(|(title, lines)| (title.to_owned(), lines)).collect();
    Some((text, Details { title: "Settings of this project".into(), sections }))
}

/// What became of the shapes in a file that are not as they were. Gaps are not mentioned here: they are among the problems
/// of the plate for as long as they are there.
pub(super) fn flaws(name: &str, flaws: &[Flaw]) -> Option<(NoteKind, String, Details)> {
    let told = [
        (FlawKind::Missing, "Missing", "Something in this file could not be read"),
        (FlawKind::Doubtful, "May be wrong", "Some shapes in this file may be wrong"),
        (FlawKind::Coarse, "Coarser than usual", "Some shapes are coarser than usual"),
        (FlawKind::NotKept, "Not kept", "Some files in this project are not kept when you save it"),
    ];
    let mut first = None;
    let mut sections = Vec::new();
    for (kind, title, summary) in told {
        let of_kind: Vec<_> = flaws.iter().filter(|flaw| flaw.kind == kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        first = first.or(Some((kind, summary)));
        let lines = of_kind.iter().flat_map(|flaw| {
            let details = flaw.details.iter().map(|detail| format!("    {detail}"));
            std::iter::once(sentence(flaw.to_string())).chain(details)
        });
        sections.push((title.to_owned(), lines.collect()));
    }
    // Files that nobody misses in the print are no reason to worry.
    let (kind, title) = match first? {
        (FlawKind::NotKept, _) => (NoteKind::Info, format!("Files in {name}")),
        _ => (NoteKind::Error, format!("Shapes in {name}")),
    };
    Some((kind, first?.1.into(), Details { title, sections }))
}

/// Objects as they arrive, turned the way the printer prefers.
// Orca: Plater.cpp::Plater::priv::load_model_objects
fn turned(mut objects: Vec<Object>, angle: f64) -> Vec<Object> {
    if angle != 0.0 {
        let turn = DAffine3::from_rotation_z(angle);
        for object in &mut objects {
            let mut copies: Vec<_> = object.instances.iter().map(|copy| copy.transform).collect();
            if copies.is_empty() {
                copies.push(DAffine3::IDENTITY);
            }
            // The plate is decided when they are placed.
            let copies = copies.into_iter().map(|at| Instance::new(PlateId::default(), turn * at));
            object.instances = copies.collect();
        }
    }
    objects
}

impl Workspace {
    /// Opens a project or G-code, or adds a model to the plate; `at` is a spot in the world, such as where a file was
    /// dropped.
    pub fn open(&mut self, path: &Path, at: Option<Vec2>) {
        self.read(Origin::of(path), at, false);
    }

    /// Adds the models of a file, also of a project.
    pub fn import(&mut self, path: &Path) {
        self.read(Origin::of(path), None, true);
    }

    pub(super) fn read(&mut self, mut origin: Origin, at: Option<Vec2>, only_models: bool) {
        let extension = origin.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if engine::open::DRAWINGS.contains(&&*extension) {
            return self.requests.push(Request::Draw(origin.path));
        }
        let at = at.and_then(|world| self.plate_under(world));
        let (engine, path) = (self.engine.clone(), origin.path.clone());
        let step = self.prefs.step.options();
        self.jobs.start(JobKey::Independent, format!("Opening {}", origin.name()), move |ctx| {
            let opened = engine.guarded(ctx, |ctx| {
                let opened = engine.open(&path, only_models, step, ctx)?;
                let objects: Vec<&Object> = match &opened {
                    Opened::Models(models) => models.objects.iter().collect(),
                    Opened::Project(project) => project.document.objects.iter().map(|o| &**o).collect(),
                    Opened::Gcode(_) => Vec::new(),
                };
                // What the first frame and the first click need: hulls and picking trees.
                for part in objects.iter().flat_map(|o| &o.parts) {
                    ctx.check()?;
                    ctx.progress(0.8, "Preparing");
                    part.mesh.hull();
                    crate::state::picking::warm(&part.mesh);
                }
                Ok(opened)
            });
            if matches!(opened, Ok(Opened::Project(_))) {
                origin.digest = digest(&path);
            }
            Done::Opened(origin, at, opened)
        });
    }

    /// Takes in what was read, after asking about anything that needs it.
    pub(super) fn arrive(&mut self, origin: Origin, at: Option<(PlateId, DVec2)>, opened: Opened) {
        self.arrivals.push_back(Arrival { origin, at, opened });
        self.take_arrivals();
    }

    /// Goes on with what was read, up to the first that needs an answer.
    fn take_arrivals(&mut self) {
        while self.waiting.is_none()
            && let Some(arrival) = self.arrivals.pop_front()
        {
            let size = arrival.size();
            if size.is_large() {
                self.requests.push(Request::Ask(Pending::Large { name: arrival.origin.name(), size }));
                self.waiting = Some(arrival);
            } else {
                self.take_in(arrival);
            }
        }
    }

    fn take_in(&mut self, Arrival { origin, at, opened }: Arrival) {
        match opened {
            Opened::Models(engine::Models { objects, colors, problems }) => {
                if objects.is_empty() {
                    return self.fail(format!("There are no models in {}.", origin.name()));
                }
                self.prefs.add_recent(&origin.path);
                let count = Size::of(objects.iter()).copies;
                let matching = colors.map(|colors| Matching::new(origin.name(), colors, self));
                let objects = matching.as_ref().map_or(objects, Matching::objects);
                let units: Vec<_> = objects.iter().map(edit::guess_unit).collect();
                let turn = self.config().get_or_default(keys::PREFERRED_ORIENTATION).to_radians();
                let known = self.risks_of_objects();
                let ids = self.place(turned(objects, turn), at);
                self.look_at_models(&known);
                self.matching = matching.map(|matching| matching.of(ids.clone()));
                if self.matching.is_some() {
                    self.requests.push(Request::Frame(self.selection_bounds()));
                }
                if let Some((kind, text, details)) = flaws(&origin.name(), &problems) {
                    self.note(kind, text, Some(NoteAction::Explain(details)));
                }
                self.ask_for_unit(&ids, &units);
                if count > objects::EASY_TO_PLACE {
                    self.arrange();
                }
                // The usual view shows the whole plate, but not what towers over it.
                let filled = self.filled_bounds(self.plate);
                if filled.max.z > self.bed().size().max_element() * 0.35 {
                    self.requests.push(Request::Frame(filled));
                }
            }
            Opened::Project(project) => {
                if self.has_unsaved_work() {
                    self.waiting = Some(Arrival { origin, at, opened: Opened::Project(project) });
                    self.requests.push(Request::Ask(Pending::Open));
                } else {
                    self.begin_file(origin, *project);
                }
            }
            Opened::Gcode(view) => {
                self.prefs.add_recent(&origin.path);
                self.forget_inspection();
                self.view(origin.path, *view);
                self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
            }
        }
    }

    pub(super) fn view(&mut self, path: PathBuf, view: engine::View) {
        let engine::View { sliced, volume, colors, package } = view;
        self.viewing = Some(Viewing {
            name: file_name(&path),
            path,
            outcome: Outcome { fingerprint: 0, sliced: Arc::new(sliced) },
            volume: volume.map(Arc::new),
            colors,
            package,
        });
        self.selection = Selection::default();
        self.show_toolpaths = true;
    }

    /// The plates of the G-code file on show, if it has several, and which of them is shown. They are counted from one.
    pub fn viewed_plates(&self) -> Option<(Arc<[usize]>, usize)> {
        let package = self.viewing.as_ref()?.package.as_ref()?;
        (package.plates.len() > 1).then(|| (package.plates.clone(), package.plate))
    }

    /// Shows another plate of a G-code file.
    pub fn view_plate(&mut self, plate: usize) {
        let Some(viewing) = &self.viewing else { return };
        let Some(package) = viewing.package.clone().filter(|p| p.plates.contains(&plate)) else { return };
        let (engine, path) = (self.engine.clone(), viewing.path.clone());
        self.jobs.start(JobKey::Load, format!("Opening plate {plate}"), move |ctx| {
            Done::Viewed(path, engine.guarded(ctx, |ctx| package.with_plate(plate).view(ctx)))
        });
    }

    /// Models without a unit are taken to be in millimetres. Offers another one if they are tiny that way.
    fn ask_for_unit(&mut self, ids: &[ObjectId], units: &[Unit]) {
        for (unit, name) in [(Unit::Inch, "inches"), (Unit::Meter, "metres")] {
            let tiny: Vec<_> =
                ids.iter().zip(units).filter(|(_, u)| **u == unit).map(|(id, _)| *id).collect();
            if !tiny.is_empty() {
                let text = match tiny.len() {
                    1 => format!("This model is tiny. Was it drawn in {name}?"),
                    count => format!("{count} of these models are tiny. Were they drawn in {name}?"),
                };
                self.note(NoteKind::Info, text, Some(NoteAction::Rescale(tiny, unit)));
            }
        }
    }

    /// Whether slicing a plate could take so much that it should not start by itself.
    pub(super) fn is_heavy(&self, plate: PlateId) -> bool {
        let parts = self.document().on_plate(plate).flat_map(|(object, _)| &object.parts);
        parts.map(|part| part.mesh.triangles().len()).sum::<usize>() > engine::check::MANY_TRIANGLES
    }

    /// Takes the numbers in the meshes of objects as another unit.
    pub fn rescale(&mut self, ids: &[ObjectId], unit: Unit) {
        self.edit("Change unit", None, |d| {
            for id in ids {
                let Some(object) = d.object(*id) else { continue };
                let object = edit::rescale_unit(object, unit);
                if let Some(old) = d.object_mut(*id) {
                    *old = object;
                }
            }
        });
        self.requests.push(Request::Frame(self.filled_bounds(self.plate)));
    }

    /// Saves the project, also while G-code is on show.
    pub fn save_project(&mut self) {
        match self.file.clone() {
            Some(path) => self.save(&path),
            None => self.requests.push(Request::PickProject),
        }
    }

    /// Saves under a name that the user typed. `moment` is when they were asked for it.
    pub fn save_as(&mut self, path: &Path, moment: Moment) {
        let full = with_ending(path, engine::PROJECT);
        if !self.is_open(moment) {
            return self.fail(format!("{} was not saved, because its project was closed.", file_name(&full)));
        }
        // The system asked about the name as it was typed.
        if full != path && full.exists() {
            return self.fail(format!("There is a {} already. Choose another name.", file_name(&full)));
        }
        self.save(&full);
    }

    pub fn save(&mut self, path: &Path) {
        let is_settled = self.is_settled();
        let path = with_ending(path, engine::PROJECT);
        let (engine, mut project) = (self.engine.clone(), (**self.project()).clone());
        project.document.info.edit().presets = self.embedded_presets();
        let (moment, photographer) = (self.moment(), self.photographer.clone());
        let must_keep = self.partly_read.as_ref() == Some(&path) && path.exists();
        let (saving, next) = std::sync::mpsc::channel();
        let before = self.last_save.replace(next);
        self.jobs.start(JobKey::Write, format!("Saving {}", file_name(&path)), move |ctx| {
            // Gone when this ends, which is what the next one waits for.
            let _saving = saving;
            _ = before.map(|before| before.recv());
            if let Some(photographer) = photographer {
                portray(&mut project, &*photographer);
            }
            let copy = || rslicer_presets::back_up(&path, engine::PROJECT);
            let backup = must_keep.then(copy).transpose();
            let backup = backup.map_err(|e| EngineError::Other(format!("Could not keep a copy of {e}")));
            let result = backup.and_then(|backup| engine.save(&project, &path, ctx).map(|()| backup));
            let digest = (is_settled && result.is_ok()).then(|| digest(&path)).flatten();
            Done::Saved(path, moment, digest, result)
        });
    }

    /// Writes a plate as it was when the user asked for it.
    pub fn export_gcode(&mut self, finished: Finished, path: &Path) {
        self.check_scripts(finished, scripts::Held::Export(path.into()));
    }

    pub(super) fn write_gcode(&mut self, finished: Finished, path: PathBuf, scripting: engine::Scripting) {
        let (engine, photographer) = (self.engine.clone(), self.photographer.clone());
        self.jobs.start(JobKey::Write, format!("Exporting {}", file_name(&path)), move |ctx| {
            let pictures = photographer.and_then(|p| finished.thumbnails(&*p)).unwrap_or_default();
            let gcode = &finished.sliced.gcode;
            let result = engine.guarded_writing(ctx, |ctx| gcode.save(&pictures, &path, &scripting, ctx));
            Done::Exported(finished, result)
        });
    }

    /// The name for the G-code file of this plate that the settings ask for.
    pub fn gcode_name(&self) -> String {
        let print = self.result(self.plate).and_then(|r| r.sliced.gcode.print()?.file_name().ok());
        let name = print.filter(|name| !name.trim().is_empty());
        name.unwrap_or_else(|| format!("{} - {}.gcode", self.name(), self.document().plate_name(self.plate)))
    }

    pub fn proceed(&mut self, pending: &Pending) {
        match pending {
            Pending::New => self.start_new(),
            Pending::Open => {
                if let Some(Arrival { origin, opened: Opened::Project(project), .. }) = self.waiting.take() {
                    self.begin_file(origin, *project);
                }
                self.take_arrivals();
            }
            Pending::Large { .. } => {
                if let Some(arrival) = self.waiting.take() {
                    self.take_in(arrival);
                }
                self.take_arrivals();
            }
            Pending::Quit
            | Pending::StopPrint { .. }
            | Pending::Home { .. }
            | Pending::RemovePrinter { .. } => {}
        }
    }

    /// The user said no.
    pub fn turn_away(&mut self, pending: &Pending) {
        if matches!(pending, Pending::Open | Pending::Large { .. }) {
            self.waiting = None;
            self.take_arrivals();
        }
    }

    /// Replaces the open project with one from a file.
    pub(super) fn begin_file(&mut self, origin: Origin, file: threemf::Project) {
        let Origin { path, recovered, digest } = origin;
        let threemf::Project { document, report, problems, .. } = file;
        let mut damaged = 0;
        // Projects without all presets go on with those of the user.
        let mine = self.presets_for_next();
        let embedded = document.info.presets.iter().filter_map(|preset| {
            let kind = match preset.kind {
                PresetKind::Printer => Kind::Printer,
                PresetKind::Process => Kind::Process,
                PresetKind::Filament => Kind::Filament,
            };
            let (file, report) = ConfigFile::from_json(&preset.json)
                .inspect_err(|error| {
                    tracing::warn!(%error, "left out a preset of the project");
                    damaged += 1;
                })
                .ok()?;
            Some((kind, file, report))
        });
        let embedded = embedded.collect::<Vec<_>>();
        self.offers = presets::Cached::default();
        for warning in self.catalog.set_project_presets(embedded) {
            tracing::warn!(issue = %warning.issue, "left out a preset of the project");
            damaged += 1;
        }
        let settings = document.setup.project.clone();
        let mut replaced = Vec::new();
        let presets = if settings.is_empty() {
            mine.clone()
        } else {
            match self.catalog.complete_project(settings.clone(), &file_name(&path), &mine) {
                Ok(mut presets) => {
                    replaced = risks::follow_presets(&mut presets, &settings);
                    presets
                }
                Err(error) => {
                    damaged += 1;
                    self.fail(format!("The settings of this project cannot be used, so yours stay: {error}"));
                    mine.clone()
                }
            }
        };
        let is_lossy = problems.iter().any(|p| matches!(p.kind, FlawKind::Missing | FlawKind::NotKept));
        let is_partly_read = damaged > 0 || is_lossy || !report.is_clean();
        if let Some(found) = recovered {
            let session::Found { slot, file, partly_read, is_settled, .. } = found;
            self.begin(Project::with(document, presets), file.clone());
            // It is not in any file that the user knows of.
            self.history.mark_saved(u64::MAX);
            self.partly_read = file.filter(|_| partly_read);
            self.session.adopt(slot, self.history.state());
            self.be_careful(mine, digest, is_settled);
            return;
        }
        self.prefs.add_recent(&path);
        self.begin(Project::with(document, presets), Some(path.clone()));
        if let Some((kind, text, details)) = flaws(&file_name(&path), &problems) {
            self.note(kind, text, Some(NoteAction::Explain(details)));
        }
        self.partly_read = is_partly_read.then_some(path);
        if let Some((text, details)) = in_plain_words(&report) {
            self.note(NoteKind::Info, text, Some(NoteAction::Explain(details)));
        }
        if !replaced.is_empty() {
            let text = "This project was made with another version of its presets. G-code and limits follow the ones here.";
            let title = "Follows the presets on this computer".into();
            let details = Details { title, sections: vec![("What the file has".into(), replaced)] };
            self.note(NoteKind::Info, text, Some(NoteAction::Explain(details)));
        }
        self.be_careful(mine, digest, false);
    }

    /// Presets that exist only in this project, to be stored with it.
    pub(super) fn embedded_presets(&self) -> Vec<EmbeddedPreset> {
        let own = self.catalog.project_presets().into_iter();
        own.map(|(kind, file)| EmbeddedPreset {
            kind: match kind {
                Kind::Printer => PresetKind::Printer,
                Kind::Process => PresetKind::Process,
                Kind::Filament => PresetKind::Filament,
            },
            json: file.to_json().into(),
        })
        .collect()
    }

    /// The presets that the user would go on with, had there been no file. Nothing in a project from a file counts as their
    /// choice, whatever became of the question about it.
    fn presets_for_next(&mut self) -> rslicer_presets::Selection {
        if let Some(mine) = &self.caution.mine {
            return mine.clone();
        }
        // Presets that the user keeps in their project must not get into another one.
        if risks::has_foreign(self.presets())
            && let Ok(project) = self.without_foreign(presets::fresh)
        {
            return project.presets;
        }
        self.presets().clone()
    }

    pub(super) fn start_new(&mut self) {
        self.catalog.set_project_presets([]);
        self.offers = presets::Cached::default();
        match presets::fresh(&self.catalog, &self.prefs) {
            Ok(project) => self.begin(project, None),
            Err(error) => self.fail(error.to_string()),
        }
    }

    /// Replaces the open project.
    fn begin(&mut self, project: Project, file: Option<PathBuf>) {
        self.viewing = None;
        self.forget_inspection();
        self.matching = None;
        self.end();
        // Whatever is still going on was meant for the project that goes. Files on their way in and out are not.
        self.jobs.stop(|job| !matches!(job.key, JobKey::Independent | JobKey::Write));
        self.number += 1;
        (self.script_question, self.risk_question) = (None, None);
        self.caution = Default::default();
        self.tool = Tool::default();
        (self.ladder, self.ears, self.lettering, self.knife, self.draft) = (None, None, None, None, None);
        self.auto_sliced = None;
        self.engine.forget();
        self.plate = project.document.plates[0].id;
        self.history = History::new(project);
        self.library_steps.clear();
        self.results.clear();
        self.problems.clear();
        self.bounds.clear();
        self.fingerprints.0 = u64::MAX;
        self.selection = Selection::default();
        self.file = file;
        self.partly_read = None;
        self.show_toolpaths = false;
        self.refresh();
        self.requests.push(Request::Frame(self.plate_bounds(self.plate)));
    }
}

/// Gives each plate with something on it the pictures that file managers and printers show.
fn portray(project: &mut Project, photographer: &dyn Photographer) {
    let plates: Vec<PlateId> = project.document.plates.iter().map(|p| p.id).collect();
    for plate in plates {
        let shoot = |view| {
            let picture = photographer.shoot(project, plate, view, &[[512, 512]]).pop()?;
            let mut png = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
            Some(Arc::from(png.into_inner()))
        };
        let pictures =
            Thumbnails { plate: shoot(View::Default), top: shoot(View::Top), ..Default::default() };
        if let Some(plate) = project.document.plates.get_mut(plate) {
            plate.thumbnails = pictures.plate.is_some().then(|| pictures.into());
        }
    }
}

/// The pictures that the printer wants in its files.
pub(super) fn thumbnails(
    photographer: &dyn Photographer,
    print: &rslicer_engine::Print,
    project: &Project,
    plate: PlateId,
) -> Option<String> {
    let format = print.settings.get_or_default(keys::THUMBNAILS_FORMAT);
    let wanted = parse_thumbnails(&print.settings.get_or_default(keys::THUMBNAILS), format)
        .inspect_err(|error| tracing::warn!(%error, "no pictures for the printer"))
        .ok()?;
    let sizes: Vec<_> = wanted.iter().map(|t| [t.width.max(1.0) as u32, t.height.max(1.0) as u32]).collect();
    let pictures = photographer.shoot(project, plate, View::Default, &sizes);
    if pictures.len() != wanted.len() {
        return None;
    }
    let pictures: Vec<_> = wanted.iter().map(|t| t.format).zip(pictures).collect();
    rslicer_gcode::write_thumbnails(&pictures).ok()
}
