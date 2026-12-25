//! Collisions between the objects on a plate.

use rslicer_config::enums::{BrimType, DraftShield, SupportType};
use rslicer_config::{DynamicConfig, Layers, Lookup, keys};
use rslicer_geometry::glam::DVec3;
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Polygon, ROUND, Segment, UNITS_PER_MM};

use crate::bed::{Footprint, hull_from_above};
use crate::{Document, InstanceId, PlateId};

/// A problem between copies on a plate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clash<Id = InstanceId> {
    /// The toolhead hits the first while it prints the second. They have to be this many mm further apart.
    TooClose(Id, Id, f64),
    /// Taller than the toolhead can pass when it prints the next ones; the limit is in mm.
    TooTall(Id, f64),
}

/// Pairs of copies on a plate that overlap as seen from above. Holes and overhangs are taken into account, but not whether
/// one fits under the other.
pub fn overlaps(document: &Document, plate: PlateId) -> Vec<(InstanceId, InstanceId)> {
    let copies: Vec<_> = document.on_plate(plate).filter(|(_, i)| i.printable).collect();
    let footprints: Vec<_> = copies.iter().map(|(o, i)| Footprint::new(o, &i.transform)).collect();
    let mut silhouettes: Vec<Option<MultiPolygon>> = vec![None; copies.len()];
    let mut out = Vec::new();
    for b in 0..copies.len() {
        for a in 0..b {
            if !footprints[a].bounds.intersects(&footprints[b].bounds) {
                continue;
            }
            for i in [a, b] {
                silhouettes[i].get_or_insert_with(|| footprints[i].silhouette());
            }
            if let (Some(first), Some(second)) = (&silhouettes[a], &silhouettes[b])
                && first.overlaps(second)
            {
                out.push((copies[a].1.id, copies[b].1.id));
            }
        }
    }
    out
}

/// The room that a toolhead needs when objects are printed one after the other, in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SequentialClearance {
    /// Radius of the toolhead around the nozzle.
    pub radius: f64,
    /// From the nozzle up to the rod or gantry, which spans the bed along X.
    pub rod: f64,
    /// From the nozzle up to the lid.
    pub lid: f64,
    pub printable_height: f64,
    /// From the nozzle up to the wide part of the toolhead. Lower objects only have to stay clear of the nozzle.
    pub nozzle: f64,
    /// How far skirts around each object reach.
    pub skirt: f64,
    /// The skirt gets higher than the nozzle, like a draft shield, so the toolhead can hit it.
    pub shield: bool,
}

/// The widest nozzle tip, in mm.
// Orca: libslic3r.h::MAX_OUTER_NOZZLE_DIAMETER
const NOZZLE_DIAMETER: f64 = 4.0;
/// Leaves room for rounding, so that objects arranged at exactly the clearance are fine.
const TOLERANCE: f64 = 0.2;

impl SequentialClearance {
    pub fn of(printer: &impl Lookup, skirt: f64) -> Self {
        let is_shield = printer.get(keys::DRAFT_SHIELD).is_some_and(|s| s != DraftShield::Disabled);
        let nozzle = printer.get_or_default(keys::NOZZLE_HEIGHT);
        let shield = is_shield || highest(printer, printer.get_or_default(keys::SKIRT_HEIGHT)) > nozzle;
        Self {
            // Orca names the diameter a radius.
            radius: 0.5 * printer.get_or_default(keys::EXTRUDER_CLEARANCE_RADIUS),
            rod: printer.get_or_default(keys::EXTRUDER_CLEARANCE_HEIGHT_TO_ROD),
            lid: printer.get_or_default(keys::EXTRUDER_CLEARANCE_HEIGHT_TO_LID),
            printable_height: printer.get_or_default(keys::PRINTABLE_HEIGHT),
            nozzle,
            skirt,
            shield: shield && skirt > 0.0,
        }
    }

    /// The distance in mm that objects need, measured from what an earlier one has above the bed to whatever a later one
    /// prints. `low` is for plates on which nothing gets as high as the wide part of the toolhead.
    pub fn distance(&self, low: bool) -> f64 {
        if low { NOZZLE_DIAMETER.max(2.0 * self.skirt) } else { 2.0 * (self.radius + self.skirt) }
    }
}

/// The most that a number of layers can be high in mm: each is thinner than the nozzle is wide.
fn highest(printer: &impl Lookup, layers: i32) -> f64 {
    let nozzles = printer.get_or_default(keys::NOZZLE_DIAMETER);
    f64::from(layers) * nozzles.iter().copied().fold(0.0, f64::max)
}

/// How far an object is printed beyond its own outline, in mm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reach {
    /// On the bed: compensation, brim, raft or support.
    pub base: f64,
    /// Higher up, where the toolhead can hit it: compensation and support.
    pub tall: f64,
}

impl Reach {
    /// What the settings of an object make certain before it is sliced.
    pub fn certain(object: &impl Lookup) -> Self {
        let base = if object.get_or_default(keys::RAFT_LAYERS) > 0 {
            object.get_or_default(keys::RAFT_FIRST_LAYER_EXPANSION).max(0.0)
        } else {
            match object.get_or_default(keys::BRIM_TYPE) {
                BrimType::Outer | BrimType::OuterAndInner => brim(object),
                _ => 0.0,
            }
        };
        // Many layers of a raft are as much in the way as the object.
        let is_high = highest(object, object.get_or_default(keys::RAFT_LAYERS))
            > object.get_or_default(keys::NOZZLE_HEIGHT);
        Self { base, tall: if is_high { base } else { 0.0 } }.grown(object)
    }

    /// Compensation moves the walls, and everything around them.
    fn grown(self, object: &impl Lookup) -> Self {
        let by = object.get_or_default(keys::XY_CONTOUR_COMPENSATION).max(0.0);
        Self { base: self.base + by, tall: self.tall + by }
    }

    /// What to leave room for before anything is sliced. `size` is that of the object.
    // Orca: Arrange.cpp::update_arrange_params, get_instance_arrange_poly
    pub fn expected(object: &impl Lookup, size: DVec3) -> Self {
        let is_tree = matches!(
            object.get_or_default(keys::SUPPORT_TYPE),
            SupportType::TreeAuto | SupportType::TreeManual
        );
        let support = match (object.get_or_default(keys::ENABLE_SUPPORT), is_tree) {
            (false, _) => 0.0,
            (true, true) => 12.0,
            (true, false) => 6.0,
        };
        let around = if object.get_or_default(keys::RAFT_LAYERS) > 0 {
            // Below trees, both the raft and its first layer are widened.
            support + 2.0 * object.get_or_default(keys::RAFT_FIRST_LAYER_EXPANSION).max(0.5)
        } else {
            match object.get_or_default(keys::BRIM_TYPE) {
                BrimType::None | BrimType::Inner => 0.0,
                BrimType::Auto => auto_brim(size),
                _ => brim(object),
            }
        };
        Self { base: around.max(support).max(1.0), tall: support }.grown(object)
    }
}

fn brim(object: &impl Lookup) -> f64 {
    let width = object.get_or_default(keys::BRIM_WIDTH);
    if width > 0.0 { width + object.get_or_default(keys::BRIM_OBJECT_GAP).max(0.0) } else { 0.0 }
}

/// About as wide as an automatic brim gets around a block that is printed fast in a material that warps.
// Orca: Brim.cpp::configBrimWidthByVolumeGroups
fn auto_brim(size: DVec3) -> f64 {
    const SPEED: f64 = 300.0;
    const THERMAL_LENGTH: f64 = 100.0;
    let (thin, long) = (size.x.min(size.y).max(0.1), size.x.max(size.y).max(0.1));
    let tipping = 12.0 * size.z * size.z / (thin * thin * long) / 1920.0 * SPEED;
    let length = thin.hypot(long);
    let shrinking = length * 8.0 / THERMAL_LENGTH * size.z.min(30.0) / 30.0;
    let width = tipping.max(shrinking).min(1.5 * length).min(18.0);
    if width < 5.0 && width < 1.5 * length { 0.0 } else { width }
}

/// Checks whether the copies on a plate can be printed one after the other, in the order of the document. `settings` are
/// those of the project.
// Orca: Print.cpp::Print::sequential_print_clearance_valid
pub fn sequence_clashes(
    document: &Document,
    plate: PlateId,
    settings: &DynamicConfig,
    clearance: &SequentialClearance,
) -> Vec<Clash> {
    let copies = document.on_plate(plate).filter(|(_, i)| i.printable).map(|(object, instance)| {
        let (hull, bounds) = hull_from_above(object, &instance.transform);
        let reach = Reach::certain(&Layers(&[&object.settings, settings]));
        (instance.id, hull, bounds.max.z, reach)
    });
    let copies = copies.filter(|(_, hull, ..)| !hull.is_empty());
    let copies = copies.map(|(id, hull, height, reach)| CopyOutline::new(id, hull, height, reach));
    clashes(&copies.collect::<Vec<_>>(), clearance)
}

/// What a copy takes up on the plate, for [`clashes`].
#[derive(Clone, Debug)]
pub struct CopyOutline<Id = InstanceId> {
    pub id: Id,
    /// What rises from the plate, as a convex outline from above: the object and its support.
    pub hull: Polygon,
    /// Everything that is printed, brims and rafts too. Convex as well.
    pub base: Polygon,
    pub height: f64,
}

impl<Id> CopyOutline<Id> {
    /// `hull` is that of the object alone.
    pub fn new(id: Id, hull: Polygon, height: f64, reach: Reach) -> Self {
        let base = grown(&hull, reach.base.max(reach.tall));
        Self { id, base, hull: grown(&hull, reach.tall), height }
    }
}

fn grown(hull: &Polygon, by: f64) -> Polygon {
    if by <= 0.0 {
        return hull.clone();
    }
    let grown = hull.offset_with(by * UNITS_PER_MM, ROUND);
    grown.iter().next().map(|e| e.contour().iter().copied().collect()).unwrap_or_default()
}

/// [`sequence_clashes`] for outlines from elsewhere, in the order in which they are printed.
///
/// The reference looks at nothing but the objects, and so lets the toolhead hit one while it prints the brim, raft or
/// support of another.
pub fn clashes<Id: Copy>(copies: &[CopyOutline<Id>], clearance: &SequentialClearance) -> Vec<Clash<Id>> {
    let is_short = copies.iter().all(|c| c.height < clearance.nozzle);
    let distance = clearance.distance(is_short) - TOLERANCE;
    let between_bases = 2.0 * clearance.skirt - TOLERANCE;
    let mut out = Vec::new();
    for (index, later) in copies.iter().enumerate() {
        for earlier in &copies[..index] {
            let rises = if clearance.shield { &earlier.base } else { &earlier.hull };
            let missing = (distance - gap(rises, &later.base, distance))
                .max(between_bases - gap(&earlier.base, &later.base, distance));
            if missing > 0.0 {
                out.push(Clash::TooClose(earlier.id, later.id, missing));
            }
        }
    }
    let reach = 0.5 * distance * UNITS_PER_MM;
    for (index, copy) in copies.iter().enumerate() {
        let own = copy.hull.bounds();
        let later = &copies[index + 1..];
        // The rod passes over this copy while something further along X is printed.
        let is_under_rod = later.iter().any(|other| {
            let other = other.base.bounds();
            let (low, high) = (f64::from(other.min.y) - reach, f64::from(other.max.y) + reach);
            low.max(own.min.y.into()) < high.min(own.max.y.into())
        });
        let limit = if is_under_rod {
            clearance.rod
        } else if later.is_empty() {
            clearance.printable_height
        } else {
            clearance.lid
        };
        if copy.height > limit {
            out.push(Clash::TooTall(copy.id, limit));
        }
    }
    out
}

/// The distance between convex outlines in mm, or how deep they are in each other as a negative number. Only roughly
/// right beyond `enough`.
fn gap(a: &Polygon, b: &Polygon, enough: f64) -> f64 {
    let (first, second) = (a.bounds(), b.bounds());
    let apart =
        |a: [i32; 2], b: [i32; 2]| (f64::from(b[0]) - f64::from(a[1])).max(f64::from(a[0]) - f64::from(b[1]));
    let rough = apart([first.min.x, first.max.x], [second.min.x, second.max.x])
        .max(apart([first.min.y, first.max.y], [second.min.y, second.max.y]))
        / UNITS_PER_MM;
    if rough > enough {
        return rough;
    }
    // They are apart if all of one is on the far side of an edge of the other.
    let beyond = beyond(a, b).max(beyond(b, a));
    if beyond <= 0.0 {
        return beyond / UNITS_PER_MM;
    }
    nearest(a, b).min(nearest(b, a)).sqrt() / UNITS_PER_MM
}

/// Counter-clockwise.
fn edges(of: &Polygon) -> impl Iterator<Item = Segment> + '_ {
    let next = of.points.iter().cycle().skip(1);
    of.points.iter().zip(next).map(|(&a, &b)| Segment::new(a, b))
}

/// How far all of `b` is outside of an edge of `a`, at most.
fn beyond(a: &Polygon, b: &Polygon) -> f64 {
    let of_edge = |edge: Segment| {
        let out = |p: &Point| (*p - edge.a).cross(edge.vector()) as f64 / edge.length();
        b.points.iter().map(out).fold(f64::INFINITY, f64::min)
    };
    edges(a).filter(|e| e.a != e.b).map(of_edge).fold(f64::NEG_INFINITY, f64::max)
}

/// The shortest squared distance from the edges of `a` to the corners of `b`.
fn nearest(a: &Polygon, b: &Polygon) -> f64 {
    let of_edge = |edge: Segment| b.points.iter().map(|p| edge.distance_sq(*p)).fold(f64::INFINITY, f64::min);
    edges(a).map(of_edge).fold(f64::INFINITY, f64::min)
}

#[cfg(test)]
mod tests {
    use rslicer_config::OptionId;
    use rslicer_geometry::glam::DVec2;

    use super::*;

    // Orca: test_sequential_clearance.cpp

    /// 5 mm along X and 10 mm along Y.
    fn copy(id: u32, x: f64, y: f64, height: f64) -> CopyOutline {
        let corner = |dx, dy| Point::from_mm(DVec2::new(x + dx, y + dy));
        let hull = [corner(0.0, 0.0), corner(5.0, 0.0), corner(5.0, 10.0), corner(0.0, 10.0)];
        CopyOutline::new(InstanceId(id), hull.into_iter().collect(), height, Reach::default())
    }

    fn too_tall(copies: &[CopyOutline]) -> Vec<(u32, f64)> {
        let clearance = SequentialClearance {
            radius: 0.1,
            rod: 10.0,
            lid: 30.0,
            printable_height: 200.0,
            nozzle: 0.0,
            skirt: 0.0,
            shield: false,
        };
        let tall = |c: Clash| match c {
            Clash::TooTall(id, limit) => Some((id.0, limit)),
            Clash::TooClose(..) => None,
        };
        clashes(copies, &clearance).into_iter().filter_map(tall).collect()
    }

    #[test]
    fn printing_order_decides_who_is_too_tall() {
        for y in [-20.0, 20.0] {
            assert_eq!(too_tall(&[copy(1, 20.0, 0.0, 50.0), copy(2, 0.0, y, 50.0)]), [(1, 30.0)]);
        }
    }

    #[test]
    fn chains_of_rows() {
        let copies = [copy(1, 20.0, 0.0, 50.0), copy(2, 10.0, 8.0, 50.0), copy(3, 0.0, 16.0, 50.0)];
        assert_eq!(too_tall(&copies), [(1, 10.0), (2, 10.0)]);
    }

    #[test]
    fn the_rod_matters_within_a_row() {
        for (y, limit) in [(9.0, 10.0), (10.0, 30.0), (11.0, 30.0)] {
            assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 50.0), copy(2, 20.0, y, 50.0)]), [(1, limit)], "{y}");
        }
    }

    #[test]
    fn the_last_may_be_as_tall_as_the_printer() {
        assert_eq!(too_tall(&[]), []);
        assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 200.0)]), []);
        assert_eq!(too_tall(&[copy(1, 0.0, 0.0, 201.0)]), [(1, 200.0)]);
    }

    const HEAD: SequentialClearance = SequentialClearance {
        radius: 20.0,
        rod: 40.0,
        lid: 90.0,
        printable_height: 200.0,
        nozzle: 3.0,
        skirt: 0.0,
        shield: false,
    };

    /// The pairs that are too close, and by how much, to 0.1 mm.
    fn too_close(copies: &[CopyOutline], clearance: &SequentialClearance) -> Vec<(u32, u32, f64)> {
        let close = |c: Clash| match c {
            Clash::TooClose(a, b, missing) => Some((a.0, b.0, (missing * 10.0).round() / 10.0)),
            Clash::TooTall(..) => None,
        };
        clashes(copies, clearance).into_iter().filter_map(close).collect()
    }

    #[test]
    fn distance_depends_on_the_height() {
        let gap = |gap: f64, height| {
            too_close(&[copy(1, 0.0, 0.0, height), copy(2, 5.0 + gap, 0.0, height)], &HEAD)
        };
        assert_eq!(gap(40.0, 20.0), []);
        assert_eq!(gap(39.0, 20.0), [(1, 2, 0.8)]);
        assert_eq!(gap(4.0, 2.0), [], "the toolhead passes over low objects");
        assert_eq!(gap(3.0, 2.0), [(1, 2, 0.8)]);
    }

    #[test]
    fn all_that_a_later_object_prints_needs_room() {
        let close = |[a, b]: [Reach; 2], distance: f64, head: &SequentialClearance| {
            let copies = [(copy(1, 0.0, 0.0, 20.0), a), (copy(2, 5.0 + distance, 0.0, 20.0), b)];
            too_close(&copies.map(|(c, reach)| CopyOutline::new(c.id, c.hull, c.height, reach)), head)
        };
        let (none, brim) = (Reach::default(), Reach { base: 8.0, tall: 0.0 });
        let support = Reach { base: 6.0, tall: 6.0 };
        // Orca lets this pass.
        assert_eq!(close([none, brim], 41.0, &HEAD), [(1, 2, 6.8)]);
        assert_eq!(close([none, brim], 48.0, &HEAD), []);
        // The toolhead passes over the brim of an earlier object.
        assert_eq!(close([brim, none], 41.0, &HEAD), []);
        assert_eq!(close([support, brim], 48.0, &HEAD), [(1, 2, 5.8)]);
        assert_eq!(close([support, brim], 54.0, &HEAD), []);
        // A draft shield goes around the brim and is high.
        let shield = SequentialClearance { skirt: 3.0, shield: true, ..HEAD };
        assert_eq!(close([brim, none], 53.0, &shield), [(1, 2, 0.8)]);
        // The brims of low objects only must not touch.
        let low = SequentialClearance { nozzle: 30.0, ..HEAD };
        assert_eq!(close([brim, brim], 14.0, &low), [(1, 2, 1.8)]);
        assert_eq!(close([brim, none], 14.0, &low), []);
        // The later brim must stay clear of the earlier object by the nozzle.
        assert_eq!(close([none, brim], 11.0, &low), [(1, 2, 0.8)]);
    }

    #[test]
    fn high_skirts_are_in_the_way() {
        let has_shield = |pairs: &[(&str, &str)]| {
            let mut config = DynamicConfig::new();
            for (key, value) in [("nozzle_height", "4"), ("nozzle_diameter", "0.4")].iter().chain(pairs) {
                config.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
            }
            SequentialClearance::of(&config, 3.0).shield
        };
        assert!(!has_shield(&[]));
        assert!(!has_shield(&[("skirt_height", "3")]));
        assert!(has_shield(&[("skirt_height", "50")]));
        assert!(has_shield(&[("draft_shield", "enabled")]));
    }

    #[test]
    fn distances_between_outlines() {
        let hull = |x: f64, y: f64| copy(0, x, y, 1.0).hull;
        let check = |x, y, expected: f64| {
            let gap = gap(&hull(0.0, 0.0), &hull(x, y), 50.0);
            assert!((gap - expected).abs() < 1e-3, "{gap} {expected}");
        };
        check(8.0, 14.0, 5.0);
        check(4.0, 5.0, -1.0);
        check(0.0, 0.0, -5.0);
        check(5.0, 0.0, 0.0);
        assert!(gap(&hull(0.0, 0.0), &hull(99.0, 0.0), 50.0) > 50.0);
    }

    #[test]
    fn settings_tell_how_far_an_object_reaches() {
        let settings = |pairs: &[(&str, &str)]| {
            let mut config = DynamicConfig::new();
            for (key, value) in pairs {
                config.set_text(OptionId::from_key(key).unwrap(), value).unwrap();
            }
            config
        };
        let brim = settings(&[("brim_type", "outer_only"), ("brim_width", "5"), ("brim_object_gap", "0.1")]);
        assert_eq!(Reach::certain(&brim), Reach { base: 5.1, tall: 0.0 });
        let raft =
            settings(&[("raft_layers", "2"), ("raft_first_layer_expansion", "3"), ("brim_width", "9")]);
        assert_eq!(Reach::certain(&raft), Reach { base: 3.0, tall: 0.0 });
        let high = settings(&[("raft_layers", "20"), ("raft_first_layer_expansion", "3")]);
        assert_eq!(Reach::certain(&high), Reach { base: 3.0, tall: 3.0 });
        let auto = settings(&[("brim_type", "auto_brim"), ("brim_width", "5")]);
        let wide = settings(&[
            ("raft_layers", "2"),
            ("raft_first_layer_expansion", "3"),
            ("xy_contour_compensation", "45"),
        ]);
        assert_eq!(Reach::certain(&wide), Reach { base: 48.0, tall: 45.0 });
        assert_eq!(Reach::certain(&auto), Reach::default(), "it may turn out not to need one");
        assert_eq!(Reach::expected(&auto, DVec3::splat(20.0)), Reach { base: 1.0, tall: 0.0 });
        assert!(Reach::expected(&auto, DVec3::new(10.0, 10.0, 80.0)).base > 10.0);
        let tree = settings(&[("enable_support", "1"), ("support_type", "tree(auto)")]);
        assert_eq!(Reach::expected(&tree, DVec3::splat(20.0)).tall, 12.0);
    }
}
