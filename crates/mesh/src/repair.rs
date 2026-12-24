//! Turns damaged meshes into closed solids.

use rslicer_geometry::glam::{DVec2, DVec3, Vec3};
use rslicer_geometry::{KdTree, Point, TriangleTree};
use rustc_hash::FxHashMap;

use crate::cut::{Plane, triangulate_loops};
use crate::topology::{NONE, Topology};
use crate::{Mesh, MeshError, Monitor};

/// What [`repair`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepairReport {
    /// Vertices joined with another one, both exact copies and those across a crack.
    pub welded_vertices: usize,
    /// Degenerate and duplicate triangles, and inner walls.
    pub removed_triangles: usize,
    /// Triangles wound against most of their neighbours.
    pub flipped_triangles: usize,
    /// Edges split at a vertex that lay on them.
    pub split_edges: usize,
    pub filled_holes: usize,
    /// Shells that enclose nothing, or nothing that is not solid already.
    pub removed_shells: usize,
    /// Shells that were inside out.
    pub reversed_shells: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Repaired {
    pub mesh: Mesh,
    /// The original triangle that each triangle is, or is a piece of. [`NONE`] where a hole was filled.
    pub sources: Vec<u32>,
    pub report: RepairReport,
}

/// Cracks up to this fraction of the diagonal of the mesh are closed.
const TOLERANCE: f64 = 1e-4;

/// Makes a mesh closed and consistently wound, with every shell bounding solid on its inside only.
///
/// Returns `None` if the mesh is so already. Shells that cross each other stay as they are, since slicing joins them;
/// [`crate::self_union`] resolves them. Fails if nothing with a volume remains.
// Orca: MeshRepair.cpp::repair_mesh
pub fn repair(mesh: &Mesh, monitor: Monitor) -> Result<Option<Repaired>, MeshError> {
    monitor.report(0.0)?;
    let tolerance = TOLERANCE * mesh.bounds().size().as_dvec3().length().max(0.0);
    let mut work = Work {
        vertices: mesh.vertices().to_vec(),
        triangles: mesh.triangles().to_vec(),
        sources: (0..mesh.triangles().len() as u32).collect(),
        report: RepairReport::default(),
    };
    if !Topology::new(mesh).is_manifold() {
        work.weld_copies();
        work.remove_duplicates();
        monitor.report(0.2)?;
        for factor in [1.0, 10.0, 100.0] {
            work.close_cracks(tolerance * factor);
            monitor.check()?;
            // A mesh in tatters was probably written with few digits.
            if work.border_edges().len() * 2 <= work.triangles.len() * 3 {
                break;
            }
        }
        monitor.report(0.4)?;
        work.unify_winding();
        work.separate();
        monitor.report(0.6)?;
        work.fill_holes(tolerance);
        // Triangles in holes can meet at edges that exist elsewhere.
        work.separate();
    }
    monitor.report(0.8)?;
    work.settle_shells(tolerance, monitor)?;
    if work.triangles.is_empty() {
        return Err(MeshError::NoVolume);
    }
    monitor.report(1.0)?;
    if work.report == RepairReport::default() && work.triangles == mesh.triangles() {
        return Ok(None);
    }
    work.drop_unused_vertices();
    tracing::debug!(report = ?work.report, "repaired a mesh");
    Ok(Some(Repaired {
        mesh: Mesh::new(work.vertices, work.triangles)?,
        sources: work.sources,
        report: work.report,
    }))
}

struct Work {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    sources: Vec<u32>,
    report: RepairReport,
}

fn sorted([a, b]: [u32; 2]) -> [u32; 2] {
    [a.min(b), a.max(b)]
}

fn edge_of(triangles: &[[u32; 3]], half: u32) -> [u32; 2] {
    let (t, e) = (triangles[half as usize / 3], half as usize % 3);
    [t[e], t[(e + 1) % 3]]
}

fn find(parents: &mut [u32], mut v: u32) -> u32 {
    while parents[v as usize] != v {
        parents[v as usize] = parents[parents[v as usize] as usize];
        v = parents[v as usize];
    }
    v
}

/// Joins two sets. The lower index stands for both.
fn join(parents: &mut [u32], a: u32, b: u32) {
    let (a, b) = (find(parents, a), find(parents, b));
    parents[a.max(b) as usize] = a.min(b);
}

impl Work {
    fn position(&self, v: u32) -> DVec3 {
        self.vertices[v as usize].as_dvec3()
    }

    /// Twice the area, along the normal.
    fn area_vector(&self, t: usize) -> DVec3 {
        let [a, b, c] = self.triangles[t].map(|v| self.position(v));
        (b - a).cross(c - a)
    }

    /// Keeps the triangles for which `keep` holds.
    fn retain(&mut self, keep: impl Fn(usize, [u32; 3]) -> bool) -> usize {
        let mut kept = 0;
        for t in 0..self.triangles.len() {
            if keep(t, self.triangles[t]) {
                self.triangles[kept] = self.triangles[t];
                self.sources[kept] = self.sources[t];
                kept += 1;
            }
        }
        let removed = self.triangles.len() - kept;
        self.triangles.truncate(kept);
        self.sources.truncate(kept);
        removed
    }

    /// Replaces vertices and drops the triangles that collapse.
    fn renumber(&mut self, vertex: impl Fn(u32) -> u32) {
        for v in self.triangles.as_flattened_mut() {
            *v = vertex(*v);
        }
        self.report.removed_triangles += self.retain(|_, [a, b, c]| a != b && b != c && c != a);
    }

    fn weld_copies(&mut self) {
        let mut first: FxHashMap<[u32; 3], u32> = FxHashMap::default();
        first.reserve(self.vertices.len());
        let mut target: Vec<u32> = Vec::with_capacity(self.vertices.len());
        for (i, v) in self.vertices.iter().enumerate() {
            // Adding zero turns -0 into 0.
            let key = v.to_array().map(|c| (c + 0.0).to_bits());
            target.push(*first.entry(key).or_insert(i as u32));
        }
        self.report.welded_vertices += target.iter().enumerate().filter(|&(i, &v)| i as u32 != v).count();
        self.renumber(|v| target[v as usize]);
    }

    /// Of triangles with the same corners keeps one, or none if as many face one way as the other: those are walls inside
    /// a solid. But where a whole region would vanish, as every triangle was exported from both sides, keeps one side.
    fn remove_duplicates(&mut self) {
        // The corners in order, whether that turned the triangle over, and its index.
        let mut keys: Vec<([u32; 3], bool, u32)> = self
            .triangles
            .iter()
            .enumerate()
            .map(|(i, &[a, b, c])| {
                let mut key = [a, b, c];
                key.sort_unstable();
                (key, ![[a, b, c], [b, c, a], [c, a, b]].contains(&key), i as u32)
            })
            .collect();
        keys.sort_unstable();
        if keys.windows(2).all(|w| w[0].0 != w[1].0) {
            return;
        }
        let mut keep = vec![true; self.triangles.len()];
        let mut walls = Vec::new();
        for group in keys.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1) {
            let turned = group.iter().filter(|k| k.1).count();
            let majority = turned * 2 > group.len();
            let kept = group.iter().filter(|k| k.1 == majority).map(|k| k.2).min();
            for k in group {
                keep[k.2 as usize] = false;
            }
            match kept {
                Some(kept) if turned * 2 != group.len() => keep[kept as usize] = true,
                Some(kept) => walls.push(kept),
                None => {}
            }
        }
        let mut region: Vec<u32> = (0..self.vertices.len() as u32).collect();
        for &[a, b, c] in &self.triangles {
            join(&mut region, a, b);
            join(&mut region, a, c);
        }
        let mut survives = vec![false; self.vertices.len()];
        for (t, _) in keep.iter().enumerate().filter(|k| *k.1) {
            survives[find(&mut region, self.triangles[t][0]) as usize] = true;
        }
        for wall in walls {
            if !survives[find(&mut region, self.triangles[wall as usize][0]) as usize] {
                keep[wall as usize] = true;
            }
        }
        self.report.removed_triangles += self.retain(|t, _| keep[t]);
    }

    /// The half-edges (`triangle * 3 + edge`) that no triangle joins, whatever its winding.
    fn border_edges(&self) -> Vec<u32> {
        let mut halves: Vec<([u32; 2], u32)> = (0..self.triangles.len() as u32 * 3)
            .map(|half| (sorted(edge_of(&self.triangles, half)), half))
            .collect();
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut halves[..]);
        let mut border: Vec<u32> =
            halves.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() == 1).map(|g| g[0].1).collect();
        border.sort_unstable();
        border
    }

    fn close_cracks(&mut self, tolerance: f64) {
        let border = self.border_edges();
        if border.is_empty() || tolerance <= 0.0 {
            return;
        }
        self.weld_border(&border, tolerance);
        // Each round splits at most one edge of a triangle.
        for _ in 0..4 {
            if self.split_border(tolerance) == 0 {
                break;
            }
        }
        self.remove_duplicates();
    }

    fn weld_border(&mut self, border: &[u32], tolerance: f64) {
        // Never as far as to fold a triangle.
        let mut reach: FxHashMap<u32, f64> = FxHashMap::default();
        for &half in border {
            for v in edge_of(&self.triangles, half) {
                reach.insert(v, tolerance);
            }
        }
        for half in 0..self.triangles.len() as u32 * 3 {
            let [a, b] = edge_of(&self.triangles, half);
            if reach.contains_key(&a) || reach.contains_key(&b) {
                let limit = 0.25 * self.position(a).distance(self.position(b));
                for v in [a, b] {
                    if let Some(reach) = reach.get_mut(&v) {
                        *reach = reach.min(limit);
                    }
                }
            }
        }
        let mut ids: Vec<u32> = reach.keys().copied().collect();
        ids.sort_unstable();
        let tree: KdTree<f32, 3> = KdTree::new(ids.iter().map(|&v| self.vertices[v as usize].to_array()));
        let mut target: FxHashMap<u32, u32> = FxHashMap::default();
        for &v in &ids {
            if target.contains_key(&v) {
                continue;
            }
            let mut near = Vec::new();
            tree.within(self.vertices[v as usize].to_array(), reach[&v], |i, _| near.push(ids[i]));
            near.sort_unstable();
            for other in near {
                let distance = self.position(v).distance(self.position(other));
                if other > v && distance <= reach[&other] && !target.contains_key(&other) {
                    target.insert(other, v);
                    // Later vertices must not move this one away from those that joined it.
                    target.insert(v, v);
                }
            }
        }
        self.report.welded_vertices += target.iter().filter(|(a, b)| a != b).count();
        self.renumber(|v| target.get(&v).copied().unwrap_or(v));
    }

    /// Splits border edges where border vertices lie on them.
    fn split_border(&mut self, tolerance: f64) -> usize {
        let border = self.border_edges();
        if border.is_empty() {
            return 0;
        }
        let mut ids: Vec<u32> = border.iter().flat_map(|&half| edge_of(&self.triangles, half)).collect();
        ids.sort_unstable();
        ids.dedup();
        // The edges as flat triangles, to find those near each vertex.
        let flat: Vec<[u32; 3]> = border
            .iter()
            .map(|&half| {
                let [a, b] = edge_of(&self.triangles, half);
                [a, b, b]
            })
            .collect();
        let edges = rslicer_geometry::Mesh { vertices: &self.vertices, triangles: &flat };
        let tree = TriangleTree::new(edges);
        let mut on_edge: Vec<(usize, f64, u32)> = Vec::new();
        for &v in &ids {
            let p = self.position(v);
            let around =
                rslicer_geometry::Aabb { min: (p - tolerance).as_vec3(), max: (p + tolerance).as_vec3() };
            let _ = tree.visit_in_box(edges, &around, |i| {
                let [a, b] = [flat[i][0], flat[i][1]];
                let (start, along) = (self.position(a), self.position(b) - self.position(a));
                let length = along.length();
                let at = (p - start).dot(along) / length;
                let away = (p - start - along * (at / length)).length();
                if a != v && b != v && away <= tolerance && at > tolerance && at < length - tolerance {
                    on_edge.push((i, at, v));
                }
                std::ops::ControlFlow::Continue(())
            });
        }
        on_edge.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)).then(x.2.cmp(&y.2)));
        let mut done = 0;
        let mut last = NONE;
        for run in on_edge.chunk_by(|x, y| x.0 == y.0) {
            let half = border[run[0].0];
            let (t, e) = (half / 3, half as usize % 3);
            let corners = self.triangles[t as usize];
            if t == last || run.iter().any(|x| x.2 == corners[(e + 2) % 3]) {
                continue;
            }
            last = t;
            done += 1;
            let apex = corners[(e + 2) % 3];
            let mut from = corners[e];
            for (k, &(_, _, v)) in run.iter().enumerate() {
                if k == 0 {
                    self.triangles[t as usize] = [from, v, apex];
                } else {
                    self.triangles.push([from, v, apex]);
                    self.sources.push(self.sources[t as usize]);
                }
                from = v;
            }
            self.triangles.push([from, corners[(e + 1) % 3], apex]);
            self.sources.push(self.sources[t as usize]);
        }
        self.report.split_edges += done;
        done
    }

    /// Winds triangles that share an edge alike, following the larger area of each connected region.
    fn unify_winding(&mut self) {
        let mut halves: Vec<([u32; 2], u32)> = (0..self.triangles.len() as u32 * 3)
            .map(|half| (sorted(edge_of(&self.triangles, half)), half))
            .collect();
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut halves[..]);
        let mut across = vec![NONE; self.triangles.len() * 3];
        // Where more triangles meet, their neighbours decide which belong together.
        for pair in halves.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() == 2) {
            across[pair[0].1 as usize] = pair[1].1;
            across[pair[1].1 as usize] = pair[0].1;
        }
        drop(halves);
        // 0 for unseen, 1 for as is, -1 for turned over.
        let mut side = vec![0i8; self.triangles.len()];
        let (mut region, mut stack) = (Vec::new(), Vec::new());
        for seed in 0..self.triangles.len() {
            if side[seed] != 0 {
                continue;
            }
            side[seed] = 1;
            region.clear();
            stack.push(seed as u32);
            while let Some(t) = stack.pop() {
                region.push(t);
                for half in t * 3..t * 3 + 3 {
                    let other = across[half as usize];
                    if other == NONE || side[other as usize / 3] != 0 {
                        continue;
                    }
                    let alike = edge_of(&self.triangles, half) != edge_of(&self.triangles, other);
                    side[other as usize / 3] = if alike { side[t as usize] } else { -side[t as usize] };
                    stack.push(other / 3);
                }
            }
            let vote: f64 =
                region.iter().map(|&t| side[t as usize] as f64 * self.area_vector(t as usize).length()).sum();
            let turned = if vote >= 0.0 { -1 } else { 1 };
            for &t in &region {
                if side[t as usize] == turned {
                    self.triangles[t as usize].swap(1, 2);
                    self.report.flipped_triangles += 1;
                }
            }
        }
    }

    /// Gives each fan of triangles its own copy of the vertex it surrounds, so that no edge has more than two triangles
    /// and what merely touches comes apart.
    fn separate(&mut self) {
        let across = self.pair_edges();
        let corners = self.triangles.len() as u32 * 3;
        let mut fan: Vec<u32> = (0..corners).collect();
        for (half, &other) in across.iter().enumerate().filter(|a| *a.1 != NONE) {
            let next = |half: u32| if half % 3 == 2 { half - 2 } else { half + 1 };
            join(&mut fan, half as u32, next(other));
        }
        let mut taken = vec![false; self.vertices.len()];
        let mut vertex = vec![NONE; corners as usize];
        for corner in 0..corners {
            let first = find(&mut fan, corner) as usize;
            let v = &mut self.triangles.as_flattened_mut()[corner as usize];
            if vertex[first] == NONE {
                vertex[first] = if std::mem::replace(&mut taken[*v as usize], true) {
                    self.vertices.push(self.vertices[*v as usize]);
                    self.vertices.len() as u32 - 1
                } else {
                    *v
                };
            }
            *v = vertex[first];
        }
    }

    /// The half-edge on the other side of each, or [`NONE`]. At edges with many triangles, pairs those with solid between
    /// them.
    fn pair_edges(&self) -> Vec<u32> {
        let mut halves: Vec<([u32; 2], u32)> = (0..self.triangles.len() as u32 * 3)
            .map(|half| (sorted(edge_of(&self.triangles, half)), half))
            .collect();
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut halves[..]);
        let mut across = vec![NONE; halves.len()];
        let mut around: Vec<(f64, bool, u32)> = Vec::new();
        for group in halves.chunk_by(|a, b| a.0 == b.0) {
            let [a, b] = group[0].0;
            let forward = |half: u32| edge_of(&self.triangles, half)[0] == a;
            if let [(_, x), (_, y)] = *group {
                if forward(x) != forward(y) {
                    across[x as usize] = y;
                    across[y as usize] = x;
                }
                continue;
            }
            if group.len() < 2 {
                continue;
            }
            let axis = (self.position(b) - self.position(a)).normalize_or(DVec3::X);
            let x = axis.any_orthonormal_vector();
            let y = axis.cross(x);
            around.clear();
            around.extend(group.iter().map(|&(_, half)| {
                let apex = self.triangles[half as usize / 3][(half as usize % 3 + 2) % 3];
                let out = self.position(apex) - self.position(a);
                (out.dot(y).atan2(out.dot(x)), !forward(half), half)
            }));
            around.sort_unstable_by(|p, q| p.0.total_cmp(&q.0).then(p.1.cmp(&q.1)).then(p.2.cmp(&q.2)));
            // Turning around the edge, a backward triangle enters solid and a forward one leaves it. Where solids touch, the
            // one is left before the other is entered.
            let mut entered: Vec<u32> = Vec::new();
            for &(_, enters, half) in around.iter().chain(&around) {
                if across[half as usize] != NONE {
                    continue;
                }
                if enters {
                    if !entered.contains(&half) {
                        entered.push(half);
                    }
                } else if let Some(other) = entered.pop() {
                    across[half as usize] = other;
                    across[other as usize] = half;
                }
            }
        }
        across
    }

    /// Closes the loops of edges without a neighbour. Needs [`Work::separate`] first, after which no two loops touch.
    fn fill_holes(&mut self, tolerance: f64) {
        let across = self.pair_edges();
        // The triangles that fill a hole run along its edges the other way.
        let mut next: FxHashMap<u32, u32> = FxHashMap::default();
        let mut starts = Vec::new();
        for half in (0..across.len() as u32).filter(|&h| across[h as usize] == NONE) {
            let [a, b] = edge_of(&self.triangles, half);
            next.insert(b, a);
            starts.push(b);
        }
        let mut holes: Vec<Hole> = Vec::new();
        for start in starts {
            let mut rim = Vec::new();
            let mut at = start;
            while let Some(to) = next.remove(&at) {
                rim.push(at);
                at = to;
            }
            if rim.len() >= 3 {
                holes.push(Hole::new(self, rim));
            }
        }
        self.report.filled_holes += holes.len();
        holes.sort_by(|a, b| b.area.length_squared().total_cmp(&a.area.length_squared()));
        // Flat holes inside others in the same plane leave rings to fill, as at the end of a pipe.
        let mut done = vec![false; holes.len()];
        for i in 0..holes.len() {
            if std::mem::replace(&mut done[i], true) {
                continue;
            }
            let mut group = vec![i];
            if let Some(plane) = holes[i].plane(self, tolerance) {
                let flat = |j: usize| {
                    holes[j].rim.iter().all(|&v| plane.height(self.position(v)).abs() <= tolerance)
                        && holes[i].bounds_contain(&holes[j], tolerance)
                };
                let inside: Vec<usize> = (i + 1..holes.len()).filter(|&j| !done[j] && flat(j)).collect();
                // Unless some hole faces the other way, each is a hole of its own.
                if inside.iter().any(|&j| holes[j].area.dot(plane.normal) < 0.0) {
                    group.extend(inside);
                }
            }
            let rims: Vec<&[u32]> = group.iter().map(|&j| &holes[j].rim[..]).collect();
            if group.len() > 1
                && let Some(triangles) = self.span(&rims, holes[i].area, holes[i].centre)
            {
                for j in group {
                    done[j] = true;
                }
                self.add_filling(triangles);
                continue;
            }
            match self.span(&rims[..1], holes[i].area, holes[i].centre) {
                Some(triangles) => self.add_filling(triangles),
                None => {
                    // Too crooked to lay flat.
                    let centre = self.vertices.len() as u32;
                    self.vertices.push(holes[i].centre.as_vec3());
                    let rim = &holes[i].rim;
                    let fan = (0..rim.len()).map(|k| [rim[k], rim[(k + 1) % rim.len()], centre]).collect();
                    self.add_filling(fan);
                }
            }
        }
    }

    fn add_filling(&mut self, triangles: Vec<[u32; 3]>) {
        self.triangles.extend(triangles);
        self.sources.resize(self.triangles.len(), NONE);
    }

    /// Triangles between rims, seen along `normal`, if they do not overlap from there.
    fn span(&self, rims: &[&[u32]], normal: DVec3, centre: DVec3) -> Option<Vec<[u32; 3]>> {
        if let [[a, b, c]] = *rims {
            return Some(vec![[*a, *b, *c]]);
        }
        let (x, y) = Plane::through(centre, normal.try_normalize()?).axes();
        let place = |v: u32| {
            let p = self.position(v) - centre;
            Point::from_mm(DVec2::new(p.dot(x), p.dot(y)))
        };
        let area = |points: &[u32]| {
            (1..points.len().saturating_sub(1))
                .map(|k| {
                    let [a, b, c] = [points[0], points[k], points[k + 1]].map(|v| place(v).as_f64());
                    (b - a).perp_dot(c - a)
                })
                .sum::<f64>()
        };
        let loops: Vec<Vec<u32>> = rims.iter().map(|r| r.to_vec()).collect();
        let triangles = triangulate_loops(&loops, place);
        let wanted: f64 = rims.iter().map(|r| area(r)).sum();
        let covered: f64 = triangles.iter().map(|t| area(t).abs()).sum();
        let whole = rims.len() > 1 || triangles.len() == rims[0].len() - 2;
        (whole && (covered - wanted).abs() <= 1e-6 * wanted.abs()).then_some(triangles)
    }

    /// Drops shells that make no difference, and turns those that are inside out.
    ///
    /// Slicing takes everything with a winding number other than 0 for solid. So a shell only matters if there is nothing
    /// on one of its sides.
    fn settle_shells(&mut self, tolerance: f64, monitor: Monitor) -> Result<(), MeshError> {
        let topology = Topology::of(self.vertices.len(), &self.triangles);
        let (shell_of, count) = topology.bodies();
        drop(topology);
        let mut members: Vec<Vec<u32>> = vec![Vec::new(); count];
        for (t, &shell) in shell_of.iter().enumerate() {
            members[shell as usize].push(t as u32);
        }
        let mut volume = vec![0.0; count];
        let mut drop = vec![false; count];
        let mut turn = vec![false; count];
        for (shell, triangles) in members.iter().enumerate() {
            let origin = self.position(self.triangles[triangles[0] as usize][0]);
            let mut area = 0.0;
            for &t in triangles {
                let normal = self.area_vector(t as usize);
                area += 0.5 * normal.length();
                volume[shell] += normal.dot(self.position(self.triangles[t as usize][0]) - origin) / 6.0;
            }
            drop[shell] = triangles.len() < 4 || volume[shell].abs() <= 0.1 * tolerance * area;
        }
        let mut order: Vec<usize> = (0..count).filter(|&s| !drop[s]).collect();
        order.sort_by(|&a, &b| volume[b].abs().total_cmp(&volume[a].abs()).then(a.cmp(&b)));
        let mut bigger: Vec<Shell> = Vec::new();
        for (rank, &s) in order.iter().enumerate() {
            monitor.check()?;
            let shell = Shell::new(self, &members[s]);
            let mut depth = Some(0);
            for other in &mut bigger {
                match other.surrounds(&shell, tolerance) {
                    Some(true) => depth = depth.map(|d| d + other.sign),
                    Some(false) => {}
                    None => depth = None,
                }
            }
            let outward = volume[s] > 0.0;
            let sign = match depth {
                // On its own, or crossing another shell.
                None | Some(0) => {
                    turn[s] = !outward;
                    1
                }
                Some(1) if !outward => -1,
                Some(_) => {
                    drop[s] = true;
                    continue;
                }
            };
            if rank + 1 < order.len() {
                bigger.push(Shell { sign, outward, ..shell });
            }
        }
        self.report.removed_shells += drop.iter().filter(|&&d| d).count();
        self.report.reversed_shells += turn.iter().filter(|&&t| t).count();
        for (t, &shell) in shell_of.iter().enumerate() {
            if turn[shell as usize] {
                self.triangles[t].swap(1, 2);
            }
        }
        self.retain(|t, _| !drop[shell_of[t] as usize]);
        Ok(())
    }

    fn drop_unused_vertices(&mut self) {
        let mut target = vec![NONE; self.vertices.len()];
        for &v in self.triangles.as_flattened() {
            target[v as usize] = 0;
        }
        let mut kept = 0;
        for (i, to) in target.iter_mut().enumerate().filter(|t| *t.1 != NONE) {
            self.vertices[kept as usize] = self.vertices[i];
            *to = kept;
            kept += 1;
        }
        self.vertices.truncate(kept as usize);
        for v in self.triangles.as_flattened_mut() {
            *v = target[*v as usize];
        }
    }
}

struct Hole {
    /// In the direction of the triangles that will fill it.
    rim: Vec<u32>,
    centre: DVec3,
    /// Twice the area, along the normal.
    area: DVec3,
    min: DVec3,
    max: DVec3,
}

impl Hole {
    fn new(work: &Work, rim: Vec<u32>) -> Self {
        let points = || rim.iter().map(|&v| work.position(v));
        let centre = points().sum::<DVec3>() / rim.len() as f64;
        let area = (0..rim.len())
            .map(|i| (work.position(rim[i]) - centre).cross(work.position(rim[(i + 1) % rim.len()]) - centre))
            .sum();
        let min = points().fold(DVec3::INFINITY, DVec3::min);
        let max = points().fold(DVec3::NEG_INFINITY, DVec3::max);
        Self { rim, centre, area, min, max }
    }

    fn plane(&self, work: &Work, tolerance: f64) -> Option<Plane> {
        let plane = Plane::through(self.centre, self.area.try_normalize()?);
        self.rim.iter().all(|&v| plane.height(work.position(v)).abs() <= tolerance).then_some(plane)
    }

    fn bounds_contain(&self, other: &Self, tolerance: f64) -> bool {
        (self.min - tolerance).cmple(other.min).all() && (self.max + tolerance).cmpge(other.max).all()
    }
}

struct Shell {
    mesh: Mesh,
    /// Built when first needed.
    tree: Option<TriangleTree>,
    /// How much its inside adds to the winding number.
    sign: i32,
    /// Whether its triangles face away from its inside, as given.
    outward: bool,
}

impl Shell {
    fn new(work: &Work, members: &[u32]) -> Self {
        let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
        let mut vertices = Vec::new();
        let triangles = members
            .iter()
            .map(|&t| {
                work.triangles[t as usize].map(|v| {
                    *ids.entry(v).or_insert_with(|| {
                        vertices.push(work.vertices[v as usize]);
                        vertices.len() as u32 - 1
                    })
                })
            })
            .collect();
        Self { mesh: Mesh::from_valid(vertices, triangles), tree: None, sign: 0, outward: true }
    }

    /// Whether another shell is inside this one, or `None` if they cross.
    fn surrounds(&mut self, other: &Self, tolerance: f64) -> Option<bool> {
        let (own, theirs) = (self.mesh.bounds(), other.mesh.bounds());
        if !own.intersects(&theirs) {
            return Some(false);
        }
        let mesh = self.mesh.view();
        let tree = self.tree.get_or_insert_with(|| TriangleTree::new(mesh));
        // In no direction that a model would have edges in.
        let direction = DVec3::new(0.348_1, 0.577_9, 0.738_3);
        let count = other.mesh.triangles().len();
        let samples = count.min(16);
        let (mut inside, mut outside) = (false, false);
        for i in 0..samples {
            let [a, b, c] = other.mesh.corners(i * count / samples).map(Vec3::as_dvec3);
            let p = (a + b + c) / 3.0;
            // Where the shells touch, a point says nothing.
            if tree.nearest_within(mesh, p, tolerance).is_some() {
                continue;
            }
            let is_inside = tree.cast_ray(mesh, p, direction).is_some_and(|hit| {
                (self.mesh.area_vector(hit.triangle).dot(direction) > 0.0) == self.outward
            });
            if is_inside {
                inside = true;
            } else {
                outside = true;
            }
        }
        match (inside, outside) {
            (true, true) => None,
            (inside, _) => Some(inside),
        }
    }
}
