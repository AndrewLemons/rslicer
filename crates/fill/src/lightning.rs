//! Trees that branch out from the walls and hold just what lies above them.
// Orca: Fill/Lightning

use rslicer_config::Step;
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Rect, Segment, SegmentTree};
use rslicer_print::{Job, LayerId, Layered, SliceError};

use crate::lines::Lines;
use crate::random::Random;
use crate::scan::{ByLine, Scan};

const NONE: u32 = u32::MAX;
/// Nodes are found through cells of this size, in units.
const CELL: i64 = 400_000;
/// Straight branches still get a node at least this often.
const MAX_STRAIGHT: f64 = 200_000.0;
/// A branch leaves the area for good only if it does so this near to its foot.
const NEAR_FOOT: f64 = 800_000.0;
/// Points this near to a wall are on it.
const TOUCH: f64 = 2.0;

/// How far each branch of a fork pulls it, in units.
const PULL: f64 = 100.0;

/// How trees grow. Lengths in units.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Growth {
    /// How far from a branch the layer above is held.
    pub reach: f64,
    /// How far from a wall it is.
    pub wall_reach: f64,
    /// How much shorter branches get with every layer down.
    pub prune: f64,
    /// How far nodes move with every layer to make branches straight.
    pub straighten: f64,
}

/// The branches of all layers.
#[derive(Clone, Debug)]
pub(crate) struct Lightning {
    layers: Layered<Lines>,
}

impl Lightning {
    /// `outlines` are the areas of sparse infill.
    // Orca: Lightning/Generator.cpp::Generator::generateTrees
    pub fn new(job: &Job, outlines: &Layered<MultiPolygon>, growth: &Growth) -> Result<Self, SliceError> {
        let samples = job.par_layers(Step::Shells, outlines.len(), |layer| {
            Ok(Samples::new(&overhang(outlines, layer, growth.wall_reach), growth.reach))
        })?;
        let mut layers = vec![Lines::default(); outlines.len()];
        let mut forest = Forest::default();
        for ((layer, area), mut samples) in outlines.iter().zip(samples.into_vec()).rev() {
            job.check()?;
            let walls = SegmentTree::from_rings(area.rings());
            forest = forest.moved_down(&walls, growth);
            if walls.is_empty() {
                continue;
            }
            let old_roots = forest.roots.clone();
            let mut finder = Finder::new(area.bounds(), &mut forest);
            forest.grow(&walls, &mut samples, &mut finder, growth);
            forest.ground(&old_roots, &walls, &mut finder, growth);
            layers[layer.index()] = forest.branches();
        }
        Ok(Self { layers: layers.into() })
    }

    /// The branches of a layer, from their tips to where they end on another one or the wall.
    pub fn branches(&self, layer: LayerId) -> &Lines {
        &self.layers[layer]
    }
}

/// Shortens lines at their last point, so that they do not overlap what they end on.
// Orca: Lightning/TreeNode.cpp::Node::removeJunctionOverlap
pub(crate) fn shorten_ends(lines: &Lines, by: f64, out: &mut Lines) {
    for line in lines.iter() {
        let mut left = by;
        for (i, segment) in line.segments().enumerate().rev() {
            let length = segment.length();
            if length >= left {
                out.extend_points(line[..=i].iter().copied());
                out.push_point(Point::from_f64(segment.b.as_f64().lerp(segment.a.as_f64(), left / length)));
                out.end_line();
                break;
            }
            left -= length;
        }
    }
}

/// The part of a layer that neither the walls nor the infill above hold.
// Orca: Lightning/Generator.cpp::Generator::generateInitialInternalOverhangs
fn overhang(outlines: &Layered<MultiPolygon>, layer: LayerId, wall_reach: f64) -> MultiPolygon {
    let inner = outlines[layer].offset(-wall_reach);
    outlines.above(layer).map_or_else(|| inner.clone(), |above| inner.difference(above))
}

/// Points on a grid that still have to be held.
// Orca: Lightning/DistanceField.cpp
struct Samples {
    reach: f64,
    /// The corner of the grid and the distance of its points.
    origin: Point,
    step: i64,
    columns: usize,
    is_open: Vec<bool>,
    /// The points in the order in which they get branches.
    order: Vec<u32>,
    next: usize,
}

impl Samples {
    fn new(area: &MultiPolygon, reach: f64) -> Self {
        let step = (reach / 6.0).max(1.0) as i64;
        let half = step as f64 / 2.0;
        let area = area.offset_twice(-half, half, rslicer_geometry::MITER);
        let bounds = area.bounds();
        let size = bounds.size();
        // Columns begin at the area, rows lie at multiples of their distance.
        let bottom = i64::from(bounds.min.y).div_euclid(step) * step;
        let columns = if area.is_empty() { 0 } else { (size.x + step - 1) / step } as usize;
        let rows = if area.is_empty() { 0 } else { (i64::from(bounds.max.y) - bottom) / step + 1 } as usize;
        let mut out = Self {
            reach,
            origin: Point::new(bounds.min.x, bottom as i32),
            step,
            columns,
            is_open: vec![false; columns * rows],
            order: Vec::new(),
            next: 0,
        };
        let mut crossings = ByLine::default();
        let segments = area.rings().flat_map(|ring| ring.segments());
        crossings.sort_segments(Scan { start: bounds.min.x.into(), step, count: columns }, segments);
        let walls = SegmentTree::from_rings(area.rings());
        let mut found = Vec::new();
        for column in 0..columns {
            for pair in crossings.of(column).as_chunks::<2>().0 {
                let row = |y: f64| (y - bottom as f64) / step as f64;
                for row in row(pair[0].0).ceil() as usize..=(row(pair[1].0).floor().max(-1.0) + 1.0) as usize
                {
                    if row as f64 > (pair[1].0 - bottom as f64) / step as f64 || row >= rows {
                        break;
                    }
                    let cell = row * columns + column;
                    let distance = walls.nearest(out.point(cell)).map_or(0.0, |n| n.distance);
                    // Branches grow inwards from the walls, but not one next to the other.
                    let mixed = Random::new(cell as u64).next();
                    found.push(((distance / reach) as u32, mixed, cell as u32));
                    out.is_open[cell] = true;
                }
            }
        }
        found.sort_unstable();
        out.order = found.into_iter().map(|(_, _, cell)| cell).collect();
        out
    }

    fn point(&self, cell: usize) -> Point {
        let along = |start: i32, cells: usize| (i64::from(start) + cells as i64 * self.step) as i32;
        Point::new(along(self.origin.x, cell % self.columns), along(self.origin.y, cell / self.columns))
    }

    /// The next point to hold.
    fn next(&mut self) -> Option<Point> {
        while let Some(&cell) = self.order.get(self.next) {
            if self.is_open[cell as usize] {
                return Some(self.point(cell as usize));
            }
            self.next += 1;
        }
        None
    }

    /// Takes away what the tip of a new branch holds.
    fn hold(&mut self, tip: Point) {
        let rows = self.is_open.len() / self.columns.max(1);
        let cell = |x: f64, start: i32, count: usize| {
            ((x - f64::from(start)) / self.step as f64).clamp(0.0, count as f64 - 1.0) as usize
        };
        let low = (tip.as_f64() - self.reach).floor();
        let high = (tip.as_f64() + self.reach).ceil();
        let (left, right) =
            (cell(low.x, self.origin.x, self.columns), cell(high.x, self.origin.x, self.columns));
        for row in cell(low.y, self.origin.y, rows)..=cell(high.y, self.origin.y, rows) {
            for column in left..=right {
                let cell = row * self.columns + column;
                if self.is_open[cell] && self.point(cell).distance(tip) <= self.reach {
                    self.is_open[cell] = false;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    at: Point,
    parent: u32,
    /// The first child, and the next one of the same parent.
    child: u32,
    sibling: u32,
    /// Where a root met the wall on the layer above.
    foot: Option<Point>,
    /// The next node in the same cell.
    in_cell: u32,
}

/// The trees of a layer. Nodes that were removed stay in memory until the next layer.
#[derive(Default)]
struct Forest {
    nodes: Vec<Node>,
    roots: Vec<u32>,
}

/// Finds nodes by their place.
struct Finder {
    origin: Point,
    columns: i64,
    rows: i64,
    /// The last node put into each cell.
    cells: Vec<u32>,
}

impl Finder {
    fn new(bounds: Rect, forest: &mut Forest) -> Self {
        let size = bounds.size();
        let (columns, rows) = (size.x / CELL + 1, size.y / CELL + 1);
        let cells = vec![NONE; (columns * rows) as usize];
        let mut out = Self { origin: bounds.min, columns, rows, cells };
        for &root in &forest.roots {
            let mut open = vec![root];
            while let Some(node) = open.pop() {
                open.extend(forest.children(node));
                out.insert(&mut forest.nodes, node);
            }
        }
        out
    }

    /// The cell of a point, or the nearest one.
    fn cell(&self, p: Point) -> (i64, i64) {
        let v = p - self.origin;
        ((v.x / CELL).clamp(0, self.columns - 1), (v.y / CELL).clamp(0, self.rows - 1))
    }

    fn insert(&mut self, nodes: &mut [Node], node: u32) {
        let (column, row) = self.cell(nodes[node as usize].at);
        let first = &mut self.cells[(row * self.columns + column) as usize];
        nodes[node as usize].in_cell = std::mem::replace(first, node);
    }
}

/// Where a branch can end.
enum Ground {
    Wall(Point),
    Node(u32),
}

impl Forest {
    fn node(&mut self, at: Point) -> u32 {
        self.nodes.push(Node { at, parent: NONE, child: NONE, sibling: NONE, foot: None, in_cell: NONE });
        (self.nodes.len() - 1) as u32
    }

    fn at(&self, node: u32) -> Point {
        self.nodes[node as usize].at
    }

    fn children(&self, node: u32) -> impl Iterator<Item = u32> + '_ {
        let some = |i: u32| (i != NONE).then_some(i);
        std::iter::successors(some(self.nodes[node as usize].child), move |&i| {
            some(self.nodes[i as usize].sibling)
        })
    }

    /// Adds a child behind the others.
    fn add_child(&mut self, parent: u32, child: u32) {
        self.nodes[child as usize].parent = parent;
        self.nodes[child as usize].sibling = NONE;
        let last = self.children(parent).last();
        match last {
            Some(last) => self.nodes[last as usize].sibling = child,
            None => self.nodes[parent as usize].child = child,
        }
    }

    fn remove_child(&mut self, parent: u32, child: u32) {
        let next = self.nodes[child as usize].sibling;
        let before = self.children(parent).take_while(|&c| c != child).last();
        match before {
            Some(before) => self.nodes[before as usize].sibling = next,
            None => self.nodes[parent as usize].child = next,
        }
        self.nodes[child as usize].parent = NONE;
        self.nodes[child as usize].sibling = NONE;
    }

    fn root_of(&self, mut node: u32) -> u32 {
        while self.nodes[node as usize].parent != NONE {
            node = self.nodes[node as usize].parent;
        }
        node
    }

    /// Makes a node the root of its tree.
    fn make_root(&mut self, node: u32) {
        let mut path = vec![node];
        while let Some(parent) = Some(self.nodes[path[path.len() - 1] as usize].parent).filter(|&p| p != NONE)
        {
            path.push(parent);
        }
        for pair in path.windows(2).rev() {
            self.remove_child(pair[1], pair[0]);
        }
        for pair in path.windows(2) {
            self.add_child(pair[0], pair[1]);
        }
    }

    /// The best place to end a branch from `p`, but not one in the tree of `exclude`.
    // Orca: Lightning/Layer.cpp::Layer::getBestGroundingLocation
    fn best_ground(
        &self,
        p: Point,
        walls: &SegmentTree,
        finder: &Finder,
        reach: f64,
        wall_reach: f64,
        exclude: Option<u32>,
    ) -> Option<Ground> {
        let wall = walls.nearest(p)?;
        let mut best = (wall.distance, Ground::Wall(wall.point));
        if wall.distance < wall_reach {
            return Some(best.1);
        }
        let corner = |by: f64| Point::from_f64(p.as_f64() + by);
        let (low, high) = (finder.cell(corner(-wall.distance)), finder.cell(corner(wall.distance)));
        for row in low.1..=high.1 {
            for column in low.0..=high.0 {
                let mut next = finder.cells[(row * finder.columns + column) as usize];
                while next != NONE {
                    let (i, node) = (next, &self.nodes[next as usize]);
                    next = node.in_cell;
                    // Rather go on with a branch than start one or have many meet.
                    let valence = usize::from(node.parent != NONE) + self.children(i).take(4).count();
                    let boost = if (1..4).contains(&valence) { 4.0 * reach } else { 0.0 };
                    let distance = node.at.distance(p) - boost;
                    if distance < best.0
                        && exclude.is_none_or(|root| self.root_of(i) != root)
                        && !walls.intersects(Segment::new(p, node.at))
                    {
                        best = (distance, Ground::Node(i));
                    }
                }
            }
        }
        Some(best.1)
    }

    /// Adds branches until everything is held.
    // Orca: Lightning/Layer.cpp::Layer::generateNewTrees
    fn grow(&mut self, walls: &SegmentTree, samples: &mut Samples, finder: &mut Finder, growth: &Growth) {
        while let Some(p) = samples.next() {
            samples.hold(p);
            let Some(ground) = self.best_ground(p, walls, finder, growth.reach, growth.wall_reach, None)
            else {
                return;
            };
            let foot = match ground {
                Ground::Wall(foot) => {
                    let root = self.node(foot);
                    self.nodes[root as usize].foot = Some(foot);
                    self.roots.push(root);
                    finder.insert(&mut self.nodes, root);
                    root
                }
                Ground::Node(node) => node,
            };
            if self.at(foot) != p {
                let tip = self.node(p);
                self.add_child(foot, tip);
                finder.insert(&mut self.nodes, tip);
            }
        }
    }

    /// Leads trees from the layer above back to a wall or into another tree.
    // Orca: Lightning/Layer.cpp::Layer::reconnectRoots
    fn ground(&mut self, old_roots: &[u32], walls: &SegmentTree, finder: &mut Finder, growth: &Growth) {
        for &root in old_roots {
            let Some(place) = self.roots.iter().position(|&r| r == root) else { continue };
            let at = self.at(root);
            // Maybe the wall is on the way to where it was on the layer above.
            let crossing = self.nodes[root as usize].foot.filter(|&foot| foot != at).and_then(|foot| {
                let hits = walls.crossings(Segment::new(at, foot));
                hits.last().map(|hit| hit.point).filter(|p| p.distance(foot) < NEAR_FOOT)
            });
            let ground = match crossing {
                Some(p) => Some(Ground::Wall(p)),
                None => self.best_ground(at, walls, finder, growth.reach, growth.wall_reach, Some(root)),
            };
            match ground {
                None => {}
                Some(Ground::Wall(p)) if p.distance(at) <= TOUCH => {}
                Some(Ground::Wall(p)) => {
                    let new = self.node(p);
                    self.nodes[new as usize].foot = Some(p);
                    let nearest = if crossing.is_some() { root } else { self.nearest_node(root, p) };
                    self.make_root(nearest);
                    self.add_child(new, nearest);
                    finder.insert(&mut self.nodes, new);
                    self.roots[place] = new;
                }
                Some(Ground::Node(node)) => {
                    let nearest = self.nearest_node(root, self.at(node));
                    self.make_root(nearest);
                    self.add_child(node, nearest);
                    self.roots.swap_remove(place);
                }
            }
        }
    }

    fn nearest_node(&self, root: u32, p: Point) -> u32 {
        let mut best = (f64::INFINITY, root);
        let mut open = vec![root];
        while let Some(node) = open.pop() {
            let distance = self.at(node).distance(p);
            if distance < best.0 {
                best = (distance, node);
            }
            open.extend(self.children(node));
        }
        best.1
    }

    /// The trees for the layer below: shorter, straighter, and cut to the area there.
    // Orca: Lightning/TreeNode.cpp::Node::propagateToNextLayer
    fn moved_down(&self, walls: &SegmentTree, growth: &Growth) -> Self {
        let mut out = self.compact();
        if walls.is_empty() {
            return Self::default();
        }
        out.prune(growth.prune);
        out.straighten(growth.straighten);
        out.cut(walls);
        out
    }

    /// A copy without unused nodes, where parents come before their children.
    fn compact(&self) -> Self {
        let mut out = Self { nodes: Vec::with_capacity(self.nodes.len()), roots: Vec::new() };
        let mut open = Vec::new();
        for &root in &self.roots {
            let copy = out.node(self.at(root));
            out.nodes[copy as usize].foot = Some(self.nodes[root as usize].foot.unwrap_or(self.at(root)));
            out.roots.push(copy);
            open.push((root, copy));
            while let Some((node, copy)) = open.pop() {
                for child in self.children(node) {
                    let new = out.node(self.at(child));
                    out.add_child(copy, new);
                    open.push((child, new));
                }
            }
        }
        out
    }

    /// Cuts a length off every tip.
    // Orca: Lightning/TreeNode.cpp::Node::prune
    fn prune(&mut self, length: f64) {
        // How much was cut behind each node.
        let mut cut = vec![0.0_f64; self.nodes.len()];
        for i in (0..self.nodes.len()).rev() {
            let Node { at, parent, .. } = self.nodes[i];
            if parent == NONE {
                continue;
            }
            let foot = self.at(parent);
            let distance = foot.distance(at);
            let total = if cut[i] >= length {
                cut[i]
            } else if cut[i] + distance <= length {
                self.remove_child(parent, i as u32);
                cut[i] + distance
            } else {
                let t = (length - cut[i]) / distance;
                self.nodes[i].at = Point::from_f64(at.as_f64().lerp(foot.as_f64(), t));
                length
            };
            cut[parent as usize] = cut[parent as usize].max(total);
        }
    }

    /// Moves nodes between two forks towards the straight line, and forks to where their branches pull.
    // Orca: Lightning/TreeNode.cpp::Node::straighten
    fn straighten(&mut self, max_move: f64) {
        #[derive(Clone, Copy)]
        struct Way {
            /// The fork towards the root, where it was before.
            above: Point,
            /// The length of the branch from there.
            length: f64,
            /// The fork at the other end, where it is now, and the length up to there.
            below: Point,
            total: f64,
        }
        let mut ways: Vec<Way> = Vec::with_capacity(self.nodes.len());
        let is_fork = |forest: &Self, i: u32| forest.children(i).take(2).count() != 1;
        for (i, node) in self.nodes.iter().enumerate() {
            let is_used = node.parent != NONE;
            let (above, length) = if !is_used {
                (node.at, 0.0)
            } else {
                let parent = &ways[node.parent as usize];
                let (at, step) = (self.at(node.parent), self.at(node.parent).distance(node.at));
                if is_fork(self, node.parent) { (at, step) } else { (parent.above, parent.length + step) }
            };
            debug_assert!(!is_used || (node.parent as usize) < i, "parents come first");
            ways.push(Way { above, length, below: node.at, total: length });
        }
        for i in (0..self.nodes.len() as u32).rev() {
            let Way { above, length, .. } = ways[i as usize];
            let Node { at, parent, child, .. } = self.nodes[i as usize];
            if is_fork(self, i) {
                let mut pull = (above - at).as_f64().normalize_or_zero();
                let mut can_move = parent != NONE && child != NONE;
                for child in self.children(i) {
                    let way = &ways[child as usize];
                    pull += (way.below - at).as_f64().normalize_or_zero();
                    // Or it would go back and forth.
                    can_move &= way.total >= max_move;
                }
                if can_move {
                    let step = (PULL * pull).clamp_length_max(0.75 * max_move);
                    self.nodes[i as usize].at = Point::from_f64(at.as_f64() + step);
                }
                (ways[i as usize].below, ways[i as usize].total) = (self.at(i), length);
                continue;
            }
            let Way { below, total, .. } = ways[child as usize];
            (ways[i as usize].below, ways[i as usize].total) = (below, total);
            let goal = above.as_f64().lerp(below.as_f64(), if total > 0.0 { length / total } else { 0.0 });
            let step = (goal - at.as_f64()).clamp_length_max(max_move);
            self.nodes[i as usize].at = Point::from_f64(at.as_f64() + step);
            if parent != NONE {
                let around = Segment::new(self.at(parent), self.at(child));
                if around.length() < MAX_STRAIGHT && around.distance_sq(self.at(i)) < 1.0 {
                    self.replace_by_child(parent, i, child);
                }
            }
        }
    }

    fn replace_by_child(&mut self, parent: u32, node: u32, child: u32) {
        let next = self.nodes[node as usize].sibling;
        let before = self.children(parent).take_while(|&c| c != node).last();
        match before {
            Some(before) => self.nodes[before as usize].sibling = child,
            None => self.nodes[parent as usize].child = child,
        }
        self.nodes[child as usize].parent = parent;
        self.nodes[child as usize].sibling = next;
        self.nodes[node as usize].parent = NONE;
        self.nodes[node as usize].child = NONE;
        self.nodes[node as usize].sibling = NONE;
    }

    /// Removes what is outside of the walls. Parts that are left without a foot become trees of their own.
    // Orca: Lightning/TreeNode.cpp::Node::realign
    fn cut(&mut self, walls: &SegmentTree) {
        let mut roots = Vec::new();
        let old_roots = std::mem::take(&mut self.roots);
        for root in old_roots {
            let mut open = vec![(root, walls.contains(self.at(root)))];
            if open[0].1 {
                roots.push(root);
            }
            while let Some((node, is_inside)) = open.pop() {
                let at = self.at(node);
                let children: Vec<u32> = self.children(node).collect();
                for child in children {
                    let own = self.at(child);
                    let child_inside = walls.contains(own);
                    open.push((child, child_inside));
                    if !child_inside {
                        self.remove_child(node, child);
                        continue;
                    }
                    // Feet stand on the wall, which is not to leave through it.
                    let leaves = || {
                        let hits = walls.crossings(Segment::new(own, at));
                        let is_between = |p: Point| p.distance(at) > TOUCH && p.distance(own) > TOUCH;
                        hits.iter().any(|hit| is_between(hit.point) && hit.point.distance(at) < NEAR_FOOT)
                    };
                    let is_cut = !is_inside || leaves();
                    if is_cut {
                        self.remove_child(node, child);
                        self.nodes[child as usize].foot = (!is_inside).then_some(at);
                        roots.push(child);
                        if is_inside {
                            self.nodes[node as usize].foot = None;
                        }
                    }
                }
            }
        }
        self.roots = roots;
    }

    /// Every branch as a line from its tip to its foot.
    // Orca: Lightning/TreeNode.cpp::Node::convertToPolylines
    fn branches(&self) -> Lines {
        let mut out = Lines::default();
        let mut line: Vec<Point> = Vec::new();
        let mut open: Vec<u32> = Vec::new();
        for &root in &self.roots {
            let at = self.at(root);
            let mut random = Random::new(u64::from(at.x as u32) << 32 | u64::from(at.y as u32));
            open.push(root);
            while let Some(start) = open.pop() {
                line.clear();
                let parent = self.nodes[start as usize].parent;
                if parent != NONE {
                    line.push(self.at(parent));
                }
                let mut node = start;
                loop {
                    line.push(self.at(node));
                    let count = self.children(node).count();
                    if count == 0 {
                        break;
                    }
                    // Any of them may go on, so that no direction gets better joints.
                    let main = random.below(count);
                    open.extend(self.children(node).enumerate().filter(|c| c.0 != main).map(|c| c.1));
                    node = self.children(node).nth(main).unwrap_or(NONE);
                }
                line.reverse();
                out.push(&line);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::Polygon;

    use super::*;

    const MM: f64 = 100_000.0;

    fn block(size: f64, layers: usize) -> Layered<MultiPolygon> {
        let end = Point::from_f64(rslicer_geometry::glam::DVec2::splat(size * MM));
        vec![Polygon::from(Rect::new(Point::ZERO, end)).merged(); layers].into()
    }

    fn growth() -> Growth {
        Growth { reach: 3.0 * MM, wall_reach: 0.2 * MM, prune: 0.2 * MM, straighten: 0.2 * MM }
    }

    #[test]
    fn holds_the_top_and_goes_away_below() {
        let trees = Lightning::new(&Job::default(), &block(20.0, 100), &growth()).unwrap();
        let length = |layer: usize| trees.branches(LayerId::from_index(layer)).length() / MM;
        assert!(length(99) > 60.0, "{}", length(99));
        // Feet on the wall stay there. Planting them anew on every layer would keep the trees from shrinking.
        assert!(length(86) < 0.75 * length(99), "{} {}", length(86), length(99));
        assert!(length(60) < 0.25 * length(99), "{} {}", length(60), length(99));
        assert!(length(0) < 0.2 * length(99), "{} {}", length(0), length(99));

        // Every place on top is near a branch.
        let top = SegmentTree::from_paths(trees.branches(LayerId::from_index(99)).iter());
        for i in 0..100 {
            let p = Point::new((1 + i % 10 * 2) * 100_000, (1 + i / 10 * 2) * 100_000);
            assert!(top.nearest(p).unwrap().distance < 3.5 * MM, "{p:?}");
        }
    }

    // Orca: test_lightning.cpp
    #[test]
    fn every_sample_is_handed_out_once() {
        let mut samples = Samples::new(&block(30.0, 1)[LayerId::FIRST], 4.4 * MM);
        let mut count = 0;
        let mut last = None;
        while let Some(p) = samples.next() {
            assert_ne!(last.replace(p), Some(p));
            samples.hold(p);
            count += 1;
        }
        assert!((10..100).contains(&count), "{count}");
        assert!(samples.is_open.iter().all(|open| !open));
    }

    #[test]
    fn ends_are_shortened_across_corners() {
        let at = |x: i32, y: i32| Point::new(x, y);
        let mut lines = Lines::default();
        lines.push(&[at(0, 0), at(100, 0), at(100, 10)]);
        lines.push(&[at(0, 0), at(20, 0)]);
        let mut out = Lines::default();
        shorten_ends(&lines, 30.0, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out.get(0)[..], [at(0, 0), at(80, 0)]);
    }
}
