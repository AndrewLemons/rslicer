use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rslicer_config::Step;
use rslicer_config::enums::SupportPattern;
use rslicer_geometry::{
    AreaIndex, AreaOps, EPSILON_MM, ExPolygon, ExPolygonRef, MultiPolygon, Point, Polygon, ROUND,
    glam::DVec2, mm_to_units_f64,
};
use rslicer_print::SliceError;

use super::node::{Forest, Node, NodeId, NodeKind};
use super::plan::TreeLayer;
use super::tips::Shape;
use super::{Tree, tips_of};
use crate::clearance::Clearance;
use crate::overhang::Overhangs;
use crate::raft;
use crate::stack::{Kind, Slab, Stack};
use crate::util::{add, cut};

/// Details of branches smaller than this, in mm, do not matter.
const FINE: f64 = 0.004;
/// Limits for the radius of the foot of a branch, in mm.
const MIN_FOOT: f64 = 2.0;
const MAX_FOOT: f64 = 12.0;
/// Holes smaller than this along X and Y, in mm, are closed.
const SMALL_HOLE: f64 = 2.0;

/// The areas of one layer.
#[derive(Debug, Default)]
struct LayerAreas {
    base: MultiPolygon,
    interface: MultiPolygon,
    /// Interface of the base's filament.
    base_interface: MultiPolygon,
    deck: MultiPolygon,
    floor: MultiPolygon,
    /// Parts of the base that come from columns.
    columns: MultiPolygon,
    /// Branches that move a lot from one layer to the next.
    leaning: MultiPolygon,
}

impl Tree<'_> {
    /// Draws all nodes, and sorts the areas into base and interfaces.
    // Orca: TreeSupport.cpp::TreeSupport::draw_circles
    pub fn areas(
        &self,
        layers: &[TreeLayer],
        nodes: &[Vec<NodeId>],
        forest: &Forest,
        overhangs: &[Overhangs],
        shape: Shape,
    ) -> Result<Stack, SliceError> {
        let tips = tips_of(overhangs);
        let clearance = Clearance::new(self.object, self.input, &tips, 0.0).below_only();
        let corners = &shape.corners();
        let tops = self.job.par_layers(Step::Support, self.object.plan.len(), |id| {
            Ok(if self.on_bed_only { MultiPolygon::new() } else { self.top_of(id.index()) })
        })?;
        let mut drawn = self
            .job
            .par_layers(Step::Support, layers.len(), |id| {
                let i = id.index();
                if nodes[i].is_empty() || layers[i].height < EPSILON_MM {
                    return Ok(LayerAreas::default());
                }
                let mut areas = self.draw(&layers[i], &nodes[i], forest, corners, shape);
                if !self.on_bed_only {
                    self.make_floor(layers, i, tops.as_slice(), &mut areas);
                }
                if i == 0 && self.hybrid && self.object.slicing.raft.is_none() {
                    let expansion = mm_to_units_f64(self.object.config.support.raft_first_layer_expansion);
                    let index = AreaIndex::new(&areas.columns);
                    let (columns, rest): (Vec<ExPolygonRef>, Vec<ExPolygonRef>) =
                        areas.base.iter().partition(|a| meets(a, &index));
                    let mut columns = columns.merged();
                    raft::widen(&mut columns, expansion, self.input.island(0), self.params);
                    areas.base = columns.union(&rest);
                    self.keep_on_bed(&mut areas.base);
                }
                let mut slab = [Slab { area: areas.base, ..layers[i].slab(Kind::Base) }];
                clearance.trim(&mut slab);
                let [slab] = slab;
                areas.base = slab.area;
                for area in [
                    &mut areas.base,
                    &mut areas.interface,
                    &mut areas.base_interface,
                    &mut areas.deck,
                    &mut areas.floor,
                ] {
                    close_small_holes(area);
                }
                Ok(areas)
            })?
            .into_vec();

        let pattern = self.object.config.support.support_base_pattern;
        let fill_all = !matches!(pattern, SupportPattern::Default | SupportPattern::Hollow);
        let fill_columns = self.hybrid && pattern == SupportPattern::Default;
        if !fill_all && !fill_columns {
            self.support_holes(&mut drawn);
        }

        let mut stack = Stack::default();
        let base_deck = self.params.top.below_contact().0 > self.params.top.below_contact().1;
        let base_floor = |i: usize| self.is_base_floor(layers, i, tops.as_slice(), &drawn[i].floor);
        for (i, areas) in drawn.iter().enumerate() {
            let (columns, leaning) = (AreaIndex::new(&areas.columns), AreaIndex::new(&areas.leaning));
            let push = |list: &mut Vec<Slab>, kind: Kind, area: &MultiPolygon| {
                if !area.is_empty() {
                    list.push(Slab { area: area.clone(), ..layers[i].slab(kind) });
                }
            };
            let kind_of = |area: &ExPolygonRef| {
                if fill_all || fill_columns && meets(area, &columns) {
                    Kind::Base
                } else if meets(area, &leaning) {
                    Kind::LeaningBranch
                } else {
                    Kind::Branch
                }
            };
            for kind in [Kind::Base, Kind::Branch, Kind::LeaningBranch] {
                let area: MultiPolygon = areas.base.iter().filter(|a| kind_of(a) == kind).collect();
                push(&mut stack.base, kind, &area);
            }
            push(&mut stack.interfaces, Kind::TopInterface, &areas.interface);
            push(&mut stack.base_interfaces, Kind::BaseInterface, &areas.base_interface);
            if base_deck {
                push(&mut stack.base_interfaces, Kind::BaseInterfaceDeck, &areas.deck);
            } else {
                push(&mut stack.interfaces, Kind::InterfaceDeck, &areas.deck);
            }
            if base_floor(i) {
                push(&mut stack.base_interfaces, Kind::BaseInterface, &areas.floor);
            } else {
                push(&mut stack.interfaces, Kind::BottomInterface, &areas.floor);
            }
        }
        Ok(stack)
    }

    fn keep_on_bed(&self, area: &mut MultiPolygon) {
        if let Some(bed) = self.input.bed
            && !area.is_empty()
        {
            *area = area.intersection(bed);
        }
    }

    /// The object with its gap at the height of a layer. Tips are held from closer.
    fn obstacle(&self, layer: usize, near: bool) -> MultiPolygon {
        let distance = if near {
            self.gap
        } else if layer == 0 {
            self.params.first_gap_xy
        } else {
            self.params.gap_xy
        };
        let mut area = self.outlines[layer].offset(mm_to_units_f64(distance));
        // Shallow slopes can come close to interfaces from above.
        let mut height = 0.0;
        for (above, outline) in self.object.plan.layers().iter().zip(&self.outlines).skip(layer + 1) {
            height += above.height;
            if self.gap <= 0.0 || height > self.gap + EPSILON_MM {
                break;
            }
            add(&mut area, outline.offset(mm_to_units_f64(self.gap)));
        }
        area
    }

    fn draw(
        &self,
        layer: &TreeLayer,
        nodes: &[NodeId],
        forest: &Forest,
        corners: &[DVec2],
        shape: Shape,
    ) -> LayerAreas {
        let obstacle = AreaIndex::new(self.obstacle(layer.object, false));
        let near_obstacle = std::cell::OnceCell::new();
        let top_layers = self.params.top.layers;
        let base_layers = self.params.top.base_layers.min(top_layers.saturating_sub(1)) as i32;
        let on_bed = layer.object == 0 && self.object.slicing.raft.is_none();
        let above_first = layer.object > 0;
        let far = mm_to_units_f64(self.params.line_width / 2.0);

        let mut base = Vec::new();
        let mut interface = Vec::new();
        let mut base_interface = Vec::new();
        let mut deck = Vec::new();
        let mut gap = Vec::new();
        let mut columns = Vec::new();
        let mut leaning = Vec::new();
        // Tips under the same overhang share it, so its area has to be made only once for each use.
        let mut grown: HashMap<*const MultiPolygon, Arc<MultiPolygon>> = HashMap::new();
        let mut grown_overhang = |overhang: &Arc<MultiPolygon>| {
            let key = Arc::as_ptr(overhang);
            if let Some(area) = grown.get(&key) {
                return area.clone();
            }
            let is_complex =
                overhang.iter().next().is_some_and(|a| a.contour().len() > 100 || a.holes().len() > 1);
            let area = if is_complex {
                overhang.clone()
            } else {
                Arc::new(overhang.offset(mm_to_units_f64(self.params.gap_xy)))
            };
            grown.insert(key, area.clone());
            area
        };
        let mut joined: HashSet<(*const MultiPolygon, u8)> = HashSet::new();
        for &id in nodes {
            let node = &forest[id];
            let list: u8 = match node.interface {
                _ if above_first && node.level < 0 => 0,
                1 if above_first && !node.under_tip => 1,
                n if n > 1 && above_first && !node.under_tip => 2 + u8::from(n <= base_layers),
                _ => 4,
            };
            let mut areas: Vec<Arc<MultiPolygon>> = Vec::new();
            let is_column = node.kind == NodeKind::Column;
            if is_column || node.level < 0 && !node.under_tip {
                let key = (Arc::as_ptr(&node.overhang), list);
                if joined.insert(key) {
                    areas.push(grown_overhang(&node.overhang).difference(obstacle.area()).into());
                }
                if is_column {
                    columns.extend(areas.iter().cloned());
                }
            } else {
                let obstacle = if node.under_tip && node.level <= 0 {
                    near_obstacle.get_or_init(|| AreaIndex::new(self.obstacle(layer.object, true)))
                } else {
                    &obstacle
                };
                let circle = self.circle(node, corners, shape, on_bed);
                areas.extend(largest_outside(circle, obstacle).map(Arc::new));
                // With the shape of the overhang added, the surface gets smoother than from circles alone. Support on
                // the bed only may lack the branches below.
                if top_layers > 0 && node.interface > 0 && !self.on_bed_only && !node.under_tip {
                    let key = (Arc::as_ptr(&node.overhang), list);
                    if joined.insert(key) {
                        areas.push(grown_overhang(&node.overhang));
                    }
                }
            }
            if node.movement.length() > far && node.child.is_some() | node.parent.is_some() {
                leaning.extend(areas.iter().cloned());
            }
            match list {
                0 => gap.append(&mut areas),
                1 => deck.append(&mut areas),
                2 => interface.append(&mut areas),
                3 => base_interface.append(&mut areas),
                _ => base.append(&mut areas),
            }
        }

        let join = |list: &[Arc<MultiPolygon>]| {
            if list.is_empty() {
                return MultiPolygon::new();
            }
            let mut joined =
                refs(list).closed(mm_to_units_f64(self.params.line_width)).difference(obstacle.area());
            self.keep_on_bed(&mut joined);
            joined
        };
        let interface = join(&interface);
        let mut base_interface = join(&base_interface);
        cut(&mut base_interface, &interface);
        let mut deck = join(&deck);
        if !deck.is_empty() {
            deck = deck.difference(&[&interface, &base_interface]);
        }
        let mut others = refs(&gap);
        others.extend([&interface, &base_interface, &deck]);
        let mut base = if base.is_empty() { MultiPolygon::new() } else { refs(&base).difference(&others) };
        self.keep_on_bed(&mut base);
        // Many circles on top of each other have edges far shorter than the nozzle can follow, which take long to offset.
        let detail = if matches!(shape, Shape::Square(_)) { self.params.line_width / 2.0 } else { FINE };
        base = base.simplify(mm_to_units_f64(detail));
        LayerAreas {
            base,
            interface,
            base_interface,
            deck,
            floor: MultiPolygon::new(),
            columns: refs(&columns).merged(),
            leaning: refs(&leaning).merged(),
        }
    }

    /// The outline of a branch, longer in the direction it moves in.
    fn circle(&self, node: &Node, corners: &[DVec2], shape: Shape, on_bed: bool) -> MultiPolygon {
        let radius = mm_to_units_f64(node.radius);
        let center = node.position.as_f64();
        let movement = node.movement.as_f64() / radius.max(1.0);
        let stretch = if matches!(shape, Shape::Circle) && movement.x.abs() > 1e-3 && movement.y.abs() > 1e-3
        {
            0.5 / (0.01 + movement.length())
        } else {
            0.0
        };
        let corner =
            |&c: &DVec2| Point::from_f64(center + radius * (c + movement * movement.dot(c) * stretch));
        let circle: Polygon = corners.iter().map(corner).collect::<Vec<_>>().into();
        if !on_bed {
            return circle.merged();
        }
        let support = &self.object.config.support;
        let foot = if support.tree_support_auto_brim {
            MIN_FOOT.max((node.radius + node.depth / node.radius * 0.5).min(MAX_FOOT) - node.radius)
        } else {
            support.tree_support_brim_width
        };
        circle.offset_with(mm_to_units_f64(foot), ROUND)
    }

    /// The part of the object's layer with nothing on it.
    fn top_of(&self, layer: usize) -> MultiPolygon {
        let islands = self.input.island(layer);
        if layer + 1 >= self.outlines.len() {
            return islands.clone();
        }
        let top = islands.difference(self.input.island(layer + 1));
        if top.is_empty() { top } else { top.opened(mm_to_units_f64(self.params.line_width) / 10.0) }
    }

    /// Object layers whose tops this layer lies on or near above, with the height of their bottom interface.
    fn grounds<'a>(
        &self,
        layer: &TreeLayer,
        tops: &'a [MultiPolygon],
    ) -> impl Iterator<Item = (f64, &'a MultiPolygon)> {
        let gap = self.object.slicing.support_bottom.gap;
        let thickness = gap + self.params.bottom.layers as f64 * self.object.slicing.layer_height;
        let bottom = layer.print_z - layer.height;
        let first =
            self.object.plan.layers().partition_point(|l| l.print_z + thickness <= bottom + EPSILON_MM);
        let layers = self.object.plan.layers().iter().zip(tops).take(layer.object + 1).skip(first);
        layers.map(move |(l, top)| (l.print_z + gap, top)).filter(|(_, top)| !top.is_empty())
    }

    /// Takes the gap to the object below out of the base, and makes a dense floor of the layers above that.
    fn make_floor(&self, layers: &[TreeLayer], i: usize, tops: &[MultiPolygon], areas: &mut LayerAreas) {
        let layer = &layers[i];
        let bottom = layer.print_z - layer.height;
        let mut floor = MultiPolygon::new();
        for (start, top) in self.grounds(layer, tops) {
            if areas.base.is_empty() {
                break;
            }
            if bottom < start - EPSILON_MM {
                cut(&mut areas.base, top);
            } else if self.params.bottom.layers > 0 {
                let part = areas.base.intersection(top);
                if !part.is_empty() {
                    areas.base = areas.base.difference(&part.offset(1.0));
                    add(&mut floor, part);
                }
            }
        }
        areas.floor = floor;
    }

    /// Whether the floor on this layer is one of the upper ones, which are of the base's filament.
    fn is_base_floor(
        &self,
        layers: &[TreeLayer],
        i: usize,
        tops: &[MultiPolygon],
        floor: &MultiPolygon,
    ) -> bool {
        let bottom = &self.params.bottom;
        if floor.is_empty() || bottom.base_layers == 0 {
            return false;
        }
        let z = layers[i].print_z - layers[i].height;
        let mut grounds = self.grounds(&layers[i], tops).filter(|(start, _)| z >= start - EPSILON_MM);
        let Some((start, _)) = grounds.next() else { return false };
        let first = layers.partition_point(|l| l.print_z <= start + EPSILON_MM);
        i.saturating_sub(first) >= bottom.layers.saturating_sub(bottom.base_layers)
    }

    /// A hole in a hollow branch has a wall, which needs one below. So holes go on downwards and get wider until they
    /// open to the outside.
    // Orca: end of TreeSupport.cpp::TreeSupport::draw_circles. There, holes also move sideways for some layers.
    fn support_holes(&self, layers: &mut [LayerAreas]) {
        let widen = mm_to_units_f64(self.params.line_width) / 4.0;
        for i in (1..layers.len()).rev() {
            let (below, here) = layers.split_at_mut(i);
            let Some(below) = below.iter_mut().rev().find(|l| !l.base.is_empty()) else { continue };
            let ground = AreaIndex::new(&below.base);
            let mut holes: Vec<MultiPolygon> = Vec::new();
            for hole in here[0].base.iter().flat_map(|a| a.holes()) {
                let mut filled = hole.to_polygon();
                filled.reverse();
                let filled = filled.merged();
                if filled.difference(&ground.within(filled.bounds())).is_empty() {
                    holes.push(filled.offset(widen));
                }
            }
            if !holes.is_empty() {
                below.base = below.base.difference(&holes);
            }
        }
    }
}

impl TreeLayer {
    fn slab(&self, kind: Kind) -> Slab {
        Slab::new(kind, self.print_z - self.height, self.print_z)
    }
}

fn meets(area: &ExPolygonRef, others: &AreaIndex<&MultiPolygon>) -> bool {
    area.overlaps(&others.within(area.bounds()))
}

fn refs(list: &[Arc<MultiPolygon>]) -> Vec<&MultiPolygon> {
    list.iter().map(|a| &**a).collect()
}

/// What the object leaves of a branch: only the largest part, the others have nothing to stand on.
// Orca: TreeSupport.cpp::avoid_object_remove_extra_small_parts
fn largest_outside(circle: MultiPolygon, obstacle: &AreaIndex) -> Option<MultiPolygon> {
    let near = obstacle.within(circle.bounds());
    if near.is_empty() {
        return Some(circle);
    }
    let rest = circle.difference(&near);
    rest.iter().max_by(|a, b| a.area().total_cmp(&b.area())).map(|largest| largest.merged())
}

fn close_small_holes(area: &mut MultiPolygon) {
    let small = mm_to_units_f64(SMALL_HOLE);
    let is_small = |hole: &rslicer_geometry::Ring| {
        let size = hole.bounds().size().as_f64();
        size.x < small && size.y < small
    };
    if !area.iter().any(|a| a.holes().any(is_small)) {
        return;
    }
    let mut out = MultiPolygon::new();
    for part in area.iter() {
        let mut kept = ExPolygon::new(part.contour().to_polygon());
        for hole in part.holes().filter(|h| !is_small(h)) {
            kept.push_hole(hole);
        }
        out.push(kept.as_ref());
    }
    *area = out;
}
