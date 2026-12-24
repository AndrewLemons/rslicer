use std::collections::HashMap;
use std::sync::OnceLock;

use rayon::prelude::*;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, SegmentTree, glam::DVec2, minimum_spanning_tree,
    mm_to_units_f64, units_to_mm,
};
use rslicer_print::SliceError;

use super::avoidance::{Avoidance, Field, radius_step};
use super::node::{Forest, NodeId, NodeKind};
use super::plan::TreeLayer;
use super::tips::with_length;
use super::{RESOLUTION, Tree};

/// Branches of strong and hybrid trees go straight down this close to the bed, in mm.
const STRAIGHT: f64 = 5.0;

/// What a node becomes on the next layer.
enum Next {
    /// Went into another node before.
    Nothing,
    /// Ends on the object.
    End,
    /// Ends in the object, where it must not.
    Lost,
    Circle {
        position: Point,
        to_bed: bool,
        radius: Option<f64>,
    },
    Columns(Vec<MultiPolygon>),
}

/// What is known about the layer that nodes leave and the one they go to.
struct Drop<'a> {
    tree: &'a Tree<'a>,
    avoidance: &'a Avoidance,
    here: Field,
    /// The object with its gap, on both layers.
    collision_here: &'a Field,
    collision_next: &'a Field,
    layer: TreeLayer,
    next: TreeLayer,
    /// How far branches can move on a layer of usual height.
    usual_move: f64,
}

impl Tree<'_> {
    /// Moves all nodes down to the bed or the object, layer by layer, and adds a node on every layer they pass.
    // Orca: TreeSupport.cpp::TreeSupport::drop_nodes
    pub fn drop(
        &self,
        layers: &[TreeLayer],
        nodes: &mut [Vec<NodeId>],
        forest: &mut Forest,
    ) -> Result<(), SliceError> {
        let avoidance = &self.avoidance(self.reachable(layers, nodes, forest))?;
        let parts: OnceLock<Vec<MultiPolygon>> = OnceLock::new();
        let walls = f64::from(self.object.config.support.tree_support_wall_count.max(1));
        for i in (1..layers.len()).rev() {
            self.job.check()?;
            if nodes[i].is_empty() {
                continue;
            }
            let (layer, next) = (layers[i], layers[i - 1]);
            let drop = Drop {
                tree: self,
                avoidance,
                here: Field::from(self.outlines[layer.object].clone()),
                collision_here: &avoidance.get(0.0, layer.object).collision,
                collision_next: &avoidance.get(0.0, next.object).collision,
                layer,
                next,
                usual_move: self.lean * self.object.slicing.layer_height * walls,
            };
            let mut lost = Vec::new();
            let mut groups: Vec<Vec<NodeId>> = vec![Vec::new()];
            for &id in &nodes[i] {
                if forest[id].to_bed {
                    groups[0].push(id);
                } else if self.on_bed_only {
                    lost.push(id);
                } else {
                    // Branches that end on different parts of the object should not meet.
                    let parts = &parts.get_or_init(|| self.below())[layer.object];
                    let part = 1 + nearest_part(parts, forest[id].position);
                    groups.resize_with(groups.len().max(part + 1), Vec::new);
                    groups[part].push(id);
                }
            }
            let mut below = std::mem::take(&mut nodes[i - 1]);
            for (index, group) in groups.into_iter().enumerate().filter(|(_, g)| !g.is_empty()) {
                drop.group(group, index == 0, forest, &mut below, &mut lost);
            }
            nodes[i - 1] = below;
            for &leaf in lost.iter().rev() {
                forest.prune(leaf);
            }
        }
        for layer in nodes {
            layer.retain(|&n| !forest[n].is_pruned);
        }
        Ok(())
    }

    /// The radii that branches can have on every layer, given how far down they are.
    fn reachable(&self, layers: &[TreeLayer], nodes: &[Vec<NodeId>], forest: &Forest) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = layers.iter().map(|l| (0, l.object)).collect();
        let key = |depth: f64| (depth * 1e4).round() as i64;
        let mut depths: Vec<i64> = Vec::new();
        for i in (1..layers.len()).rev() {
            let next = layers[i - 1];
            let tips = nodes[i].iter().map(|&n| &forest[n]).filter(|n| n.kind == NodeKind::Circle);
            let step = |depth: f64| radius_step(self.radius_at(depth + next.height));
            for depth in depths.iter().map(|&d| d as f64 * 1e-4).chain(tips.clone().map(|n| n.depth)) {
                out.push((step(depth - 1e-4), next.object));
                out.push((step(depth + 1e-4), next.object));
            }
            let height = key(layers[i].height);
            depths.iter_mut().for_each(|d| *d += height);
            depths.extend(tips.map(|n| key(n.depth + n.height)));
            depths.sort_unstable();
            depths.dedup();
        }
        out.par_sort_unstable();
        out.dedup();
        out
    }
}

/// The part that `p` is in, or else the one with the nearest corner.
fn nearest_part(parts: &MultiPolygon, p: Point) -> usize {
    if let Some(inside) = parts.iter().position(|part| part.bounds().contains(p) && part.contains(p)) {
        return inside;
    }
    let distance =
        |part: rslicer_geometry::ExPolygonRef| part.contour().iter().map(|&c| c.distance_sq(p)).min();
    (0..parts.len()).min_by_key(|&i| parts.get(i).and_then(distance)).unwrap_or(0)
}

impl Drop<'_> {
    fn reach(&self, id: NodeId, forest: &mut Forest) -> f64 {
        let node = &mut forest[id];
        if node.reach == 0.0 {
            if node.radius == 0.0 {
                node.radius = self.tree.radius_at(node.depth);
            }
            node.reach = (self.tree.lean * node.height).min(self.tree.params.line_width);
        }
        node.reach
    }

    /// Moves nodes that may merge with each other.
    fn group(
        &self,
        group: Vec<NodeId>,
        outside: bool,
        forest: &mut Forest,
        below: &mut Vec<NodeId>,
        lost: &mut Vec<NodeId>,
    ) {
        // Of several nodes at one place, one is enough.
        let mut at: HashMap<Point, usize> = HashMap::with_capacity(group.len());
        let mut nodes: Vec<NodeId> = Vec::with_capacity(group.len());
        for id in group {
            let slot = *at.entry(forest[id].position).or_insert(nodes.len());
            if slot == nodes.len() { nodes.push(id) } else { nodes[slot] = id }
        }
        let points: Vec<Point> = nodes.iter().map(|&n| forest[n].position).collect();
        let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); nodes.len()];
        for (a, b) in minimum_spanning_tree(&points) {
            neighbours[a as usize].push(b);
            neighbours[b as usize].push(a);
        }
        for &id in &nodes {
            self.reach(id, forest);
        }
        self.merge(&nodes, &neighbours, outside, forest, below);

        let next: Vec<Next> = (0..nodes.len())
            .into_par_iter()
            .map(|i| self.advance(i, &nodes, &neighbours, outside, forest))
            .collect();
        let heights = (self.next.print_z, self.next.height);
        let growth = self.tree.growth;
        for (&id, next) in nodes.iter().zip(next) {
            match next {
                Next::Nothing => {}
                Next::End => forest[id].is_done = true,
                Next::Lost => lost.push(id),
                Next::Circle { position, to_bed, radius } => {
                    let new = forest.extend(id, position, heights, to_bed, growth);
                    let parent_radius = forest[id].radius;
                    let node = &mut forest[new];
                    // Branches must not grow into the object.
                    node.radius = parent_radius.max(node.radius.min(radius.unwrap_or(f64::INFINITY)));
                    self.reach(new, forest);
                    below.push(new);
                }
                Next::Columns(areas) => {
                    for area in areas {
                        let center = area
                            .iter()
                            .next()
                            .map_or(points[0], |a| a.contour().centroid().unwrap_or(points[0]));
                        let new = forest.extend(id, center, heights, true, growth);
                        forest[new].overhang = area.into();
                        below.push(new);
                    }
                }
            }
        }
    }

    /// Merges nodes that are close enough to meet on the next layer.
    fn merge(
        &self,
        nodes: &[NodeId],
        neighbours: &[Vec<u32>],
        outside: bool,
        forest: &mut Forest,
        below: &mut Vec<NodeId>,
    ) {
        let take = |forest: &mut Forest, into: NodeId, other: NodeId| {
            let others = std::mem::take(&mut forest[other].merged);
            forest[into].merged.push(other);
            forest[into].merged.extend(&others);
            forest[other].merged = others;
            forest[other].is_done = true;
        };
        for (i, &id) in nodes.iter().enumerate() {
            if forest[id].is_done {
                continue;
            }
            let near = &neighbours[i];
            if forest[id].kind == NodeKind::Column {
                let column = SegmentTree::from(&*forest[id].overhang);
                for &n in near {
                    let other = nodes[n as usize];
                    let node = &forest[other];
                    if node.is_done || node.kind == NodeKind::Column {
                        continue;
                    }
                    let radius = mm_to_units_f64(node.radius) as i32;
                    let p = node.position;
                    let around = [(0, 0), (0, radius), (0, -radius), (radius, 0), (-radius, 0)];
                    if around.iter().all(|&(x, y)| column.contains(Point::new(p.x + x, p.y + y))) {
                        let (level, interface, depth) = (node.level, node.interface, node.depth);
                        let column = &mut forest[id];
                        column.level = column.level.max(level);
                        column.interface = column.interface.max(interface);
                        column.depth = column.depth.max(depth);
                        take(forest, id, other);
                    }
                }
                continue;
            }
            let position = forest[id].position;
            let reach = forest[id].reach;
            let is_near = |other: NodeId, forest: &Forest| {
                forest[other].position.distance(position) < mm_to_units_f64(reach)
            };
            if let [only] = near[..] {
                let other = nodes[only as usize];
                if neighbours[only as usize].len() > 1
                    || forest[other].kind == NodeKind::Column
                    || !is_near(other, forest)
                {
                    continue;
                }
                // The last two meet halfway.
                let mut middle = position.midpoint(forest[other].position);
                let radius = self.tree.radius_at(forest[id].depth + self.next.height);
                if outside {
                    let avoidance = &self.avoidance.get(radius, self.next.object).avoidance;
                    let reach = self.usual_move + RESOLUTION + EPSILON_MM;
                    middle =
                        Tree::move_out(avoidance, middle, RESOLUTION + EPSILON_MM, reach).unwrap_or(middle);
                }
                let (a, b) = (&forest[id], &forest[other]);
                let first = match (a.parent, b.parent) {
                    (Some(_), Some(_)) => a.depth >= b.depth,
                    (parent, _) => parent.is_some(),
                };
                let (keep, gone) = if first { (id, other) } else { (other, id) };
                forest[keep].merged.insert(0, gone);
                let to_bed = !self.collision_next.contains(middle);
                let new = forest.extend(
                    keep,
                    middle,
                    (self.next.print_z, self.next.height),
                    to_bed,
                    self.tree.growth,
                );
                self.reach(new, forest);
                below.push(new);
                forest[id].is_done = true;
                forest[other].is_done = true;
            } else {
                for &n in near {
                    let other = nodes[n as usize];
                    // Large branches take in small ones, or those would have to move a lot.
                    if is_near(other, forest)
                        && forest[other].kind == NodeKind::Circle
                        && forest[id].depth >= forest[other].depth
                    {
                        take(forest, id, other);
                    }
                }
            }
        }
    }

    fn advance(
        &self,
        i: usize,
        nodes: &[NodeId],
        neighbours: &[Vec<u32>],
        outside: bool,
        forest: &Forest,
    ) -> Next {
        let tree = self.tree;
        let node = &forest[nodes[i]];
        if node.is_done {
            return Next::Nothing;
        }
        if node.kind == NodeKind::Column {
            let rest = node.overhang.difference(&self.collision_next.area);
            return Next::Columns(rest.iter().map(|part| part.merged()).collect());
        }
        let position = node.position;
        if !outside && self.collision_here.contains(position) {
            let depth = self
                .collision_here
                .nearest(position)
                .map_or(f64::INFINITY, |p| units_to_mm(p.distance(position)));
            if depth >= node.radius {
                return if tree.on_bed_only { Next::Lost } else { Next::End };
            }
            if node.parent.is_some_and(|p| self.here.crosses(position, forest[p].position)) {
                return Next::End;
            }
        }

        let reach = node.reach;
        let straight = if tree.slim { 0.0 } else { STRAIGHT };
        let near = &neighbours[i];
        let distance = |n: u32| units_to_mm(forest[nodes[n as usize]].position.distance(position));
        let mut together = DVec2::ZERO;
        if node.print_z > straight && (near.len() > 1 || near.len() == 1 && distance(near[0]) >= reach) {
            for &n in near {
                let other = &forest[nodes[n as usize]];
                if other.is_done {
                    continue;
                }
                // They have to meet before they are at the bed.
                let foot = |n: &super::node::Node| tree.radius_at(n.depth + n.print_z);
                let farthest = tree.lean * (node.print_z - straight) + foot(node).max(foot(other));
                let length = distance(n);
                if length > farthest || self.here.crosses(position, other.position) {
                    continue;
                }
                let way = (other.position - position).as_f64();
                together += if tree.strong { way } else { way / (length * length) };
            }
        }

        let radius = tree.radius_at(node.depth + self.next.height);
        let obstacles = self.avoidance.get(radius, self.next.object);
        let mut away = obstacles.avoidance.nearest(position).map_or(DVec2::ZERO, |p| (p - position).as_f64());
        let farthest = self.usual_move * self.layer.object as f64;
        let is_blocked = !obstacles.avoidance.contains(position)
            || units_to_mm(away.length()) > farthest
            || self.here.crosses(position, position + rslicer_geometry::Vector::from_f64(away));
        if is_blocked {
            // It cannot get to the bed, or need not go anywhere for that. Then at least avoid the next layer.
            let step = self.usual_move + RESOLUTION + EPSILON_MM;
            let out = Tree::move_out(&obstacles.collision, position, step, step);
            away = out.map_or(DVec2::ZERO, |p| (p - position).as_f64());
        }
        let movement = if node.under_tip && node.depth < 3.0 {
            with_length(node.direction.as_f64(), reach)
        } else if away != DVec2::ZERO {
            with_length(away, reach)
        } else {
            with_length(together, reach)
        };
        let target = position + movement;
        let room = self.collision_next.nearest(target).map(|p| units_to_mm(p.distance(position)));
        Next::Circle { position: target, to_bed: !self.collision_next.contains(target), radius: room }
    }
}
