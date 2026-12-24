//! From a sliced plate, or a G-code file on show, to something a printer can be sent.

use rslicer_device::{PrinterConfig, UploadJob, discovery::Found};
use rslicer_presets::{Library, Model};
use tempfile::TempDir;

use super::*;
use crate::engine::parcel;
use crate::printers::spools::{Need, Spool};

/// What the user decided about a print.
pub struct Order {
    /// Id of the connection.
    pub printer: String,
    /// The printer takes `.gcode.3mf`.
    pub is_bundle: bool,
    /// Everything but the file.
    pub job: UploadJob,
}

/// A file that is ready to be sent.
pub struct Parcel {
    pub printer: String,
    pub job: UploadJob,
    /// Holds the file if it was made for this.
    pub folder: Option<TempDir>,
}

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
    /// The settings that the G-code on show was made with, if they are known.
    fn sliced_with(&self) -> Option<&DynamicConfig> {
        self.result(self.plate)?.sliced.gcode.settings()
    }

    /// The printer that the G-code on show is for, if it says so.
    pub fn sliced_for(&self) -> String {
        self.sliced_with().map(|s| s.get_or_default(keys::PRINTER_MODEL).to_string()).unwrap_or_default()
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

    /// The file on show, if it is not one for the plate of the project.
    pub fn viewed_file(&self) -> Option<&Path> {
        self.viewing.as_ref().map(|viewing| viewing.path.as_path())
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
                format!("{}{plate}.gcode.3mf", self.name())
            }
            None => self.gcode_name(),
        };
        name.replace(['/', '\\', ':', '"', '<', '>', '|', '?', '*'], "-")
    }

    /// Prepares a file for a printer. It arrives in [`Workspace::parcels`].
    pub fn dispatch(&mut self, order: Order) {
        if let Some(viewing) = &self.viewing {
            let Order { printer, mut job, .. } = order;
            job.file.clone_from(&viewing.path);
            job.plate = viewing.package.as_ref().map(|package| package.plate as u32 - 1);
            self.parcels.push(Parcel { printer, job, folder: None });
            return;
        }
        if let Some((scripts::Held::Send(order), scripting)) =
            self.may_run_scripts(scripts::Held::Send(order))
        {
            self.pack_order(order, scripting);
        }
    }

    pub(super) fn pack_order(&mut self, order: Order, scripting: engine::Scripting) {
        let Order { printer, is_bundle, mut job } = order;
        let Some(outcome) = self.results.get(&self.plate) else { return };
        let (sliced, request) = (outcome.sliced.clone(), self.job(self.plate));
        let photographer = self.photographer.clone();
        self.jobs.start(JobKey::Independent, "Preparing the file", move |ctx| {
            let thumbnails = photographer.and_then(|photographer| {
                files::thumbnails(&*photographer, sliced.gcode.print()?, &request.project, request.plate)
            });
            job.plate = is_bundle
                .then(|| request.project.document.plates.index_of(request.plate).unwrap_or(0) as u32);
            let packed =
                parcel::pack(&request, &sliced, &thumbnails.unwrap_or_default(), is_bundle, &scripting, ctx);
            Done::Packed(packed.map(|parcel| {
                job.file = parcel.file;
                Parcel { printer, job, folder: Some(parcel.folder) }
            }))
        });
    }

    // ---- What printers know ----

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
