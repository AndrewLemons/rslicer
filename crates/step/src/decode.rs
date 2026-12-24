//! Reads curves and surfaces from their instances.

use std::sync::Arc;

use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};

use crate::budget::Share;
use crate::curve::{Curve, Frame};
use crate::error::{Problem, What};
use crate::limits;
use crate::nurbs::{Knots, Spline, SplineSurface, weighted};
use crate::p21::{Arg, Args, File, Id, Kind};
use crate::surface::{self, MAX_CONE, Shape, Surface};

/// Reads the geometry of one representation, whose units it knows.
#[derive(Clone, Copy)]
pub struct Decoder<'a> {
    pub file: &'a File<'a>,
    /// Size of the unit of length in mm.
    pub length: f64,
    /// Size of the unit of angles in radians.
    pub angle: f64,
    pub share: &'a Share<'a>,
}

type Result<T> = std::result::Result<T, Problem>;

impl<'a> Decoder<'a> {
    fn charge(&self, points: usize, id: Id) -> Result<()> {
        self.share.control_points(points).map_err(|what| what.at(id))
    }

    pub fn unsupported(&self, id: Id) -> Problem {
        What::Unsupported(self.file.keyword(id)).at(id)
    }

    /// Checks the type of an instance before giving its attributes.
    pub fn args_of(&self, id: Id, kinds: &[Kind], wanted: &'static str) -> Result<Args<'a>> {
        let kind = self.file.kind(id)?;
        if kinds.contains(&kind) { self.file.args(id) } else { Err(What::Expected(wanted).at(id)) }
    }

    fn numbers(&self, id: Id, arg: Arg<'a>) -> Result<DVec3> {
        let n = arg.reals()?;
        match n[..] {
            [x, y] => Ok(DVec3::new(x, y, 0.0)),
            [x, y, z] => Ok(DVec3::new(x, y, z)),
            _ => Err(What::Expected("three coordinates").at(id)),
        }
    }

    fn point_with(&self, id: Id, unit: f64) -> Result<DVec3> {
        let args = self.args_of(id, &[Kind::CartesianPoint], "a point")?;
        let p = self.numbers(id, args.get(1))? * unit;
        // Points of curves can be far away, but not where nothing can be calculated any more.
        if p.abs().max_element() < 1e3 * limits::SIZE {
            Ok(p)
        } else {
            Err(What::TooLarge("a coordinate").at(id))
        }
    }

    pub fn point(&self, id: Id) -> Result<DVec3> {
        self.point_with(id, self.length)
    }

    pub fn direction(&self, id: Id) -> Result<DVec3> {
        let args = self.args_of(id, &[Kind::Direction], "a direction")?;
        self.numbers(id, args.get(1))
    }

    fn optional_direction(&self, arg: Arg<'a>) -> Result<Option<DVec3>> {
        arg.reference_opt().map(|id| self.direction(id)).transpose()
    }

    pub fn frame(&self, id: Id) -> Result<Frame> {
        self.frame_with(id, self.length)
    }

    fn frame_with(&self, id: Id, unit: f64) -> Result<Frame> {
        let kind = self.file.kind(id)?;
        let kinds = [Kind::Axis2Placement3d, Kind::Axis2Placement2d, Kind::Axis1Placement];
        let args = self.args_of(id, &kinds, "a placement")?;
        let origin = self.point_with(args.get(1).reference()?, unit)?;
        let second = self.optional_direction(args.get(2))?;
        Ok(match kind {
            Kind::Axis2Placement3d => {
                let x = self.optional_direction(args.get(3))?;
                Frame::new(origin, second.unwrap_or(DVec3::Z), x)
            }
            Kind::Axis1Placement => Frame::new(origin, second.unwrap_or(DVec3::Z), None),
            _ => Frame::new(origin, DVec3::Z, second),
        })
    }

    /// The operator that a replica or a mapped item is made with, which can scale and mirror.
    pub fn operator(&self, id: Id) -> Result<DAffine3> {
        let args = match self.file.kind(id)? {
            Kind::CartesianTransformationOperator3d | Kind::CartesianTransformationOperator2d => {
                self.file.args(id)?
            }
            Kind::Axis2Placement3d => return Ok(self.frame(id)?.affine()),
            Kind::Complex => {
                let part = self.file.part(id, Kind::CartesianTransformationOperator)?;
                part.ok_or_else(|| self.unsupported(id))?
            }
            _ => return Err(self.unsupported(id)),
        };
        // The simple form has the name of the item and that of the operator in front.
        let first =
            (0..args.len()).find(|i| args.get(*i).text().is_empty() && !is_name(&args.get(*i))).unwrap_or(0);
        let x = self.optional_direction(args.get(first))?.unwrap_or(DVec3::X);
        let y = self.optional_direction(args.get(first + 1))?.unwrap_or(DVec3::Y);
        let origin = self.point(args.get(first + 2).reference()?)?;
        let scale = args.get(first + 3).real().unwrap_or(1.0);
        let own = self.file.part(id, Kind::CartesianTransformationOperator3d)?;
        let z = match own.filter(|_| self.file.kind(id) == Ok(Kind::Complex)) {
            Some(own) => self.optional_direction(own.get(0))?,
            None => self.optional_direction(args.get(first + 4))?,
        };
        let x = x.try_normalize().unwrap_or(DVec3::X);
        let frame = Frame::new(origin, z.unwrap_or(x.cross(y)), Some(x));
        let side = if frame.y.dot(y) < 0.0 { -1.0 } else { 1.0 };
        if !(1e-6..1e6).contains(&scale) {
            return Err(What::Invalid("the scale is out of range").at(id));
        }
        let matrix =
            DMat3::from_cols(frame.x, frame.y * side, frame.z) * DMat3::from_diagonal(DVec3::splat(scale));
        Ok(DAffine3::from_mat3_translation(matrix, origin))
    }

    fn radius(&self, id: Id, arg: Arg<'a>, unit: f64) -> Result<f64> {
        let radius = arg.real()? * unit;
        if radius > 1e-9 && radius < 1e6 * limits::SIZE {
            Ok(radius)
        } else {
            Err(What::Invalid("a radius is out of range").at(id))
        }
    }

    pub fn curve(&self, id: Id) -> Result<Curve> {
        self.curve_with(id, self.length, limits::NESTING)
    }

    /// Curves in the parameters of surfaces have no unit of their own.
    fn curve_with(&self, id: Id, unit: f64, depth: usize) -> Result<Curve> {
        let depth = depth.checked_sub(1).ok_or(What::TooDeep.at(id))?;
        let kind = self.file.kind(id)?;
        if kind == Kind::Complex {
            let parts = self.file.parts(id)?;
            let has = |kind: Kind| parts.iter().find(|(k, _)| *k == kind).map(|(_, args)| args);
            if has(Kind::BSplineCurve).is_some() {
                return self.spline(id, unit, &parts);
            }
            if let Some(args) = has(Kind::SurfaceCurve) {
                return self.curve_with(args.get(0).reference()?, unit, depth);
            }
            return Err(self.unsupported(id));
        }
        let args = self.file.args(id)?;
        let frame = || self.frame_with(args.get(1).reference()?, unit);
        let inner = |index: usize| self.curve_with(args.get(index).reference()?, unit, depth);
        let curve = match kind {
            Kind::Line => {
                let origin = self.point_with(args.get(1).reference()?, unit)?;
                let id = args.get(2).reference()?;
                let vector = self.args_of(id, &[Kind::Vector], "a vector")?;
                let direction = self.direction(vector.get(1).reference()?)?.normalize_or_zero();
                let direction = direction * vector.get(2).real()? * unit;
                if !(direction.length() > 0.0) {
                    return Err(What::Invalid("the line has no direction").at(id));
                }
                Curve::Line { origin, direction }
            }
            Kind::Circle => {
                Curve::Ellipse { frame: frame()?, radii: [self.radius(id, args.get(2), unit)?; 2] }
            }
            Kind::Ellipse | Kind::Hyperbola => {
                let radii = [self.radius(id, args.get(2), unit)?, self.radius(id, args.get(3), unit)?];
                let frame = frame()?;
                if kind == Kind::Ellipse {
                    Curve::Ellipse { frame, radii }
                } else {
                    Curve::Hyperbola { frame, radii }
                }
            }
            Kind::Parabola => {
                let focus = args.get(2).real()? * unit;
                if !(focus.abs() > 1e-9) {
                    return Err(What::Invalid("the parabola has no size").at(id));
                }
                Curve::Parabola { frame: frame()?, focus }
            }
            Kind::Polyline => {
                let points = self.points(args.get(1), unit)?;
                if points.len() < 2 {
                    return Err(What::Invalid("the line has less than two points").at(id));
                }
                Curve::Polyline(points)
            }
            Kind::BSplineCurveWithKnots
            | Kind::BezierCurve
            | Kind::UniformCurve
            | Kind::QuasiUniformCurve => self.spline(id, unit, &[(kind, args)])?,
            Kind::SurfaceCurve | Kind::SeamCurve | Kind::IntersectionCurve | Kind::BoundedSurfaceCurve => {
                inner(1)?
            }
            Kind::TrimmedCurve => {
                let curve = inner(1)?;
                let ends = self.trims(id, &args, &curve, unit)?;
                Curve::Chain(vec![(curve, ends)])
            }
            Kind::CompositeCurve
            | Kind::CompositeCurveOnSurface
            | Kind::BoundaryCurve
            | Kind::OuterBoundaryCurve => {
                let mut pieces = Vec::new();
                for segment in args.get(1).references()? {
                    // A piece is as large as a few points, and the same one can be used again and again.
                    self.charge(8, id)?;
                    let segment =
                        self.args_of(segment, &[Kind::CompositeCurveSegment], "a segment of a curve")?;
                    let piece = segment.get(2).reference()?;
                    let curve = self.curve_with(piece, unit, depth)?;
                    let [start, end] = curve.domain().ok_or(What::Expected("a curve that ends").at(piece))?;
                    pieces.push((curve, if segment.get(1).flag() { [start, end] } else { [end, start] }));
                }
                if pieces.is_empty() {
                    return Err(What::Invalid("the curve is empty").at(id));
                }
                Curve::Chain(pieces)
            }
            Kind::Pcurve => {
                let surface = Arc::new(self.surface_with(args.get(1).reference()?, depth)?);
                let curve = self.parameter_curve(args.get(2).reference()?, depth)?;
                if surface.flipped || !has_standard_parameters(&surface) {
                    return Err(self.unsupported(id));
                }
                Curve::OnSurface { curve: Box::new(self.in_units(&surface, curve)), surface }
            }
            Kind::OffsetCurve3d => Curve::Offset {
                curve: Box::new(inner(1)?),
                distance: args.get(2).real()? * unit,
                direction: self.direction(args.get(4).reference()?)?.normalize_or_zero(),
            },
            Kind::CurveReplica => {
                Curve::Moved { curve: Box::new(inner(1)?), by: self.operator(args.get(2).reference()?)? }
            }
            _ => return Err(self.unsupported(id)),
        };
        if curve.cost() > limits::COST { Err(What::TooDeep.at(id)) } else { Ok(curve) }
    }

    /// The curve of a `DEFINITIONAL_REPRESENTATION`.
    fn parameter_curve(&self, id: Id, depth: usize) -> Result<Curve> {
        let kinds = [Kind::DefinitionalRepresentation, Kind::Representation];
        let args = self.args_of(id, &kinds, "a curve in parameters")?;
        let items = args.get(1).references()?;
        let first = items.first().ok_or(What::Expected("a curve in parameters").at(id))?;
        self.curve_with(*first, 1.0, depth)
    }

    /// Scales the parameters that are lengths or angles.
    fn in_units(&self, surface: &Surface, curve: Curve) -> Curve {
        let scale = match &surface.shape {
            Shape::Plane(_) => [self.length; 2],
            Shape::Cylinder { .. } | Shape::Cone { .. } => [self.angle, self.length],
            Shape::Sphere { .. } | Shape::Torus { .. } => [self.angle; 2],
            _ => return curve,
        };
        Curve::Moved { curve: Box::new(curve), by: DAffine3::from_scale(DVec3::new(scale[0], scale[1], 1.0)) }
    }

    fn points(&self, list: Arg<'a>, unit: f64) -> Result<Vec<DVec3>> {
        let ids = list.references()?;
        self.charge(ids.len(), ids.first().copied().unwrap_or(Id(0)))?;
        ids.into_iter().map(|id| self.point_with(id, unit)).collect()
    }

    /// Where a trimmed curve starts and ends.
    fn trims(&self, id: Id, args: &Args<'a>, curve: &Curve, unit: f64) -> Result<[f64; 2]> {
        let by_point = args.get(5).word() == b"CARTESIAN";
        let trim = |index: usize| -> Result<f64> {
            let list = args.get(index).list()?;
            let point = list.iter().find_map(|item| item.reference_opt());
            let number = list.iter().find_map(|item| item.real().ok());
            match (point, number) {
                (Some(point), number) if by_point || number.is_none() => {
                    Ok(curve.nearest(self.point_with(point, unit)?))
                }
                (_, Some(number)) => Ok(match curve {
                    Curve::Ellipse { .. } => number * self.angle,
                    _ => number,
                }),
                _ => Err(What::Expected("where the curve ends").at(id)),
            }
        };
        let [start, mut end] = [trim(2)?, trim(3)?];
        let forward = args.get(4).flag();
        if let Some(period) = curve.period() {
            // Always more than nothing, so that the same place twice is once around.
            let turn = if forward { end - start } else { start - end };
            let turn = turn - period * (turn / period - 1e-9).floor();
            end = if forward { start + turn } else { start - turn };
        }
        if !(end - start).is_normal() || (end - start).abs() > 1e12 {
            return Err(What::Invalid("the curve is empty").at(id));
        }
        Ok([start, end])
    }

    fn spline(&self, id: Id, unit: f64, parts: &[(Kind, Args<'a>)]) -> Result<Curve> {
        let find = |kinds: &[Kind]| parts.iter().find(|(kind, _)| kinds.contains(kind));
        // Instances of a single type have a name in front, and all attributes in one list.
        let single = parts.len() == 1;
        let (base, first) =
            if single { (&parts[0], 1) } else { (find(&[Kind::BSplineCurve]).unwrap_or(&parts[0]), 0) };
        let degree = base.1.get(first).count()?;
        let points = self.points(base.1.get(first + 1), unit)?;
        let count = points.len();
        let knots = match find(&[Kind::BSplineCurveWithKnots]) {
            Some((_, args)) => {
                let at = if single { 6 } else { 0 };
                Knots::new(degree, count, &args.get(at + 1).reals()?, &args.get(at).counts()?)
            }
            None if find(&[Kind::BezierCurve]).is_some() => Knots::clamped(degree, count, degree),
            None if find(&[Kind::UniformCurve]).is_some() => Knots::uniform(degree, count),
            None => Knots::clamped(degree, count, 1),
        };
        let weights = find(&[Kind::RationalBSplineCurve]).map(|(_, args)| args.get(0).reals()).transpose()?;
        let spline = knots.and_then(|knots| Spline::new(knots, weighted(points, weights)?));
        spline.map(Curve::Spline).map_err(|what| what.at(id))
    }

    fn spline_surface(&self, id: Id, parts: &[(Kind, Args<'a>)]) -> Result<Shape> {
        let find = |kinds: &[Kind]| parts.iter().find(|(kind, _)| kinds.contains(kind));
        let single = parts.len() == 1;
        let (base, first) =
            if single { (&parts[0], 1) } else { (find(&[Kind::BSplineSurface]).unwrap_or(&parts[0]), 0) };
        let degrees = [base.1.get(first).count()?, base.1.get(first + 1).count()?];
        // The file has a list for each `u`, but here all points of the first `v` come first.
        let rows = base.1.get(first + 2).list()?;
        let rows = rows.iter().map(|row| row.references()).collect::<Result<Vec<_>>>()?;
        let (nu, nv) = (rows.len(), rows.first().map_or(0, Vec::len));
        if rows.iter().any(|row| row.len() != nv) || nu.saturating_mul(nv) > limits::CONTROL_POINTS {
            return Err(What::Invalid("the net of the spline is not a rectangle, or too large").at(id));
        }
        self.charge(nu * nv, id)?;
        let by_v = |j: usize| rows.iter().map(move |row| row[j]);
        let points = (0..nv).flat_map(by_v).map(|id| self.point(id)).collect::<Result<Vec<_>>>()?;
        let counts = [nu, nv];
        let all = |knots: &dyn Fn(usize) -> std::result::Result<Knots, What>| -> Result<[Knots; 2]> {
            Ok([knots(0).map_err(|e| e.at(id))?, knots(1).map_err(|e| e.at(id))?])
        };
        let [u, v] = match find(&[Kind::BSplineSurfaceWithKnots]) {
            Some((_, args)) => {
                let at = if single { 8 } else { 0 };
                let repeats = [args.get(at).counts()?, args.get(at + 1).counts()?];
                let knots = [args.get(at + 2).reals()?, args.get(at + 3).reals()?];
                all(&|i| Knots::new(degrees[i], counts[i], &knots[i], &repeats[i]))?
            }
            None if find(&[Kind::BezierSurface]).is_some() => {
                all(&|i| Knots::clamped(degrees[i], counts[i], degrees[i]))?
            }
            None if find(&[Kind::UniformSurface]).is_some() => {
                all(&|i| Knots::uniform(degrees[i], counts[i]))?
            }
            None => all(&|i| Knots::clamped(degrees[i], counts[i], 1))?,
        };
        let weights = match find(&[Kind::RationalBSplineSurface]) {
            Some((_, args)) => {
                let by_u = args.get(0).reals()?;
                if by_u.len() != nu * nv {
                    return Err(What::Invalid("the weights of the spline are not right").at(id));
                }
                Some((0..nv).flat_map(|j| (0..nu).map(move |i| i * nv + j)).map(|i| by_u[i]).collect())
            }
            None => None,
        };
        let points = weighted(points, weights).and_then(|points| SplineSurface::new(u, v, points));
        points.map(Shape::Spline).map_err(|what| what.at(id))
    }

    pub fn surface(&self, id: Id) -> Result<Surface> {
        self.surface_with(id, limits::NESTING)
    }

    fn surface_with(&self, id: Id, depth: usize) -> Result<Surface> {
        let depth = depth.checked_sub(1).ok_or(What::TooDeep.at(id))?;
        let kind = self.file.kind(id)?;
        if kind == Kind::Complex {
            let parts = self.file.parts(id)?;
            if parts.iter().any(|(kind, _)| *kind == Kind::BSplineSurface) {
                return self.spline_surface(id, &parts).map(Surface::new);
            }
            return Err(self.unsupported(id));
        }
        let args = self.file.args(id)?;
        let frame = || self.frame(args.get(1).reference()?);
        let radius = |index: usize| self.radius(id, args.get(index), self.length);
        let shape = match kind {
            Kind::Plane => Shape::Plane(frame()?),
            Kind::CylindricalSurface => Shape::Cylinder { frame: frame()?, radius: radius(2)? },
            Kind::ConicalSurface => {
                let radius = args.get(2).real()? * self.length;
                let angle = args.get(3).real()? * self.angle;
                if !(0.0..1e6 * limits::SIZE).contains(&radius) || !(angle.abs() < MAX_CONE) {
                    return Err(What::Invalid("the cone is flat or too large").at(id));
                }
                surface::cone(frame()?, radius, angle)
            }
            Kind::SphericalSurface => Shape::Sphere { frame: frame()?, radius: radius(2)? },
            Kind::ToroidalSurface | Kind::DegenerateToroidalSurface => {
                let major = args.get(2).real()? * self.length;
                if !(0.0..1e6 * limits::SIZE).contains(&major) {
                    return Err(What::Invalid("a radius is out of range").at(id));
                }
                let inner = kind == Kind::DegenerateToroidalSurface && !args.get(4).flag();
                Shape::Torus { frame: frame()?, major, minor: radius(3)?, inner }
            }
            Kind::BSplineSurfaceWithKnots
            | Kind::BezierSurface
            | Kind::UniformSurface
            | Kind::QuasiUniformSurface => self.spline_surface(id, &[(kind, args)])?,
            Kind::SurfaceOfLinearExtrusion => {
                let curve = self.curve_with(args.get(1).reference()?, self.length, depth)?;
                let vector = self.args_of(args.get(2).reference()?, &[Kind::Vector], "a vector")?;
                let direction = self.direction(vector.get(1).reference()?)?.normalize_or_zero();
                let direction = direction * vector.get(2).real()? * self.length;
                if !(direction.length() > 1e-12) {
                    return Err(What::Invalid("the extrusion has no direction").at(id));
                }
                Shape::Extrusion { curve, direction }
            }
            Kind::SurfaceOfRevolution => {
                let curve = self.curve_with(args.get(1).reference()?, self.length, depth)?;
                let frame = self.frame(args.get(2).reference()?)?;
                let domain = curve.domain().or(curve.period().map(|p| [0.0, p])).unwrap_or([-1e3, 1e3]);
                Shape::Revolution { curve, frame, domain }
            }
            Kind::OffsetSurface => {
                let base = self.surface_with(args.get(1).reference()?, depth)?;
                let distance = args.get(2).real()? * self.length;
                if !(distance.abs() < limits::SIZE) {
                    return Err(What::Invalid("the offset is too large").at(id));
                }
                offset(base, distance).ok_or(What::Invalid("nothing is left of the surface").at(id))?
            }
            Kind::RectangularTrimmedSurface | Kind::CurveBoundedSurface => {
                return self.surface_with(args.get(1).reference()?, depth);
            }
            Kind::SurfaceReplica => {
                let base = self.surface_with(args.get(1).reference()?, depth)?;
                return Ok(surface::moved(base, self.operator(args.get(2).reference()?)?));
            }
            _ => return Err(self.unsupported(id)),
        };
        if shape.cost() > limits::COST {
            return Err(What::TooDeep.at(id));
        }
        Ok(Surface::simplified(shape))
    }
}

/// Whether the file means the same as we do with the parameters.
fn has_standard_parameters(surface: &Surface) -> bool {
    !matches!(surface.shape, Shape::Offset { .. } | Shape::Moved { .. })
}

fn is_name(arg: &Arg) -> bool {
    arg.reference_opt().is_none() && !arg.is_null()
}

/// Offsets of simple surfaces are simple too. The distance is along the normal of the surface in the file.
fn offset(base: Surface, distance: f64) -> Option<Shape> {
    let distance = if base.flipped { -distance } else { distance };
    let plain = !base.flipped;
    let grown = |radius: f64| (radius + distance > 1e-9).then_some(radius + distance);
    Some(match base.shape {
        Shape::Plane(frame) if plain => {
            Shape::Plane(Frame { origin: frame.origin + frame.z * distance, ..frame })
        }
        Shape::Cylinder { frame, radius } if plain => Shape::Cylinder { frame, radius: grown(radius)? },
        Shape::Sphere { frame, radius } if plain => Shape::Sphere { frame, radius: grown(radius)? },
        Shape::Torus { frame, major, minor, inner } if plain => {
            Shape::Torus { frame, major, minor: grown(minor)?, inner }
        }
        _ => Shape::Offset { base: Box::new(base), distance },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with<T>(body: &str, check: impl FnOnce(Decoder) -> T) -> T {
        let text = format!("ISO-10303-21;HEADER;ENDSEC;DATA;{body}ENDSEC;END-ISO-10303-21;");
        let file = File::open(text.as_bytes(), &|| Ok(())).unwrap();
        let budget = crate::budget::Budget::default();
        check(Decoder { file: &file, length: 25.4, angle: 1f64.to_radians(), share: &budget.share() })
    }

    const PLACE: &str = "#1=CARTESIAN_POINT('',(1.,0.,0.));#2=DIRECTION('',(0.,0.,1.));#3=DIRECTION('',(1.,0.,0.));\
        #4=AXIS2_PLACEMENT_3D('',#1,#2,#3);";

    #[test]
    fn lengths_and_angles_have_units() {
        let body = format!(
            "{PLACE}#5=CONICAL_SURFACE('',#4,2.,45.);#6=TRIMMED_CURVE('',#7,(PARAMETER_VALUE(0.)),\
            (PARAMETER_VALUE(90.)),.T.,.PARAMETER.);#7=CIRCLE('',#4,1.);"
        );
        with(&body, |decoder| {
            let Shape::Cone { radius, slope, .. } = decoder.surface(Id(5)).unwrap().shape else { panic!() };
            assert!((radius - 50.8).abs() < 1e-9 && (slope - 1.0).abs() < 1e-9);
            let arc = decoder.curve(Id(6)).unwrap();
            assert!((arc.eval(1.0).0 - DVec3::new(25.4, 25.4, 0.0)).length() < 1e-9);
        });
    }

    #[test]
    fn splines_come_in_two_forms() {
        let points: String =
            (0..6).map(|i| format!("#{}=CARTESIAN_POINT('',({}.,{}.,0.));", 10 + i, i / 2, i % 2)).collect();
        let body = format!(
            "{points}#1=B_SPLINE_SURFACE_WITH_KNOTS('',2,1,((#10,#11),(#12,#13),(#14,#15)),.UNSPECIFIED.,.F.,.F.,.F.,\
             (3,3),(2,2),(0.,1.),(0.,2.),.UNSPECIFIED.);\
             #2=(BOUNDED_SURFACE()B_SPLINE_SURFACE(2,1,((#10,#11),(#12,#13),(#14,#15)),.UNSPECIFIED.,.F.,.F.,.F.)\
             B_SPLINE_SURFACE_WITH_KNOTS((3,3),(2,2),(0.,1.),(0.,2.),.UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()\
             RATIONAL_B_SPLINE_SURFACE(((1.,1.),(1.,1.),(1.,1.)))REPRESENTATION_ITEM('')SURFACE());\
             #3=B_SPLINE_SURFACE_WITH_KNOTS('',2,1,((#10,#11),(#12,#13),(#14)),.U.,.F.,.F.,.F.,(3,3),(2,2),(0.,1.),(0.,2.),.U.);\
             #4=B_SPLINE_CURVE_WITH_KNOTS('',2,(#10,#11,#12),.U.,.F.,.F.,(3,99999999999),(0.,1.),.U.);"
        );
        with(&body, |decoder| {
            for id in [1, 2] {
                let surface = decoder.surface(Id(id)).unwrap();
                let p = surface.eval(0.5, 1.0).0;
                assert!((p - DVec3::new(25.4, 12.7, 0.0)).length() < 1e-9, "{p}");
            }
            assert!(decoder.surface(Id(3)).is_err() && decoder.curve(Id(4)).is_err());
        });
    }

    #[test]
    fn circles_of_references_end() {
        let body = "#1=OFFSET_SURFACE('',#1,1.,.F.);#2=CURVE_REPLICA('',#3,#9);#3=SURFACE_CURVE('',#2,(),.CURVE_3D.);\
            #9=CARTESIAN_TRANSFORMATION_OPERATOR_3D('','',$,$,#10,1.,$);#10=CARTESIAN_POINT('',(0.,0.,1E99));#4=BLOCK('');";
        with(body, |decoder| {
            assert_eq!(decoder.surface(Id(1)).unwrap_err().what, What::TooDeep);
            assert_eq!(decoder.curve(Id(2)).unwrap_err().what, What::TooDeep);
            assert_eq!(decoder.surface(Id(4)).unwrap_err().what, What::Unsupported("BLOCK".into()));
            assert_eq!(decoder.point(Id(10)).unwrap_err().what, What::TooLarge("a coordinate"));
            assert_eq!(decoder.point(Id(77)).unwrap_err().what, What::Missing);
        });
    }

    #[test]
    fn operators_mirror_and_scale() {
        let body = format!(
            "{PLACE}#6=DIRECTION('',(0.,-1.,0.));\
            #5=CARTESIAN_TRANSFORMATION_OPERATOR_3D('','',#3,#6,#1,2.,#2);\
            #7=(CARTESIAN_TRANSFORMATION_OPERATOR(#3,#6,#1,2.)CARTESIAN_TRANSFORMATION_OPERATOR_3D(#2)\
            GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''));"
        );
        with(&body, |decoder| {
            for id in [5, 7] {
                let p = decoder.operator(Id(id)).unwrap().transform_point3(DVec3::new(1.0, 1.0, 1.0));
                assert!((p - DVec3::new(27.4, -2.0, 2.0)).length() < 1e-9, "{p}");
            }
        });
    }
}
