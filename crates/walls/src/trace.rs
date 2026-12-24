//! Turns walls into toolpaths: makes them fuzzy, finds what hangs over, and chooses their direction.

use rslicer_config::enums::WallSequence;
use rslicer_geometry::{
    AreaOps, MultiPolygon, Path, PathClipper, Point, Polyline, Ring, SegmentTree, ThickPolyline,
    UNITS_PER_MM, carry, split_line,
};
use rslicer_print::{ChainInfo, FlowRole, GroupInfo, IslandId, Order, PathStyle, Role, Toolpaths};

use crate::classic::narrow_flow;
use crate::context::{Context, Wall, is_variable};
use crate::fuzzy::Fuzzy;

/// Part of a wall that is supported throughout, or not at all.
struct Part {
    points: Vec<Point>,
    widths: Option<Vec<f32>>,
    overhang: bool,
}

struct Traced {
    wall: Wall,
    parts: Vec<Part>,
    after_infill: bool,
}

impl Traced {
    fn hangs(&self) -> bool {
        self.wall.closed && self.parts.iter().all(|part| part.overhang)
    }
}

/// Writes walls. One for all islands of a layer that share settings.
pub struct Tracer<'a> {
    cx: &'a Context<'a>,
    fuzzy: Fuzzy,
    /// Where lines have enough below them. `None` to not care.
    supported: Option<PathClipper>,
    styles: Styles,
}

struct Styles {
    outer: PathStyle,
    narrow: PathStyle,
    inner: PathStyle,
    overhang: PathStyle,
    gap: PathStyle,
    /// Line width beyond the spacing, in mm.
    extra_width: f32,
}

impl<'a> Tracer<'a> {
    /// `supported` is the layer below with the reach of half a nozzle, if overhangs matter.
    pub fn new(
        cx: &'a Context<'a>,
        fuzzy: Fuzzy,
        supported: Option<&MultiPolygon>,
    ) -> Result<Self, rslicer_print::FlowError> {
        let solid = cx.object.flow(cx.region, FlowRole::SolidInfill, cx.layer)?;
        let styles = Styles {
            outer: PathStyle::new(Role::OuterWall, &cx.outer),
            narrow: PathStyle::new(Role::OuterWall, &narrow_flow(cx)),
            inner: PathStyle::new(Role::InnerWall, &cx.inner),
            overhang: PathStyle::new(Role::OverhangWall, &cx.overhang),
            gap: PathStyle::new(Role::GapFill, &solid),
            extra_width: (cx.height * (1.0 - std::f64::consts::FRAC_PI_4)) as f32,
        };
        Ok(Self { cx, fuzzy, supported: supported.map(AreaOps::path_clipper), styles })
    }

    /// Writes the walls of an island, after `extra` lines that hold them up.
    pub fn write(
        &mut self,
        walls: Vec<Wall>,
        extra: &[Polyline],
        gaps: &[ThickPolyline],
        island: IslandId,
        out: &mut Toolpaths,
    ) {
        let mut walls: Vec<Traced> = walls.into_iter().filter_map(|wall| self.trace(wall)).collect();
        self.turn(&mut walls);
        self.defer_unsupported(&mut walls);

        let cx = self.cx;
        let info = GroupInfo::new(cx.region, island, Order::Fixed);
        let has_inner = walls.iter().any(|wall| wall.wall.inset > 0);
        // An island without inner walls must not load their filament for the extra lines alone.
        let same = !has_inner
            || cx.object.filament(cx.region, FlowRole::OuterWall)
                == cx.object.filament(cx.region, FlowRole::InnerWall);
        let inner_first =
            cx.config.walls.wall_sequence != WallSequence::OuterInner && !cx.outer_first_for_brim();
        for outer in if same { [None, None] } else { [Some(!inner_first), Some(inner_first)] } {
            let mut group = out.group(info);
            if outer != Some(true) {
                for line in extra {
                    let inside = ChainInfo::default().with_inset(has_inner.into());
                    group.chain(inside).path(&self.styles.overhang, line);
                }
            }
            for wall in walls.iter().filter(|wall| outer.is_none_or(|outer| outer == (wall.wall.inset == 0)))
            {
                let mut chain = group.chain(ChainInfo {
                    closed: wall.wall.closed,
                    hole: wall.wall.hole,
                    one_way: wall.wall.closed,
                    after_infill: wall.after_infill,
                    inset: u8::try_from(wall.wall.inset).unwrap_or(u8::MAX),
                });
                for part in &wall.parts {
                    let style = match wall.wall.inset {
                        _ if part.overhang => &self.styles.overhang,
                        0 if wall.wall.narrow => &self.styles.narrow,
                        0 => &self.styles.outer,
                        _ => &self.styles.inner,
                    };
                    match &part.widths {
                        // A thread in the air is as thick as the nozzle makes it.
                        Some(widths) if !style.bridging => {
                            let widths: Vec<f32> = widths.iter().map(|&w| self.styles.width(w)).collect();
                            chain.variable(style, &part.points, &widths);
                        }
                        _ => {
                            chain.path(style, &part.points);
                        }
                    }
                }
            }
            if same {
                break;
            }
        }
        let mut group = out.group(GroupInfo::new(cx.region, island, Order::Any));
        for gap in gaps {
            let widths: Vec<f32> = gap.widths.iter().map(|&w| self.styles.width(w as f32)).collect();
            let info = ChainInfo { closed: gap.is_loop(), ..ChainInfo::default() };
            group.chain(info).variable(&self.styles.gap, &gap.points, &widths);
        }
    }

    fn trace(&mut self, mut wall: Wall) -> Option<Traced> {
        self.fuzzy.apply(&mut wall.points, wall.widths.as_mut(), wall.inset, wall.hole);
        if wall.points.len() < 2 {
            return None;
        }
        let whole = |wall: &mut Wall, overhang| {
            vec![Part { points: std::mem::take(&mut wall.points), widths: wall.widths.take(), overhang }]
        };
        let backwards = wall.closed && Ring::new(&wall.points[1..]).is_ccw() != wall.ccw;
        // Thin lines between classic walls print as usual, whatever is below.
        let thin = wall.widths.is_some() && !is_variable(&self.cx.object.config, self.cx.spiral);
        let mut parts = match self.supported.as_mut().filter(|_| !thin) {
            None => whole(&mut wall, false),
            Some(clipper) => {
                let end = wall.points.len() - usize::from(wall.closed);
                let pieces = split_line(clipper, &wall.points[..end], wall.closed);
                if pieces.len() <= 1 {
                    let inside = pieces.first().is_none_or(|(.., inside)| *inside);
                    whole(&mut wall, !inside)
                } else {
                    let widths: Option<Vec<f64>> =
                        wall.widths.as_ref().map(|widths| widths[..end].iter().map(|&w| w.into()).collect());
                    let to_part = |(piece, points, inside): (_, Vec<Point>, bool)| {
                        let widths = widths.as_ref().map(|widths| {
                            let widths = carry(&piece, &points, &wall.points[..end], widths);
                            widths.into_iter().map(|w| w as f32).collect()
                        });
                        Part { points, widths, overhang: !inside }
                    };
                    pieces.into_iter().map(to_part).collect()
                }
            }
        };
        if backwards {
            reverse(&mut parts);
        }
        Some(Traced { wall, parts, after_infill: false })
    }

    /// Reverses walls on every other layer where one of them is a steep overhang, so that their tension cancels out.
    // Orca: PerimeterGenerator.cpp::reorient_perimeters and detect_steep_overhang
    fn turn(&self, walls: &mut [Traced]) {
        let cx = self.cx;
        let config = &cx.config.walls;
        let Some(below) = cx.below.filter(|_| config.overhang_reverse && cx.number % 2 == 1) else { return };
        let mut steep = [false, false];
        for hole in [false, true] {
            let mut walls = walls.iter().filter(|wall| wall.wall.closed && wall.wall.hole == hole);
            steep[usize::from(hole)] = self.supported.is_none()
                || self.fuzzy.affects(hole)
                || walls.any(|wall| {
                    let flow = if wall.wall.inset == 0 { &cx.outer } else { &cx.inner };
                    let threshold = config.overhang_reverse_threshold.over(flow.width());
                    let reach = (threshold - 0.5 * flow.width()) * UNITS_PER_MM;
                    let overhangs = wall.parts.iter().any(|part| part.overhang);
                    threshold < 1e-4 || (overhangs && reach <= cx.nozzle / 2.0) || {
                        let bounds = wall.parts.iter().map(|part| Path::new(&part.points).bounds());
                        let bounds = bounds.reduce(|a, b| a.union(b)).unwrap_or_default();
                        let below = crate::context::near(below, bounds, reach.max(0.0)).offset(reach);
                        let paths = wall.parts.iter().map(|part| Path::new(&part.points));
                        !below.clip_paths(paths, rslicer_geometry::Keep::Outside).is_empty()
                    }
                });
        }
        for wall in walls.iter_mut().filter(|wall| wall.wall.closed && steep[usize::from(wall.wall.hole)]) {
            let is_outer = wall.wall.inset == 0 && wall.parts.iter().any(|part| !part.overhang);
            if !(is_outer && config.overhang_reverse_internal_only) {
                reverse(&mut wall.parts);
            }
        }
    }

    /// Loops that hang in the air go last, those close to supported ones first. Those that touch nothing wait for infill.
    // Orca: PerimeterGenerator.cpp::defer_unsupported_loops
    fn defer_unsupported(&self, walls: &mut [Traced]) {
        if !self.cx.config.walls.unsupported_wall_last {
            return;
        }
        walls.sort_by_key(Traced::hangs);
        let supported = walls.partition_point(|wall| !wall.hangs());
        let (supported, hanging) = walls.split_at_mut(supported);
        hanging.sort_by_key(|wall| std::cmp::Reverse(wall.wall.inset));
        let paths = |walls: &[&Traced]| -> SegmentTree {
            let paths = walls.iter().flat_map(|wall| &wall.parts).map(|part| Path::new(&part.points));
            SegmentTree::from_paths(paths)
        };
        let reach = 1.5 * self.cx.outer_spacing.max(self.cx.inner_spacing);
        let mut anchors = paths(&supported.iter().collect::<Vec<_>>());
        let mut waiting: Vec<usize> = (0..hanging.len()).collect();
        while !anchors.is_empty() && !waiting.is_empty() {
            let (near, far): (Vec<_>, _) = waiting.iter().partition(|&&i| {
                let mut points = hanging[i].parts.iter().flat_map(|part| &part.points);
                points.any(|&p| anchors.nearest_within(p, reach).is_some())
            });
            anchors = paths(&near.iter().map(|&i| &hanging[i]).collect::<Vec<_>>());
            waiting = far;
        }
        for i in waiting {
            hanging[i].after_infill = true;
        }
    }
}

impl Styles {
    /// Line width in mm for a spacing in units.
    fn width(&self, spacing: f32) -> f32 {
        spacing / UNITS_PER_MM as f32 + self.extra_width
    }
}

fn reverse(parts: &mut [Part]) {
    parts.reverse();
    for part in parts {
        part.points.reverse();
        if let Some(widths) = &mut part.widths {
            widths.reverse();
        }
    }
}
