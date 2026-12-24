//! Solids and surfaces by their faces, edges and corners.

use std::sync::Arc;

use rslicer_geometry::glam::DVec3;
use rustc_hash::FxHashMap;

use crate::curve::{Curve, Frame};
use crate::decode::Decoder;
use crate::error::{Problem, What};
use crate::limits;
use crate::p21::{Id, Kind};
use crate::surface::{Shape, Surface};

type Result<T> = std::result::Result<T, Problem>;

/// Marks a direction that something is used in.
pub type Forward = bool;

#[derive(Default)]
pub struct Brep {
    pub corners: Vec<DVec3>,
    pub edges: Vec<Edge>,
    pub faces: Vec<Face>,
    /// What could not be read, all of which is missing here.
    pub problems: Vec<Problem>,
    /// Every face that was looked at, also those with a problem.
    pub seen: Vec<Id>,
    /// What each shell was read from.
    pub shells: Vec<Id>,
}

pub struct Edge {
    pub id: Id,
    pub ends: [u32; 2],
    /// The part of a curve from the first to the second end. A straight line if there is none.
    pub curve: Option<(Arc<Curve>, [f64; 2])>,
}

pub struct Face {
    pub id: Id,
    pub surface: Arc<Surface>,
    /// Whether the outside is where `du` × `dv` points.
    pub outward: bool,
    /// Go around what belongs to the face so that it is on the left in the parameters of the surface.
    pub loops: Vec<Loop>,
    /// Counts the shells, of which only some may be closed.
    pub shell: u32,
}

pub enum Loop {
    Edges(Vec<(u32, Forward)>),
    /// A single point, such as the tip of a cone.
    Point,
}

/// How faces are listed.
struct Shell {
    id: Id,
    faces: Vec<(Id, Forward)>,
}

pub struct Reader<'a> {
    decoder: Decoder<'a>,
    brep: Brep,
    corner_of: FxHashMap<Id, u32>,
    edge_of: FxHashMap<Id, u32>,
    /// Straight edges of faces that are only lists of points.
    line_of: FxHashMap<[u32; 2], u32>,
    surface_of: FxHashMap<Id, Arc<Surface>>,
    curve_of: FxHashMap<Id, Arc<Curve>>,
    uses: usize,
}

impl<'a> Reader<'a> {
    pub fn new(decoder: Decoder<'a>) -> Self {
        Self {
            decoder,
            brep: Brep::default(),
            corner_of: FxHashMap::default(),
            edge_of: FxHashMap::default(),
            line_of: FxHashMap::default(),
            surface_of: FxHashMap::default(),
            curve_of: FxHashMap::default(),
            uses: 0,
        }
    }

    pub fn finish(self) -> Brep {
        self.brep
    }

    /// Adds a solid, a shell or a single surface.
    pub fn add(&mut self, id: Id) -> Result<()> {
        for shell in self.shells(id, true, limits::NESTING)? {
            for (face, forward) in shell.faces {
                if self.brep.faces.len() >= limits::FACES {
                    return Err(What::TooLarge("the number of faces").at(id));
                }
                self.decoder.share.work(64).map_err(|what| what.at(id))?;
                if let Err(problem) = self.face(face, forward) {
                    self.brep.problems.push(problem);
                }
            }
            self.brep.shells.push(shell.id);
        }
        Ok(())
    }

    fn shells(&self, id: Id, forward: Forward, depth: usize) -> Result<Vec<Shell>> {
        let depth = depth.checked_sub(1).ok_or(What::TooDeep.at(id))?;
        let file = self.decoder.file;
        let kind = file.kind(id)?;
        let mut all = Vec::new();
        if kind == Kind::Complex {
            // Solids can have another type for what they mean.
            for (kind, args) in file.parts(id)? {
                let outer = match kind {
                    Kind::ManifoldSolidBrep => vec![args.get(0).reference()?],
                    Kind::BrepWithVoids => args.get(0).references()?,
                    _ => continue,
                };
                for shell in outer {
                    all.extend(self.shells(shell, forward, depth)?);
                }
            }
            return if all.is_empty() { Err(self.decoder.unsupported(id)) } else { Ok(all) };
        }
        let args = file.args(id)?;
        let mut inner: Vec<(Id, Forward)> = Vec::new();
        match kind {
            Kind::ManifoldSolidBrep | Kind::FacetedBrep => inner.push((args.get(1).reference()?, forward)),
            Kind::BrepWithVoids => {
                inner.push((args.get(1).reference()?, forward));
                inner.extend(args.get(2).references()?.into_iter().map(|id| (id, forward)));
            }
            Kind::ShellBasedSurfaceModel | Kind::FaceBasedSurfaceModel => {
                inner.extend(args.get(1).references()?.into_iter().map(|id| (id, forward)));
            }
            Kind::OrientedClosedShell | Kind::OrientedOpenShell => {
                inner.push((args.get(2).reference()?, forward == args.get(3).flag()));
            }
            Kind::ClosedShell | Kind::OpenShell | Kind::ConnectedFaceSet => {
                let faces = args.get(1).references()?;
                return Ok(vec![Shell { id, faces: faces.into_iter().map(|id| (id, forward)).collect() }]);
            }
            // Surfaces on their own.
            _ => return Ok(vec![Shell { id, faces: vec![(id, forward)] }]),
        }
        let mut count = 0;
        for (id, forward) in inner {
            for shell in self.shells(id, forward, depth)? {
                count += shell.faces.len();
                if count > limits::FACES {
                    return Err(What::TooLarge("the number of faces").at(id));
                }
                all.push(shell);
            }
        }
        Ok(all)
    }

    fn face(&mut self, id: Id, mut forward: Forward) -> Result<()> {
        let file = self.decoder.file;
        let mut id = id;
        let mut kind = file.kind(id)?;
        if kind == Kind::OrientedFace {
            let args = file.args(id)?;
            forward = forward == args.get(3).flag();
            id = args.get(2).reference()?;
            kind = file.kind(id)?;
        }
        self.brep.seen.push(id);
        match kind {
            Kind::AdvancedFace | Kind::FaceSurface => {
                let args = file.args(id)?;
                let surface = self.surface(args.get(2).reference()?)?;
                let same = args.get(3).flag() != surface.flipped;
                let loops = self.loops(id, args.get(1).references()?, same)?;
                self.push(id, surface, same, forward, loops);
            }
            Kind::Face => {
                let loops = self.loops(id, file.args(id)?.get(1).references()?, true)?;
                let surface = Arc::new(Surface::new(Shape::Plane(
                    self.plane_of(&loops).ok_or(What::NoFace("it is flat").at(id))?,
                )));
                self.push(id, surface, true, forward, loops);
            }
            Kind::RectangularTrimmedSurface => self.rectangle(id, forward)?,
            Kind::CurveBoundedSurface => self.bounded(id, forward)?,
            // Everything else has to be a surface without an end, such as a whole sphere.
            _ => {
                let surface = self.surface(id)?;
                let same = !surface.flipped;
                self.push(id, surface, same, forward, Vec::new());
            }
        }
        Ok(())
    }

    fn push(&mut self, id: Id, surface: Arc<Surface>, same: bool, forward: Forward, loops: Vec<Loop>) {
        self.brep.faces.push(Face {
            id,
            surface,
            outward: same == forward,
            loops,
            shell: self.brep.shells.len() as u32,
        });
    }

    fn surface(&mut self, id: Id) -> Result<Arc<Surface>> {
        if let Some(surface) = self.surface_of.get(&id) {
            return Ok(surface.clone());
        }
        let surface = Arc::new(self.decoder.surface(id)?);
        self.surface_of.insert(id, surface.clone());
        Ok(surface)
    }

    fn curve(&mut self, id: Id) -> Result<Arc<Curve>> {
        if let Some(curve) = self.curve_of.get(&id) {
            return Ok(curve.clone());
        }
        let curve = Arc::new(self.decoder.curve(id)?);
        self.curve_of.insert(id, curve.clone());
        Ok(curve)
    }

    /// The corner at a `CARTESIAN_POINT` or `VERTEX_POINT`.
    fn corner(&mut self, id: Id) -> Result<u32> {
        let file = self.decoder.file;
        let point = if file.kind(id)? == Kind::VertexPoint { file.args(id)?.get(1).reference()? } else { id };
        if let Some(corner) = self.corner_of.get(&point) {
            return Ok(*corner);
        }
        let corner = self.new_corner(self.decoder.point(point)?);
        self.corner_of.insert(point, corner);
        Ok(corner)
    }

    fn new_corner(&mut self, p: DVec3) -> u32 {
        self.brep.corners.push(p);
        (self.brep.corners.len() - 1) as u32
    }

    fn new_edge(&mut self, edge: Edge) -> u32 {
        self.brep.edges.push(edge);
        (self.brep.edges.len() - 1) as u32
    }

    /// Loops in the direction that the surface has, not the face, unless both are the `same`.
    fn loops(&mut self, face: Id, bounds: Vec<Id>, same: bool) -> Result<Vec<Loop>> {
        let mut loops = Vec::new();
        for bound in bounds {
            let args =
                self.decoder.args_of(bound, &[Kind::FaceBound, Kind::FaceOuterBound], "a bound of a face")?;
            let forward = args.get(2).flag() == same;
            let id = args.get(1).reference()?;
            let mut around = match self.decoder.file.kind(id)? {
                Kind::EdgeLoop => self.edge_loop(id)?,
                Kind::PolyLoop => self.poly_loop(id)?,
                Kind::VertexLoop => {
                    loops.push(Loop::Point);
                    continue;
                }
                _ => return Err(self.decoder.unsupported(id)),
            };
            if around.is_empty() {
                continue;
            }
            self.uses += around.len();
            self.decoder.share.work(around.len()).map_err(|what| what.at(face))?;
            if self.uses > limits::EDGE_USES {
                return Err(What::TooLarge("the number of edges").at(face));
            }
            if !forward {
                around.reverse();
                around.iter_mut().for_each(|(_, forward)| *forward = !*forward);
            }
            loops.push(Loop::Edges(around));
        }
        Ok(loops)
    }

    fn edge_loop(&mut self, id: Id) -> Result<Vec<(u32, Forward)>> {
        let file = self.decoder.file;
        let mut around = Vec::new();
        for id in file.args(id)?.get(1).references()? {
            let args = self.decoder.args_of(id, &[Kind::OrientedEdge], "an edge")?;
            around.push((self.edge(args.get(3).reference()?)?, args.get(4).flag()));
        }
        Ok(self.chained(around))
    }

    /// Puts right what does not go on where the edge before ended, which some programs get wrong.
    fn chained(&self, mut around: Vec<(u32, Forward)>) -> Vec<(u32, Forward)> {
        let ends = |(edge, forward): (u32, Forward)| {
            let [a, b] = self.brep.edges[edge as usize].ends;
            if forward { [a, b] } else { [b, a] }
        };
        let count = around.len();
        let is_chain = |around: &[(u32, Forward)]| {
            (0..count).all(|i| ends(around[i])[1] == ends(around[(i + 1) % count])[0])
        };
        if is_chain(&around) {
            return around;
        }
        let mut fixed = around.clone();
        for i in 1..count {
            let last = ends(fixed[i - 1])[1];
            if ends(fixed[i])[0] != last && ends(fixed[i])[1] == last {
                fixed[i].1 = !fixed[i].1;
            }
        }
        if is_chain(&fixed) {
            around = fixed;
        }
        around
    }

    fn edge(&mut self, id: Id) -> Result<u32> {
        if let Some(edge) = self.edge_of.get(&id) {
            return Ok(*edge);
        }
        let args = self.decoder.args_of(id, &[Kind::EdgeCurve], "an edge with a curve")?;
        let ends = [self.corner(args.get(1).reference()?)?, self.corner(args.get(2).reference()?)?];
        let curve = match args.get(3).reference_opt() {
            Some(curve) => {
                let curve = self.curve(curve)?;
                self.part_between(id, curve, ends, args.get(4).flag())?
            }
            None => None,
        };
        let edge = self.new_edge(Edge { id, ends, curve });
        self.edge_of.insert(id, edge);
        Ok(edge)
    }

    /// Finds where an edge is on its curve.
    fn part_between(
        &self,
        id: Id,
        curve: Arc<Curve>,
        ends: [u32; 2],
        forward: Forward,
    ) -> Result<Option<(Arc<Curve>, [f64; 2])>> {
        if matches!(*curve, Curve::Line { .. }) {
            return Ok(None);
        }
        let [a, b] = ends.map(|end| self.brep.corners[end as usize]);
        let work = 1 + curve.breaks().len().min(4000) / 4;
        self.decoder.share.work(work * curve.cost()).map_err(|what| what.at(id))?;
        let [mut start, mut end] = [curve.nearest(a), curve.nearest(b)];
        for (t, p) in [(start, a), (end, b)] {
            let gap = (curve.eval(t).0 - p).length();
            // Not a matter of tolerance any more. The edge would jump.
            if !(gap < 0.1 + 0.01 * (a - b).length()) {
                return Err(What::Invalid("the ends of the edge are not on its curve").at(id));
            }
        }
        if let Some(period) = curve.period() {
            let turn = if forward { end - start } else { start - end };
            let mut turn = turn - period * (turn / period).floor();
            let is_around = turn < 1e-9 * period || turn > period * (1.0 - 1e-9);
            if ends[0] == ends[1] {
                turn = period;
            } else if is_around {
                // Two corners at almost the same place are the ends of a tiny edge and not of one all around.
                turn = if turn < 0.5 * period { turn } else { turn - period };
            }
            end = if forward { start + turn } else { start - turn };
        } else if ends[0] == ends[1] {
            // Ends at the same corner, but the curve does not say so.
            if let Some([low, high]) = curve.domain()
                && (curve.eval(low).0 - curve.eval(high).0).length() < 0.1
            {
                [start, end] = if forward { [low, high] } else { [high, low] };
            }
        }
        Ok((start != end).then_some((curve, [start, end])))
    }

    fn poly_loop(&mut self, id: Id) -> Result<Vec<(u32, Forward)>> {
        let points = self.decoder.file.args(id)?.get(1).references()?;
        let mut corners = points.into_iter().map(|id| self.corner(id)).collect::<Result<Vec<_>>>()?;
        corners.dedup();
        if corners.len() > 1 && corners.first() == corners.last() {
            corners.pop();
        }
        if corners.len() < 3 {
            return Err(What::Invalid("the outline has less than three points").at(id));
        }
        let next = corners.iter().skip(1).chain(&corners[..1]);
        let sides: Vec<[u32; 2]> = corners.iter().zip(next).map(|(a, b)| [*a, *b]).collect();
        Ok(sides.into_iter().map(|side| self.straight(id, side)).collect())
    }

    fn straight(&mut self, id: Id, [a, b]: [u32; 2]) -> (u32, Forward) {
        let ends = [a.min(b), a.max(b)];
        let edge = match self.line_of.get(&ends) {
            Some(edge) => *edge,
            None => {
                let edge = self.new_edge(Edge { id, ends, curve: None });
                self.line_of.insert(ends, edge);
                edge
            }
        };
        (edge, a < b)
    }

    /// The plane of a face that does not name one.
    fn plane_of(&self, loops: &[Loop]) -> Option<Frame> {
        let mut best: Option<(DVec3, DVec3)> = None;
        for around in loops {
            let Loop::Edges(around) = around else { continue };
            let start = |(edge, forward): &(u32, Forward)| {
                self.brep.corners[self.brep.edges[*edge as usize].ends[usize::from(!forward)] as usize]
            };
            let first = start(around.first()?);
            let points = around.iter().map(|side| start(side) - first);
            let next = around.iter().cycle().skip(1).map(|side| start(side) - first);
            let normal: DVec3 = points.zip(next).map(|(a, b)| a.cross(b)).sum();
            if best.is_none_or(|(_, n)| normal.length_squared() > n.length_squared()) {
                best = Some((first, normal));
            }
        }
        best.filter(|(_, normal)| normal.length() > 0.0).map(|(p, normal)| Frame::new(p, normal, None))
    }

    /// A part of a surface from one parameter to another in both directions.
    fn rectangle(&mut self, id: Id, forward: Forward) -> Result<()> {
        let args = self.decoder.file.args(id)?;
        let base = args.get(1).reference()?;
        let surface = self.surface(base)?;
        let units = match &surface.shape {
            Shape::Plane(_) => [self.decoder.length; 2],
            Shape::Cylinder { .. } | Shape::Cone { .. } => [self.decoder.angle, self.decoder.length],
            Shape::Sphere { .. } | Shape::Torus { .. } => [self.decoder.angle; 2],
            _ => [1.0; 2],
        };
        // The parameters in the file are those of the surface before it was made simpler.
        if surface.flipped {
            return Err(self.decoder.unsupported(id));
        }
        let mut ends = [0.0; 4];
        for (i, end) in ends.iter_mut().enumerate() {
            *end = args.get(2 + i).real()? * units[i / 2];
        }
        let mut same = true;
        let [mut u, mut v] = [[ends[0], ends[1]], [ends[2], ends[3]]];
        for (range, (period, sense)) in
            [&mut u, &mut v].into_iter().zip(surface.periods.into_iter().zip([args.get(6), args.get(7)]))
        {
            if !sense.flag() {
                range.swap(0, 1);
                same = !same;
            }
            if let Some(period) = period
                && range[1] <= range[0]
            {
                range[1] += period * ((range[0] - range[1]) / period).floor() + period;
            }
            if range[1] < range[0] {
                range.swap(0, 1);
            }
            if range[1] - range[0] < 1e-12 {
                return Err(What::NoFace("it is flat").at(id));
            }
        }
        let is_whole =
            |i: usize, r: [f64; 2]| surface.periods[i].is_some_and(|p| r[1] - r[0] > p * (1.0 - 1e-9));
        let whole = [is_whole(0, u), is_whole(1, v)];
        let line = |from: [f64; 2], to: [f64; 2]| {
            let (a, b) = (DVec3::new(from[0], from[1], 0.0), DVec3::new(to[0], to[1], 0.0));
            Curve::OnSurface { surface: surface.clone(), curve: Box::new(Curve::Polyline(vec![a, b])) }
        };
        let mut loops = Vec::new();
        let places = [[u[0], v[0]], [u[1], v[0]], [u[1], v[1]], [u[0], v[1]]];
        let corners = places.map(|[u, v]| self.new_corner(surface.eval(u, v).0));
        let side = |reader: &mut Self, i: usize, ends: [u32; 2]| {
            let curve = Arc::new(line(places[i], places[(i + 1) % 4]));
            let is_point =
                (0..=4).all(|k| (curve.eval(f64::from(k) / 4.0).0 - curve.eval(0.0).0).length() < 1e-6);
            (!is_point).then(|| (reader.new_edge(Edge { id, ends, curve: Some((curve, [0.0, 1.0])) }), true))
        };
        match whole {
            [true, true] => {}
            [true, false] => {
                loops.extend(side(self, 0, [corners[0]; 2]).map(|s| Loop::Edges(vec![s])));
                loops.extend(side(self, 2, [corners[2]; 2]).map(|s| Loop::Edges(vec![s])));
            }
            [false, true] => {
                loops.extend(side(self, 1, [corners[1]; 2]).map(|s| Loop::Edges(vec![s])));
                loops.extend(side(self, 3, [corners[3]; 2]).map(|s| Loop::Edges(vec![s])));
            }
            [false, false] => {
                let mut around = Vec::new();
                for i in 0..4 {
                    around.extend(side(self, i, [corners[i], corners[(i + 1) % 4]]));
                }
                loops.push(Loop::Edges(around));
            }
        }
        self.push(id, surface, same, forward, loops);
        Ok(())
    }

    /// A surface with curves around it, which may be shared with other surfaces but do not say so.
    fn bounded(&mut self, id: Id, forward: Forward) -> Result<()> {
        let args = self.decoder.file.args(id)?;
        let surface = self.surface(args.get(1).reference()?)?;
        let mut loops = Vec::new();
        for boundary in args.get(2).references()? {
            let curve = self.curve(boundary)?;
            let Some([start, end]) = curve.domain().or(curve.period().map(|p| [0.0, p])) else {
                return Err(What::Expected("a curve that ends").at(boundary));
            };
            if (curve.eval(start).0 - curve.eval(end).0).length() > 0.1 {
                return Err(What::Invalid("the outline is open").at(boundary));
            }
            let corner = self.new_corner(curve.eval(start).0);
            let edge =
                self.new_edge(Edge { id: boundary, ends: [corner; 2], curve: Some((curve, [start, end])) });
            loops.push(Loop::Edges(vec![(edge, true)]));
        }
        if args.get(3).flag() || loops.is_empty() {
            // Up to where the surface itself ends.
            return Err(self.decoder.unsupported(id));
        }
        let same = !surface.flipped;
        self.push(id, surface, same, forward, loops);
        Ok(())
    }
}
