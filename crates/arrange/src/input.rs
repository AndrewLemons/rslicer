use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{MultiPolygon, Point, PointsExt, Polygon, Rotation, Vector};

/// Where a part lies on its plate: turned about the origin of its outline, then moved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// Radians, counter-clockwise.
    pub rotation: f64,
    pub offset: Vector,
}

impl Pose {
    pub fn apply(&self, outline: &MultiPolygon) -> MultiPolygon {
        let mut placed = outline.clone();
        placed.points_mut().rotate(Rotation::new(self.rotation));
        placed.translate(self.offset);
        placed
    }
}

/// Filaments of a high and a low temperature class cannot share a plate: one of them would clog or not stick.
// Orca: Print.cpp::is_filaments_compatible
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Temperature {
    Low,
    High,
    /// Prints along with either.
    #[default]
    Any,
}

/// A part to arrange. Lengths are in millimetres, outlines in units.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// What the part covers when seen from above, before `rotation`. Parts may nest into concave outlines and holes;
    /// pass the convex hull to prevent that. Printing object by object always uses the hull.
    pub outline: MultiPolygon,
    /// The present rotation, kept unless [`Options::rotate`] or [`Options::align_to_y`] is set.
    pub rotation: f64,
    pub height: f64,
    /// Height of the lowest point above the plate.
    pub bottom: f64,
    /// How far a brim or support sticks out from the outline. Orca assumes 1 without support, 6 with normal and 12 with
    /// tree support.
    pub reach: f64,
    /// How far something that the print head can hit sticks out higher up: supports, but no brim or raft.
    pub high_reach: f64,
    /// Items of high priority get their place first.
    pub priority: i32,
    /// Filament slots the part uses.
    pub filaments: Vec<u16>,
    pub temperature: Temperature,
    /// Bed temperature of the first layer. Items that share it are placed together.
    pub bed_temperature: i32,
    /// Nozzles that print the part, for [`KeepOut::nozzle`]. Empty means any.
    pub nozzles: Vec<u16>,
}

/// A part that stays where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Fixed {
    pub part: Item,
    pub offset: Vector,
}

/// An area of the plate that parts stay out of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeepOut {
    pub area: MultiPolygon,
    /// Distance to parts, on top of their reach.
    pub gap: f64,
    /// Only parts printed by this nozzle are affected.
    pub nozzle: Option<u16>,
    /// Only parts that occupy heights in this range are affected.
    pub heights: Option<(f64, f64)>,
    /// Parts that fit nowhere else may use the area, such as the strip for flow calibration.
    pub soft: bool,
}

/// The prime tower of a plate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tower {
    pub outline: MultiPolygon,
    pub reach: f64,
    /// A tower that is already there. Without a pose the tower is placed next to the parts, on plates that need it.
    pub pose: Option<Pose>,
    /// Whether plates with a single filament need the tower too, as smooth timelapses do.
    pub always: bool,
    /// Set when the tower stays lower than the parts because layers without a tool change skip it. The print head then has
    /// to come down beside them.
    pub low: Option<Clearance>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plate {
    /// The printable area, in any shape. For printers with several carriages, the zone of the main one.
    pub area: Polygon,
    pub keep_outs: Vec<KeepOut>,
    pub fixed: Vec<Fixed>,
    pub tower: Option<Tower>,
    /// Nothing is placed on a locked plate.
    pub locked: bool,
}

/// The room the print head needs when it comes down next to something printed earlier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clearance {
    /// From anything high of a part printed earlier to all of a part printed later, its brim, raft and support included.
    /// The head is this wide above `nozzle.height`. Includes skirts around the parts.
    pub radius: f64,
    /// The same if all parts are lower than that.
    pub nozzle_radius: f64,
    pub nozzle_height: f64,
    /// The gantry sweeps the whole width of the plate at this height above the nozzle, over the depth of the part being
    /// printed and this much more.
    pub rod_height: f64,
    pub rod_distance: f64,
    /// Nothing printed earlier may be higher than this.
    pub lid_height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

/// A printer with an endless belt: parts print in the order they lie along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Belt {
    pub axis: Axis,
    /// Printing starts at the high end.
    pub reversed: bool,
    /// How far the tilted layers lean forward per height: the cotangent of the angle to the belt.
    pub lean: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Distance between parts. `None` leaves room for the reach of both.
    pub spacing: Option<f64>,
    /// Distance between the reach of a part and the edge of the plate. Given up for parts that would not fit otherwise.
    pub edge_margin: f64,
    /// Room for the skirt at the edge of the plate. Never given up.
    pub skirt: f64,
    /// Turns parts where that packs them better.
    pub rotate: bool,
    /// Turns the long side of parts along Y, which suits printers that move the bed. Takes precedence over `rotate`.
    pub align_to_y: bool,
    /// Prints one object after the other. [`Arrangement::print_order`] is the order that works.
    pub by_object: Option<Clearance>,
    /// Lets parts of different filaments share a plate.
    pub mix_filaments: bool,
    /// Where on the plate parts go, as fractions of its width and depth.
    pub center: DVec2,
    pub belt: Option<Belt>,
    /// The printable height.
    pub max_height: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            spacing: None,
            edge_margin: 1.0,
            skirt: 0.0,
            rotate: false,
            align_to_y: false,
            by_object: None,
            mix_filaments: true,
            center: DVec2::splat(0.5),
            belt: None,
            max_height: f64::INFINITY,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub plate: usize,
    pub pose: Pose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The outline covers no area.
    Empty,
    TooHigh,
    /// Larger than the free room of any plate, even with nothing else to place.
    TooLarge,
    /// All plates are full, or hold parts it cannot be printed with.
    NoRoom,
}

/// Something on a plate, by its index in the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Item(usize),
    Fixed(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arrangement {
    /// For each item its place, or why it has none.
    pub placements: Vec<Result<Placement, Reason>>,
    /// Per plate, the tower that was placed. `None` when the plate needs none or came with one.
    pub towers: Vec<Option<Pose>>,
    /// Per plate, the parts from first to last to print. Matters when printing by object.
    pub print_order: Vec<Vec<Part>>,
}

impl Arrangement {
    /// Items without a place.
    pub fn left_over(&self) -> impl Iterator<Item = (usize, Reason)> + '_ {
        self.placements.iter().enumerate().filter_map(|(i, p)| Some((i, p.err()?)))
    }
}

pub(crate) fn vector(p: Point) -> Vector {
    p - Point::ZERO
}
