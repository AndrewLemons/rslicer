//! Walls of variable width, which fill an area without gaps.
//!
//! The area is divided along its skeleton. Where it is wide enough, all walls have their normal width; where it is not,
//! the number and width of beads follow the thickness. The method is from "A framework for adaptive width control of dense
//! contour-parallel toolpaths in fused deposition modeling" by Kuipers et al.
//!
//! [`graph`] builds the skeleton, [`beading`] divides a thickness into beads, [`transitions`] decides where their number
//! changes, [`lines`] places them, and [`refine`] joins and cleans up the lines.

mod beading;
mod graph;
mod lines;
mod prepare;
mod refine;
mod repeats;
mod transitions;

use std::sync::Arc;

use rslicer_geometry::{
    Area, AreaOps, FillRule, MultiPolygon, Point, Polygon, Ring, UNITS_PER_MM, Workspace,
};
use rslicer_print::Flow;

use beading::Beading;
pub use repeats::Repeats;
use repeats::Settings;

/// Settings in units, unless noted.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    /// Distance between the outer walls and their neighbors.
    pub outer_spacing: f64,
    pub inner_spacing: f64,
    /// How far the outer wall is moved inwards.
    pub outer_inset: f64,
    /// In mm.
    pub layer_height: f64,
    pub min_bead_width: f64,
    pub min_feature_size: f64,
    /// Shorter lines are left out, in multiples of their width.
    pub min_length_factor: f64,
    pub transition_length: f64,
    /// In radians.
    pub transition_angle: f64,
    pub transition_deviation: f64,
    pub distribution_count: i32,
    pub resolution: f64,
    pub max_deviation: f64,
}

/// A line of variable width.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bead {
    /// The first point is repeated at the end if it is closed.
    pub points: Vec<Point>,
    /// One per point, in units: how far apart neighbors are, not how wide the line gets. See [`Flow::spacing`].
    pub widths: Vec<f32>,
    /// The number of walls between this one and the outline.
    pub inset: u32,
    pub closed: bool,
    /// The only one in the middle of an odd number, so that it has no counterpart on the other side.
    pub odd: bool,
}

impl Bead {
    fn push(&mut self, p: Point, width: f64) {
        self.points.push(p);
        self.widths.push(width as f32);
    }

    fn reverse(&mut self) {
        self.points.reverse();
        self.widths.reverse();
    }

    pub fn length(&self) -> f64 {
        rslicer_geometry::Path::new(&self.points).length()
    }

    /// A closed line as ring.
    pub fn ring(&self) -> &Ring {
        let end = if self.closed { self.points.len() - 1 } else { self.points.len() };
        Ring::new(&self.points[..end])
    }

    /// Whether it goes around the outside of the area rather than around a hole. Lines run clockwise around the area.
    // Orca: Arachne/utils/ExtrusionLine.cpp::is_contour
    pub fn is_contour(&self) -> bool {
        self.closed && !self.ring().is_ccw()
    }
}

/// Working memory.
#[derive(Default)]
pub struct Arachne {
    builder: rslicer_voronoi::Builder,
    graph: graph::Graph,
    transitions: transitions::Transitions,
    lines: lines::Lines,
    clipper: Workspace,
    repeats: Arc<Repeats>,
}

impl Arachne {
    /// One for each thread. What one of them has filled, the others need not fill again.
    pub fn sharing(repeats: &Arc<Repeats>) -> Self {
        Self { repeats: Arc::clone(repeats), ..Self::default() }
    }

    /// Fills an area from the outline inwards with up to `walls` walls on each side, and returns them with the area that
    /// is left.
    // Orca: Arachne/WallToolPaths.cpp::generate
    pub fn fill(
        &mut self,
        area: &(impl Area + ?Sized),
        walls: u32,
        is_shell: bool,
        params: &Params,
    ) -> (Vec<Bead>, MultiPolygon) {
        if walls == 0 {
            return (Vec::new(), area.merged());
        }
        let settings = Settings { walls, is_shell, params: params.clone() };
        Arc::clone(&self.repeats).fill(area, settings, |settings| self.fill_anew(area, settings))
    }

    fn fill_anew(&mut self, area: &(impl Area + ?Sized), settings: &Settings) -> (Vec<Bead>, MultiPolygon) {
        let Settings { walls, is_shell, ref params } = *settings;
        let outline = prepare::clean(area, params);
        let beading = params.beading(walls);
        let mut lines = Vec::new();
        // Each area for itself, to keep the memory small.
        for part in outline.iter() {
            if !self.graph.build(&mut self.builder, part.rings().map(|r| &**r), params.transition_angle) {
                continue;
            }
            transitions::assign_beads(
                &mut self.graph,
                &beading,
                params.transition_angle,
                params.transition_deviation,
                &mut self.transitions,
            );
            lines::trace(&self.graph, &beading, params.transition_length, &mut self.lines, &mut lines);
        }

        let mut beads = Vec::new();
        let mut inner: Vec<Polygon> = Vec::new();
        for inset in lines {
            for mut line in refine::stitch(inset, params.inner_spacing) {
                if line.widths[0] == 0.0 {
                    // Not a wall but the border of what remains.
                    if !line.odd && line.closed {
                        inner.push(line.ring().to_polygon());
                    }
                    continue;
                }
                let min_length = if is_shell { 0.5 } else { params.min_length_factor };
                if line.odd && !line.closed && refine::is_shorter(&line, min_length) {
                    continue;
                }
                refine::simplify(
                    &mut line.points,
                    Some(&mut line.widths),
                    line.closed,
                    params.resolution,
                    params.max_deviation,
                );
                beads.push(line);
            }
        }
        let mut rest = MultiPolygon::default();
        self.clipper.merge(&inner, FillRule::EvenOdd, &mut rest);
        (beads, rest)
    }
}

impl Params {
    fn beading(&self, walls: u32) -> Beading {
        let width = |spacing: f64| Flow::width_for_spacing(spacing / UNITS_PER_MM, self.layer_height);
        let min_bead = self.min_bead_width / UNITS_PER_MM;
        Beading {
            outer_width: self.outer_spacing,
            inner_width: self.inner_spacing,
            min_feature: self.min_feature_size,
            min_bead: self.min_bead_width,
            split_middle: (2.0 * min_bead / width(self.outer_spacing) - 1.0).clamp(0.01, 0.99),
            add_middle: (min_bead / width(self.inner_spacing)).clamp(0.01, 0.99),
            max_beads: 2 * walls.min(1 << 20) as i32,
            outer_inset: self.outer_inset,
            distribution: self.distribution_count,
            transition_length: self.transition_length,
        }
    }
}

#[cfg(test)]
mod tests;
