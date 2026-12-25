//! From a sliced plate, or a G-code file on show, to something a printer can be sent.

use rslicer_device::{PrinterConfig, SlotFilament, UploadJob, discovery::Found};
use rslicer_formats::Format;
use rslicer_presets::{Library, Model};
use tempfile::TempDir;

use super::*;
use crate::engine::parcel;
use crate::printers::spools::{Need, Spool};

/// A sliced plate at the moment when the user decided what becomes of it. The project may go on changing, or be closed,
/// before that is done.
#[derive(Clone)]
pub struct Finished {
    pub(super) sliced: Arc<Sliced>,
    pub(super) request: SliceRequest,
    pub(super) moment: Moment,
    fingerprint: u64,
}

impl Finished {
    pub(super) fn thumbnails(&self, photographer: &dyn Photographer) -> Option<String> {
        let SliceRequest { project, plate, .. } = &self.request;
        files::thumbnails(photographer, self.sliced.gcode.print()?, project, *plate)
    }
}

/// What the user decided about a print.
pub struct Order {
    /// Id of the connection.
    pub printer: String,
    /// The printer takes `.gcode.3mf`.
    pub is_bundle: bool,
    /// Everything but the file.
    pub job: UploadJob,
    /// Those that the user chose, as they were then.
    pub spools: Vec<Spool>,
    /// The harm that the user knows of and accepts, for files that were not made here. See [`Workspace::inspect`].
    pub accepted: Vec<String>,
}

/// A file that is ready to be sent.
pub struct Parcel {
    pub printer: String,
    pub job: UploadJob,
    /// Holds the file if it was made for this.
    pub folder: Option<Arc<TempDir>>,
    /// What can be skipped later.
    pub sent: Option<Sent>,
    pub spools: Vec<Spool>,
}

/// Printers of Bambu Lab skip objects only on plates with no more than this.
// Orca: PartSkipDialog.cpp::PartSkipDialog::UpdateApplyButtonStatus
const MOST_SKIPPED: usize = 64;

/// The library's name for a printer: connections may only know a code such as `C12`.
pub fn model_name(model: &str) -> &str {
    find_model(model).map_or(model, |model| model.name())
}

pub fn find_model(model: &str) -> Option<Model<'static>> {
    let models = || Library::embedded().vendors().flat_map(|vendor| vendor.models());
    let is_named = |m: &Model| m.name().eq_ignore_ascii_case(model);
    // Several makers may use the same code, but only Bambu Lab's printers introduce themselves by theirs.
    let bambu = || Library::embedded().find_vendor("BBL").into_iter().flat_map(|vendor| vendor.models());
    if model.is_empty() {
        return None;
    }
    models().find(is_named).or_else(|| bambu().find(|m| m.model_id() == model))
}

/// Whether Bambu Lab makes a printer.
fn is_bambu(model: &str) -> bool {
    Library::embedded().find_vendor("BBL").is_some_and(|vendor| vendor.models().any(|m| m.name() == model))
}

impl Workspace {
    /// The plate as it was sliced, unless it was changed since.
    pub fn finished(&self) -> Option<Finished> {
        let plate = self.plate;
        let outcome = self.results.get(&plate).filter(|_| !self.is_viewing() && self.is_sliced(plate))?;
        Some(Finished {
            sliced: outcome.sliced.clone(),
            request: self.job(plate),
            moment: self.moment(),
            fingerprint: outcome.fingerprint,
        })
    }

    pub(super) fn is_current(&self, finished: &Finished) -> bool {
        self.is_open(finished.moment) && self.fingerprint(finished.request.plate) == finished.fingerprint
    }

    /// The settings that the G-code on show was made with, if they are known.
    fn sliced_with(&self) -> Option<&DynamicConfig> {
        self.result(self.plate)?.sliced.gcode.settings()
    }

    /// The printer that the G-code on show is for, if it says so.
    pub fn sliced_for(&self) -> String {
        let settings = self.sliced_with().map(|s| s.get_or_default(keys::PRINTER_MODEL).to_string());
        match settings {
            // The printer of a project can call itself anything.
            Some(_) if !self.is_viewing() => self.printer_model(),
            settings => settings.unwrap_or_default(),
        }
    }

    /// The filaments that the G-code on show needs.
    pub fn needs(&self) -> Vec<Need> {
        let Some(result) = self.result(self.plate) else { return Vec::new() };
        let settings = self.sliced_with();
        let colors = self.filament_colors();
        let map = result.sliced.gcode.print().map(|print| print.tools.filament_map());
        let nozzles = settings.map_or(1, |s| s.get_or_default(keys::NOZZLE_DIAMETER).len());
        let is_bambu = is_bambu(&self.sliced_for());
        let need = |used: &engine::FilamentUse| Need {
            slot: used.slot,
            material: settings
                .map(|s| s.get_or_default(keys::FILAMENT_TYPE).at(used.slot).to_string())
                .unwrap_or_default(),
            color: colors.get(used.slot).copied().unwrap_or([128; 3]),
            grams: used.grams,
            extruder: map.as_ref().and_then(|map| usize::try_from(*map.get(used.slot)? - 1).ok()).map(|e| {
                // Settings count the nozzles of Bambu Lab's printers from the left, the printers from the right.
                if is_bambu && nozzles == 2 { 1 - e.min(1) } else { e }
            }),
        };
        result.sliced.filaments.iter().map(need).collect()
    }

    /// The size of each nozzle that the G-code on show is for, with its number as the printer counts them.
    pub fn nozzles_needed(&self) -> Vec<(usize, f64)> {
        let Some(sizes) = self.sliced_with().and_then(|s| s.get(keys::NOZZLE_DIAMETER)) else {
            return Vec::new();
        };
        let needs = self.needs();
        let is_bambu = is_bambu(&self.sliced_for());
        let count = sizes.len();
        let numbered = sizes.iter().enumerate().map(|(i, size)| {
            // See `needs`.
            (if is_bambu && count == 2 { 1 - i } else { i }, *size)
        });
        // Nobody minds the nozzle that is not used.
        numbered.filter(|(i, _)| count == 1 || needs.iter().any(|need| need.extruder == Some(*i))).collect()
    }

    /// The file on show, if it is not one for the plate of the project.
    pub fn viewed_file(&self) -> Option<&Path> {
        self.viewing.as_ref().map(|viewing| viewing.path.as_path())
    }

    /// The name of the project, or that of the first object as long as it has none.
    // Orca: PartPlate.cpp::PartPlateList::get_plate_name, Plater.cpp::get_export_gcode_filename
    fn job_name(&self) -> String {
        let first = self.document().on_plate(self.plate).find(|(_, copy)| copy.printable);
        match first.filter(|_| self.file.is_none()) {
            // Objects are named after their file.
            Some((object, _)) => match object.name.rsplit_once('.') {
                Some((name, ending))
                    if Format::of(Path::new(&*object.name)).is_some() && !ending.contains(' ') =>
                {
                    name.to_owned()
                }
                _ => object.name.to_string(),
            },
            None => self.name(),
        }
    }

    /// A name for the file on the printer.
    pub fn remote_name(&self, is_bundle: bool) -> String {
        let name = match self.viewed_file() {
            Some(path) => file_name(path),
            None if is_bundle => {
                let plate = match self.document().plates.len() {
                    1 => String::new(),
                    _ => format!(" - {}", self.document().plate_name(self.plate)),
                };
                format!("{}{plate}.gcode.3mf", self.job_name())
            }
            None => self.gcode_name(),
        };
        name.replace(['/', '\\', ':', '"', '<', '>', '|', '?', '*'], "-")
    }

    /// Prepares a file for a printer. It arrives in [`Workspace::parcels`].
    pub fn dispatch(&mut self, order: Order) {
        if let Some(viewing) = &self.viewing {
            let Order { printer, mut job, spools, accepted, .. } = order;
            // Every way to a printer leads through here.
            let Some(Look::Done(inspected)) = self.look_for(&printer) else {
                return self.fail("The file was not sent, because it was not checked for this printer.");
            };
            if inspected.harms.iter().any(|harm| !accepted.contains(harm)) {
                return self.fail("The file was not sent, because it can harm the printer.");
            }
            job.file.clone_from(&inspected.file);
            job.plate = viewing.package.as_ref().map(|package| package.plate as u32 - 1);
            self.parcels.push(Parcel {
                printer,
                job,
                folder: Some(inspected.folder.clone()),
                sent: None,
                spools,
            });
            return;
        }
        match self.finished() {
            Some(finished) => self.check_scripts(finished, scripts::Held::Send(order.into())),
            None => self.fail("The plate was not sent, because it has to be sliced again first."),
        }
    }

    pub(super) fn pack_order(&mut self, finished: Finished, order: Order, scripting: engine::Scripting) {
        let Order { printer, is_bundle, mut job, spools, .. } = order;
        let (engine, photographer) = (self.engine.clone(), self.photographer.clone());
        self.jobs.start(JobKey::Write, "Preparing the file", move |ctx| {
            let thumbnails = photographer.and_then(|photographer| finished.thumbnails(&*photographer));
            let Finished { sliced, request, .. } = finished;
            job.plate = is_bundle
                .then(|| request.project.document.plates.index_of(request.plate).unwrap_or(0) as u32);
            let thumbnails = thumbnails.unwrap_or_default();
            let packed = engine.guarded_writing(ctx, |ctx| {
                parcel::pack(&request, &sliced, &thumbnails, is_bundle, &scripting, ctx)
            });
            Done::Packed(packed.map(|parcel| {
                job.file = parcel.file;
                let sent = sent_objects(&sliced, &job.remote_name, &request.volume);
                Parcel { printer, job, folder: Some(Arc::new(parcel.folder)), sent, spools }
            }))
        });
    }

    // ---- What printers know ----

    /// The preset that fits what a printer says about a spool.
    pub fn filament_of(&self, offers: &[Offer], spool: &rslicer_device::FilamentSlot) -> Option<String> {
        self.filament_like(offers, rslicer_presets::preset_filament_id(&spool.preset_id), &spool.material)
    }

    /// What to tell a printer of Bambu Lab about a spool with the filament of a preset.
    // Orca: AMSMaterialsSetting.cpp::AMSMaterialsSetting::on_select_ok
    pub fn slot_filament(&self, name: &str, [r, g, b]: [u8; 3]) -> Result<SlotFilament, PresetError> {
        let entry =
            self.catalog.find(Kind::Filament, name).ok_or_else(|| PresetError::Unknown(name.into()))?;
        let id = rslicer_presets::bambu_filament_id(entry.filament_id()).to_owned();
        let setting_id = match &entry {
            rslicer_presets::Entry::System(preset) => preset.setting_id().unwrap_or_default(),
            // Only the cloud gives presets of users one, and the printer does without.
            rslicer_presets::Entry::Own(_) => String::new(),
        };
        let material = entry.material().to_string();
        let filament = Choice::from(entry.preset()?);
        let celsius = |key: rslicer_config::Key<_>| {
            let list: rslicer_config::List<i32> = filament.get(key).unwrap_or_default();
            list.first().map_or(0, |celsius| (*celsius).clamp(0, 500) as u16)
        };
        Ok(SlotFilament {
            material,
            color: [r, g, b, 255],
            preset_id: id,
            setting_id,
            nozzle_range: (
                celsius(keys::NOZZLE_TEMPERATURE_RANGE_LOW),
                celsius(keys::NOZZLE_TEMPERATURE_RANGE_HIGH),
            ),
        })
    }

    /// Offers the presets of a printer that was just connected, unless it is in use already.
    pub fn suggest_presets(&mut self, connection: &PrinterConfig) {
        let Some(model) = find_model(&connection.model) else { return };
        if self.printer_model() == model.name() {
            return;
        }
        if self.needs_printer() {
            // There is nothing to lose, and this is what the user would do next.
            self.add_printer(model, &usual_nozzle(model));
            return;
        }
        let text = format!("This project is for {}", self.printer_model());
        self.note(NoteKind::Info, text, Some(NoteAction::UsePrinter(model.name().into())));
    }

    pub(super) fn use_printer(&mut self, name: &str) {
        if let Some(model) = find_model(name) {
            self.add_printer(model, &usual_nozzle(model));
        }
    }

    /// Takes the filaments that are in a printer into the project, in their order.
    // Orca: Sidebar::sync_ams_list
    pub fn adopt_spools(&mut self, spools: &[Spool]) {
        let offers = self.all_filaments();
        let loaded: Vec<&Spool> =
            spools.iter().filter(|s| s.filament.loaded && !s.filament.material.is_empty()).collect();
        let mut chosen: Vec<(String, Option<[u8; 3]>)> = Vec::new();
        let mut unknown = Vec::new();
        for spool in &loaded {
            let own = rslicer_presets::preset_filament_id(&spool.filament.preset_id);
            let color = spool.filament.colors.first().map(|[r, g, b, _]| [*r, *g, *b]);
            match self.filament_like(&offers, own, &spool.filament.material) {
                Some(name) => chosen.push((name, color)),
                None => unknown.push(format!("{}: {}", spool.name, spool.filament.material)),
            }
        }
        if chosen.is_empty() {
            return self.fail("The printer does not know which filaments are loaded.");
        }
        self.set_filaments(&chosen);
        self.note(
            NoteKind::Success,
            format!("Took over {} from the printer", counted(chosen.len(), "filament")),
            Some(NoteAction::Undo),
        );
        if !unknown.is_empty() {
            let sections = vec![("There is no preset that fits".into(), unknown)];
            let details = Details { title: "Filaments left out".into(), sections };
            self.note(NoteKind::Info, "Some filaments were left out", Some(NoteAction::Explain(details)));
        }
    }

    /// The preset with an id, else a generic one of the material.
    fn filament_like(&self, offers: &[Offer], id: &str, material: &str) -> Option<String> {
        let fitting = || offers.iter().filter_map(|o| self.catalog.get(Kind::Filament, &o.name));
        let same = |entry: &rslicer_presets::Entry| !id.is_empty() && entry.filament_id() == id;
        let of_material = |entry: &rslicer_presets::Entry| entry.material().eq_ignore_ascii_case(material);
        let generic =
            |entry: &rslicer_presets::Entry| of_material(entry) && entry.name().starts_with("Generic");
        let entry = fitting().find(same).or_else(|| fitting().find(generic));
        entry.or_else(|| fitting().find(of_material)).map(|entry| entry.name().to_owned())
    }
}

/// `None` if there is nothing to choose from.
fn sent_objects(sliced: &Sliced, name: &str, volume: &BuildVolume) -> Option<Sent> {
    let print = sliced.gcode.print()?;
    // The names in the G-code are for firmware, these are the user's.
    let names = print.slice_info(1).objects;
    if !(2..=MOST_SKIPPED).contains(&names.len()) || names.len() != print.labels.len() {
        return None;
    }
    let bounds = volume.bounds();
    let edges = [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y].map(|v| v as f32);
    let objects = names.into_iter().zip(&print.labels).map(|(object, label)| SentObject {
        number: label.number,
        name: object.name,
        outline: label.outline.iter().map(|at| at.as_vec2().to_array()).collect(),
    });
    Some(Sent { name: name.into(), bed: edges, objects: objects.collect(), print: String::new() })
}

/// The nozzle to suggest: 0.4 mm if there is one.
pub fn usual_nozzle(model: Model) -> String {
    let mut variants = model.variants();
    let first = variants.next().unwrap_or("0.4");
    std::iter::once(first).chain(variants).find(|v| *v == "0.4").unwrap_or(first).to_owned()
}

/// Whether a printer that announced itself is one the user has already.
pub fn is_known(found: &Found, mine: &[PrinterConfig]) -> bool {
    mine.iter().any(|own| {
        own.kind == found.kind
            && (own.address == found.address || !own.serial.is_empty() && own.serial == found.serial)
    })
}
