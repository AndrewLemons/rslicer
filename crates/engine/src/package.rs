//! Packages for printers: `.gcode.3mf` files with the G-code of plates, its checksum, and what the printer shows and
//! checks before it prints. Printers of Bambu Lab take nothing else over the network.
//!
//! ```no_run
//! # fn f(document: &rslicer_model::Document, plate: rslicer_model::PlateId, print: &rslicer_engine::Print)
//! # -> Result<(), Box<dyn std::error::Error>> {
//! use rslicer_engine::package::{PackedPlate, save_package};
//!
//! let gcode = std::fs::File::open("plate_1.gcode")?;
//! let plate = PackedPlate { plate, print, gcode: Box::new(gcode), pictures: None };
//! save_package(document, vec![plate], "plate_1.gcode.3mf".as_ref(), rslicer_mesh::Monitor::NONE)?;
//! # Ok(()) }
//! ```

use std::io::{Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;

use rslicer_config::enums::{BedType, ExtruderType, Kinematics, NozzleFlow, PrintSequence, TimelapseMode};
use rslicer_config::mixed::MixedFilaments;
use rslicer_config::{ConfigEnum, DynamicConfig, Lookup, keys, queries};
use rslicer_formats::FormatError;
use rslicer_formats::threemf::{
    Export, LayerFilaments, MixedFilament, Sequence, SliceInfo, SlicedObject, SlicedPlate, UsedFilament,
    UsedNozzle, Warning,
};
use rslicer_geometry::{Aabb, Rect, glam::DVec2};
use rslicer_mesh::Monitor;
use rslicer_model::{BuildVolume, Document, InstanceId, PlateId, Thumbnails};
use rslicer_plan::sequence;
use rslicer_presets::{Kind, Libraries, Section};
use rslicer_print::LayerId;
use serde_json::json;

use crate::Print;
use crate::pictures::{PictureError, package_pictures};
use crate::plate::Plate;
use crate::print::{avoid, complete_groups};
use crate::snapshot::Snapshot;

/// The result of slicing a plate, to go in a package.
pub struct PackedPlate<'a> {
    pub plate: PlateId,
    pub print: &'a Print,
    /// The finished file, after any scripts of the user. It is copied as it is.
    pub gcode: Box<dyn Read + 'a>,
    /// Without them, pictures of the plate in `document` are drawn.
    pub pictures: Option<Thumbnails>,
}

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("the project does not have the plate that was sliced")]
    NoPlate,
    #[error("there is no G-code to pack")]
    Empty,
    #[error(transparent)]
    Picture(#[from] PictureError),
    #[error(transparent)]
    Format(#[from] FormatError),
}

/// Writes a package for a printer. If that fails or is cancelled, what was there before stays.
pub fn save_package(
    document: &Document,
    plates: Vec<PackedPlate>,
    path: &Path,
    monitor: Monitor,
) -> Result<(), PackageError> {
    with_export(document, plates, monitor, |export| export.save(path))
}

/// As [`save_package`], to memory or anything else.
pub fn write_package<W: Write + Seek>(
    document: &Document,
    plates: Vec<PackedPlate>,
    out: W,
    monitor: Monitor,
) -> Result<W, PackageError> {
    with_export(document, plates, monitor, |export| export.write(out))
}

// Orca: Plater.cpp::Plater::send_gcode, bbs_3mf.cpp::_BBS_3MF_Exporter::_save_model_to_file with SkipModel
fn with_export<T>(
    document: &Document,
    plates: Vec<PackedPlate>,
    monitor: Monitor,
    write: impl FnOnce(Export) -> Result<T, FormatError>,
) -> Result<T, PackageError> {
    // Shares everything with the original but the pictures.
    let mut document = document.clone();
    // As the project has them. The G-code says what became of them.
    let mut settings = (*plates.first().ok_or(PackageError::Empty)?.print.facts.settings).clone();
    let count = settings.get(keys::MATERIAL_TYPE).map_or(1, |types| types.len());
    complete_groups(&mut settings, count);
    let mut sliced = Vec::with_capacity(plates.len());
    for PackedPlate { plate, print, gcode, pictures } in plates {
        let index = document.plates.index_of(plate).ok_or(PackageError::NoPlate)?;
        let pictures = pictures.map_or_else(|| package_pictures(&document, plate, &print.settings), Ok)?;
        let packed = document.plates.at_mut(index);
        packed.thumbnails = Some(pictures.into());
        if packed.settings.get(keys::PROJECT_FILAMENT_ASSIGNMENT).is_none() {
            let mode = settings.get_or_default(keys::PROJECT_FILAMENT_ASSIGNMENT);
            packed.settings.set(keys::PROJECT_FILAMENT_ASSIGNMENT, mode);
        }
        let info = print.slice_info(index + 1);
        sliced.push(SlicedPlate { info, gcode, layout: Some(print.layout(index + 1)) });
    }
    let mut export = Export::new(&document, Some(&settings));
    (export.sliced, export.is_only_gcode, export.monitor) = (sliced, true, monitor);
    Ok(write(export)?)
}

/// What a package says about a print that the G-code does not.
#[derive(Clone, Debug)]
pub(crate) struct Facts {
    /// Those of the project.
    settings: Arc<DynamicConfig>,
    objects: Vec<PrintedObject>,
    tower: Rect,
    /// The extruders that cannot print each filament, as bits.
    unreachable: Vec<u32>,
    /// The mixed filaments that are used.
    mixed: Vec<usize>,
    is_bambu: bool,
}

#[derive(Clone, Debug)]
struct PrintedObject {
    name: Arc<str>,
    /// Of each copy, in the G-code.
    numbers: Vec<u32>,
    /// The first layer of all copies, with their brims.
    bounds: Rect,
    /// Of the first layer of a copy, in mm².
    area: f64,
    layer_height: f64,
}

impl Facts {
    pub fn new(snapshot: &Snapshot, plate: &Plate, input: &sequence::Input) -> Self {
        let line = plate.print.line_width.first_layer;
        let nozzle = plate.config.get_or_default(keys::NOZZLE_DIAMETER).at(0);
        let half_line = (line.over(nozzle) / 2.0 * rslicer_geometry::UNITS_PER_MM).round();
        let mut objects: Vec<PrintedObject> = Vec::with_capacity(input.objects.len());
        for (object, print) in input.objects.iter().zip(&plate.objects) {
            let first = object.layers.islands.as_deref().and_then(|layers| layers.get(LayerId::FIRST));
            let areas = first.map(|layer| layer.areas());
            let own = areas.map_or(Rect::EMPTY, |areas| areas.bounds());
            let copies = object.copies.iter().filter(|_| !own.is_empty()).map(|c| own.translated(c.shift));
            objects.push(PrintedObject {
                name: snapshot.objects[print.source].name.clone(),
                numbers: object.copies.iter().map(|c| c.label.number).collect(),
                bounds: copies.fold(Rect::EMPTY, Rect::union),
                area: areas.map_or(0.0, |areas| areas.area()) / rslicer_geometry::UNITS_PER_MM.powi(2),
                layer_height: object.context.plan.layers().first().map_or(0.0, |layer| layer.height),
            });
        }
        for brim in &input.brims {
            let bounds = brim.loops.bounds();
            for (object, _) in brim.copies.iter().filter(|_| !bounds.is_empty()) {
                let object = &mut objects[*object].bounds;
                *object = object.union(bounds.inflated(half_line));
            }
        }
        let mixed = MixedFilaments::of(&*plate.config);
        Self {
            settings: snapshot.config.clone(),
            objects,
            tower: input.tower.as_ref().map_or(Rect::EMPTY, |tower| tower.shape.footprint.bounds()),
            unreachable: avoid(snapshot, plate).iter().map(|avoid| avoid.tools).collect(),
            mixed: plate.filaments.iter().map(|f| f.index()).filter(|f| mixed.is_mixed(*f)).collect(),
            is_bambu: plate.is_bambu,
        }
    }
}

impl Print {
    /// What lists of files and printers show about the plate, which counts from one.
    // Orca: PartPlate.cpp::PartPlateList::store_to_3mf_structure, bbs_3mf.cpp::PlateData::parse_filament_info
    pub fn slice_info(&self, plate: usize) -> SliceInfo {
        let settings = &*self.settings;
        let bits = |list: rslicer_config::List<ExtruderType>| list.iter().map(|t| t.index().into()).collect();
        let used = || self.statistics.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0);
        let nozzle_of =
            |slot: usize| usize::from(self.tools.nozzle_of.get(slot).copied().unwrap_or_default());
        let diameters = settings.get_or_default(keys::NOZZLE_DIAMETER);

        let codes = settings.get_or_default(keys::BOOKKEEPING_FILAMENT_IDS);
        let filaments = used().map(|(slot, filament)| {
            let nozzle = nozzle_of(slot);
            let code = codes.get(slot).map(|code| code.to_string()).unwrap_or_default();
            let code = if self.facts.is_bambu { code_of_printer(code) } else { code };
            let volume = self.tools.nozzles.get(nozzle).map_or(NozzleFlow::Standard, |n| n.volume);
            UsedFilament {
                slot,
                kind: queries::filament_type(settings, slot, Some(&code)).0,
                code,
                color: self.color(slot),
                meters: filament.length(filament.total()) / 1000.0,
                grams: filament.weight(filament.total()),
                nozzles: vec![nozzle as i32],
                nozzle_diameter: diameters.at(self.extruder(nozzle)),
                nozzle_volume: volume.orca_name().to_owned(),
                is_for_objects: filament.model > 0.0,
                is_for_supports: filament.support > 0.0,
            }
        });
        let filaments: Vec<UsedFilament> = filaments.collect();
        let mixed = |slot: &usize| MixedFilament {
            number: slot + 1,
            kind: settings.get_or_default(keys::MATERIAL_TYPE).at(*slot).to_string(),
            color: self.color(*slot),
            components: settings.get_or_default(keys::MIXED_FILAMENT_COMPONENTS).at(*slot).to_string(),
        };
        let mut nozzles: Vec<i32> = filaments.iter().flat_map(|f| f.nozzles.iter().copied()).collect();
        nozzles.sort_unstable();
        nozzles.dedup();
        let nozzles = nozzles.into_iter().map(|id| UsedNozzle {
            id,
            extruder: self.extruder(id as usize) as i32 + 1,
            diameter: diameters.at(self.extruder(id as usize)).to_string(),
            volume: self.tools.nozzles[id as usize].volume.orca_name().to_owned(),
        });

        let model = settings.get_or_default(keys::BOOKKEEPING_PRINTER_MODEL);
        let timelapse = settings.get_or_default(keys::TIMELAPSE_TYPE);
        SliceInfo {
            plate,
            extruder_types: bits(settings.get_or_default(keys::EXTRUDER_TYPE)),
            nozzle_volume_types: {
                let types = settings.get_or_default(keys::NOZZLE_FLOW);
                types.iter().map(|t| t.wire_id()).collect()
            },
            printer_model: model_id(&model).unwrap_or_default(),
            nozzle_diameters: diameters.iter().copied().collect(),
            timelapse: timelapse.index().into(),
            seconds: self.estimate.normal.time as u64,
            grams: self.statistics.weight_and_cost().0,
            first_layer_seconds: self.estimate.normal.first_layer,
            leaves_plate: self.leaves_plate(),
            has_supports: used().any(|(_, f)| f.support > 0.0),
            has_labels: self.facts.is_bambu || self.config.output.exclude_object.enabled,
            has_dynamic_nozzles: false,
            has_filament_switcher: false,
            filament_maps: self.tools.filament_map(),
            limit_filament_maps: self.facts.unreachable.iter().map(|tools| u64::from(*tools)).collect(),
            objects: self.printed_objects(),
            filaments,
            mixed_filaments: self.facts.mixed.iter().map(mixed).collect(),
            warnings: self.warnings_for_printers(timelapse),
            nozzles: nozzles.collect(),
            layer_filaments: self.layer_filaments(),
            sequence: self.sequence(),
        }
    }

    /// Where things are on the plate, which counts from one: the JSON file that printers read to level the bed there and
    /// to choose a filament.
    // Orca: Plater.cpp::Plater::priv::generate_first_layer_bbox, ThumbnailData.cpp::PlateBBoxData::to_json
    pub fn layout(&self, plate: usize) -> String {
        /// The reference adds the number of the plate, counted from zero.
        const TOWER: usize = 1000;
        let settings = &*self.settings;
        let round = |v: f64| (v * 1e6).round() / 1e6;
        let corners = |r: Rect| {
            let (min, max) = (r.min.to_mm(), r.max.to_mm());
            [min.x, min.y, max.x, max.y].map(round)
        };
        let mut all = self.facts.tower;
        let mut entries = Vec::new();
        for object in self.facts.objects.iter().filter(|object| !object.bounds.is_empty()) {
            all = all.union(object.bounds);
            entries.push(json!({
                "area": round(object.area),
                "bbox": corners(object.bounds),
                "id": object.numbers.first(),
                "layer_height": round(object.layer_height),
                "name": &*object.name,
            }));
        }
        if !self.facts.tower.is_empty() {
            let size = self.facts.tower.size().to_mm();
            entries.push(json!({
                "area": round(size.x * size.y),
                "bbox": corners(self.facts.tower),
                "id": TOWER + plate.saturating_sub(1),
                "layer_height": round(self.config.layer.first_layer_height),
                "name": "wipe_tower",
            }));
        }
        let used = self.statistics.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0);
        let used: Vec<usize> = used.map(|(slot, _)| slot).collect();
        let first = self.tools.first_filament().map_or(0, |f| f.index());
        let nozzle = self.tools.nozzle_of.get(first).copied().unwrap_or_default();
        let diameters = settings.get_or_default(keys::NOZZLE_DIAMETER);
        json!({
            "bbox_all": corners(if all.is_empty() { Rect::default() } else { all }),
            "bbox_objects": entries,
            "bed_type": bed_name(settings.get_or_default(keys::BED_TYPE)),
            "filament_colors": used.iter().map(|slot| self.color(*slot)).collect::<Vec<_>>(),
            "filament_ids": used,
            "first_extruder": first,
            "first_layer_time": round(self.estimate.normal.first_layer),
            "is_seq_print": settings.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject,
            "nozzle_diameter": diameters.at(self.extruder(nozzle.into())),
            "version": 2,
        })
        .to_string()
    }

    fn color(&self, slot: usize) -> String {
        self.settings.get_or_default(keys::PROJECT_FILAMENT_COLORS).at(slot).to_string()
    }

    /// The extruder of a nozzle, counted from zero.
    fn extruder(&self, nozzle: usize) -> usize {
        self.tools.nozzles.get(nozzle).map_or(0, |n| n.tool.0.into())
    }

    /// The copies that can be skipped, with the numbers and names that the G-code has for them.
    fn printed_objects(&self) -> Vec<SlicedObject> {
        // Printers of Bambu Lab show the name, others look for it.
        let numbers = self.facts.objects.iter().flat_map(|o| o.numbers.iter().map(|n| (*n, &o.name)));
        let objects = numbers.zip(&self.labels).map(|((number, name), label)| SlicedObject {
            id: InstanceId(number),
            name: if self.facts.is_bambu { name.to_string() } else { label.name.clone() },
            is_skipped: false,
        });
        objects.collect()
    }

    fn leaves_plate(&self) -> bool {
        let volume = BuildVolume::of(&*self.settings);
        let extent = self.statistics.extent;
        if extent.is_empty() {
            return false;
        }
        let extent: Aabb<DVec2> = Aabb::new(extent.min.to_mm(), extent.max.to_mm());
        let bed = volume.outline.bounds().inflated(1e-3);
        let is_inside = bed.contains(extent.min) && bed.contains(extent.max);
        !is_inside
            || !self.labels.iter().flat_map(|label| &label.outline).all(|p| volume.outline.contains(*p))
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::update_slice_warnings, GCode.cpp::GCode::process_layer
    fn warnings_for_printers(&self, timelapse: TimelapseMode) -> Vec<Warning> {
        use rslicer_gcode::Warning as W;
        let warning =
            |message: &str, level, code: &str| Warning { message: message.into(), level, code: code.into() };
        let own = self.statistics.warnings.iter().filter_map(|w| match w {
            W::BedTooHot { .. } => Some(warning("bed_temperature_too_high_than_filament", 3, "1000C001")),
            W::NozzleTooSoft { .. } => {
                Some(warning("the_actual_nozzle_hrc_smaller_than_the_required_nozzle_hrc", 3, "1000C002"))
            }
            // Printers have no code for it.
            W::TooHeavy { .. } | W::Collision { .. } => None,
        });
        let mut warnings: Vec<Warning> = own.collect();
        // The head stays over the print for pictures, and the walls suffer.
        let settings = &*self.settings;
        let has_pictures = timelapse == TimelapseMode::Traditional
            && !settings.get_or_default(keys::GCODE_TIMELAPSE).is_empty();
        let is_bed_moving = settings.get_or_default(keys::MOTION_KINEMATICS) == Kinematics::I3;
        let mut tools = self.tools.visits().map(|visit| self.tools.tool(visit));
        let first = tools.next();
        if has_pictures && (is_bed_moving || tools.any(|tool| Some(tool) != first)) {
            warnings.push(warning("not_support_traditional_timelapse", 2, "10018003"));
            warnings.push(warning("not_support_traditional_timelapse", 3, "1000C003"));
        }
        warnings
    }

    fn layer_filaments(&self) -> Vec<LayerFilaments> {
        let mut lists: Vec<LayerFilaments> = Vec::new();
        for (index, layer) in self.tools.passes.iter().flat_map(|pass| &pass.layers).enumerate() {
            let index = index as u32;
            let mut slots: Vec<usize> = layer.filaments().map(|f| f.index()).collect();
            slots.sort_unstable();
            slots.dedup();
            match lists.iter_mut().find(|list| list.slots == slots) {
                Some(list) => match list.layers.last_mut() {
                    Some([_, last]) if *last + 1 == index => *last = index,
                    _ => list.layers.push([index, index]),
                },
                None => lists.push(LayerFilaments { slots, layers: vec![[index, index]] }),
            }
        }
        lists
    }

    fn sequence(&self) -> Sequence {
        let mut visits: Vec<(usize, i32)> =
            self.tools.visits().map(|visit| (visit.filament.index(), visit.nozzle.into())).collect();
        visits.dedup();
        let (filaments, nozzles) = visits.into_iter().unzip();
        let optimal_assignment = self.tools.nozzle_of.iter().map(|n| i32::from(*n)).collect();
        Sequence { filaments, nozzles, optimal_assignment }
    }
}

/// What a printer of Bambu Lab calls a filament. The settings have the ids of Orca.
///
// Orca: BBLPrinterAgent.cpp::BBLPrinterAgent::bambu_filament_id
fn code_of_printer(id: String) -> String {
    let known = rslicer_library::bambu_filament_ids().find(|(_, orca)| *orca == id);
    known.map_or(id, |(bambu, _)| bambu.to_owned())
}

/// How a printer calls its own model, such as `C12` for the P1S.
// Orca: Preset.cpp::Preset::get_printer_type
fn model_id(model: &str) -> Option<String> {
    let mut libraries = Libraries::new();
    libraries.insert(rslicer_library::official());
    libraries.all(Kind::Printer).filter(|found| !found.entry().is_abstract).find_map(|found| {
        let Section::Printer(mut section) = libraries.summary(found).ok()?.section else { return None };
        let name = &found.entry().name;
        let is_it = match (&section.model, &section.maker) {
            (Some(own), _) => own == model,
            (None, Some(maker)) => {
                model.strip_prefix(&**maker).is_some_and(|rest| rest.trim_start() == &**name)
            }
            (None, None) => **name == *model,
        };
        if is_it { section.codes.pop_first().map(|(_, code)| code) } else { None }
    })
}

/// What printers call the plate.
// Orca: PrintConfig.hpp::bed_type_to_gcode_string
fn bed_name(bed: BedType) -> &'static str {
    match bed {
        BedType::Default => "unknown",
        BedType::Cool => "cool_plate",
        BedType::Engineering => "eng_plate",
        BedType::HighTemp => "hot_plate",
        BedType::TexturedPei => "textured_plate",
        BedType::TexturedCool => "textured_cool_plate",
        BedType::Supertack => "supertack_plate",
    }
}
