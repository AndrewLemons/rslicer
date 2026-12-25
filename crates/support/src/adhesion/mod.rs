//! What keeps the print on the bed or shields it: brims and skirts. Made for the whole plate at once, because neighbors
//! share them or are in each other's way.

mod auto_width;
mod brim;
mod skirt;
#[cfg(test)]
mod tests;

use rslicer_config::PrintConfig;
use rslicer_config::enums::BrimType;
use rslicer_geometry::{MultiPolygon, Point, Vector};
use rslicer_print::{
    FilamentId, FlowRole, IslandLayer, Job, Layered, ObjectContext, PathStyle, RegionAreas, Role, SliceError,
    SupportLayer, Toolpaths,
};

pub use brim::has_brim;

/// An object with its places on the plate.
#[derive(Clone, Copy, Debug)]
pub struct PlacedObject<'a> {
    pub context: &'a ObjectContext,
    pub islands: &'a Layered<IslandLayer>,
    /// Brims start from the first of these if they are to follow the compensated outline.
    pub outlines: &'a Layered<RegionAreas>,
    pub support: &'a [SupportLayer],
    /// From the object to the plate, for each copy.
    pub copies: &'a [Vector],
    /// Discs under corners, placed by hand. Only those on the bed.
    pub ears: &'a [Ear],
    /// Whether the object consists of parts that stand apart, each of which may need a brim of its own width.
    pub has_parts: bool,
}

/// A disc of a brim, in the coordinates of its object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ear {
    pub center: Point,
    /// In mm.
    pub radius: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Plate<'a> {
    pub print: &'a PrintConfig,
    pub objects: &'a [PlacedObject<'a>],
    /// What the prime tower covers on the first layer, with its brim, on the plate. Empty without a tower.
    pub tower: &'a MultiPolygon,
    /// All filaments of the print.
    pub filaments: &'a [FilamentId],
}

/// Loops around the print, from the outermost, on the plate.
#[derive(Clone, Debug)]
pub struct Skirt {
    /// Objects and copies that it surrounds. Empty if that is all of them.
    pub copies: Vec<(usize, usize)>,
    /// With the flow of the first layer.
    pub loops: Toolpaths,
}

/// Loops that widen the first layer of one or more copies, on the plate.
#[derive(Clone, Debug)]
pub struct Brim {
    /// Objects and copies.
    pub copies: Vec<(usize, usize)>,
    /// That of the outer walls.
    pub filament: FilamentId,
    /// From the outermost.
    pub loops: Toolpaths,
}

#[derive(Clone, Debug, Default)]
pub struct Adhesion {
    pub skirts: Vec<Skirt>,
    pub brims: Vec<Brim>,
}

/// The SkirtBrim step.
// Orca: Print.cpp::Print::process, Print::_make_skirt
pub fn adhesion(job: &Job, plate: &Plate<'_>) -> Result<Adhesion, SliceError> {
    if plate.print.belt.belt_printer {
        // A flat brim or skirt means nothing on a belt.
        // TODO: brims for belts, see `BeltBrim.cpp`.
        let wants = |o: &PlacedObject<'_>| {
            !matches!(o.context.config.brim.brim_type, BrimType::None | BrimType::Auto)
        };
        if plate.objects.iter().any(wants) {
            return Err(failed("brims for belt printers are not implemented yet"));
        }
        return Ok(Adhesion::default());
    }
    let areas = brim::areas(job, plate)?;
    job.check()?;
    let skirts = skirt::skirts(job, plate, &areas)?;
    job.check()?;
    Ok(Adhesion { skirts, brims: brim::brims(plate, areas)? })
}

fn failed(reason: impl Into<String>) -> SliceError {
    SliceError::Step { step: rslicer_config::Step::SkirtBrim, layer: None, reason: reason.into() }
}

/// Lines around the objects.
struct Line {
    style: PathStyle,
    /// From one to the next, in mm.
    spacing: f64,
}

/// Lines of the first layer, which are the same for all objects.
fn line(plate: &Plate<'_>, role: Role) -> Result<Line, SliceError> {
    let context = plate.objects.first().ok_or_else(|| failed("there are no objects"))?.context;
    let line_width = context.config.slicing.line_width;
    let (print, tools) = (plate.print, &context.tools);
    let on_bed = Some(print.first_layer.initial_layer_line_width).filter(|w| w.number() > 0.0);
    let region = rslicer_print::RegionId(0);
    // Orca: Print.cpp::Print::brim_flow, Print::skirt_flow
    let (filament, width) = match role {
        Role::Brim => {
            let width = on_bed.unwrap_or(context.region(region).walls.inner_wall_line_width);
            (context.filament(region, FlowRole::OuterWall), width)
        }
        _ => (tools.filament(context.config.support.support_filament), on_bed.unwrap_or(line_width)),
    };
    let nozzle = tools.nozzle(filament).diameter;
    let width = FlowRole::InnerWall.resolve_width(width, line_width, nozzle);
    let height = print.first_layer.initial_layer_print_height;
    let flow = rslicer_print::Flow::new(width, height, nozzle)?;
    Ok(Line { style: PathStyle::new(role, &flow), spacing: flow.spacing() })
}
