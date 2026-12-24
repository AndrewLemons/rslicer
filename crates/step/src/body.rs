//! Turns the faces of a body into one mesh that is closed where the body is.

use std::sync::Arc;

use rayon::prelude::*;
use rslicer_geometry::glam::DVec3;
use rslicer_mesh::{Mesh, Monitor, repair};
use rustc_hash::FxHashMap;

use crate::brep::{Brep, Loop};
use crate::budget::Budget;
use crate::curve::Curve;
use crate::divide::{Quality, divide};
use crate::error::{Problem, StepError, What};
use crate::fill::{Filled, fill};
use crate::layout::{Edges, OWN, Trouble, lay_out};
use crate::limits;
use crate::p21::Id;
use crate::tessellated::Triangles;

/// Triangles of a body, and the face in the file that each is from.
pub struct Meshed {
    pub mesh: Option<Arc<Mesh>>,
    pub face_of: Vec<Id>,
    pub problems: Vec<Problem>,
}

/// Corners at the same distance are the same.
const SAME: f64 = 2e-5;
/// The same for faces that do not say that they share edges.
const SEWN: f64 = 1e-3;
/// How often edges are divided more finely so that they do not cross each other.
const ROUNDS: u8 = 4;

/// `id` is that of the body. Only solids have to be closed.
pub fn mesh(
    mut brep: Brep,
    id: Id,
    is_solid: bool,
    quality: Quality,
    budget: &Budget,
    monitor: Monitor,
) -> Result<Meshed, StepError> {
    let mut problems = std::mem::take(&mut brep.problems);
    sew(&mut brep);
    let Brep { corners, edges, faces, .. } = &brep;

    let mut points: Vec<DVec3> = corners.clone();
    let mut chains: Vec<Vec<u32>> = vec![Vec::new(); edges.len()];
    let mut levels = vec![0u8; edges.len()];
    let mut stale: Vec<u32> = (0..edges.len() as u32).collect();
    let mut users: Vec<Vec<u32>> = vec![Vec::new(); edges.len()];
    for (index, face) in faces.iter().enumerate() {
        for (edge, _) in edges_of(&face.loops) {
            users[edge as usize].push(index as u32);
        }
    }
    let mut filled: Vec<Option<Filled>> = Vec::new();
    filled.resize_with(faces.len(), || None);
    let mut failed: Vec<Option<What>> = vec![None; faces.len()];
    let mut waiting: Vec<u32> = (0..faces.len() as u32).collect();
    for round in 0..=ROUNDS {
        let divided: Vec<_> = stale
            .par_iter()
            .map(|edge| {
                let i = *edge as usize;
                let ends = edges[i].ends.map(|end| corners[end as usize]);
                divide(edges[i].curve.as_ref(), ends, quality, levels[i], budget)
            })
            .collect::<Result<_, StepError>>()?;
        for (edge, divided) in stale.drain(..).zip(divided) {
            let ends = edges[edge as usize].ends;
            let inner = divided.unwrap_or_else(|what| {
                problems.push(what.at(edges[edge as usize].id));
                Vec::new()
            });
            let first = points.len() as u32;
            let count = inner.len() as u32;
            points.extend(inner);
            chains[edge as usize] =
                [ends[0]].into_iter().chain(first..first + count).chain([ends[1]]).collect();
        }
        let shared = Edges { chains: &chains, points: &points };
        let is_last = round == ROUNDS;
        let results: Vec<(u32, Result<Filled, Trouble>)> = waiting
            .par_iter()
            .map(|index| {
                if let Err(error) = monitor.check() {
                    return (*index, Err(Trouble::Stop(error.into())));
                }
                let face = &faces[*index as usize];
                let filled = lay_out(&face.surface, &face.loops, &shared, quality, budget)
                    .and_then(|layout| fill(&face.surface, layout, &points, quality, budget, is_last));
                (*index, filled)
            })
            .collect();
        waiting.clear();
        for (index, result) in results {
            match result {
                Ok(done) => filled[index as usize] = Some(done),
                Err(Trouble::Fail(why)) => failed[index as usize] = Some(What::NoFace(why)),
                Err(Trouble::Stop(error)) => return Err(error),
                Err(Trouble::Edges(_)) if is_last => {
                    failed[index as usize] = Some(What::NoFace("its edges are not clear on the surface"));
                }
                Err(Trouble::Edges(finer)) => {
                    waiting.push(index);
                    stale.extend(finer);
                }
            }
        }
        if waiting.is_empty() {
            break;
        }
        stale.sort_unstable();
        stale.dedup();
        for edge in &stale {
            levels[*edge as usize] += 1;
            waiting.extend(users[*edge as usize].iter().filter(|face| failed[**face as usize].is_none()));
        }
        waiting.sort_unstable();
        waiting.dedup();
    }
    drop(chains);

    let mut soup = Soup { points, triangles: Vec::new(), face_of: Vec::new(), shell_of: Vec::new() };
    for (index, (face, filled)) in faces.iter().zip(filled).enumerate() {
        if let Some(what) = failed[index].take() {
            problems.push(what.at(face.id));
            continue;
        }
        let Some(filled) = filled else { continue };
        let off = Some(filled.off).filter(|off| *off > limits::OFF).map(What::OffSurface);
        problems.extend(filled.rough.clone().into_iter().chain(off).map(|what| what.at(face.id)));
        soup.add(filled, face.outward, face.id, face.shell);
    }
    soup.finish(id, is_solid, problems, monitor)
}

/// The same for triangles that are in the file.
pub fn of_triangles(
    triangles: Triangles,
    id: Id,
    is_solid: bool,
    monitor: Monitor,
) -> Result<Meshed, StepError> {
    let Triangles { points, triangles, face_of, problems, .. } = triangles;
    let shell_of = vec![0; triangles.len()];
    Soup { points, triangles, face_of, shell_of }.finish(id, is_solid, problems, monitor)
}

fn edges_of(loops: &[Loop]) -> impl Iterator<Item = (u32, bool)> + '_ {
    let around = |around: &'_ Loop| match around {
        Loop::Edges(edges) => edges.clone(),
        Loop::Point => Vec::new(),
    };
    loops.iter().flat_map(around)
}

struct Soup {
    points: Vec<DVec3>,
    triangles: Vec<[u32; 3]>,
    face_of: Vec<Id>,
    shell_of: Vec<u32>,
}

impl Soup {
    fn add(&mut self, filled: Filled, outward: bool, face: Id, shell: u32) {
        let first = self.points.len() as u32;
        self.points.extend(filled.own);
        let number = |point: u32| if point >= OWN { point - OWN + first } else { point };
        self.triangles.extend(filled.triangles.into_iter().map(|t| {
            let [a, b, c] = t.map(number);
            if outward { [a, b, c] } else { [a, c, b] }
        }));
        self.face_of.resize(self.triangles.len(), face);
        self.shell_of.resize(self.triangles.len(), shell);
    }

    /// Joins points at the same place and checks what came out.
    fn finish(
        self,
        id: Id,
        is_solid: bool,
        mut problems: Vec<Problem>,
        monitor: Monitor,
    ) -> Result<Meshed, StepError> {
        let Self { points, mut triangles, mut face_of, mut shell_of } = self;
        const NEW: u32 = u32::MAX;
        let mut numbers = vec![NEW; points.len()];
        let mut vertices = Vec::new();
        let mut at_place: FxHashMap<[u32; 3], u32> = FxHashMap::default();
        for corner in triangles.iter_mut().flatten() {
            let number = &mut numbers[*corner as usize];
            if *number == NEW {
                let p = points[*corner as usize].as_vec3() + rslicer_geometry::glam::Vec3::ZERO;
                *number = *at_place.entry(p.to_array().map(f32::to_bits)).or_insert_with(|| {
                    vertices.push(p);
                    vertices.len() as u32 - 1
                });
            }
            *corner = *number;
        }
        drop((points, numbers, at_place));
        let mut kept = 0;
        for i in 0..triangles.len() {
            let [a, b, c] = triangles[i];
            if a != b && b != c && c != a {
                (triangles[kept], face_of[kept], shell_of[kept]) = (triangles[i], face_of[i], shell_of[i]);
                kept += 1;
            }
        }
        triangles.truncate(kept);
        face_of.truncate(kept);
        shell_of.truncate(kept);
        if triangles.is_empty() {
            return Ok(Meshed { mesh: None, face_of, problems });
        }
        if vertices.iter().any(|p| p.abs().max_element() > limits::SIZE as f32 || !p.is_finite()) {
            problems.push(What::TooLarge("the size").at(id));
            return Ok(Meshed { mesh: None, face_of: Vec::new(), problems });
        }

        let turned = unify(&mut triangles);
        if turned > 0 {
            tracing::debug!(%id, turned, "triangles of faces that were inside out");
        }
        let mut mesh = Mesh::new(vertices, triangles)?;
        // Sheets have no outside.
        if is_solid || mesh.stats().open_edges == 0 {
            mesh = outside_out(mesh, &shell_of, is_solid)?;
        }
        if is_solid && mesh.stats().open_edges > 0 {
            let open = mesh.stats().open_edges;
            match repair(&mesh, monitor) {
                Ok(Some(fixed)) => {
                    let still_open = fixed.mesh.stats().open_edges;
                    tracing::debug!(%id, open, still_open, report = ?fixed.report, "repaired");
                    let last = face_of.last().copied().unwrap_or(id);
                    face_of = fixed
                        .sources
                        .iter()
                        .map(|source| face_of.get(*source as usize).copied().unwrap_or(last))
                        .collect();
                    mesh = fixed.mesh;
                    problems.push(What::Closed.at(id));
                }
                Ok(None) => {}
                Err(rslicer_mesh::MeshError::Cancelled) => return Err(StepError::Cancelled),
                Err(_) => problems.push(What::Open.at(id)),
            }
        }
        Ok(Meshed { mesh: Some(Arc::new(mesh)), face_of, problems })
    }
}

/// Turns shells that are inside out. Only the first one of a solid has something around it, the others are holes in it.
fn outside_out(mesh: Mesh, shell_of: &[u32], is_solid: bool) -> Result<Mesh, StepError> {
    let origin = mesh.vertices()[0].as_dvec3();
    let mut volumes: FxHashMap<u32, f64> = FxHashMap::default();
    for (triangle, shell) in shell_of.iter().enumerate() {
        let [a, b, c] = mesh.corners(triangle).map(|p| p.as_dvec3() - origin);
        *volumes.entry(*shell).or_default() += a.dot(b.cross(c));
    }
    let is_wrong = |shell: u32| (volumes[&shell] < 0.0) != (is_solid && shell > 0);
    if !volumes.keys().any(|shell| is_wrong(*shell)) {
        return Ok(mesh);
    }
    let (vertices, mut triangles) = mesh.into_parts();
    for (triangle, shell) in triangles.iter_mut().zip(shell_of) {
        if is_wrong(*shell) {
            triangle.swap(1, 2);
        }
    }
    Ok(Mesh::new(vertices, triangles)?)
}

/// Turns triangles so that neighbours agree on which side is out. Most of them stay as they are. Returns how many do not.
fn unify(triangles: &mut [[u32; 3]]) -> usize {
    let key = |a: u32, b: u32| (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
    let sides = |t: [u32; 3]| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]];
    let mut all: Vec<(u64, u32, bool)> = triangles
        .iter()
        .enumerate()
        .flat_map(|(i, t)| sides(*t).map(|[a, b]| (key(a, b), i as u32, a < b)))
        .collect();
    all.par_sort_unstable();
    let pairs =
        || all.chunk_by(|a, b| a.0 == b.0).filter(|side| side.len() == 2).map(|side| (side[0], side[1]));
    if pairs().all(|(a, b)| a.2 != b.2) {
        return 0;
    }
    // Neighbours of each triangle with whether they agree.
    let mut next = vec![[(u32::MAX, true); 3]; triangles.len()];
    let mut set = |of: u32, to: u32, agree: bool| {
        if let Some(free) = next[of as usize].iter_mut().find(|n| n.0 == u32::MAX) {
            *free = (to, agree);
        }
    };
    for (a, b) in pairs() {
        set(a.1, b.1, a.2 != b.2);
        set(b.1, a.1, a.2 != b.2);
    }
    let mut turn: Vec<Option<bool>> = vec![None; triangles.len()];
    let mut turned = 0;
    for start in 0..triangles.len() {
        if turn[start].is_some() {
            continue;
        }
        turn[start] = Some(false);
        let mut group = vec![start as u32];
        let mut at = 0;
        while let Some(i) = group.get(at).copied() {
            at += 1;
            let now = turn[i as usize] == Some(true);
            for (to, agree) in next[i as usize] {
                if to != u32::MAX && turn[to as usize].is_none() {
                    turn[to as usize] = Some(now == agree);
                    group.push(to);
                }
            }
        }
        let count = group.iter().filter(|i| turn[**i as usize] == Some(true)).count();
        let flip = count * 2 <= group.len();
        for i in group {
            if (turn[i as usize] == Some(true)) == flip {
                triangles[i as usize].swap(1, 2);
                turned += 1;
            }
        }
    }
    turned
}

/// Joins corners at the same place, and edges that are used only once but are the same as another.
fn sew(brep: &mut Brep) {
    let mut into: Vec<u32> = (0..brep.corners.len() as u32).collect();
    let all: Vec<u32> = into.clone();
    join(&brep.corners, &all, SAME, &mut into);
    renumber(brep, &mut into);

    let mut uses = vec![0u32; brep.edges.len()];
    for (edge, _) in brep.faces.iter().flat_map(|face| edges_of(&face.loops)) {
        uses[edge as usize] += 1;
    }
    let single: Vec<u32> = (0..uses.len() as u32).filter(|e| uses[*e as usize] == 1).collect();
    if single.len() < 2 {
        return;
    }
    let mut loose: Vec<u32> = single.iter().flat_map(|e| brep.edges[*e as usize].ends).collect();
    loose.sort_unstable();
    loose.dedup();
    join(&brep.corners, &loose, SEWN, &mut into);
    renumber(brep, &mut into);

    let middle = |edge: u32, part: f64| {
        let edge = &brep.edges[edge as usize];
        match &edge.curve {
            Some((curve, [a, b])) => curve.eval(a + (b - a) * part).0,
            None => {
                let [a, b] = edge.ends.map(|end| brep.corners[end as usize]);
                a.lerp(b, part)
            }
        }
    };
    let mut by_ends: FxHashMap<[u32; 2], Vec<u32>> = FxHashMap::default();
    // The other edge, and whether it goes the same way.
    let mut same_as: FxHashMap<u32, (u32, bool)> = FxHashMap::default();
    for edge in single {
        let [a, b] = brep.edges[edge as usize].ends;
        let others = by_ends.entry([a.min(b), a.max(b)]).or_default();
        // No more than a few edges really have the same ends.
        let found = others.iter().take(16).position(|other| {
            let half = middle(edge, 0.5);
            if (half - middle(*other, 0.5)).length() < SEWN {
                return true;
            }
            // Parameters of the two can run differently.
            let near = |curve: &Curve, p: DVec3| (curve.eval(curve.nearest(p)).0 - p).length() < SEWN;
            match (&brep.edges[edge as usize].curve, &brep.edges[*other as usize].curve) {
                (Some((x, _)), Some((y, _))) if a != b => {
                    [0.3, 0.5, 0.7].iter().all(|t| near(y, middle(edge, *t)) && near(x, middle(*other, *t)))
                }
                _ => false,
            }
        });
        match found {
            Some(at) => {
                let other = others.swap_remove(at);
                let forward = if a == b {
                    let quarter = middle(edge, 0.25);
                    (quarter - middle(other, 0.25)).length() < (quarter - middle(other, 0.75)).length()
                } else {
                    brep.edges[other as usize].ends == [a, b]
                };
                same_as.insert(edge, (other, forward));
            }
            None => others.push(edge),
        }
    }
    for side in brep.faces.iter_mut().flat_map(|face| &mut face.loops).filter_map(|around| match around {
        Loop::Edges(edges) => Some(edges),
        Loop::Point => None,
    }) {
        for (edge, forward) in side {
            if let Some((other, same)) = same_as.get(edge) {
                *forward = *forward == *same;
                *edge = *other;
            }
        }
    }
}

/// Notes for each of the corners which one at the same place takes its place.
fn join(points: &[DVec3], corners: &[u32], distance: f64, into: &mut [u32]) {
    // Damaged files have points so far out that the next cell has no number.
    let far = DVec3::splat(1e18);
    let cell = |p: DVec3| (p / distance).round().clamp(-far, far).as_i64vec3();
    let mut cells: FxHashMap<rslicer_geometry::glam::I64Vec3, u32> = FxHashMap::default();
    for corner in corners {
        let p = points[*corner as usize];
        let middle = cell(p);
        let mut near = None;
        for i in 0..27i64 {
            let around = middle + rslicer_geometry::glam::I64Vec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
            if let Some(other) = cells.get(&around)
                && (points[*other as usize] - p).length() < distance
            {
                near = Some(*other);
                break;
            }
        }
        match near {
            Some(other) => into[*corner as usize] = other,
            None => {
                cells.insert(middle, *corner);
            }
        }
    }
}

fn renumber(brep: &mut Brep, into: &mut [u32]) {
    for edge in &mut brep.edges {
        edge.ends = edge.ends.map(|end| into[end as usize]);
    }
    into.iter_mut().zip(0..).for_each(|(to, own)| *to = own);
}
