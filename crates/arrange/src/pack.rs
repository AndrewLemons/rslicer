//! Fills one plate. Several simple strategies run side by side and the best result wins, which beats a single elaborate one.

use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{BooleanOp, MultiPolygon, Point, Polygon, Rect, Vector, Workspace, round_to_coord};

use crate::Axis;
use crate::arena::{Arena, Class, Kind, Placed, SLACK, ShapeId, units};
use crate::input::{Temperature, vector};

/// How a strategy chooses between positions.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    /// Rows along an axis from the first corner, inside a part of the plate if given.
    Rows(Axis, Option<Rect>),
    /// Around the target, keeping the whole compact.
    Center,
    /// From the end of the belt that prints first.
    Belt,
}

#[derive(Clone, Copy, Debug)]
enum Order {
    Area,
    LongSide,
}

#[derive(Clone, Copy, Debug)]
pub struct Strategy {
    goal: Goal,
    order: Order,
    /// Places items of the same filaments one after the other. On a belt it also keeps their runs apart.
    grouped: bool,
}

/// One plate filled by one strategy.
#[derive(Debug)]
pub struct Filled {
    pub parts: Vec<Placed>,
    pub tower: Option<Placed>,
    grouped: bool,
    /// Area placed for each priority, highest first.
    areas: Vec<(i32, f64)>,
    /// Lower is tidier.
    spread: f64,
}

/// What to try for the items. The order settles ties, so the tidiest come first.
pub fn strategies(arena: &Arena, items: &[usize]) -> Vec<Strategy> {
    let mixed = items.windows(2).any(|w| {
        let (a, b) = (&item_class(arena, w[0]).item, &item_class(arena, w[1]).item);
        a.filaments != b.filaments || a.bed_temperature != b.bed_temperature
    });
    let new = |goal, order| Strategy { goal, order, grouped: true };
    if arena.options.belt.is_some() {
        let first = new(Goal::Belt, Order::LongSide);
        let mut all = vec![first, new(Goal::Belt, Order::Area)];
        if mixed {
            all.push(Strategy { grouped: false, ..first });
        }
        return all;
    }
    if items.len() == 1 {
        return vec![new(Goal::Center, Order::Area)];
    }

    let mut all = Vec::new();
    // Rows in blocks of a few proportions, as long as there is room for the block.
    let gap = arena.options.spacing.map_or(0.0, units);
    let (mut total, mut widest) = (0.0, DVec2::ZERO);
    for &i in items {
        let class = item_class(arena, i);
        if let Some(shape) = class.shapes.first() {
            let clearance = arena.options.by_object.map_or(0.0, |c| units(c.radius));
            let size = shape.bounds.size().as_f64() + gap.max(units(class.item.reach) * 2.0).max(clearance);
            total += size.x * size.y;
            widest = widest.max(size);
        }
    }
    let plate = arena.bounds.size().as_f64();
    for (axis, proportion) in
        [(Axis::X, 1.0), (Axis::Y, 1.0), (Axis::X, 1.5), (Axis::Y, 1.5), (Axis::X, 0.75), (Axis::Y, 0.75)]
    {
        let across = |v: DVec2| if axis == Axis::X { v } else { DVec2::new(v.y, v.x) };
        let width = (total * proportion).sqrt().max(across(widest).x) + 2.0 * SLACK;
        let height = total / width;
        if width >= across(plate).x || height >= across(plate).y {
            continue;
        }
        let low = across(arena.target) - DVec2::new(width, height) / 2.0;
        let size = DVec2::new(width, across(plate).y * 2.0);
        let window = Rect::new(Point::from_f64(across(low)), Point::from_f64(across(low + size)));
        all.push(new(Goal::Rows(axis, Some(window)), Order::LongSide));
    }
    for (goal, order) in [
        (Goal::Center, Order::Area),
        (Goal::Rows(Axis::X, None), Order::LongSide),
        (Goal::Rows(Axis::Y, None), Order::LongSide),
        (Goal::Rows(Axis::X, None), Order::Area),
        (Goal::Rows(Axis::Y, None), Order::Area),
    ] {
        all.push(new(goal, order));
        if mixed {
            all.push(Strategy { goal, order, grouped: false });
        }
    }
    all
}

fn item_class<'a>(arena: &'a Arena, item: usize) -> &'a Class {
    &arena.classes[arena.class_of[item] as usize]
}

/// Filaments and temperatures on a plate so far.
#[derive(Default)]
struct Materials {
    filaments: Vec<u16>,
    temperature: Temperature,
}

impl Materials {
    fn accept(&self, class: &Class, mix: bool) -> bool {
        let clash = matches!(
            (self.temperature, class.item.temperature),
            (Temperature::Low, Temperature::High) | (Temperature::High, Temperature::Low)
        );
        // Parts of several filaments go together when one's filaments include the other's.
        // Orca: Arrange.cpp::objfunc, same_color_with_previous_items
        let within = |a: &[u16], b: &[u16]| a.iter().all(|f| b.contains(f));
        let (here, new) = (&self.filaments[..], &class.item.filaments[..]);
        !clash && (mix || here.is_empty() || within(here, new) || within(new, here))
    }

    fn add(&mut self, class: &Class) {
        if self.temperature == Temperature::Any {
            self.temperature = class.item.temperature;
        }
        for &filament in &class.item.filaments {
            if !self.filaments.contains(&filament) {
                self.filaments.push(filament);
            }
        }
    }
}

struct Packer<'a, 'b> {
    arena: &'a Arena<'b>,
    strategy: Strategy,
    /// Parts in the order they were placed, fixed ones first.
    parts: Vec<Placed>,
    /// Per class and shape, the positions left and how many of `parts` they take into account.
    rooms: Vec<Vec<(MultiPolygon, usize)>>,
    /// Bounds of what was placed.
    pile: Rect,
    workspace: Workspace,
    blocked: Vec<Polygon>,
    scratch: MultiPolygon,
}

/// Fills the plate with as many of the items as fit. `placed` hears of every item dealt with and returns whether to go on.
pub fn fill(
    arena: &Arena,
    strategy: Strategy,
    items: &[usize],
    all: &[crate::Item],
    step: &(dyn Fn() -> bool + Sync),
) -> Option<Filled> {
    let mut order = items.to_vec();
    let size = |i: usize| {
        let class = item_class(arena, i);
        let side = |s: DVec2| s.max_element();
        class.shapes.first().map_or(0.0, |s| match strategy.order {
            Order::Area => class.item.outline.area(),
            Order::LongSide => side(s.bounds.size().as_f64()),
        })
    };
    // Orca: Arrange.cpp, sortfunc
    order.sort_by(|&a, &b| {
        let group = |i: usize| (std::cmp::Reverse(all[i].bed_temperature), &all[i].filaments);
        let grouped = if strategy.grouped { group(a).cmp(&group(b)) } else { std::cmp::Ordering::Equal };
        let priority = all[b].priority.cmp(&all[a].priority);
        priority.then(grouped).then(size(b).total_cmp(&size(a))).then(a.cmp(&b))
    });

    let mut packer = Packer::new(arena, strategy);
    let fixed = arena.fixed.len();
    let mut materials = Materials::default();
    arena
        .fixed
        .iter()
        .map(|p| arena.class(p.shape))
        .filter(|c| c.kind == Kind::Part)
        .for_each(|c| materials.add(c));
    // Room only shrinks: once one item of a class does not fit, neither do the others.
    let mut full = vec![false; arena.classes.len()];
    for i in order {
        if !step() {
            return None;
        }
        let class = arena.class_of[i];
        let kind = &arena.classes[class as usize];
        if full[class as usize] || !materials.accept(kind, arena.options.mix_filaments) {
            continue;
        }
        match packer.place(class, i) {
            Some(part) => {
                packer.add(part);
                materials.add(kind);
            }
            None => full[class as usize] = true,
        }
    }

    let mut tower = None;
    if let Some(class) = arena.tower
        && packer.parts.len() > fixed
        && (materials.filaments.len() > 1 || arena.tower_always)
        && !arena.classes[class as usize].shapes.is_empty()
    {
        packer.strategy.goal = Goal::Center;
        while packer.parts.len() > fixed {
            tower = packer.place(class, usize::MAX);
            if tower.is_some() {
                break;
            }
            // Make room by leaving out the part placed last.
            packer.parts.pop();
            packer.rooms[class as usize].clear();
        }
    }

    let mut movable = packer.parts.split_off(fixed);
    movable.extend(tower);
    let keep = arena.options.belt.map(|b| b.axis);
    arena.settle(&mut movable, keep);
    // Measured from the target, so being off center counts as well.
    let reach = movable.iter().map(|p| arena.bounds_of(p)).fold(DVec2::ZERO, |r, b| {
        r.max((b.max.as_f64() - arena.target).abs()).max((arena.target - b.min.as_f64()).abs())
    });
    let spread = match arena.options.belt {
        Some(belt) => {
            let pile = movable.iter().fold(Rect::EMPTY, |b, p| b.union(arena.bounds_of(p)));
            if belt.axis == Axis::X { pile.size().x as f64 } else { pile.size().y as f64 }
        }
        None => reach.x * reach.y * (1.0 + 0.05 * (reach.max_element() / reach.min_element().max(1.0) - 1.0)),
    };
    let tower = tower.and_then(|_| movable.pop());
    let mut areas: Vec<(i32, f64)> = Vec::new();
    for part in &movable {
        let (priority, area) = (all[part.item].priority, arena.class(part.shape).item.outline.area());
        match areas.iter_mut().find(|a| a.0 == priority) {
            Some(sum) => sum.1 += area,
            None => areas.push((priority, area)),
        }
    }
    areas.sort_by_key(|a| std::cmp::Reverse(a.0));
    Some(Filled { parts: movable, tower, grouped: strategy.grouped, areas, spread })
}

impl Filled {
    /// Whether this result is clearly better than one of a strategy that comes earlier.
    pub fn beats(&self, other: &Self, items: usize) -> bool {
        const CLEARLY: f64 = 1.01;
        let complete = |f: &Self| f.parts.len() == items;
        if complete(self) != complete(other) {
            return complete(self);
        }
        if self.grouped != other.grouped && !complete(self) {
            // Mixing filaments has to be worth another purge.
            return self.grouped;
        }
        if self.grouped != other.grouped {
            return self.grouped && self.spread < other.spread * CLEARLY;
        }
        if !complete(self) {
            for (a, b) in self.areas.iter().zip(&other.areas) {
                if a.0 != b.0 {
                    return a.0 > b.0;
                }
                if (a.1 - b.1).abs() > 1e-6 * a.1.max(b.1) {
                    return a.1 > b.1;
                }
            }
            if self.areas.len() != other.areas.len() {
                return self.areas.len() > other.areas.len();
            }
        }
        self.spread * CLEARLY < other.spread
    }
}

impl<'a, 'b> Packer<'a, 'b> {
    fn new(arena: &'a Arena<'b>, strategy: Strategy) -> Self {
        Self {
            arena,
            strategy,
            parts: arena.fixed.clone(),
            rooms: arena.classes.iter().map(|_| Vec::new()).collect(),
            pile: Rect::EMPTY,
            workspace: Workspace::new(),
            blocked: Vec::new(),
            scratch: MultiPolygon::new(),
        }
    }

    fn add(&mut self, part: Placed) {
        self.pile = self.pile.union(self.arena.bounds_of(&part));
        self.parts.push(part);
    }

    /// The best position for an item of the class.
    fn place(&mut self, class: u32, item: usize) -> Option<Placed> {
        let mut best: Option<(f64, Placed)> = None;
        for shape in 0..self.arena.classes[class as usize].shapes.len() as u32 {
            let id = (class, shape);
            self.update_room(id);
            let bounds = self.arena.shape_at(id).bounds;
            let room = &self.rooms[class as usize][shape as usize].0;
            let mut consider = |at: Point| {
                let cost = self.cost(bounds.translated(vector(at)));
                if best.is_none_or(|(b, _)| cost < b) {
                    best = Some((cost, Placed { shape: id, offset: vector(at), item }));
                }
            };
            room.points().iter().copied().for_each(&mut consider);
            if self.strategy.goal == Goal::Center {
                self.aligned(bounds, room, &mut consider);
            }
        }
        best.map(|(_, placed)| placed)
    }

    /// Lower is better.
    fn cost(&self, bounds: Rect) -> f64 {
        /// Breaks ties between positions in a row without giving up height for it.
        const ALONG: f64 = 1e-3;
        let (min, max) = (bounds.min.as_f64(), bounds.max.as_f64());
        match self.strategy.goal {
            Goal::Rows(Axis::X, _) => max.y + ALONG * min.x,
            Goal::Rows(Axis::Y, _) => max.x + ALONG * min.y,
            Goal::Belt => {
                let belt = self.arena.options.belt.expect("the goal is only used with one");
                let (end, side) = match belt.axis {
                    Axis::X => (if belt.reversed { -min.x } else { max.x }, min.y),
                    Axis::Y => (if belt.reversed { -min.y } else { max.y }, min.x),
                };
                end + ALONG * side
            }
            Goal::Center => {
                let all = self.pile.union(bounds).size().as_f64();
                let distance = bounds.center().as_f64().distance(self.arena.target);
                all.x + all.y + 0.2 * (all.x - all.y).abs() + 0.5 * distance
            }
        }
    }

    /// Positions along the edge of the room at which a side or the middle lines up with a placed part or the target.
    fn aligned(&self, bounds: Rect, room: &MultiPolygon, consider: &mut impl FnMut(Point)) {
        let center = Point::from_f64(self.arena.target);
        let (mut xs, mut ys) = (vec![center.x - bounds.center().x], vec![center.y - bounds.center().y]);
        let direct = Point::new(xs[0], ys[0]);
        if room.contains(direct) {
            consider(direct);
        }
        for part in &self.parts {
            let other = self.arena.bounds_of(part);
            for (mine, theirs) in
                [(bounds.min, other.min), (bounds.max, other.max), (bounds.center(), other.center())]
            {
                xs.push(theirs.x.saturating_sub(mine.x));
                ys.push(theirs.y.saturating_sub(mine.y));
            }
        }
        for list in [&mut xs, &mut ys] {
            list.sort_unstable();
            list.dedup();
        }
        for edge in room.rings().flat_map(|r| r.segments()) {
            let (a, b) = (edge.a.as_f64(), edge.b.as_f64());
            let between = |list: &[i32], from: i32, to: i32| {
                let (low, high) = (from.min(to), from.max(to));
                list.partition_point(|&v| v <= low)..list.partition_point(|&v| v < high)
            };
            for &x in xs.get(between(&xs, edge.a.x, edge.b.x)).unwrap_or(&[]) {
                let y = a.y + (b.y - a.y) * ((f64::from(x) - a.x) / (b.x - a.x));
                consider(Point::new(x, round_to_coord(y)));
            }
            for &y in ys.get(between(&ys, edge.a.y, edge.b.y)).unwrap_or(&[]) {
                let x = a.x + (b.x - a.x) * ((f64::from(y) - a.y) / (b.y - a.y));
                consider(Point::new(round_to_coord(x), y));
            }
        }
    }

    /// Takes the parts placed since the last call out of the room of a shape.
    fn update_room(&mut self, id: ShapeId) {
        let (class, arena) = (id.0 as usize, self.arena);
        if self.rooms[class].is_empty() {
            self.rooms[class] = arena.classes[class].shapes.iter().map(|s| (self.window(s), 0)).collect();
        }
        let (room, known) = &mut self.rooms[class][id.1 as usize];
        if room.is_empty() || *known == self.parts.len() {
            return;
        }
        self.blocked.clear();
        for part in &self.parts[*known..] {
            arena.blocked(id, part, Vector::ZERO, &mut self.blocked);
            if self.strategy.grouped {
                self.blocked.extend(arena.behind(id, part));
            }
        }
        *known = self.parts.len();
        self.workspace.boolean(BooleanOp::Difference, room, &self.blocked, &mut self.scratch);
        std::mem::swap(room, &mut self.scratch);
    }

    fn window(&self, shape: &crate::arena::Shape) -> MultiPolygon {
        use rslicer_geometry::AreaOps;
        let Goal::Rows(_, Some(window)) = self.strategy.goal else { return shape.room.clone() };
        let (low, high) = (
            window.min.as_f64() - shape.bounds.min.as_f64(),
            window.max.as_f64() - shape.bounds.max.as_f64(),
        );
        if low.x > high.x || low.y > high.y {
            return MultiPolygon::new();
        }
        shape.room.intersection(&Polygon::from(Rect::new(Point::from_f64(low), Point::from_f64(high))))
    }
}
