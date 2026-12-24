//! Ways around walls and around what the toolhead must not run into.

use rslicer_config::exclusions::{ExcludedVolume, Exclusion, Exclusions};
use rslicer_config::{FloatOrPercent, PrintConfig};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MITER, MultiPolygon, Point, Polygon, Rect, Segment, SegmentTree, UNITS_PER_MM,
};

/// Rings are followed this closely, in mm. Fewer points make smoother travels.
const TOLERANCE: f64 = 0.02;
/// Points on rings are rounded, so ways between them are looked at without their last few units.
const ROUNDING: f64 = 20.0;

/// Closed outlines that can be walked along.
#[derive(Debug)]
struct Rings {
    tree: SegmentTree,
    rings: Vec<Vec<Point>>,
    /// For each point of each ring, the way to it from the first one, and at the end the whole length.
    distances: Vec<Vec<f64>>,
}

impl Rings {
    fn new(area: &MultiPolygon) -> Self {
        let rings: Vec<Vec<Point>> = area.rings().map(|r| r[..].to_vec()).collect();
        let distances = area.rings().map(|ring| {
            let mut sum = 0.0;
            let lengths = ring.segments().map(|s| {
                sum += s.length();
                sum
            });
            std::iter::once(0.0).chain(lengths).collect()
        });
        Self { tree: SegmentTree::from(area), distances: distances.collect(), rings }
    }

    /// The straight way from `a` to `b`, but along each ring from where it first meets that to where it last does.
    /// Of the two ways along a ring it takes the shorter one that is `allowed`.
    // Orca: AvoidCrossingPerimeters.cpp::avoid_perimeters_inner
    fn follow(&self, a: Point, b: Point, allowed: impl Fn(&[Point]) -> bool) -> Option<Vec<Point>> {
        let crossings: Vec<_> = self.tree.crossings(Segment::new(a, b));
        let crossings: Vec<_> = crossings.iter().map(|c| (self.tree.locate(c.segment), c.point)).collect();
        let mut out = vec![a];
        let mut next = 0;
        while let Some(&((ring, from), enters)) = crossings.get(next) {
            let last = crossings.iter().rposition(|((r, _), _)| *r == ring).unwrap_or(next);
            let ((_, to), leaves) = crossings[last];
            next = last + 1;
            out.push(enters);
            if (from, enters) != (to, leaves) {
                let mut ways = self.along(ring, (from, enters), (to, leaves));
                if ways[1].0 < ways[0].0 {
                    ways.swap(0, 1);
                }
                let is_allowed = |way: &&(f64, Vec<Point>)| allowed(&way.1);
                out.extend(&ways.iter().find(is_allowed)?.1);
            }
            out.push(leaves);
        }
        out.push(b);
        out.dedup();
        Some(out)
    }

    /// Both ways along a ring from one point on it to another, with their lengths.
    fn along(&self, ring: usize, from: (usize, Point), to: (usize, Point)) -> [(f64, Vec<Point>); 2] {
        let (points, distances) = (&self.rings[ring], &self.distances[ring]);
        let count = points.len();
        let place = |(i, p): (usize, Point)| distances[i] + points[i].distance(p);
        let ahead = place(to) - place(from);
        let ahead_first = ahead >= 0.0;
        // Corners between the two in the direction of the ring.
        let forward = |from: usize, to: usize, wraps: bool| -> Vec<Point> {
            let steps = if wraps { (to + count - from - 1) % count + 1 } else { to - from };
            (1..=steps).map(|i| points[(from + i) % count]).collect()
        };
        let there = forward(from.0, to.0, !ahead_first);
        let mut back = forward(to.0, from.0, ahead_first);
        back.reverse();
        let whole = distances[count];
        [(ahead.rem_euclid(whole), there), ((-ahead).rem_euclid(whole), back)]
    }
}

/// Leaves out points that `is_free` ways can skip.
// Orca: AvoidCrossingPerimeters.cpp::simplify_travel, ExclusionVolumeTravelAvoidance.cpp::simplify_path
fn cut_corners(way: &[Point], is_free: impl Fn(Point, Point) -> bool) -> Vec<Point> {
    let end = way.len() - 1;
    let mut out = vec![way[0]];
    let mut at = 0;
    while at < end {
        let fits = |to: usize| to == at + 1 || is_free(way[at], way[to]);
        let mut to = end;
        if !fits(end) {
            // Ever larger steps, then halves of the last one: trying all points would take too long on round outlines.
            let mut step = 1;
            while at + 2 * step < end && fits(at + 2 * step) {
                step *= 2;
            }
            to = at + step;
            while step > 1 {
                step /= 2;
                if to + step < end && fits(to + step) {
                    to += step;
                }
            }
        }
        out.push(way[to]);
        at = to;
    }
    out
}

/// A way without its ends, which may lie on a ring. `None` if nothing is left.
fn inner(a: Point, b: Point) -> Option<Segment> {
    let length = a.distance(b);
    let t = ROUNDING / length;
    (length > 4.0 * ROUNDING).then(|| Segment::new(a.lerp(b, t), a.lerp(b, 1.0 - t)))
}

/// Where the nozzle can travel over an object without crossing its walls.
#[derive(Debug)]
pub struct Interior {
    /// The slices, a bit smaller. Ways inside do not cross walls.
    slices: SegmentTree,
    bounds: Rect,
    /// Where detours go, well inside of the walls.
    rings: Rings,
    /// Distance between walls in units.
    spacing: f64,
}

impl Interior {
    /// `width` and `spacing` are those of walls, in mm. `visible` are areas that detours should not lead over.
    // Orca: AvoidCrossingPerimeters.cpp::get_boundary, init_layer
    pub fn new(slices: &MultiPolygon, visible: &MultiPolygon, width: f64, spacing: f64) -> Self {
        let spacing = spacing * UNITS_PER_MM;
        let mut inside = MultiPolygon::default();
        for island in slices.iter() {
            // Narrow parts need detours closer to the walls, or else islands fall apart.
            let holes = island.holes().len();
            let whole =
                |area: &MultiPolygon| area.len() == 1 && area.iter().all(|a| a.holes().len() == holes);
            let area = [1.5, 1.0, 0.6].map(|part| part * spacing);
            let area = area.iter().map(|d| island.offset(-d)).find(whole);
            inside.extend(area.unwrap_or_else(|| island.offset(-0.6 * spacing)).iter());
        }
        if !visible.is_empty() {
            inside = inside.difference(visible);
        }
        let slices = SegmentTree::from(&slices.offset_with(-0.45 * width * UNITS_PER_MM, MITER));
        let rings = Rings::new(&inside.simplify(TOLERANCE * UNITS_PER_MM));
        Self { bounds: slices.bounds(), slices, rings, spacing }
    }

    fn contains(&self, way: Segment) -> bool {
        self.bounds.contains(way.a)
            && self.bounds.contains(way.b)
            && self.slices.contains(way.a)
            && !self.slices.intersects(way)
    }

    /// A way from `a` to `b` that crosses walls as little as possible, unless that is too much longer than the
    /// straight one. It includes both ends.
    // Orca: AvoidCrossingPerimeters.cpp::AvoidCrossingPerimeters::travel_to
    pub fn detour(&self, a: Point, b: Point, longest: FloatOrPercent) -> Vec<Point> {
        let straight = vec![a, b];
        if a == b || self.rings.tree.is_empty() || self.contains(Segment::new(a, b)) {
            return straight;
        }
        // Lines next to an outline start and end outside of the rings.
        let enter = |p: Point| {
            let near = || self.rings.tree.nearest_within(p, 2.0 * self.spacing).map(|n| n.point);
            if self.rings.tree.contains(p) { p } else { near().unwrap_or(p) }
        };
        let Some(between) = self.rings.follow(enter(a), enter(b), |_| true) else { return straight };
        let mut way = vec![a];
        way.extend(between);
        way.push(b);
        way.dedup();
        let is_free = |p: Point, q: Point| {
            let Some(line) = inner(p, q) else { return true };
            // From outside of the rings, a way may enter them once.
            let outside = [(p, a), (q, b)].into_iter().filter(|(p, end)| p == end && enter(*p) != *p).count();
            match self.rings.tree.crossings(line).len() {
                0 => self.rings.tree.contains(line.midpoint()) || self.contains(line),
                n => n <= outside && self.contains(line),
            }
        };
        let way = cut_corners(&way, is_free);
        let direct = a.distance(b);
        let longest = match longest {
            FloatOrPercent::Value(mm) => mm * UNITS_PER_MM,
            FloatOrPercent::Percent(_) => longest.over(direct),
        };
        let length: f64 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
        if longest > 0.0 && length - direct > longest { straight } else { way }
    }
}

/// What a nozzle must not run into, in the coordinates of the model.
#[derive(Debug, Default)]
pub struct Obstacles {
    volumes: Vec<ExcludedVolume>,
    bed: Option<SegmentTree>,
    /// Units kept between the nozzle and the volumes.
    clearance: f64,
    /// Around the volumes at the heights of the last travel, which most travels share.
    last: Option<Around>,
}

#[derive(Debug)]
struct Around {
    active: Vec<bool>,
    /// What travels stay out of.
    blocked: SegmentTree,
    /// Where detours go, a bit farther out.
    rings: Rings,
}

impl Obstacles {
    /// Those of all extruders.
    // Orca: ExclusionVolumeTravelAvoidance.cpp::ExclusionVolumeTravelAvoidance::init
    pub fn of(config: &PrintConfig) -> Vec<Self> {
        let widest = config.extruders.nozzle_diameter.iter().copied().fold(0.0, f64::max);
        let clearance = (0.1 * widest).max(0.05) * UNITS_PER_MM;
        let bed = polygon(&config.bed.printable_area.iter().copied().collect::<Vec<_>>());
        let of = |mut volumes: Vec<ExcludedVolume>| {
            volumes.retain(|v| v.kind == Exclusion::Collision);
            let bed = (!volumes.is_empty() && bed.len() > 2).then(|| SegmentTree::from_rings([&*bed]));
            Self { volumes, bed, clearance, last: None }
        };
        Exclusions::from(config).by_extruder().into_iter().map(of).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.volumes.is_empty()
    }

    /// Leads a way over the plate around the volumes between two heights in mm. Returns whether it had to change.
    // Orca: ExclusionVolumeTravelAvoidance.cpp::ExclusionVolumeTravelAvoidance::route
    pub fn avoid(&mut self, way: &mut Vec<Point>, [low, high]: [f64; 2]) -> bool {
        let is_active = |v: &ExcludedVolume| v.z_min <= high + EPSILON_MM && low <= v.z_max + EPSILON_MM;
        let active: Vec<bool> = self.volumes.iter().map(is_active).collect();
        if !active.contains(&true) {
            return false;
        }
        if self.last.as_ref().is_none_or(|a| a.active != active) {
            let used = self.volumes.iter().zip(&active).filter(|(_, active)| **active);
            let outlines: Vec<_> = used.map(|(v, _)| polygon(&v.outline)).collect();
            let merged = outlines.merged();
            let grown = |part| merged.offset(part * self.clearance).merged();
            let (blocked, rings) = (SegmentTree::from(&grown(0.8)), Rings::new(&grown(1.0)));
            self.last = Some(Around { active, blocked, rings });
        }
        let Some(Around { blocked, rings, .. }) = &self.last else { return false };
        let is_free = |a: Point, b: Point| !blocked.intersects(Segment::new(a, b)) && !blocked.contains(a);
        if way.windows(2).all(|w| is_free(w[0], w[1])) {
            return false;
        }
        let ends = [way.first(), way.last()].into_iter().flatten();
        if ends.into_iter().any(|p| blocked.contains(*p)) {
            tracing::warn!("a travel starts or ends in an excluded volume");
            return false;
        }
        let on_bed =
            |points: &[Point]| self.bed.as_ref().is_none_or(|bed| points.iter().all(|p| bed.contains(*p)));
        let mut around = vec![];
        for w in way.windows(2) {
            let part = if is_free(w[0], w[1]) { Some(w.to_vec()) } else { rings.follow(w[0], w[1], on_bed) };
            let Some(part) = part else {
                tracing::warn!("a travel cannot get around an excluded volume");
                return false;
            };
            around.extend(part);
        }
        around.dedup();
        *way = cut_corners(&around, is_free);
        true
    }
}

fn polygon(points: &[DVec2]) -> Polygon {
    points.iter().map(|p| Point::from_mm(*p)).collect()
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::ExPolygon;

    use super::*;

    const NO_LIMIT: FloatOrPercent = FloatOrPercent::Value(0.0);

    fn mm(x: f64, y: f64) -> Point {
        Point::from_mm(DVec2::new(x, y))
    }

    fn ring(points: &[(f64, f64)]) -> Polygon {
        points.iter().map(|&(x, y)| mm(x, y)).collect()
    }

    fn rect(x: [f64; 2], y: [f64; 2]) -> Polygon {
        ring(&[(x[0], y[0]), (x[1], y[0]), (x[1], y[1]), (x[0], y[1])])
    }

    fn interior(slices: &MultiPolygon) -> Interior {
        Interior::new(slices, &MultiPolygon::default(), 0.45, 0.4)
    }

    fn length(way: &[Point]) -> f64 {
        way.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>() / UNITS_PER_MM
    }

    fn crossings(slices: &MultiPolygon, way: &[Point]) -> usize {
        let tree = SegmentTree::from(slices);
        way.windows(2).map(|w| tree.crossings(Segment::new(w[0], w[1])).len()).sum()
    }

    /// Two arms, 10 mm wide and 30 mm long, that hang together at the bottom.
    fn u() -> MultiPolygon {
        let points = [
            (0.0, 0.0),
            (30.0, 0.0),
            (30.0, 40.0),
            (20.0, 40.0),
            (20.0, 10.0),
            (10.0, 10.0),
            (10.0, 40.0),
            (0.0, 40.0),
        ];
        ExPolygon::new(ring(&points)).into()
    }

    #[test]
    fn goes_through_the_object_instead_of_across_a_gap() {
        let slices = u();
        let interior = interior(&slices);
        // From infill to infill, and from outer wall to outer wall.
        for (a, b) in [(mm(5.0, 35.0), mm(25.0, 35.0)), (mm(9.8, 35.0), mm(20.2, 35.0))] {
            let way = interior.detour(a, b, NO_LIMIT);
            assert_eq!((way[0], way[way.len() - 1]), (a, b));
            assert_eq!(crossings(&slices, &way), 0, "{way:?}");
            assert!((50.0..72.0).contains(&length(&way)), "{}", length(&way));
            assert!(way.len() < 9, "{way:?}");
        }
    }

    #[test]
    fn stays_straight_where_nothing_is_in_the_way_or_the_detour_is_too_long() {
        let interior = interior(&u());
        let (a, b) = (mm(5.0, 35.0), mm(25.0, 35.0));
        assert_eq!(interior.detour(a, mm(5.0, 2.0), NO_LIMIT).len(), 2);
        for limit in [FloatOrPercent::Value(20.0), FloatOrPercent::Percent(100.0)] {
            assert_eq!(interior.detour(a, b, limit), [a, b]);
        }
        assert!(interior.detour(a, b, FloatOrPercent::Percent(400.0)).len() > 2);
    }

    #[test]
    fn takes_the_shorter_way_around_a_hole() {
        let circle = |r: f64| -> Vec<(f64, f64)> {
            (0..720).map(|i| f64::from(i).to_radians() / 2.0).map(|a| (r * a.cos(), r * a.sin())).collect()
        };
        let mut hole = circle(5.0);
        hole.reverse();
        let slices: MultiPolygon = ExPolygon::from_rings([&*ring(&circle(15.0)), &*ring(&hole)]).into();
        let way = interior(&slices).detour(mm(-10.0, 1.0), mm(10.0, 1.0), NO_LIMIT);
        assert_eq!(crossings(&slices, &way), 0);
        assert!(way[1..way.len() - 1].iter().all(|p| p.y > 0), "{way:?}");
        assert!(length(&way) < 23.5, "{}", length(&way));
    }

    #[test]
    fn crosses_between_islands_once() {
        let slices = [rect([0.0, 10.0], [0.0, 10.0]), rect([20.0, 30.0], [0.0, 10.0])].merged();
        let way = interior(&slices).detour(mm(5.0, 5.0), mm(25.0, 5.0), NO_LIMIT);
        assert_eq!(crossings(&slices, &way), 2);
        assert!(length(&way) < 20.1);
    }

    fn obstacles(volumes: &[(Polygon, [f64; 2])]) -> Obstacles {
        let volume = |(outline, z): &(Polygon, [f64; 2])| ExcludedVolume {
            outline: outline.points.iter().map(|p| p.to_mm()).collect(),
            z_min: z[0],
            z_max: z[1],
            kind: Exclusion::Collision,
            has_z_range: true,
        };
        Obstacles {
            volumes: volumes.iter().map(volume).collect(),
            bed: Some(SegmentTree::from_rings([&*rect([0.0, 100.0], [0.0, 100.0])])),
            clearance: 0.05 * UNITS_PER_MM,
            last: None,
        }
    }

    #[test]
    fn goes_around_excluded_volumes_at_their_heights() {
        // They overlap, so the way has to go around both.
        let volumes = [
            (rect([40.0, 50.0], [20.0, 60.0]), [0.0, 10.0]),
            (rect([45.0, 60.0], [50.0, 70.0]), [0.0, 10.0]),
        ];
        let mut obstacles = obstacles(&volumes);
        let (a, b) = (mm(20.0, 40.0), mm(80.0, 40.0));
        let mut way = vec![a, b];
        assert!(!obstacles.avoid(&mut way, [11.0, 12.0]));
        assert!(obstacles.avoid(&mut way, [5.0, 12.0]));
        assert_eq!((way[0], way[way.len() - 1]), (a, b));
        let blocked = volumes.map(|v| v.0).merged();
        assert_eq!(crossings(&blocked, &way), 0, "{way:?}");
        assert!(way.len() == 4 && way[1..3].iter().all(|p| p.y < mm(0.0, 20.0).y), "{way:?}");
        assert!(!obstacles.avoid(&mut way, [5.0, 12.0]));
    }

    #[test]
    fn stays_on_the_bed() {
        // The short way would leave the bed.
        let mut obstacles = obstacles(&[(rect([40.0, 60.0], [-5.0, 70.0]), [0.0, 10.0])]);
        let mut way = vec![mm(20.0, 10.0), mm(80.0, 10.0)];
        assert!(obstacles.avoid(&mut way, [1.0, 1.0]));
        assert!(way.iter().any(|p| p.y > mm(0.0, 70.0).y), "{way:?}");
        // No way at all.
        let mut wall = self::obstacles(&[(rect([40.0, 60.0], [-5.0, 105.0]), [0.0, 10.0])]);
        assert!(!wall.avoid(&mut vec![mm(20.0, 10.0), mm(80.0, 10.0)], [1.0, 1.0]));
    }
}
