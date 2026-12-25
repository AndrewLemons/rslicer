use std::ops::Range;
use std::sync::OnceLock;

use rslicer_geometry::glam::{DVec3, Vec3};
use rustc_hash::FxHashMap;

use super::painter::depth_inside;
use super::{Division, Paint, Reader, State, Step, midpoint};
use crate::topology::{NONE, Topology};
use crate::{Mesh, Plane};

/// The pieces that paint divides a mesh into. Those of a triangle follow each other, in the order of the triangles.
pub struct Facets {
    /// Those of the mesh, then those in the middle of divided sides.
    vertices: Vec<Vec3>,
    middles: FxHashMap<[u32; 2], u32>,
    corners: Vec<[u32; 3]>,
    states: Vec<State>,
    /// The first facet of each triangle, and the number of facets.
    starts: Vec<u32>,
    normals: Vec<Vec3>,
    /// Across the sides of the triangles of the mesh.
    neighbors: Vec<[u32; 3]>,
    /// Pairs of facets that touch along `edge` where triangles are divided, sorted by the first.
    /// They need more memory than all else, and only choosing facets needs them.
    contacts: OnceLock<Vec<Contact>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Contact {
    from: u32,
    to: u32,
    edge: [u32; 2],
}

/// Some facets, in ascending order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection(Vec<u32>);

/// How far [`Facets::fill`] spreads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    /// The facet under the pointer.
    Facet,
    /// All connected facets with the same paint, up to edges sharper than an angle in radians.
    SamePaint { max_angle: Option<f64> },
    /// Whole triangles, up to edges sharper than an angle in radians, whatever their paint.
    Smooth { max_angle: f64 },
}

/// The part of a surface with one kind of paint. It is open at its border.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub state: State,
    pub mesh: Mesh,
    /// The triangle of the painted mesh that each triangle is a part of.
    pub sources: Vec<u32>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn facets(&self) -> &[u32] {
        &self.0
    }

    pub fn contains(&self, facet: u32) -> bool {
        self.0.binary_search(&facet).is_ok()
    }
}

impl Paint {
    /// The pieces that this paint divides a mesh into. Ignores paint for triangles that the mesh does not have.
    pub fn facets(&self, mesh: &Mesh) -> Facets {
        Facets::new(mesh, self, None)
    }

    /// The parts of a mesh with paint, one for each state in use. Their triangles do not all meet corner to corner; see
    /// [`Facets::joined_patch`].
    // Orca: TriangleSelector.cpp::get_facets
    pub fn patches(&self, mesh: &Mesh) -> Vec<Patch> {
        /// Corners are the same if all their bits are.
        #[derive(Default)]
        struct Part {
            ids: FxHashMap<[u32; 3], u32>,
            vertices: Vec<Vec3>,
            triangles: Vec<[u32; 3]>,
            sources: Vec<u32>,
        }
        let mut parts: Vec<Part> = Vec::new();
        for &(t, start) in self.triangles.iter().filter(|t| (t.0 as usize) < mesh.triangles().len()) {
            pieces(
                &mut Reader { paint: self, at: start },
                mesh.corners(t as usize),
                &mut midpoint,
                &mut |corners, state| {
                    if state == 0 {
                        return;
                    }
                    parts.resize_with(parts.len().max(state as usize), Part::default);
                    let Part { ids, vertices, triangles, sources } = &mut parts[state as usize - 1];
                    triangles.push(corners.map(|p| {
                        *ids.entry(p.to_array().map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                            vertices.push(p);
                            vertices.len() as u32 - 1
                        })
                    }));
                    sources.push(t);
                },
            );
        }
        let used = parts.into_iter().enumerate().filter(|(_, part)| !part.triangles.is_empty());
        used.map(|(i, Part { vertices, triangles, sources, .. })| Patch {
            state: i as State + 1,
            mesh: Mesh::from_valid(vertices, triangles),
            sources,
        })
        .collect()
    }
}

/// Calls `leaf` with the corners and state of each piece of a tree. The children of a division come from last to first.
fn pieces<T: Copy>(
    reader: &mut Reader,
    corners: [T; 3],
    middle: &mut impl FnMut(T, T) -> T,
    leaf: &mut impl FnMut([T; 3], State),
) {
    match reader.step() {
        Some(Step::Leaf(state)) => leaf(corners, state),
        Some(Step::Divided(division)) => {
            let parts = division.split(corners, &mut *middle);
            for part in parts[..division.children()].iter().rev() {
                pieces(reader, *part, middle, leaf);
            }
        }
        // `Paint` checks what it takes in.
        None => {}
    }
}

impl Facets {
    pub(super) fn new(mesh: &Mesh, paint: &Paint, topology: Option<&Topology>) -> Self {
        let count = mesh.triangles().len();
        let mut facets = Self {
            vertices: mesh.vertices().to_vec(),
            middles: FxHashMap::default(),
            corners: Vec::with_capacity(count),
            states: Vec::with_capacity(count),
            starts: Vec::with_capacity(count + 1),
            normals: mesh.normals(),
            neighbors: topology
                .map_or_else(|| Topology::new(mesh).neighbors().to_vec(), |t| t.neighbors().to_vec()),
            contacts: OnceLock::new(),
        };
        let mut painted = paint.triangles.iter().peekable();
        for (t, &corners) in mesh.triangles().iter().enumerate() {
            facets.starts.push(facets.corners.len() as u32);
            let Some(&(_, start)) = painted.next_if(|p| p.0 as usize == t) else {
                facets.corners.push(corners);
                facets.states.push(0);
                continue;
            };
            let (vertices, middles) = (&mut facets.vertices, &mut facets.middles);
            let mut middle = |a: u32, b: u32| {
                *middles.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                    vertices.push(midpoint(vertices[a as usize], vertices[b as usize]));
                    vertices.len() as u32 - 1
                })
            };
            let first = facets.corners.len();
            pieces(&mut Reader { paint, at: start }, corners, &mut middle, &mut |corners, state| {
                facets.corners.push(corners);
                facets.states.push(state);
            });
            // The painter goes through children from first to last.
            facets.corners[first..].reverse();
            facets.states[first..].reverse();
        }
        facets.starts.push(facets.corners.len() as u32);
        facets
    }

    pub fn len(&self) -> usize {
        self.corners.len()
    }

    pub fn is_empty(&self) -> bool {
        self.corners.is_empty()
    }

    pub fn corners(&self, facet: u32) -> [Vec3; 3] {
        self.corners[facet as usize].map(|v| self.vertices[v as usize])
    }

    pub fn state(&self, facet: u32) -> State {
        self.states[facet as usize]
    }

    /// The triangle of the mesh that a facet is a part of.
    pub fn source(&self, facet: u32) -> u32 {
        self.starts.partition_point(|&start| start <= facet) as u32 - 1
    }

    pub fn of_triangle(&self, triangle: u32) -> Range<u32> {
        self.starts[triangle as usize]..self.starts[triangle as usize + 1]
    }

    /// The facet of a triangle at a point on it.
    // Orca: TriangleSelector.cpp::select_unsplit_triangle
    pub fn at(&self, triangle: u32, point: DVec3) -> u32 {
        let range = self.of_triangle(triangle);
        let normal = self.normals[triangle as usize].as_dvec3();
        let depth = |facet: u32| depth_inside(self.corners(facet), normal, point);
        let start = range.start;
        range.map(|f| (f, depth(f))).max_by(|a, b| a.1.total_cmp(&b.1)).map_or(start, |f| f.0)
    }

    fn middle(&self, a: u32, b: u32) -> Option<u32> {
        self.middles.get(&[a.min(b), a.max(b)]).copied()
    }

    fn find_contacts(&self) -> Vec<Contact> {
        // The sides of the parts of divided triangles.
        let mut sides: FxHashMap<[u32; 2], u32> = FxHashMap::default();
        let divided = |t: u32| self.of_triangle(t).len() > 1;
        let count = self.starts.len() as u32 - 1;
        for t in (0..count).filter(|&t| divided(t)) {
            for facet in self.of_triangle(t) {
                let c = self.corners[facet as usize];
                (0..3).for_each(|e| {
                    sides.insert([c[e], c[(e + 1) % 3]], facet);
                });
            }
        }
        if sides.is_empty() {
            return Vec::new();
        }
        // Each contact is found from the facet with the longer side there.
        let mut contacts = Vec::new();
        for t in 0..count {
            if !divided(t) && !self.neighbors[t as usize].iter().any(|&n| n != NONE && divided(n)) {
                continue;
            }
            for facet in self.of_triangle(t) {
                let c = self.corners[facet as usize];
                for e in 0..3 {
                    let mut open = vec![[c[e], c[(e + 1) % 3]]];
                    while let Some([a, b]) = open.pop() {
                        if let Some(&to) = sides.get(&[b, a]) {
                            contacts.push(Contact { from: facet, to, edge: [a, b] });
                            contacts.push(Contact { from: to, to: facet, edge: [b, a] });
                        } else if let Some(m) = self.middle(a, b) {
                            open.extend([[a, m], [m, b]]);
                        }
                    }
                }
            }
        }
        contacts.sort_unstable();
        contacts.dedup();
        contacts
    }

    /// Calls `visit` with each facet that touches this one along a side, and that side.
    fn visit_touching(&self, facet: u32, mut visit: impl FnMut(u32, [u32; 2])) {
        let contacts = self.contacts.get_or_init(|| self.find_contacts());
        let first = contacts.partition_point(|c| c.from < facet);
        contacts[first..].iter().take_while(|c| c.from == facet).for_each(|c| visit(c.to, c.edge));
        let t = self.source(facet);
        if self.of_triangle(t).len() == 1 {
            for (e, n) in self.neighbors[t as usize].into_iter().enumerate() {
                if n != NONE && self.of_triangle(n).len() == 1 {
                    let c = self.corners[facet as usize];
                    visit(self.starts[n as usize], [c[e], c[(e + 1) % 3]]);
                }
            }
        }
    }

    /// Chooses facets around a facet, not going above `clip`.
    // Orca: TriangleSelector.cpp::{seed_fill_select_triangles, bucket_fill_select_triangles}
    pub fn fill(&self, start: u32, fill: Fill, clip: Option<Plane>) -> Selection {
        let clipped = |corners: [Vec3; 3]| {
            clip.is_some_and(|clip| corners.iter().any(|p| clip.height(p.as_dvec3()) > 0.0))
        };
        let smooth = |a: u32, b: u32, max_angle: f64| {
            let cos = self.normals[a as usize].dot(self.normals[b as usize]).clamp(0.0, 1.0);
            cos as f64 >= max_angle.cos() - 1e-4
        };
        let mut chosen = match fill {
            Fill::Facet => vec![start],
            Fill::SamePaint { max_angle } => {
                let mut seen = vec![false; self.len()];
                seen[start as usize] = true;
                let (mut chosen, mut next) = (vec![start], 0);
                while next < chosen.len() {
                    let facet = chosen[next];
                    let source = self.source(facet);
                    next += 1;
                    self.visit_touching(facet, |to, _| {
                        if !seen[to as usize]
                            && self.state(to) == self.state(start)
                            && !clipped(self.corners(to))
                            && max_angle.is_none_or(|angle| smooth(source, self.source(to), angle))
                        {
                            seen[to as usize] = true;
                            chosen.push(to);
                        }
                    });
                }
                chosen
            }
            Fill::Smooth { max_angle } => {
                let start = self.source(start);
                let mut seen = vec![false; self.neighbors.len()];
                seen[start as usize] = true;
                let (mut triangles, mut next) = (vec![start], 0);
                while next < triangles.len() {
                    let t = triangles[next];
                    next += 1;
                    for n in self.neighbors[t as usize] {
                        if n != NONE
                            && !seen[n as usize]
                            && smooth(t, n, max_angle)
                            && !self.of_triangle(n).any(|f| clipped(self.corners(f)))
                        {
                            seen[n as usize] = true;
                            triangles.push(n);
                        }
                    }
                }
                triangles.into_iter().flat_map(|t| self.of_triangle(t)).collect()
            }
        };
        chosen.sort_unstable();
        Selection(chosen)
    }

    /// The segments between chosen facets and others, for drawing.
    // Orca: TriangleSelector.cpp::get_seed_fill_contour
    pub fn outline(&self, selection: &Selection) -> Vec<[Vec3; 2]> {
        let mut out = Vec::new();
        for &facet in selection.facets() {
            self.visit_touching(facet, |to, edge| {
                if !selection.contains(to) {
                    out.push(edge.map(|v| self.vertices[v as usize]));
                }
            });
        }
        out
    }

    /// The facets with a state as a mesh whose triangles meet corner to corner, also with those of the other states.
    // Orca: TriangleSelector.cpp::get_facets_strict
    pub fn joined_patch(&self, state: State) -> Patch {
        let mut parts = Vec::new();
        let mut sources = Vec::new();
        for t in 0..self.starts.len() as u32 - 1 {
            for facet in self.of_triangle(t).filter(|&f| self.state(f) == state) {
                self.join(self.corners[facet as usize], [true; 3], &mut parts);
            }
            sources.resize(parts.len(), t);
        }
        let mut target = vec![NONE; self.vertices.len()];
        let mut vertices = Vec::new();
        for v in parts.as_flattened_mut() {
            let to = &mut target[*v as usize];
            if *to == NONE {
                *to = vertices.len() as u32;
                vertices.push(self.vertices[*v as usize]);
            }
            *v = *to;
        }
        Patch { state, mesh: Mesh::from_valid(vertices, parts), sources }
    }

    /// Splits a triangle where others have corners on its sides. Sides just made for that have none.
    // Orca: TriangleSelector.cpp::get_facets_split_by_tjoints
    fn join(&self, corners: [u32; 3], outer: [bool; 3], out: &mut Vec<[u32; 3]>) {
        // Opposite each corner.
        let middles =
            [1, 2, 0].map(|e| if outer[e] { self.middle(corners[e], corners[(e + 1) % 3]) } else { None });
        let sides = middles.iter().flatten().count() as u8;
        let corner = match sides {
            0 => return out.push(corners),
            1 => middles.iter().position(Option::is_some),
            2 => middles.iter().position(Option::is_none),
            _ => None,
        }
        .unwrap_or(0);
        let parts =
            Division { sides, corner: corner as u8 }.split(corners, |a, b| self.middle(a, b).unwrap_or(NONE));
        let [first, next, last] = [0, 1, 2].map(|i| outer[(corner + i) % 3]);
        let flags = match sides {
            1 => [[first, next, false], [next, last, false], [false; 3], [false; 3]],
            2 => [[true, false, true], [true, false, false], [next, true, false], [false; 3]],
            _ => [[true, false, true], [true, true, false], [true, true, false], [false; 3]],
        };
        for k in 0..=sides as usize {
            self.join(parts[k], flags[k], out);
        }
    }
}
