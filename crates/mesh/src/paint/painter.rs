use std::sync::{Arc, OnceLock};

use rslicer_geometry::glam::Vec3;

use super::brush::{Tool, normal_matrix};
use super::{Division, MAX_DEPTH, MAX_STATE, Paint, Reader, State, Step, midpoint};
use super::{Facets, Selection, Stroke};
use crate::topology::{NONE, Topology};
use crate::{Brush, Mesh};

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
    pub fn new(mesh: Arc<Mesh>, paint: &Paint) -> Self {
        let topology = Topology::new(&mesh);
        let roots = vec![Cell(0); mesh.triangles().len()];
        let mut painter =
            Self { mesh, topology, roots, divided: Vec::new(), free: Vec::new(), facets: OnceLock::new() };
        painter.set(paint);
        painter
    }

    pub fn mesh(&self) -> &Arc<Mesh> {
        &self.mesh
    }

    /// Replaces all paint, for example to undo. Ignores paint for triangles that the mesh does not have.
    pub fn set(&mut self, paint: &Paint) {
        self.clear();
        for &(triangle, start) in &paint.triangles {
            if (triangle as usize) < self.roots.len() {
                self.roots[triangle as usize] = self.read(&mut Reader { paint, at: start });
            }
        }
    }

    pub fn clear(&mut self) {
        self.facets.take();
        self.roots.fill(Cell(0));
        self.divided.clear();
        self.free.clear();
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
        self.facets.take();
        for t in triangles {
            let old = std::mem::replace(&mut self.roots[t as usize], Cell(state as u32));
            self.release(old);
        }
    }

    /// Paints the pieces chosen with [`Facets::fill`] on the facets of this painter, as they are now.
    // Orca: TriangleSelector.cpp::seed_fill_apply_on_triangles
    pub fn apply(&mut self, selection: &Selection, state: State) {
        assert!(state <= MAX_STATE, "no such paint: {state}");
        let Some(facets) = self.facets.take() else { return };
        for group in selection.facets().chunk_by(|&a, &b| facets.source(a) == facets.source(b)) {
            let root = facets.source(group[0]);
            let mut leaf = facets.of_triangle(root).start;
            let mut wanted = group.iter().copied().peekable();
            let cell = self.roots[root as usize];
            self.roots[root as usize] = self.recolour(cell, state, &mut leaf, &mut wanted);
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
        self.facets.take();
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
        self.facets.take();
        self.touch(t, tool, true, state);
    }

    fn touch(&mut self, t: u32, tool: &Tool, divide: bool, state: State) -> bool {
        let corners = self.mesh.corners(t as usize);
        let painted = self.cover(self.roots[t as usize], corners, tool, divide, state, 0);
        if let Some(cell) = painted {
            self.roots[t as usize] = cell;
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
