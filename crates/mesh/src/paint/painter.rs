use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use rslicer_geometry::glam::{DVec3, Vec3};

use super::brush::{Tool, normal_matrix};
use super::{Division, MAX_DEPTH, MAX_STATE, Paint, Reader, State, Step, midpoint};
use super::{Facets, Selection, Stroke};
use crate::topology::{NONE, Topology};
use crate::{Brush, Mesh, Plane};

/// Changes the paint of a mesh.
// Orca: TriangleSelector.cpp
pub struct Painter {
    mesh: Arc<Mesh>,
    topology: Topology,
    /// For each triangle of the mesh.
    roots: Vec<Cell>,
    divided: Vec<Divided>,
    /// Entries of `divided` to use again.
    free: Vec<u32>,
    facets: OnceLock<Facets>,
    /// For each [`Painter::BLOCK`] triangles.
    stamps: Vec<u64>,
    /// What is changed now gets this stamp.
    now: u64,
}

/// Never the same twice, so that stamps of different painters cannot be mixed up either.
fn next_stamp() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// A triangle or part of one: a state, or [`MAX_STATE`] + 1 + an index of [`Painter::divided`].
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell(u32);

#[derive(Clone, Copy)]
struct Divided {
    division: Division,
    children: [Cell; 4],
}

impl Cell {
    const FIRST: u32 = MAX_STATE as u32 + 1;

    fn divided(self) -> Option<usize> {
        self.0.checked_sub(Self::FIRST).map(|i| i as usize)
    }
}

impl Painter {
    /// As many triangles of the mesh share a stamp.
    pub const BLOCK: usize = 1 << 14;

    pub fn new(mesh: Arc<Mesh>, paint: &Paint) -> Self {
        let topology = Topology::new(&mesh);
        let roots = vec![Cell(0); mesh.triangles().len()];
        let now = next_stamp();
        let stamps = vec![now; roots.len().div_ceil(Self::BLOCK)];
        let mut painter = Self {
            mesh,
            topology,
            roots,
            divided: Vec::new(),
            free: Vec::new(),
            facets: OnceLock::new(),
            stamps,
            now,
        };
        painter.set(paint);
        painter
    }

    pub fn mesh(&self) -> &Arc<Mesh> {
        &self.mesh
    }

    /// Replaces all paint, for example to undo. Ignores paint for triangles that the mesh does not have.
    pub fn set(&mut self, paint: &Paint) {
        self.begin();
        let mut wanted = paint.triangles.iter().peekable();
        for t in 0..self.roots.len() {
            let start = wanted.next_if(|w| w.0 as usize == t).map(|w| w.1);
            let old = self.roots[t];
            // Most of the paint stays when a step is undone.
            let stays = match start {
                None => old == Cell(0),
                Some(at) => self.is_same(old, &mut Reader { paint, at }),
            };
            if !stays {
                self.release(old);
                let new = start.map_or(Cell(0), |at| self.read(&mut Reader { paint, at }));
                self.put(t as u32, new);
            }
        }
    }

    pub fn clear(&mut self) {
        self.set(&Paint::default());
    }

    /// To be called before each change.
    fn begin(&mut self) {
        self.facets.take();
        self.now = next_stamp();
    }

    fn put(&mut self, t: u32, cell: Cell) {
        self.roots[t as usize] = cell;
        self.stamps[t as usize / Self::BLOCK] = self.now;
    }

    /// For each [`Self::BLOCK`] triangles of the mesh a number that is new whenever their paint may have changed. For
    /// showing the paint without going through all of it at every stroke.
    pub fn stamps(&self) -> &[u64] {
        &self.stamps
    }

    /// Calls `visit` with the painted pieces of a block of triangles.
    pub fn visit_block(&self, block: usize, mut visit: impl FnMut([Vec3; 3], State)) {
        let first = block * Self::BLOCK;
        let roots = self.roots.iter().enumerate().skip(first).take(Self::BLOCK);
        for (t, &root) in roots.filter(|r| *r.1 != Cell(0)) {
            self.visit(root, self.mesh.corners(t), &mut |corners, state| {
                if state != 0 {
                    visit(corners, state);
                }
            });
        }
    }

    /// Calls `leaf` with the pieces of a triangle, in the order of [`Facets`].
    fn visit(&self, cell: Cell, corners: [Vec3; 3], leaf: &mut impl FnMut([Vec3; 3], State)) {
        match cell.divided() {
            None => leaf(corners, cell.0 as State),
            Some(i) => {
                let Divided { division, children } = self.divided[i];
                let parts = division.split(corners, midpoint);
                for k in 0..division.children() {
                    self.visit(children[k], parts[k], leaf);
                }
            }
        }
    }

    fn is_same(&self, cell: Cell, reader: &mut Reader) -> bool {
        match (reader.step(), cell.divided()) {
            (Some(Step::Leaf(state)), None) => cell.0 == state as u32,
            (Some(Step::Divided(division)), Some(i)) => {
                let divided = &self.divided[i];
                let children = &divided.children[..division.children()];
                divided.division == division && children.iter().rev().all(|c| self.is_same(*c, reader))
            }
            (None, None) => cell == Cell(0),
            _ => false,
        }
    }

    /// The triangles that [`Fill::Smooth`](super::Fill::Smooth) chooses, in ascending order. Does not need the facets,
    /// which take long to find on a large mesh.
    // Orca: TriangleSelector.cpp::seed_fill_select_triangles
    pub fn smooth_area(&self, start: u32, max_angle: f64, clip: Option<Plane>) -> Vec<u32> {
        let limit = max_angle.cos() - 1e-4;
        let normal = |t: u32| self.mesh.normal(t as usize);
        let clipped = |t: u32| {
            clip.is_some_and(|c| self.mesh.corners(t as usize).iter().any(|p| c.height(p.as_dvec3()) > 0.0))
        };
        let mut seen = vec![false; self.roots.len()];
        seen[start as usize] = true;
        let mut open = vec![start];
        while let Some(t) = open.pop() {
            let from = normal(t);
            for n in self.topology.neighbors()[t as usize] {
                if n != NONE
                    && !seen[n as usize]
                    && from.dot(normal(n)).clamp(0.0, 1.0) as f64 >= limit
                    && !clipped(n)
                {
                    seen[n as usize] = true;
                    open.push(n);
                }
            }
        }
        (0..).zip(seen).filter(|s| s.1).map(|s| s.0).collect()
    }

    /// The piece of a triangle at a point on it: its number within the triangle and its corners.
    // Orca: TriangleSelector.cpp::select_unsplit_triangle
    pub fn piece_at(&self, triangle: u32, point: DVec3) -> (u32, [Vec3; 3]) {
        let normal = self.mesh.area_vector(triangle as usize).normalize_or_zero();
        let whole = self.mesh.corners(triangle as usize);
        let mut best = (f64::NEG_INFINITY, 0, whole);
        let mut number = 0;
        self.visit(self.roots[triangle as usize], whole, &mut |corners, _| {
            let depth = depth_inside(corners, normal, point);
            if depth >= best.0 {
                best = (depth, number, corners);
            }
            number += 1;
        });
        (best.1, best.2)
    }

    /// Paints a piece found with [`Self::piece_at`].
    pub fn set_piece(&mut self, triangle: u32, piece: u32, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        self.begin();
        let root = self.roots[triangle as usize];
        let new = self.recolour(root, state, &mut 0, &mut std::iter::once(piece).peekable());
        self.put(triangle, new);
    }

    fn read(&mut self, reader: &mut Reader) -> Cell {
        match reader.step() {
            Some(Step::Leaf(state)) => Cell(state as u32),
            Some(Step::Divided(division)) => {
                let mut children = [Cell(0); 4];
                for child in children[..division.children()].iter_mut().rev() {
                    *child = self.read(reader);
                }
                self.add(Divided { division, children })
            }
            None => Cell(0),
        }
    }

    /// The paint as it is now.
    pub fn paint(&self) -> Paint {
        let mut paint = Paint::default();
        for (t, &root) in self.roots.iter().enumerate().filter(|r| *r.1 != Cell(0)) {
            paint.triangles.push((t as u32, paint.digit_count));
            self.write(root, &mut paint);
        }
        paint
    }

    fn write(&self, cell: Cell, paint: &mut Paint) {
        match cell.divided() {
            None => paint.push_step(Step::Leaf(cell.0 as State)),
            Some(i) => {
                let Divided { division, children } = self.divided[i];
                paint.push_step(Step::Divided(division));
                for &child in children[..division.children()].iter().rev() {
                    self.write(child, paint);
                }
            }
        }
    }

    /// The pieces that the paint divides the mesh into, for showing them or for choosing some with [`Facets::fill`].
    pub fn facets(&self) -> &Facets {
        self.facets.get_or_init(|| Facets::new(&self.mesh, &self.paint(), Some(&self.topology)))
    }

    /// Paints whole triangles.
    pub fn set_triangles(&mut self, triangles: impl IntoIterator<Item = u32>, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        self.begin();
        for t in triangles {
            let old = self.roots[t as usize];
            if old != Cell(state as u32) {
                self.release(old);
                self.put(t, Cell(state as u32));
            }
        }
    }

    /// Paints the pieces chosen with [`Facets::fill`] on the facets of this painter, as they are now.
    // Orca: TriangleSelector.cpp::seed_fill_apply_on_triangles
    pub fn apply(&mut self, selection: &Selection, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        let Some(facets) = self.facets.take() else { return };
        self.begin();
        for group in selection.facets().chunk_by(|&a, &b| facets.source(a) == facets.source(b)) {
            let root = facets.source(group[0]);
            let mut leaf = facets.of_triangle(root).start;
            let mut wanted = group.iter().copied().peekable();
            let cell = self.roots[root as usize];
            let new = self.recolour(cell, state, &mut leaf, &mut wanted);
            self.put(root, new);
        }
    }

    fn recolour(
        &mut self,
        cell: Cell,
        state: State,
        leaf: &mut u32,
        wanted: &mut std::iter::Peekable<impl Iterator<Item = u32>>,
    ) -> Cell {
        match cell.divided() {
            None => {
                *leaf += 1;
                if wanted.next_if_eq(&(*leaf - 1)).is_some() { Cell(state as u32) } else { cell }
            }
            Some(i) => {
                for k in 0..self.divided[i].division.children() {
                    let child = self.recolour(self.divided[i].children[k], state, leaf, wanted);
                    self.divided[i].children[k] = child;
                }
                self.joined(cell)
            }
        }
    }

    /// Moves the brush over the mesh, starting at a triangle under it. Spreads from there as far as the brush reaches
    /// without a gap. Height ranges cover the whole mesh, wherever they start.
    // Orca: TriangleSelector.cpp::select_patch
    pub fn stroke(&mut self, start: u32, stroke: &Stroke, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        self.begin();
        let tool = Tool::new(stroke);
        let normals = normal_matrix(&stroke.to_world);
        let steepest = stroke.overhangs.map(|angle| -angle.cos());
        let mesh = self.mesh.clone();
        let allowed = |t: u32| {
            steepest
                .is_none_or(|limit| (normals * mesh.area_vector(t as usize)).normalize_or_zero().z < limit)
        };
        if matches!(stroke.brush, Brush::Heights { .. }) {
            for t in (0..self.roots.len() as u32).filter(|&t| allowed(t)) {
                self.touch(t, &tool, stroke.divide, state);
            }
        } else {
            self.spread(start, &tool, stroke.divide, state, allowed);
        }
    }

    /// Applies a tool to a triangle and those around it, as far as it touches them.
    fn spread(&mut self, start: u32, tool: &Tool, divide: bool, state: State, allowed: impl Fn(u32) -> bool) {
        let mut seen = rustc_hash::FxHashSet::default();
        seen.insert(start);
        let mut queue = vec![start];
        while let Some(t) = queue.pop() {
            if !allowed(t) || !self.touch(t, tool, divide, state) {
                continue;
            }
            for n in self.topology.neighbors()[t as usize] {
                if n != NONE
                    && tool.reaches(self.mesh.area_vector(n as usize).normalize_or_zero())
                    && seen.insert(n)
                {
                    queue.push(n);
                }
            }
        }
    }

    /// Applies a tool to a single triangle of the mesh.
    pub(super) fn cover_triangle(&mut self, t: u32, tool: &Tool, state: State) {
        self.begin();
        self.touch(t, tool, true, state);
    }

    fn touch(&mut self, t: u32, tool: &Tool, divide: bool, state: State) -> bool {
        let corners = self.mesh.corners(t as usize);
        let old = self.roots[t as usize];
        let painted = self.cover(old, corners, tool, divide, state, 0);
        // The parts of a divided triangle may have changed even if it is the same cell.
        if let Some(cell) = painted.filter(|&cell| cell != old || cell.divided().is_some()) {
            self.put(t, cell);
        }
        painted.is_some()
    }

    /// Paints the part of a triangle that is inside the tool. Returns `None` if they do not touch.
    // Orca: TriangleSelector.cpp::select_triangle_recursive
    fn cover(
        &mut self,
        cell: Cell,
        corners: [Vec3; 3],
        tool: &Tool,
        divide: bool,
        state: State,
        depth: usize,
    ) -> Option<Cell> {
        let placed = tool.place(corners);
        let clipped = tool.clips(&corners);
        if clipped == [true; 3] {
            return None;
        }
        let inside = (0..3).filter(|&i| !clipped[i] && tool.contains(placed[i])).count();
        if inside == 0 && !tool.touches(&placed) {
            return None;
        }
        let whole = Cell(state as u32);
        if inside == 3 {
            self.release(cell);
            return Some(whole);
        }
        if cell == whole {
            return Some(cell);
        }
        let index = match cell.divided() {
            Some(index) => index,
            None if !divide => return Some(whole),
            None => match division(&placed, tool.detail).filter(|_| depth < MAX_DEPTH) {
                Some(division) => {
                    let cell = self.add(Divided { division, children: [cell; 4] });
                    (cell.0 - Cell::FIRST) as usize
                }
                None => return Some(if tool.greedy { whole } else { cell }),
            },
        };
        let division = self.divided[index].division;
        let parts = division.split(corners, midpoint);
        for (k, &part) in parts[..division.children()].iter().enumerate() {
            let child = self.divided[index].children[k];
            if let Some(child) = self.cover(child, part, tool, divide, state, depth + 1) {
                self.divided[index].children[k] = child;
            }
        }
        Some(self.joined(Cell(index as u32 + Cell::FIRST)))
    }

    /// The same cell, or a whole one if it is divided for no reason.
    // Orca: TriangleSelector.cpp::remove_useless_children
    fn joined(&mut self, cell: Cell) -> Cell {
        let Some(index) = cell.divided() else { return cell };
        let Divided { division, children } = self.divided[index];
        let same = children[..division.children()].iter().all(|&c| c == children[0]);
        if same && children[0].divided().is_none() {
            self.free.push(index as u32);
            children[0]
        } else {
            cell
        }
    }

    fn add(&mut self, divided: Divided) -> Cell {
        let index = match self.free.pop() {
            Some(index) => {
                self.divided[index as usize] = divided;
                index
            }
            None => {
                self.divided.push(divided);
                self.divided.len() as u32 - 1
            }
        };
        Cell(index + Cell::FIRST)
    }

    fn release(&mut self, cell: Cell) {
        if let Some(index) = cell.divided() {
            let Divided { division, children } = self.divided[index];
            self.free.push(index as u32);
            children[..division.children()].iter().for_each(|&child| self.release(child));
        }
    }
}

/// How far a point is inside a triangle, at worst a little outside due to rounding.
pub(super) fn depth_inside(corners: [Vec3; 3], normal: DVec3, point: DVec3) -> f64 {
    let c = corners.map(Vec3::as_dvec3);
    let from_side = |i: usize| normal.cross((c[(i + 1) % 3] - c[i]).normalize_or_zero()).dot(point - c[i]);
    from_side(0).min(from_side(1)).min(from_side(2))
}

/// Splits the sides longer than `detail`.
// Orca: TriangleSelector.cpp::split_triangle
fn division(corners: &[rslicer_geometry::glam::DVec3; 3], detail: f64) -> Option<Division> {
    // Whether the side opposite each corner is to be split.
    let long =
        [0, 1, 2].map(|i| corners[(i + 1) % 3].distance_squared(corners[(i + 2) % 3]) > detail * detail);
    let sides = long.iter().filter(|&&l| l).count() as u8;
    let corner = match sides {
        0 => return None,
        1 => long.iter().position(|&l| l),
        2 => long.iter().position(|&l| !l),
        _ => None,
    };
    Some(Division { sides, corner: corner.unwrap_or(0) as u8 })
}
