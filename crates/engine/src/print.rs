//! From the toolpaths of all objects to a file: what is done for the plate as a whole.

use std::io::{self, Write};
use std::sync::Arc;

use rayon::prelude::*;
use rslicer_config::enums::{BedTemperatureFormula, ScarfSeam};
use rslicer_config::{DynamicConfig, Key, List, Lookup, PrintConfig, Step, TemplateCache, keys};
use rslicer_gcode::emit::{Document, Emitter, LineWidths};
use rslicer_gcode::stages::{Pipeline, StageError};
use rslicer_gcode::variables::{FileStatistics, PrintVariables, file_name};
use rslicer_gcode::{
    Conflict, Counter, Estimate, EstimateConfig, Estimator, Layer, LayerTimes, ObjectLabel, Statistics,
    find_conflict, preheat, rest_idle,
};
use rslicer_geometry::{AreaOps, Point, UNITS_PER_MM, Vector};
use rslicer_model::{BuildVolume, PartKind};
use rslicer_plan::seam::Visibility;
use rslicer_plan::sequence;
use rslicer_plan::tools::{self, Avoid, ToolPlan};
use rslicer_plan::tower::Tower;
use rslicer_print::{
    FilamentId, FlowRole, Job, LayerId, ObjectContext, ObjectLayers, SliceError, SlicingParams,
};
use rslicer_support::{Adhesion, Ear, PlacedObject};

use crate::package::Facts;
use crate::plate::{Plate, has_support};
use crate::problem::Problem;
use crate::relay::relay;
use crate::seams::find_seams;
use crate::session::Failure;
use crate::snapshot::{About, Snapshot};
use crate::tower::make_tower;
use crate::validate::bed_temperatures;

/// An object with its toolpaths, by [`ObjectId`](rslicer_print::ObjectId).
pub(crate) struct Finished {
    pub context: Arc<ObjectContext>,
    pub layers: ObjectLayers,
    /// For seams. Found when they are placed if it is not there.
    pub visibility: Option<Arc<Visibility>>,
}

/// A finished print, ready to be shown and written.
#[derive(Clone, Debug)]
pub struct Print {
    pub config: Arc<PrintConfig>,
    /// All settings, as the file has them.
    pub settings: Arc<DynamicConfig>,
    pub tools: Arc<ToolPlan>,
    /// Every move, in order.
    pub layers: Vec<Layer>,
    pub times: Vec<LayerTimes>,
    pub estimate: Estimate,
    pub statistics: Statistics,
    /// What [`Cmd::Object`](rslicer_gcode::Cmd::Object) refers to.
    pub labels: Vec<ObjectLabel>,
    /// The first place where objects are in each other's way.
    pub conflict: Option<Conflict>,
    variables: PrintVariables,
    widths: Vec<LineWidths>,
    first_layer_temperatures: [i32; 2],
    file_start: String,
    created: String,
    /// Of the tallest object, in mm.
    height: f64,
    pub(crate) facts: Facts,
}

/// Calls `work` with what the plan and the tower are made from.
fn with_request<T>(
    snapshot: &Snapshot,
    plate: &Plate,
    finished: &[Finished],
    work: impl FnOnce(&tools::Request) -> T,
) -> T {
    let of = |(object, print): (&Finished, &crate::PrintObject)| {
        (object.context.clone(), object.layers.clone(), print.copies.len())
    };
    let owned: Vec<(Arc<ObjectContext>, ObjectLayers, usize)> =
        finished.iter().zip(&plate.objects).map(of).collect();
    let objects: Vec<tools::Object> = owned
        .iter()
        .map(|(context, layers, copies)| tools::Object { context, layers, copies: *copies })
        .collect();
    let avoid = avoid(snapshot, plate);
    work(&tools::Request {
        maps_filaments: plate.is_bambu,
        avoid: &avoid,
        ..tools::Request::new(&plate.print, &objects, &snapshot.custom_gcode)
    })
}

/// Decides which filaments and nozzles print each layer.
pub(crate) fn plan_tools(
    snapshot: &Snapshot,
    plate: &Plate,
    finished: &[Finished],
) -> Result<ToolPlan, Failure> {
    with_request(snapshot, plate, finished, tools::plan).map_err(|error| {
        Failure::Plate(SliceError::Step { step: Step::Tools, layer: None, reason: error.to_string() })
    })
}

/// Makes the prime tower. What the user should know about it comes with it.
pub(crate) fn plan_tower(
    snapshot: &Snapshot,
    plate: &Plate,
    finished: &[Finished],
    plan: &ToolPlan,
) -> Result<(Option<Tower>, Vec<Problem>), Failure> {
    with_request(snapshot, plate, finished, |request| make_tower(request, plan, plate, finished))
        .map_err(Failure::Problems)
}

/// The extruders and nozzles that cannot print each filament.
// Orca: Print.cpp::Print::get_geometric_unprintable_filaments, PartPlate.cpp::check_objects_state
pub(crate) fn avoid(snapshot: &Snapshot, plate: &Plate) -> Vec<Avoid> {
    let mut avoid: Vec<Avoid> = (0..plate.tools.filament_count())
        .map(|f| Avoid { tools: 0, nozzles: tools::layers::avoided_nozzles(&*snapshot.config, f) })
        .collect();
    let volume = BuildVolume::of(&*plate.config);
    for object in plate.objects.iter().filter(|_| volume.nozzles.len() > 1) {
        let (hull, bounds) = object.hull_from_above();
        for (tool, (outline, height)) in volume.nozzles.iter().enumerate() {
            let is_inside =
                |copy: &Point| hull.points.iter().all(|p| outline.contains((*p + copy.to_vector()).to_mm()));
            let is_reached = bounds.max.z <= *height && object.copies.iter().all(is_inside);
            for filament in object.filaments.iter().filter(|_| !is_reached) {
                avoid[filament.index()].tools |= 1 << tool;
            }
        }
    }
    avoid
}

/// Makes the skirts and brims.
pub(crate) fn make_adhesion(
    job: &Job,
    plate: &Plate,
    objects: &[Finished],
    tower: Option<&Tower>,
) -> Result<Adhesion, SliceError> {
    /// Ears belong to the first layer. Rounding must not lift them off the bed.
    const ON_BED: f64 = 1e-3;
    let placed: Vec<(Vec<Vector>, Vec<Ear>)> = plate
        .objects
        .iter()
        .map(|object| {
            let ears = object.object.brim_ears.iter().filter_map(|ear| {
                let at = object.transform.transform_point3(ear.position);
                let ear = Ear { center: Point::from_mm(at.truncate()), radius: ear.radius };
                (at.z < ON_BED).then_some(ear)
            });
            (object.copies.iter().map(|c| c.to_vector()).collect(), ears.collect())
        })
        .collect();
    let missing =
        || SliceError::Step { step: Step::SkirtBrim, layer: None, reason: "an object is not sliced".into() };
    let mut together = Vec::with_capacity(objects.len());
    for ((object, print), (copies, ears)) in objects.iter().zip(&plate.objects).zip(&placed) {
        let layers = &object.layers;
        let solid = print.object.parts.iter().filter(|p| p.kind == PartKind::Solid);
        together.push(PlacedObject {
            context: &object.context,
            islands: layers.islands.as_deref().ok_or_else(missing)?,
            outlines: layers.outlines.as_deref().ok_or_else(missing)?,
            support: layers.support.as_deref().map_or(&[], Vec::as_slice),
            copies,
            ears,
            has_parts: solid.count() > 1,
        });
    }
    rslicer_support::adhesion(
        job,
        &rslicer_support::Plate {
            print: &plate.print,
            objects: &together,
            tower: &tower.map(|t| t.shape.footprint.merged()).unwrap_or_default(),
            filaments: &plate.filaments,
        },
    )
}

/// Everything that the order of moves depends on.
pub(crate) fn sequence_input(
    job: &Job,
    snapshot: &Snapshot,
    plate: &Plate,
    (tools, tower): (Arc<ToolPlan>, Option<Arc<Tower>>),
    objects: Vec<Finished>,
    adhesion: Adhesion,
) -> Result<sequence::Input, SliceError> {
    let labels = labels(snapshot, plate);
    let seams: Vec<_> = objects
        .par_iter()
        .zip(&plate.objects)
        .map(|(object, print)| find_seams(job, object, print).map(Arc::new))
        .collect::<Result<_, _>>()?;
    let objects = objects.into_iter().zip(&plate.objects).zip(labels).zip(seams).map(
        |(((object, print), labels), seams)| {
            let copies = print.copies.iter().zip(labels);
            let copies = copies.map(|(copy, label)| sequence::Copy { shift: copy.to_vector(), label });
            sequence::Object {
                context: object.context,
                layers: object.layers,
                copies: copies.collect(),
                seams: Some(seams),
            }
        },
    );
    let skirt = |s: rslicer_support::Skirt| sequence::Skirt { copies: s.copies, loops: s.loops };
    let brim = |b: rslicer_support::Brim| sequence::Brim {
        copies: b.copies,
        filament: Some(b.filament),
        loops: b.loops,
    };
    Ok(sequence::Input {
        settings: for_templates(&plate.config),
        config: plate.print.clone(),
        tools: plate.tools.clone(),
        plan: tools,
        tower,
        objects: objects.collect(),
        skirts: adhesion.skirts.into_iter().map(skirt).collect(),
        brims: adhesion.brims.into_iter().map(brim).collect(),
        custom_gcode: snapshot.custom_gcode.clone(),
        variables: variables(snapshot, plate),
        templates: TemplateCache::default(),
    })
}

/// The settings as templates see them. Many of them write accelerations of the process, which moves only get up to the limits
/// of the printer.
fn for_templates(settings: &Arc<DynamicConfig>) -> Arc<DynamicConfig> {
    let most = |key: Key<List<f64>>| settings.get_or_default(key).at(0);
    let printing = most(keys::LIMITS_MAX_ACCELERATION_EXTRUDING);
    let travel = printing.max(most(keys::LIMITS_MAX_ACCELERATION_TRAVEL));
    let mut capped = settings.clone();
    for key in [
        keys::ACCELERATION_DEFAULT,
        keys::ACCELERATION_FIRST_LAYER,
        keys::ACCELERATION_OUTER_WALL,
        keys::ACCELERATION_INNER_WALL,
        keys::ACCELERATION_TOP_SURFACE,
        keys::ACCELERATION_TRAVEL,
    ] {
        let own = settings.get_or_default(key);
        let limit = if key.id == keys::ACCELERATION_TRAVEL.id { travel } else { printing };
        if limit > 0.0 && own.iter().any(|value| *value > limit) {
            let own: List<f64> = own.iter().map(|value| value.min(limit)).collect();
            Arc::make_mut(&mut capped).set(key, own);
        }
    }
    capped
}

/// How the G-code calls each copy, by object.
///
/// Printers of Bambu Lab match copies by their numbers in the project. Other firmware counts them from zero.
// Orca: GCode.cpp::GCode::set_object_info, assign_object_label_ids, get_instance_name
fn labels(snapshot: &Snapshot, plate: &Plate) -> Vec<Vec<ObjectLabel>> {
    let output = &plate.print.output;
    let tolerance = output.exclude_object.tolerance * UNITS_PER_MM;
    let mut count = 0;
    let of_object = |(id, object): (usize, &crate::PrintObject)| {
        let name = &snapshot.objects[object.source].name;
        let (hull, bounds) = object.hull_from_above();
        let hull = hull.simplified(tolerance);
        let mut of_copy = |(copy, at): (usize, &Point)| {
            count += 1;
            let at = at.to_mm();
            ObjectLabel {
                comment: if output.label_objects {
                    format!("{name} id:{id} copy {copy}")
                } else {
                    String::new()
                },
                name: plain_name(&format!("{}_id_{id}_copy_{copy}", plain_name(name))),
                number: if plate.is_bambu { object.numbers[copy] } else { count - 1 },
                center: bounds.center().truncate() + at,
                outline: hull.points.iter().map(|p| p.to_mm() + at).collect(),
            }
        };
        object.copies.iter().enumerate().map(&mut of_copy).collect()
    };
    plate.objects.iter().enumerate().map(of_object).collect()
}

/// Firmware cannot read names with spaces and most other special characters.
// Orca: GCode.cpp::sanitize_instance_name
fn plain_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut is_gap = false;
    for c in name.chars() {
        let is_special = " !@#$%^&*()=+[]{};:\",'".contains(c);
        if !is_special {
            out.push(c);
        } else if !is_gap {
            out.push('_');
        }
        is_gap = is_special;
    }
    let out = out.strip_prefix('_').unwrap_or(&out);
    out.strip_suffix('_').unwrap_or(out).to_owned()
}

/// Names and dates for templates.
// Orca: PrintBase.cpp::PrintBase::update_object_placeholders, PlaceholderParser.cpp::update_timestamp
fn variables(snapshot: &Snapshot, plate: &Plate) -> PrintVariables {
    let About { plate_name, plate_number, created: t } = &snapshot.about;
    let first = snapshot.objects.first().map(|o| o.name.to_string()).unwrap_or_default();
    let base = first.rsplit_once('.').map_or(&*first, |(base, _)| base).to_owned();
    let preset = |name: Option<Arc<str>>| name.unwrap_or_default().to_string();
    let filaments = plate.config.get(keys::BOOKKEEPING_FILAMENT_PRESETS).unwrap_or_default();
    let scale = |object: &crate::Object| {
        let matrix = object.instances.first().map(|i| i.matrix3).unwrap_or_default();
        let [x, y, z] = [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|axis| {
            // Rounded to what it was entered as.
            (axis.length() * 1e8).round() / 1e6
        });
        format!("x:{x}% y:{y}% z:{z}%")
    };
    PrintVariables {
        version: env!("CARGO_PKG_VERSION").into(),
        year: t.year,
        month: t.month as i32,
        day: t.day as i32,
        hour: t.hour as i32,
        minute: t.minute as i32,
        second: t.second as i32,
        timestamp: format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        ),
        print_preset: preset(plate.config.get(keys::BOOKKEEPING_PROCESS_PRESET)),
        filament_preset: preset(filaments.first().cloned()),
        printer_preset: preset(plate.config.get(keys::BOOKKEEPING_PRINTER_PRESET)),
        plate_name: plate_name.to_string(),
        plate_number: format!("{plate_number:02}"),
        model_name: base.clone(),
        input_filename: format!("{base}.gcode"),
        input_filename_base: base,
        first_object_name: first,
        num_objects: snapshot.objects.iter().filter(|o| !o.instances.is_empty()).count() as i32,
        num_instances: snapshot.objects.iter().map(|o| o.instances.len() as i32).sum(),
        scale: snapshot.objects.iter().map(scale).collect(),
        ..PrintVariables::default()
    }
}

impl Print {
    /// Puts everything in order, takes the moves through all that depends on their order, and adds them up.
    pub(crate) fn new(
        job: &Job,
        snapshot: &Snapshot,
        plate: &Plate,
        input: sequence::Input,
    ) -> Result<Self, SliceError> {
        /// Layers that go through the stages at once, or fewer with so many commands together.
        const BATCH: usize = 64;
        const MOST_OPS: usize = 1 << 21;
        let config = &*plate.print;
        let failed =
            |e: StageError| SliceError::Step { step: Step::Gcode, layer: None, reason: e.to_string() };
        let pipeline = Pipeline::new(config).map_err(failed)?;
        let pipeline = if input.can_skip_objects() { pipeline.with_skips() } else { pipeline };
        let mut sequence = sequence::sequence(job, &input)?;
        let count = sequence.layer_count();
        let file_start = sequence.file_start().to_owned();
        let batches = std::iter::from_fn(move || {
            let mut batch = Vec::with_capacity(BATCH);
            let mut ops = 0;
            while batch.len() < BATCH && ops < MOST_OPS {
                match sequence.next() {
                    Some(Ok(layer)) => {
                        ops += layer.ops.len();
                        batch.push(layer);
                    }
                    Some(Err(error)) => return Some(Err(error)),
                    None => break,
                }
            }
            (!batch.is_empty()).then_some(Ok(batch))
        });
        let mut pipeline = Some(pipeline);
        let mut done = 0;
        let stages = |batch: Option<Vec<Layer>>| -> Vec<Layer> {
            let layers = match batch {
                Some(batch) => pipeline.as_mut().map(|stages| stages.push(batch)),
                None => pipeline.take().map(Pipeline::finish),
            };
            let layers: Vec<Layer> = layers.into_iter().flatten().map(compact).collect();
            done += layers.len();
            job.progress(Step::Gcode, done.min(count), count + count / 4);
            layers
        };
        // Both the order and the estimate go move by move, so neither waits for the other.
        let (mut layers, mut times, estimate) = relay(batches, stages, |batches| {
            let mut estimator = Estimator::new(EstimateConfig::new(config, false));
            let (mut layers, mut times) = (Vec::with_capacity(count + 2), Vec::with_capacity(count + 2));
            for layer in batches.flatten() {
                times.extend(estimator.push(&layer));
                layers.push(layer);
            }
            let (rest, estimate) = estimator.finish();
            times.extend(rest);
            (layers, times, estimate)
        })?;
        let labels = input.labels();
        let tools = input.plan.clone();
        let facts = Facts::new(snapshot, plate, &input);
        let objects: Vec<Arc<ObjectContext>> = input.objects.iter().map(|o| o.context.clone()).collect();
        // Frees the toolpaths unless they are kept.
        drop(input);
        preheat(config, &mut layers, &mut times);
        rest_idle(config, &mut layers, &mut times);
        let (conflict, statistics) = rayon::join(
            || find_conflict(&layers),
            || {
                let mut counter = Counter::new(config);
                layers.iter().zip(&times).for_each(|(layer, times)| counter.add(layer, times));
                counter.finish()
            },
        );
        let first = tools.first_filament().unwrap_or_default();
        let top = |o: &Arc<ObjectContext>| o.plan.layers().last().map_or(0.0, |layer| layer.print_z);
        let t = &snapshot.about.created;
        Ok(Self {
            config: plate.print.clone(),
            settings: Arc::new(written_settings(plate, &tools, &objects)),
            layers,
            times,
            estimate,
            statistics,
            labels,
            conflict,
            variables: PrintVariables {
                initial_tool: first.index() as i32,
                num_filaments: plate.tools.filament_count() as i32,
                ..variables(snapshot, plate)
            },
            widths: line_widths(plate, &objects),
            first_layer_temperatures: first_layer_temperatures(plate, &tools, first),
            file_start,
            created: format!(
                "{:04}-{:02}-{:02} at {:02}:{:02}:{:02}",
                t.year, t.month, t.day, t.hour, t.minute, t.second
            ),
            height: objects.iter().map(top).fold(0.0, f64::max),
            facts,
            tools,
        })
    }

    /// Writes the G-code file. `thumbnails` come from [`rslicer_gcode::write_thumbnails`].
    pub fn write(&self, thumbnails: &str, out: &mut impl Write) -> io::Result<()> {
        self.emitter(thumbnails).write(out)
    }

    /// Writes single layers as text, to show them.
    pub fn emitter<'a>(&'a self, thumbnails: &'a str) -> Emitter<'a> {
        Emitter::new(Document {
            config: &self.config,
            settings: Some(&self.settings),
            layers: &self.layers,
            times: &self.times,
            estimate: &self.estimate,
            statistics: &self.statistics,
            objects: &self.labels,
            thumbnails,
            widths: &self.widths,
            file_start: &self.file_start,
            generator: concat!("rslicer ", env!("CARGO_PKG_VERSION")),
            created: &self.created,
            first_layer_temperatures: self.first_layer_temperatures,
        })
        .with_height(self.height)
    }

    /// The name for the file that the settings ask for.
    pub fn file_name(&self) -> Result<String, rslicer_gcode::variables::FailedTemplate> {
        let format = self.settings.get_or_default(keys::OUTPUT_FILENAME_FORMAT);
        let statistics = FileStatistics::new(&self.estimate, &self.statistics, &self.config);
        file_name(&format, &*self.settings, &self.variables, &statistics)
    }
}

/// Drops the room for growth. All layers of a print are alive at the end.
fn compact(mut layer: Layer) -> Layer {
    layer.ops.shrink_to_fit();
    layer.text.shrink_to_fit();
    layer
}

/// The settings with what was decided while slicing.
// Orca: GCode.cpp::GCode::append_full_config
fn written_settings(plate: &Plate, tools: &ToolPlan, objects: &[Arc<ObjectContext>]) -> DynamicConfig {
    let mut settings = (*plate.config).clone();
    if plate.is_bambu {
        settings.set(keys::PROJECT_FILAMENT_TO_EXTRUDER, tools.filament_map().into_iter().collect());
    }
    let slots: List<i32> =
        settings.get_or_default(keys::PROJECT_FILAMENT_TO_EXTRUDER).iter().map(|tool| tool - 1).collect();
    settings.set(keys::PROJECT_FILAMENT_TO_EXTRUDER_2, slots.clone());
    settings.set(keys::PROJECT_FILAMENT_TO_NOZZLE, slots);
    let count = plate.tools.filament_count();
    let volumes = settings.get_or_default(keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW);
    settings.set(keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW, (0..count).map(|i| volumes.at(i)).collect());
    complete_groups(&mut settings, count);
    let has_scarf =
        |o: &ObjectContext| o.regions.iter().any(|r| r.config.seam.scarf.walls != ScarfSeam::None);
    settings.set(keys::PROJECT_HAS_SCARF_SEAM, objects.iter().any(|o| has_scarf(o)));
    // Viewers show filaments in these colors.
    settings.set(keys::EXTRUDER_COLOR, settings.get_or_default(keys::PROJECT_FILAMENT_COLORS));
    // The volumes that are purged, not those before the factors of the nozzles.
    let matrix = settings.get_or_default(keys::PROJECT_FLUSH_VOLUMES);
    let factors = settings.get_or_default(keys::PROJECT_FLUSH_MULTIPLIER);
    let per_nozzle = (matrix.len() / settings.get_or_default(keys::NOZZLE_DIAMETER).len().max(1)).max(1);
    let scaled = matrix.iter().enumerate().map(|(i, v)| (v * factors.at(i / per_nozzle)).round());
    settings.set(keys::PROJECT_FLUSH_VOLUMES, scaled.collect::<List<f64>>());
    settings
}

/// Programs that read projects back expect an entry for the process, each filament and the printer.
pub(crate) fn complete_groups(settings: &mut DynamicConfig, count: usize) {
    for (key, len) in [
        (keys::BOOKKEEPING_COMPATIBLE_PRINTERS_EXPRESSIONS, count + 2),
        (keys::BOOKKEEPING_COMPATIBLE_PROCESSES_EXPRESSIONS, count),
        (keys::BOOKKEEPING_CHANGED_SETTINGS, count + 2),
        (keys::BOOKKEEPING_INHERITS_ALL, count + 2),
    ] {
        let list = settings.get_or_default(key);
        settings.set(key, (0..len).map(|i| list.get(i).cloned().unwrap_or_default()).collect());
    }
}

/// Widths of each region that differs from the others, by the layer height of the first object.
// Orca: GCode.cpp::GCode::_do_export
fn line_widths(plate: &Plate, objects: &[Arc<ObjectContext>]) -> Vec<LineWidths> {
    let Some(first) = objects.first() else { return Vec::new() };
    let mut regions = Vec::new();
    for region in objects.iter().flat_map(|o| &o.regions) {
        if !regions.iter().any(|r: &rslicer_print::RegionContext| r.config == region.config) {
            regions.push(region.clone());
        }
    }
    let height = first.slicing.layer_height;
    let has_support = plate.objects.iter().any(|o| has_support(&o.config));
    let slicing = SlicingParams { raft: None, ..first.slicing };
    let context = ObjectContext { regions, slicing, ..(**first).clone() };
    let widths = context.region_ids().filter_map(|region| {
        let width = |role| context.flow_with_height(region, role, LayerId(1), height).ok().map(|f| f.width());
        let first_width = plate.print.line_width.first_layer;
        let first_height = plate.print.layer.first_layer_height;
        let on_bed =
            || context.flow_with_height(region, FlowRole::InnerWall, LayerId::FIRST, first_height).ok();
        Some(LineWidths {
            outer_wall: width(FlowRole::OuterWall)?,
            inner_wall: width(FlowRole::InnerWall)?,
            sparse_infill: width(FlowRole::SparseInfill)?,
            solid_infill: width(FlowRole::SolidInfill)?,
            top_surface: width(FlowRole::TopSurface)?,
            support: context
                .support_flow(FlowRole::Support, height)
                .ok()
                .filter(|_| has_support)
                .map(|f| f.width()),
            first_layer: on_bed().filter(|_| first_width.over(1.0) > 0.0).map(|f| f.width()),
        })
    });
    widths.collect()
}

/// Of the bed and the nozzle that prints first.
// Orca: GCode.cpp::GCode::_do_export, get_highest_bed_temperature
fn first_layer_temperatures(plate: &Plate, tools: &ToolPlan, first: FilamentId) -> [i32; 2] {
    let config = &*plate.config;
    let bed = bed_temperatures(config.get_or_default(keys::BED_TYPE)).map_or(0, |(key, _)| {
        let of = |f: FilamentId| config.get_or_default(key).at(f.index());
        match config.get_or_default(keys::TEMPERATURE_BED_CHOICE) {
            BedTemperatureFormula::HighestTemperature => tools.on_bed().map(of).max().unwrap_or_default(),
            _ => of(first),
        }
    });
    [bed, config.get_or_default(keys::TEMPERATURE_FIRST_LAYER_NOZZLE).at(first.index())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_get_no_more_than_the_printer_allows() {
        let mut settings = DynamicConfig::defaults();
        settings.set(keys::LIMITS_MAX_ACCELERATION_EXTRUDING, vec![20_000.0].into());
        settings.set(keys::ACCELERATION_DEFAULT, vec![100_000.0, 500.0].into());
        settings.set(keys::ACCELERATION_OUTER_WALL, vec![5000.0].into());
        let seen = for_templates(&settings.into());
        assert_eq!(seen.get(keys::ACCELERATION_DEFAULT), Some(vec![20_000.0, 500.0].into()));
        assert_eq!(seen.get(keys::ACCELERATION_OUTER_WALL), Some(vec![5000.0].into()));
    }

    #[test]
    fn names_for_firmware() {
        assert_eq!(plain_name("my part (2).stl"), "my_part_2_.stl");
        assert_eq!(plain_name("[a]"), "a");
        assert_eq!(plain_name("20mm_cube.obj_id_1_copy_0"), "20mm_cube.obj_id_1_copy_0");
    }
}
