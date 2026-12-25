//! Draws areas as lines: filled, with walls, or hollow.

use rslicer_fill::{Hatcher, Hatching};
use rslicer_geometry::{
    AreaOps, Cap, EPSILON, ExPolygon, ExPolygonRef, Keep, MITER, MultiPolygon, Path, PathClipper, Pieces,
    Point, PointsExt, Polygon, Polyline, Ring, Rotation, Segment, SegmentTree, mm_to_units_f64, stroke,
};
use rslicer_print::{ChainInfo, FlowError, GroupInfo, GroupWriter, Order, PathStyle, RegionId, Toolpaths};

use crate::util::SQUARE;

const REGION: RegionId = RegionId(0);
/// Nozzles would hit the start of a loop if it were closed, in line spacings.
const LOOP_GAP: f64 = 0.15;
/// Length of the line that leads to a loop, in line spacings.
const ANCHOR: f64 = 6.0;

pub fn group(order: Order) -> GroupInfo {
    GroupInfo::without_island(REGION, order)
}

/// How an area is printed.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub hatching: Hatching,
    pub style: PathStyle,
    /// Between lines that touch, in units.
    pub spacing: f64,
    pub walls: Walls,
    /// Sparse lines leave stretches of the outline bare. Draw those that are long, or things on top would sag there.
    pub edges: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Walls {
    None,
    /// An outline around the filling, which may come first or later.
    Sheath,
    /// An outline, and then the filling.
    SheathFirst,
    /// This many loops, and then the filling next to them.
    Loops(usize),
    /// One or two loops and no filling, for branches.
    Hollow {
        /// Areas larger than this get two loops, in square units.
        double_above: f64,
    },
}

/// Writes the toolpaths of a layer.
pub struct Pen<'a> {
    pub hatcher: &'a mut Hatcher,
    pub out: &'a mut Toolpaths,
    pub covers: Covers,
}

impl Pen<'_> {
    pub fn draw(&mut self, area: &MultiPolygon, look: &Look) {
        match look.walls {
            // Lines often lie exactly on the edge. Rounding must not decide whether they are drawn.
            Walls::None => self.hatch(&area.snug(), look, group(Order::Any)),
            Walls::Sheath | Walls::SheathFirst => self.sheathed(area, look),
            Walls::Loops(count) => {
                for island in area.iter() {
                    self.looped(&single(island), look, count);
                }
            }
            Walls::Hollow { double_above } => self.hollow(area, &look.style, look.spacing, double_above),
        }
    }

    /// Fills an area with lines.
    pub fn hatch(&mut self, area: &MultiPolygon, look: &Look, info: GroupInfo) {
        let mut group = self.out.group(info);
        let covers = &mut self.covers;
        if !look.edges {
            self.hatcher.fill(area, &look.hatching, |line| covers.line(&mut group, &look.style, line, false));
            return;
        }
        let mut lines: Vec<Polyline> = Vec::new();
        // Mirrored, so that lines join on the same sides as in the reference.
        let how = Hatching { angle: -look.hatching.angle, ..look.hatching };
        self.hatcher.fill(&mirrored(area), &how, |line| {
            let mut line = line.to_polyline();
            line.points.mirror_x(0);
            lines.push(line);
        });
        add_edges(area, look, &mut lines);
        lines.iter().for_each(|line| covers.line(&mut group, &look.style, line, false));
    }

    /// Fills an area within an outline.
    // Orca: SupportCommon.cpp::fill_expolygons_with_sheath_generate_paths
    fn sheathed(&mut self, area: &MultiPolygon, look: &Look) {
        let outlines = middle_of_outline(area, &look.style);
        let is_first = look.walls == Walls::SheathFirst;
        let islands: Vec<MultiPolygon> =
            if is_first { outlines.iter().map(single).collect() } else { vec![outlines] };
        for outline in islands {
            let mut loops = self.out.group(group(if is_first { Order::Fixed } else { Order::Any }));
            for ring in outline.rings() {
                let line = open_loop(ring, LOOP_GAP * look.spacing);
                self.covers.line(&mut loops, &look.style, &line, false);
            }
            drop(loops);
            let info = if is_first { group(Order::Together).after_previous() } else { group(Order::Any) };
            self.hatch(&outline.offset(-0.4 * look.spacing), look, info);
        }
    }

    /// Fills an area within a number of loops. If there are none, areas too narrow for the lines get a loop all the same.
    // Orca: TreeSupport.cpp::make_perimeter_and_infill
    fn looped(&mut self, area: &MultiPolygon, look: &Look, count: usize) {
        let inside = area.offset_with(-(count as f64) * look.spacing, SQUARE);
        let mut lines = Toolpaths::default();
        let mut pen = Pen { hatcher: self.hatcher, out: &mut lines, covers: Covers::default() };
        pen.hatch(&inside, look, group(Order::Together));
        if count > 0 || lines.is_empty() {
            self.loops(area, look, count);
        }
        let has_loops = count > 0;
        for from in lines.groups() {
            let info = group(Order::Together);
            let mut to = self.out.group(if has_loops { info.after_previous() } else { info });
            from.chains().for_each(|chain| to.push(chain));
        }
    }

    /// Loops along the edge of an area, from the outermost. At least one.
    // Orca: TreeSupport.cpp::_make_loops
    pub fn loops(&mut self, area: &MultiPolygon, look: &Look, count: usize) {
        let mut group = self.out.group(group(Order::Fixed));
        let mut edge = area.offset_with(-0.5 * look.spacing, SQUARE);
        for i in 0..count.max(1) {
            if i > 0 {
                edge = edge.offset_twice(-1.4 * look.spacing, 0.4 * look.spacing, MITER);
            }
            edge.rings().for_each(|r| group.ring(&look.style, r, ChainInfo::LOOP));
        }
    }

    /// An area with outlines, and the parts of lines that are within them.
    // Orca: TreeSupport.cpp::TreeSupport::generate_toolpaths
    pub fn branched(&mut self, area: &MultiPolygon, look: &Look, lines: &[&Path]) {
        const SHORTEST: f64 = 100_000.0;
        self.draw(area, look);
        let mut group = self.out.group(group(Order::Together).after_previous());
        for line in area.offset(-look.spacing).clip_paths(lines.iter().copied(), Keep::Inside) {
            if line.length() >= SHORTEST {
                self.covers.line(&mut group, &look.style, &line, false);
            }
        }
    }

    /// Outlines only. Every loop starts with a line on its inside, so that it sticks before it gets to the edge.
    // Orca: SupportCommon.cpp::tree_supports_generate_paths
    fn hollow(&mut self, area: &MultiPolygon, style: &PathStyle, spacing: f64, double_above: f64) {
        let width = mm_to_units_f64(f64::from(style.width));
        for island in middle_of_outline(area, style).iter() {
            let mut inner = single(island);
            let mut order = Order::Any;
            if island.area() > double_above {
                // Several small branches with links between them are not a large one.
                let second = inner.offset_twice(-1.5 * width, 0.5 * width, MITER);
                let is_large = |part: &ExPolygonRef<'_>| part.offset(width).area() > double_above;
                let second: MultiPolygon = second.iter().filter(is_large).collect();
                if !second.is_empty() {
                    inner = second;
                    order = Order::Fixed;
                }
            }
            let mut group = self.out.group(group(order));
            // Linked branches can have as many holes as there are branches.
            let anchors = inner.offset(-width);
            let anchors: Vec<&Ring> = anchors.rings().collect();
            let anchors = (SegmentTree::from_rings(anchors.iter().copied()), anchors);
            for ring in inner.rings() {
                let line = anchored_loop(ring, &anchors, width, spacing);
                self.covers.line(&mut group, style, &line, true);
            }
            if order == Order::Fixed {
                for ring in island.rings() {
                    self.covers.line(&mut group, style, &open_loop(ring, LOOP_GAP * spacing), true);
                }
            }
        }
    }
}

/// The area as seen from below.
fn mirrored(area: &MultiPolygon) -> MultiPolygon {
    let turn = |ring: &Ring| ring.iter().rev().map(|p| Point::new(-p.x, p.y)).collect::<Polygon>();
    let island = |island: ExPolygonRef<'_>| {
        let mut out = ExPolygon::new(turn(island.contour()));
        island.holes().for_each(|hole| out.push_hole(&turn(hole)));
        out
    };
    let islands: Vec<ExPolygon> = area.iter().map(island).collect();
    islands.iter().map(ExPolygon::as_ref).collect()
}

/// Adds stretches of the outline that a zigzag leaves bare: those that go on from the end of a line, and those far away
/// from all others.
// Orca: FillBase.cpp::Fill::connect_base_support
fn add_edges(area: &MultiPolygon, look: &Look, lines: &mut Vec<Polyline>) {
    /// How far lines go past the outline, in line spacings.
    const PAST: f64 = 0.45;
    let spacing = look.hatching.spacing;
    let distance = spacing / look.hatching.density;
    let near = 0.25 * mm_to_units_f64(f64::from(look.style.width));
    let around = |radius: f64| stroke(lines.iter().map(|l| &**l), radius, SQUARE, Cap::Butt);
    let mut close = around(spacing).path_clipper();
    let mut far = Pieces::default();
    let outline = area.offset(-0.5 * spacing);
    let mut edges = around(near).clip_rings(outline.rings(), Keep::Outside);
    // Those along a line are not needed.
    edges.retain(|edge| {
        far.clear();
        close.clip_lines([&***edge], Keep::Outside, &mut far);
        !far.is_empty()
    });
    let mut edges: Vec<(f64, Polyline)> = edges.into_iter().map(|e| (e.length(), e)).collect();
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    let turn = Rotation::new(-look.hatching.angle - std::f64::consts::FRAC_PI_2);
    let count = lines.len();
    let mut is_free = vec![[true; 2]; count];
    for (length, mut edge) in edges {
        if edge.is_closed() {
            if length > 0.5 * distance {
                lines.push(edge.split_at_length(length - LOOP_GAP * spacing).0);
            }
            continue;
        }
        if length + 2.0 * near < 0.5 * distance {
            continue;
        }
        let ends = [edge.points[0], edge.points[edge.points.len() - 1]];
        let is_cap = ends.map(|p| f64::from(p.rotated(turn).x)).into_iter().reduce(|a, b| (a - b).abs());
        let is_cap = is_cap.is_some_and(|d| d < 0.5 * distance);
        let next = (0..count).flat_map(|i| [(i, 0), (i, 1)]).find_map(|(i, end)| {
            let line = &lines[i].points;
            let p = if end == 0 { line[0] } else { line[line.len() - 1] };
            let side = ends.iter().position(|e| e.distance(p) < spacing)?;
            (is_free[i][end] && lines[i].length() > spacing).then_some((i, end, side))
        });
        let least = if is_cap { 0.5 } else { 1.3 } * distance;
        let Some((i, end, side)) = next.filter(|_| length + 2.0 * near > least) else {
            if bulge(&edge, turn) > if is_cap { 0.5 } else { 3.0 } * distance {
                lines.push(edge);
            }
            continue;
        };
        is_free[i][end] = false;
        let line = &mut lines[i];
        if side == 1 {
            edge.points.reverse();
        }
        if end == 0 {
            line.points.reverse();
        }
        let length = line.length();
        *line = line.split_at_length(length - PAST * spacing).0;
        line.points.append(&mut edge.points);
        line.points.dedup();
        if end == 0 {
            line.points.reverse();
        }
    }
}

/// How far a stretch of outline is from the ends of the lines next to it, which are upright once turned.
// Orca: FillBase.cpp::evaluate_support_arch_cost
fn bulge(edge: &Path, turn: Rotation) -> f64 {
    let (first, last) = (edge[0].rotated(turn), edge[edge.len() - 1].rotated(turn));
    let chord = Segment::new(first, last);
    let (low, high) = (first.y.min(last.y), first.y.max(last.y));
    let far = |p: &Point| {
        let p = p.rotated(turn);
        chord.distance_sq(p).sqrt().max(f64::from(p.y - high)).max(f64::from(low - p.y))
    };
    edge.iter().map(far).fold(0.0, f64::max)
}

fn single(island: ExPolygonRef<'_>) -> MultiPolygon {
    [island].into_iter().collect()
}

/// The path of the nozzle along the edge.
fn middle_of_outline(area: &MultiPolygon, style: &PathStyle) -> MultiPolygon {
    let half = 0.5 * mm_to_units_f64(f64::from(style.width));
    area.offset_twice(f64::from(EPSILON), -f64::from(EPSILON) - half, MITER)
}

/// A loop as a line that ends a bit before its start. Always counter-clockwise.
// Orca: SupportCommon.cpp::draw_perimeters
fn open_loop(ring: &Ring, gap: f64) -> Vec<Point> {
    let mut line = ring.open_at(0);
    if !ring.is_ccw() {
        line.points.reverse();
    }
    let length = line.length();
    if length <= gap {
        return Vec::new();
    }
    line.split_at_length(length - gap).0.points
}

/// A loop with a line that leads to it, along the nearest of `anchors`.
fn anchored_loop(
    ring: &Ring,
    (tree, anchors): &(SegmentTree, Vec<&Ring>),
    width: f64,
    spacing: f64,
) -> Vec<Point> {
    // Backwards: the loop starts where the anchor ends.
    let mut line = open_loop(ring, LOOP_GAP * spacing);
    line.reverse();
    let Some(&start) = line.last() else { return line };
    if let Some(near) = tree.nearest_within(start, 3.0 * width) {
        let ((anchor, edge), foot) = (tree.locate(near.segment), near.point);
        let anchor = anchors[anchor];
        line.push(foot);
        let mut left = ANCHOR * spacing - foot.distance(start);
        let count = anchor.len();
        // Clockwise, as the line is backwards. Once around at most.
        let forward = !anchor.is_ccw();
        let mut from = foot;
        for step in 0..count {
            let i = if forward { edge + 1 + step } else { edge + count - step };
            let to = anchor[i % count];
            let length = from.distance(to);
            if left <= length {
                if left > 0.0 && length > 0.0 {
                    line.push(from.lerp(to, left / length));
                }
                break;
            }
            line.push(to);
            left -= length;
            from = to;
        }
    }
    line.dedup();
    line.reverse();
    line
}

/// Slabs that end within the height of another. Lines above them get as much less filament.
// Orca: SupportCommon.cpp::modulate_extrusion_by_overlapping_layers
#[derive(Default)]
pub struct Covers {
    /// From the highest. The height is what is left above.
    slabs: Vec<(PathClipper, f64)>,
    inside: Pieces,
    outside: Pieces,
}

impl Covers {
    pub fn new(slabs: impl Iterator<Item = (MultiPolygon, f64)>) -> Self {
        let slabs = slabs.map(|(area, height)| (area.path_clipper(), height)).collect();
        Self { slabs, ..Self::default() }
    }

    /// Writes a line as one chain, whose parts differ in height.
    pub fn line(&mut self, to: &mut GroupWriter<'_>, style: &PathStyle, points: &[Point], one_way: bool) {
        let info = ChainInfo { one_way, ..ChainInfo::default() };
        if points.len() < 2 {
            return;
        }
        if self.slabs.is_empty() {
            to.chain(info).path(style, points);
            return;
        }
        let mut parts: Vec<(Vec<Point>, Option<f64>)> = vec![(points.to_vec(), None)];
        for (area, height) in &mut self.slabs {
            let mut cut = Vec::with_capacity(parts.len());
            for (points, thin) in parts {
                if thin.is_some() {
                    cut.push((points, thin));
                    continue;
                }
                self.inside.clear();
                self.outside.clear();
                let line = Path::new(&points);
                area.clip_lines([&**line], Keep::Inside, &mut self.inside);
                area.clip_lines([&**line], Keep::Outside, &mut self.outside);
                if self.inside.is_empty() {
                    cut.push((points, None));
                    continue;
                }
                let inside = self.inside.iter().map(|p| (p, Some(*height)));
                let mut pieces: Vec<_> = inside.chain(self.outside.iter().map(|p| (p, None))).collect();
                let at = |c: &rslicer_geometry::Cut| f64::from(c.segment) + c.t;
                pieces.sort_by(|a, b| at(&a.0.0.start).total_cmp(&at(&b.0.0.start)));
                cut.extend(pieces.into_iter().map(|((_, points), thin)| (points.to_vec(), thin)));
            }
            parts = cut;
        }
        let mut chain = to.chain(info);
        for (points, thin) in parts {
            match thin.map(|height| thinner(style, height)) {
                None => _ = chain.path(style, &points),
                Some(Ok(style)) => _ = chain.path(&style, &points),
                // Too thin for a line.
                Some(Err(_)) => {}
            }
        }
    }
}

fn thinner(style: &PathStyle, height: f64) -> Result<PathStyle, FlowError> {
    let flow = rslicer_print::Flow::new(style.width.into(), height, style.width.into())?;
    Ok(PathStyle::new(style.role, &flow))
}
