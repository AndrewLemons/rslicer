//! A look at G-code that was not made here, before it goes to a printer.

use std::fs::File;
use std::io::BufReader;

use rslicer_device::PrinterConfig;
use rslicer_engine::inspect::{Found, Harm, InspectError, LONGEST, Machine};
use rslicer_formats::threemf::{Package, write_anew};
use rslicer_gcode::{Change, Effect, Heater, Probe};
use rslicer_mesh::Monitor;
use rslicer_presets::{Library, Origin, Preset, SystemPreset, trusted};
use tempfile::TempDir;

use super::sending::{find_model, usual_nozzle};
use super::*;
use crate::jobs::JobCtx;

/// The file on show, looked through for one printer.
pub struct Inspected {
    /// What would harm the printer, each in a sentence.
    pub harms: Vec<String>,
    /// What it changes in the printer without danger, in a sentence.
    pub note: Option<String>,
    /// It is known what printer it is. Otherwise only what holds for all could be checked.
    pub is_known: bool,
    /// The file as it was then. This is what is sent, so nobody can put another one in its place. A package is written anew
    /// from what was checked, so that the printer cannot find something else in it.
    pub(super) file: PathBuf,
    pub(super) folder: Arc<TempDir>,
}

/// How far that is.
#[derive(Clone)]
pub enum Look {
    Running,
    Done(Arc<Inspected>),
    Failed(String),
}

pub(super) struct Inspection {
    /// Id and model of the printer, and the preset that stands for it.
    of: [String; 3],
    look: Look,
}

/// What a file is held against.
struct Judge {
    /// `None` if nobody said what printer it is.
    printer: Option<Choice>,
    model: String,
    own_filaments: Vec<Arc<Preset>>,
}

/// What is known about a printer that files are sent to.
enum Behind<'a> {
    Unknown,
    Mine(&'a Preset),
    Shipped(SystemPreset<'static>),
}

impl Behind<'_> {
    fn key(&self, connection: &PrinterConfig) -> [String; 3] {
        let name = match self {
            Self::Unknown => "",
            Self::Mine(preset) => &preset.name,
            Self::Shipped(preset) => preset.name(),
        };
        [connection.id.clone(), connection.model.clone(), name.to_owned()]
    }

    fn choice(&self) -> Option<Choice> {
        match self {
            Self::Unknown => None,
            Self::Mine(preset) => Some((*preset).clone().into()),
            Self::Shipped(preset) => Some(Preset::from_system(*preset).ok()?.into()),
        }
    }
}

impl Workspace {
    /// What is known about the file on show for a printer. Starts to look if nobody has yet.
    pub fn inspect(&mut self, connection: &PrinterConfig) -> Look {
        let Some(viewing) = &self.viewing else { return Look::Failed("There is no file to look at.".into()) };
        let path = viewing.path.clone();
        let behind = self.printer_behind(connection);
        let of = behind.key(connection);
        if let Some(inspection) = self.inspection.as_ref().filter(|inspection| inspection.of == of) {
            return inspection.look.clone();
        }
        let printer = behind.choice();
        let model = printer.as_ref().map(|p| p.get_or_default(keys::PRINTER_MODEL).to_string());
        let own_filaments = printer.as_ref().map(|p| self.own_filaments(p)).unwrap_or_default();
        let judge = Judge { printer, model: model.unwrap_or_default(), own_filaments };
        self.inspection = Some(Inspection { of: of.clone(), look: Look::Running });
        self.jobs.start(JobKey::Inspect, "Checking the file", move |ctx| {
            Done::Inspected(of, judge.look(&path, ctx))
        });
        Look::Running
    }

    /// The result for a connection as it is now.
    pub(super) fn look_for(&self, printer: &str) -> Option<Look> {
        let connection = self.prefs.connections.iter().find(|connection| connection.id == printer)?;
        let inspection = self
            .inspection
            .as_ref()
            .filter(|inspection| inspection.of == self.printer_behind(connection).key(connection))?;
        Some(inspection.look.clone())
    }

    pub(super) fn inspected(&mut self, of: [String; 3], result: Result<Inspected, EngineError>) {
        if let Some(inspection) = self.inspection.as_mut().filter(|inspection| inspection.of == of) {
            inspection.look = match result {
                Ok(inspected) => Look::Done(Arc::new(inspected)),
                Err(error) => Look::Failed(error.to_string()),
            };
        }
    }

    /// Forgets what is known about the file on show, because it is another one now.
    pub(super) fn forget_inspection(&mut self) {
        self.jobs.cancel(JobKey::Inspect);
        self.inspection = None;
    }

    /// The preset that says what a connected printer can do. The one in use, if it is for the same model or if nobody said what
    /// model the printer is.
    fn printer_behind(&self, connection: &PrinterConfig) -> Behind<'_> {
        // Whatever a project brought says nothing about the printer on the desk.
        let mine = trusted(&self.presets().printer).filter(|preset| preset.origin != Origin::Default);
        let Some(model) = find_model(&connection.model) else {
            return mine.filter(|_| connection.model.is_empty()).map_or(Behind::Unknown, Behind::Mine);
        };
        if let Some(mine) =
            mine.filter(|mine| *mine.config.get_or_default(keys::PRINTER_MODEL) == *model.name())
        {
            return Behind::Mine(mine);
        }
        let nozzle = usual_nozzle(model);
        let preset = model.printers().find(|preset| preset.variant() == nozzle);
        preset.map_or(Behind::Unknown, Behind::Shipped)
    }

    fn own_filaments(&self, printer: &Choice) -> Vec<Arc<Preset>> {
        let mut own = self
            .catalog
            .own(Kind::Filament)
            .filter(|stored| matches!(stored.preset.origin, Origin::User))
            .peekable();
        if own.peek().is_none() {
            return Vec::new();
        }
        let fit = self.catalog.fit(printer);
        let own = own.filter(|stored| fit.accepts(rslicer_presets::Entry::Own(stored)));
        own.map(|stored| stored.preset.clone()).collect()
    }

    /// The size of the nozzle in the preset that is in use, if that is for this model.
    pub fn usual_nozzles(&self, connection: &PrinterConfig) -> Vec<f64> {
        let printer = &self.presets().printer;
        let is_it = find_model(&connection.model).is_some_and(|model| *model.name() == *self.printer_model());
        let mine = trusted(printer).filter(|_| is_it);
        mine.map(|preset| preset.config.get_or_default(keys::NOZZLE_DIAMETER).to_vec()).unwrap_or_default()
    }
}

impl Judge {
    fn look(self, path: &Path, ctx: &JobCtx) -> Result<Inspected, EngineError> {
        let read = |source| EngineError::Read { path: path.into(), source };
        let folder = tempfile::Builder::new().prefix("rslicer-").tempdir().map_err(read)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let is_package = name.ends_with(".3mf");
        let file = folder.path().join(if is_package { "plate.gcode.3mf" } else { "plate.gcode" });
        let unreadable = |error| crate::engine::open::failed(path, error, false);
        if is_package {
            // Nothing else may see it before it is written again.
            let raw = folder.path().join("raw");
            std::fs::copy(path, &raw).map_err(read)?;
            let cancelled = || ctx.check().is_err();
            write_anew(&raw, &file, Monitor { cancelled: Some(&cancelled), ..Monitor::default() })
                .map_err(unreadable)?;
            std::fs::remove_file(raw).map_err(read)?;
        } else {
            std::fs::copy(path, &file).map_err(read)?;
        }
        ctx.check()?;
        let machine = match &self.printer {
            Some(printer) => Machine::of(Library::embedded(), printer, &self.own_filaments)
                .map_err(|error| EngineError::Other(error.to_string()))?,
            None => Machine::unknown(),
        };
        let mut found = Vec::new();
        let mut models = Vec::new();
        let mut harms = Vec::new();
        let mut left = LONGEST;
        let unread = |error: InspectError| match error {
            InspectError::Cancelled => EngineError::Cancelled(crate::jobs::Cancelled),
            error => EngineError::Other(format!("The file cannot be checked: {error}")),
        };
        let is_wanted = || ctx.check().is_ok();
        let model_of =
            |probe: Probe| probe.config.map(|config| config.get_or_default(keys::PRINTER_MODEL).to_string());
        if is_package {
            let package = Package::open_on_disk(&file).map_err(unreadable)?;
            // The printer has all of them, and offers each.
            for plate in package.gcode_plates() {
                let missing = || EngineError::Other(format!("The G-code for plate {plate} cannot be read."));
                let source = || package.gcode(plate).ok_or_else(missing);
                models.extend(model_of(Probe::of_stream(source()?).map_err(read)?));
                let source = BufReader::with_capacity(1 << 18, source()?);
                let of_plate = machine.inspect(source, &mut left, is_wanted).map_err(unread)?;
                found.extend(of_plate.into_iter().map(|found| (Some(plate), found)));
            }
            // Printers of Bambu Lab go by this.
            models.extend(package.sliced().into_iter().flatten().map(|info| info.printer_model));
            if package.gcode_plates().len() < 2 {
                found.iter_mut().for_each(|(plate, _)| *plate = None);
            }
        } else {
            let mut source = File::open(&file).map_err(read)?;
            models.extend(model_of(Probe::new(&mut source).map_err(read)?));
            std::io::Seek::rewind(&mut source).map_err(read)?;
            let source = BufReader::with_capacity(1 << 18, source);
            let found_here = machine.inspect(source, &mut left, is_wanted).map_err(unread)?;
            found.extend(found_here.into_iter().map(|found| (None, found)));
        }
        let mut others: Vec<String> =
            models.iter().map(|model| sending::model_name(model).to_owned()).collect();
        others.retain(|model| !model.is_empty() && *model != self.model && !self.model.is_empty());
        others.sort();
        others.dedup();
        harms.extend(others.iter().take(3).map(|other| format!("It was made for the {}.", short(other))));
        // The worst of each kind, or there would be a list for each plate.
        let (changes, mut found): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|(_, found)| matches!(found.harm, Harm::Changes(_)));
        let (notes, dangers): (Vec<_>, Vec<_>) =
            changes.into_iter().partition(|(_, found)| found.harm.is_note());
        found.sort_by(|(_, a), (_, b)| {
            a.harm.kind().cmp(&b.harm.kind()).then(b.harm.degree().total_cmp(&a.harm.degree()))
        });
        found.dedup_by_key(|(_, found)| found.harm.kind());
        harms.extend(found.iter().map(|(plate, found)| in_words(*plate, found)));
        harms.extend(changes_in_words(&dangers).map(|changes| {
            format!("It changes the printer itself, so that it can crash or overheat, also later: {changes}.")
        }));
        let note = changes_in_words(&notes)
            .map(|changes| format!("It changes settings of the printer itself: {changes}."));
        Ok(Inspected { harms, note, is_known: machine.is_known(), file, folder: Arc::new(folder) })
    }
}

/// "its offsets (M206, line 3), the limits of its axes (M211, line 9)".
fn changes_in_words(found: &[(Option<usize>, Found)]) -> Option<String> {
    let mut known: Vec<Change> = Vec::new();
    let mut all = Vec::new();
    for (plate, found) in found {
        // Once is enough for all plates.
        let Harm::Changes(change) = found.harm else { continue };
        if known.contains(&change) {
            continue;
        }
        known.push(change);
        let what = match change.effect {
            Effect::Offset => "its offsets",
            Effect::Axes => "how far its axes move",
            Effect::Limits => "the limits of its axes",
            Effect::Units => "the unit of temperatures",
            Effect::Sensors => "how it measures and limits temperatures",
            Effect::Heaters => "how it controls its heaters",
            Effect::Cold => "extrusion with a cold nozzle",
            Effect::Flow => "how much it extrudes",
            Effect::Flood => "how much it extrudes, to more than twice of it",
            Effect::Speed => "how fast it prints",
            Effect::Motors => "the current of its motors",
            Effect::Stored => "what it has stored",
            Effect::Firmware => "its firmware",
            Effect::Files => "files that are stored on it",
            Effect::Network => "how it is reached",
        };
        all.push(format!("{what} ({}, {})", change.code, place(*plate, found.line)));
    }
    (!all.is_empty()).then(|| all.join(", "))
}

fn place(plate: Option<usize>, line: u64) -> String {
    let plate = plate.map_or(String::new(), |plate| format!("plate {plate}, "));
    format!("{plate}line {line}")
}

fn in_words(plate: Option<usize>, Found { harm, line, z, .. }: &Found) -> String {
    let text = match harm {
        Harm::Below { .. } => match -z {
            depth if depth < 0.05 => "It prints without any distance to the bed".into(),
            depth => format!("It drives the nozzle {depth:.1} mm below the surface of the bed"),
        },
        Harm::Hot { heater, celsius, most } => {
            let what = match heater {
                Heater::Nozzle => "the nozzle",
                Heater::Bed => "the bed",
                Heater::Chamber => "the chamber",
            };
            format!(
                "It heats {what} to {celsius:.0} °C. Filaments for this printer need no more than {most:.0} °C"
            )
        }
        Harm::Outside { feature: Some(_), beyond } => {
            format!("It prints {beyond:.1} mm out of the printable space")
        }
        Harm::Outside { feature: None, beyond } => {
            format!("It moves the nozzle {beyond:.0} mm further than this printer usually goes")
        }
        Harm::Excluded { .. } => "It prints where the printer needs the space for something else".into(),
        Harm::Heap { filament } => {
            format!("It pushes {filament:.0} mm of filament out in one place, which can bury the nozzle")
        }
        Harm::Unclear => {
            "It has commands that cannot be read reliably, so the printer may do something else than was checked"
                .into()
        }
        Harm::Changes(change) => format!("It changes the printer with {}", change.code),
    };
    format!("{text} ({}).", place(plate, *line))
}

#[cfg(test)]
mod tests {
    use rslicer_device::UploadJob;
    use rslicer_formats::threemf::{Export, SliceInfo, SlicedPlate};
    use rslicer_model::Document;

    use super::super::tests::{settle, workspace};
    use super::*;
    use crate::printers::pretend;

    fn viewing(path: &Path) -> Workspace {
        let mut w = workspace();
        w.prefs.connections = vec![pretend::config("p1s", "Workshop")];
        w.open(path, None);
        settle(&mut w);
        assert!(w.is_viewing(), "{:?}", w.notes);
        w
    }

    /// What is said about a file for the printer.
    fn look(w: &mut Workspace) -> Look {
        let connection = w.prefs.connections[0].clone();
        w.inspect(&connection);
        settle(w);
        w.inspect(&connection)
    }

    fn harms(w: &mut Workspace) -> Vec<String> {
        match look(w) {
            Look::Done(inspected) => inspected.harms.clone(),
            Look::Running => panic!("it goes on forever"),
            Look::Failed(error) => panic!("{error}"),
        }
    }

    fn send(w: &mut Workspace, accepted: Vec<String>) -> Option<Parcel> {
        let job = UploadJob::default();
        w.dispatch(Order { printer: "p1s".into(), is_bundle: false, job, spools: Vec::new(), accepted });
        w.parcels.pop()
    }

    const MOVES: &str = "G28\nG1 X100 Y100 Z0.2\nG1 X120 E1\n";

    #[test]
    fn harmful_files_need_a_yes_for_each_harm() {
        let folder = tempfile::tempdir().unwrap();
        for (text, said) in [
            ("G1 Z-9", "9.0 mm below"),
            ("M104 S400", "the nozzle to 400 °C"),
            ("M140 S190", "the bed to 190 °C"),
            ("M191 S150", "the chamber to 150 °C"),
            (";LAYER_CHANGE\n;TYPE:Outer wall\nG1 X300 E2", "out of the printable space"),
            ("G1 X500", "further than this printer"),
            ("G1 Z5 Z1", "cannot be read reliably"),
            ("G1 X50 Z -9", "cannot be read reliably"),
            ("M98 P1", "files that are stored on it (M98, line 4)"),
            ("M997", "its firmware (M997, line 4)"),
            ("G1 Z-0.2\nG1 X130 E1", "0.2 mm below"),
            ("M851 Z-3\nM500\nM211 S0", "its offsets (M851, line 4), the limits of its axes (M211, line 6)."),
            ("M149 K", "the unit of temperatures (M149, line 4)"),
            (
                "; generated by OrcaSlicer 2.5.4\n; CONFIG_BLOCK_START\n; printer_model = Elegoo OrangeStorm Giga\n; CONFIG_BLOCK_END",
                "made for the Elegoo OrangeStorm Giga",
            ),
        ] {
            let path = folder.path().join("lamp.gcode");
            // Enough of them that the settings count as such.
            let more = "; layer_height = 0.2\n".repeat(100);
            let text = text.replace("; printer_model", &format!("{more}; printer_model"));
            std::fs::write(&path, format!("{MOVES}{text}\n")).unwrap();
            let mut w = viewing(&path);
            assert!(send(&mut w, Vec::new()).is_none(), "nobody has looked");
            let harms = harms(&mut w);
            assert!(harms.len() == 1 && harms[0].contains(said), "{text}: {harms:?}");
            assert!(send(&mut w, Vec::new()).is_none());
            assert!(send(&mut w, vec!["It has something else.".into()]).is_none());
            assert!(send(&mut w, harms).is_some());
        }
    }

    #[test]
    fn harmless_files_are_sent_as_they_were_checked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lamp.gcode");
        let text = format!("{MOVES}M302 P1\nM301 P20\n");
        std::fs::write(&path, &text).unwrap();
        let mut w = viewing(&path);
        assert_eq!(harms(&mut w), Vec::<String>::new());
        let Look::Done(inspected) = look(&mut w) else { panic!() };
        let note = "It changes settings of the printer itself: extrusion with a cold nozzle (M302, line 4), how it controls \
                    its heaters (M301, line 5).";
        assert_eq!(inspected.note.as_deref(), Some(note));
        drop(inspected);
        std::fs::write(&path, "M104 S400").unwrap();
        let parcel = send(&mut w, Vec::new()).unwrap();
        assert_eq!(std::fs::read_to_string(&parcel.job.file).unwrap(), text);
        // It has to last until it arrived, and no longer.
        w.close_view();
        assert!(parcel.job.file.exists());
        let file = parcel.job.file.clone();
        drop(parcel);
        assert!(!file.exists());
        assert!(send(&mut w, Vec::new()).is_none());
        // The same name again is another file.
        std::fs::write(&path, format!("{MOVES}M104 S400")).unwrap();
        w.open(&path, None);
        settle(&mut w);
        assert_eq!(harms(&mut w).len(), 1);
        // Another printer in its place, too.
        w.prefs.connections[0].model = "Bambu Lab A1 mini".into();
        assert!(send(&mut w, vec![]).is_none());
    }

    #[test]
    fn what_was_sliced_here_is_fine_as_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cube.gcode");
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Slice);
        settle(&mut w);
        w.export_gcode(w.finished().unwrap(), &path);
        settle(&mut w);
        let mut w = viewing(&path);
        w.prefs.connections[0].model = w.printer_model();
        assert_eq!(harms(&mut w), Vec::<String>::new());
    }

    #[test]
    fn unknown_printers_are_said_to_be_unknown() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lamp.gcode");
        std::fs::write(&path, format!("{MOVES}M104 S400\nG1 X900")).unwrap();
        let mut w = viewing(&path);
        w.prefs.connections[0].model = "Something of my own".into();
        let Look::Done(inspected) = look(&mut w) else { panic!("it can be read") };
        assert!(!inspected.is_known && inspected.harms.len() == 1);
    }

    #[test]
    fn every_plate_of_a_file_is_checked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("both.gcode.3mf");
        let mut document = Document::default();
        document.add_plate();
        let mut export = Export::new(&document, None);
        for (plate, more) in [(1, ""), (2, "M104 S400\n")] {
            export.sliced.push(SlicedPlate {
                info: SliceInfo { plate, printer_model: "N1".into(), ..Default::default() },
                gcode: Box::new(std::io::Cursor::new(format!("{MOVES}{more}").into_bytes())),
                layout: None,
            });
        }
        export.is_only_gcode = true;
        export.save(&path).unwrap();
        let harms = self::harms(&mut viewing(&path));
        assert!(harms[0].contains("made for the Bambu Lab A1 mini"), "{harms:?}");
        assert!(harms[1].contains("400 °C") && harms[1].contains("plate 2, line 4"), "{harms:?}");
        // Two files under one name: the printer only gets the one that was checked.
        let mut data = std::fs::read(&path).unwrap();
        for at in 0..data.len() - 13 {
            if &data[at..at + 13] == b"plate_2.gcode" {
                data[at + 6] = b'1';
            }
        }
        std::fs::write(&path, data).unwrap();
        let mut w = viewing(&path);
        let harms = self::harms(&mut w);
        assert!(harms.len() == 2 && harms[1].contains("400 °C"), "{harms:?}");
        let parcel = send(&mut w, harms).unwrap();
        let sent = std::fs::read(&parcel.job.file).unwrap();
        let count = |name: &[u8]| sent.windows(name.len()).filter(|part| *part == name).count();
        // Before its contents, in the list, and with its checksum. The settings of the plates name it too, but packed.
        assert_eq!((count(b"plate_1.gcode"), count(b"plate_2.gcode")), (4, 0));
        assert_eq!(std::fs::read_dir(parcel.job.file.parent().unwrap()).unwrap().count(), 1);
    }
}
