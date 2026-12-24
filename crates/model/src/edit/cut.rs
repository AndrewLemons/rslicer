//! Cutting an object in two.

use std::f64::consts::PI;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3};
use rslicer_geometry::{Aabb, TransformExt};
use rslicer_mesh::{Connector, ConnectorKind, Dovetail, Monitor, Plane, cut_dovetail};

use super::boolean::placed;
use super::{EditError, about, place_on_face};
use crate::paint;
use crate::shared::unique;
use crate::{
    BrimEar, CutGroup, CutRole, Instance, InstanceId, Object, ObjectId, Origin, Painting, Part,
    PartConnector, PartId, PartKind,
};

/// How to cut an object, as seen in one of its copies.
#[derive(Clone, Debug)]
pub struct Cut {
    /// The cut plane: its XY plane, with the upper side towards Z. In the coordinates of the plate.
    pub frame: DAffine3,
    /// What to do with each side, or `None` to throw it away.
    pub upper: Option<SideOptions>,
    pub lower: Option<SideOptions>,
    /// Keep both sides in one object, as parts named A and B, instead of making two objects.
    pub as_parts: bool,
    /// Pins across the cut.
    pub connectors: Vec<PlacedConnector>,
    /// Cut along a joint that runs along the Y axis of the frame, instead of flat.
    pub dovetail: Option<Dovetail>,
}

/// How a side of a cut ends up on the plate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SideOptions {
    /// With the cut face down.
    pub on_cut: bool,
    /// Upside down.
    pub flipped: bool,
}

/// A connector and where it goes on the cut plane.
#[derive(Clone, Copy, Debug)]
pub struct PlacedConnector {
    pub shape: Connector,
    pub position: DVec2,
    /// About the normal of the plane, in radians.
    pub angle: f64,
}

/// Room between the pieces when they are laid out beside each other, in mm.
const GAP: f64 = 10.0;

impl Cut {
    /// A flat cut that keeps both sides as they are.
    pub fn new(frame: DAffine3) -> Self {
        let keep = Some(SideOptions::default());
        Self { frame, upper: keep, lower: keep, as_parts: false, connectors: Vec::new(), dovetail: None }
    }
}

/// Cuts an object as seen in one of its copies. All copies are cut the same way.
///
/// Returns the pieces: the lower part first, then the upper part, laid beside it, then the dowels. With
/// [`Cut::as_parts`] it is one object and any dowels. Holes for connectors are negative parts, so that their size can still
/// be changed. The first object keeps the ids of the original, so replace the original by the result.
// Orca: CutUtils.cpp::Cut::perform_with_plane, perform_with_groove
pub fn cut(
    object: &Object,
    seen_in: &Instance,
    cut: &Cut,
    monitor: Monitor,
) -> Result<Vec<Object>, EditError> {
    let to_plate = seen_in.transform;
    let to_object = to_plate.inverse();
    if !to_object.is_finite() || !cut.frame.is_finite() {
        return Err(EditError::Missed);
    }
    // Only a proper frame makes sense: scale and mirror of the view's gizmo do not belong to the cut.
    let mut frame = cut.frame.decompose();
    frame.stretch = DMat3::IDENTITY;
    let frame = frame.compose();

    let [mut upper, mut lower] = cut_parts(object, &to_plate, &frame, cut.dovetail.as_ref(), monitor)?;
    let has_solid = |parts: &[Part]| parts.iter().any(Part::is_solid);
    if !has_solid(&upper) || !has_solid(&lower) {
        return Err(EditError::Missed);
    }
    if cut.dovetail.is_none() {
        add_connectors(cut, &(to_object * frame), &mut upper, &mut lower);
    }

    let dowels = dowels(object, cut);
    let connectors = cut.connectors.len() as u32;
    let group = |pieces: usize| {
        let mut hasher = DefaultHasher::new();
        (unique(), &object.name, frame.to_cols_array().map(f64::to_bits)).hash(&mut hasher);
        Some(CutGroup { id: hasher.finish(), pieces: pieces as u32, connectors })
    };

    let mut out = Vec::new();
    if cut.as_parts {
        let rename = |part: Part, suffix: &str| {
            let is_piece = part.is_solid() && part.cut.is_none_or(|c| c.connector.is_none());
            let name = if is_piece { format!("{}_{suffix}", part.name) } else { part.name.clone() };
            Part { name, ..part }
        };
        let upper = upper.into_iter().map(|p| rename(p, "A"));
        let lower = lower.into_iter().map(|p| rename(p, "B"));
        let mut whole = Object { parts: upper.chain(lower).collect(), ..object.clone() };
        whole.sort_parts();
        whole.recenter_in_place();
        out.push(whole);
    } else {
        for (parts, options, up) in [(lower, cut.lower, false), (upper, cut.upper, true)] {
            let Some(options) = options else { continue };
            let is_first = out.is_empty();
            out.push(side(object, parts, options, up, &frame, &to_plate, is_first));
        }
        if out.is_empty() {
            return Err(EditError::NothingLeft);
        }
        for (piece, suffix) in out.iter_mut().zip(["B", "A"]) {
            if cut.lower.is_some() && cut.upper.is_some() {
                piece.name = format!("{}_{suffix}", object.name);
            }
        }
    }
    out.extend(dowels);
    lay_out(&mut out);
    if out.len() > 1 {
        let group = group(out.len());
        out.iter_mut().for_each(|o| o.cut = group.clone());
    }
    Ok(out)
}

/// The parts of the object above and below the plane, in its coordinates.
fn cut_parts(
    object: &Object,
    to_plate: &DAffine3,
    frame: &DAffine3,
    joint: Option<&Dovetail>,
    monitor: Monitor,
) -> Result<[Vec<Part>; 2], EditError> {
    let mut sides = [Vec::new(), Vec::new()];
    let plane = Plane::of_frame(frame);
    for part in &object.parts {
        let world = *to_plate * part.transform;
        if !part.is_solid() {
            // Modifiers go with each side they reach.
            let heights = part.mesh.extent(&(frame.inverse() * world));
            let reaches = [heights.max.z > 0.0, heights.min.z < 0.0];
            for (side, reaches) in sides.iter_mut().zip(reaches) {
                if reaches {
                    side.push(Part { id: PartId::default(), ..Part::clone(part) });
                }
            }
            continue;
        }
        let pieces: [Result<_, EditError>; 2] = match joint {
            Some(joint) => {
                let (mesh, paint) = placed(part, to_plate)?;
                let back = to_plate.inverse();
                cut_dovetail(&mesh, frame, joint, monitor)?.map(|piece| {
                    let piece = Arc::new(piece);
                    // The joint does not tell where its triangles come from.
                    let paint = paint.map(|p| paint::transferred(&mesh, p, &piece));
                    Ok((Arc::new(piece.transformed(&back)?), paint, DAffine3::IDENTITY))
                })
            }
            None => {
                // Cutting the mesh in its own coordinates keeps the untouched triangles exactly as they were.
                let normal = world.matrix3.transpose() * plane.normal;
                let origin = world.inverse().transform_point3(frame.translation);
                let halves = rslicer_mesh::cut(&part.mesh, Plane::through(origin, normal));
                [halves.upper, halves.lower].map(|half| {
                    let source =
                        |t: usize| half.sources.get(t).filter(|s| **s != rslicer_mesh::NONE).map(|s| (0, *s));
                    let mesh = Arc::new(half.mesh);
                    let paint = Painting::gathered(&[(&part.mesh, &part.paint)], &mesh, source);
                    Ok((mesh, paint, part.transform))
                })
            }
        };
        for ((side, piece), from_upper) in sides.iter_mut().zip(pieces).zip([true, false]) {
            let (mesh, paint, transform) = piece?;
            if mesh.is_empty() {
                continue;
            }
            side.push(Part {
                id: PartId::default(),
                mesh: mesh.into(),
                paint,
                transform,
                origin: Origin::default(),
                emboss: None,
                texture: None,
                cut: Some(CutRole { from_upper, connector: None }),
                ..Part::clone(part)
            });
        }
    }
    Ok(sides)
}

/// Adds pegs to the lower side and holes to the upper one, or holes to both for dowels.
// Orca: CutUtils.cpp::process_connector_cut
fn add_connectors(cut: &Cut, frame: &DAffine3, upper: &mut Vec<Part>, lower: &mut Vec<Part>) {
    for (index, connector) in cut.connectors.iter().enumerate() {
        let shape = &connector.shape;
        let place = *frame
            * DAffine3 {
                matrix3: DMat3::from_rotation_z(connector.angle),
                translation: connector.position.extend(0.0),
            };
        let role = |from_upper| {
            Some(CutRole {
                from_upper,
                connector: Some(PartConnector {
                    kind: shape.kind,
                    radius_tolerance: shape.radius_tolerance,
                    depth_tolerance: shape.depth_tolerance,
                }),
            })
        };
        let part = |mesh, kind, from_upper| Part {
            kind,
            transform: place,
            cut: role(from_upper),
            ..Part::new(format!("Connector {}", index + 1), mesh)
        };
        upper.push(part(shape.upper_hole(), PartKind::Negative, true));
        lower.push(match shape.lower_hole() {
            Some(hole) => part(hole, PartKind::Negative, false),
            None => part(shape.body(), PartKind::Solid, false),
        });
    }
}

/// The dowels as objects of their own, one for each shape with a copy for each place, lying flat on the plate.
fn dowels(object: &Object, cut: &Cut) -> Vec<Object> {
    let mut shapes: Vec<(Connector, usize)> = Vec::new();
    for connector in cut.connectors.iter().filter(|c| c.shape.kind == ConnectorKind::Dowel) {
        match shapes.iter_mut().find(|(shape, _)| *shape == connector.shape) {
            Some((_, count)) => *count += 1,
            None => shapes.push((connector.shape, 1)),
        }
    }
    let mut out = Vec::new();
    for (shape, count) in shapes {
        let role = PartConnector {
            kind: shape.kind,
            radius_tolerance: shape.radius_tolerance,
            depth_tolerance: shape.depth_tolerance,
        };
        let name = format!("{}-Dowel-{}", object.name, out.len() + 1);
        let mut part = Part::new(name.clone(), shape.body());
        part.cut = Some(CutRole { from_upper: false, connector: Some(role) });
        let mut dowel = Object::new(name, [part]);
        dowel.settings = object.settings.clone();
        let width = dowel.bounds(&DAffine3::IDENTITY).size().y + 1.0;
        for original in &object.instances {
            for index in 0..count {
                let offset = DAffine3::from_translation(DVec3::Y * (index as f64 * width));
                let at = DAffine3::from_translation(original.transform.translation.with_z(0.0));
                let transform = offset * at;
                dowel.instances.push(Instance {
                    id: InstanceId::default(),
                    transform,
                    assembly: None,
                    ..Instance::clone(original)
                });
            }
        }
        out.push(dowel);
    }
    out
}

/// An object of the parts of one side, placed as the options say.
fn side(
    object: &Object,
    parts: Vec<Part>,
    options: SideOptions,
    is_upper: bool,
    frame: &DAffine3,
    seen_in: &DAffine3,
    is_first: bool,
) -> Object {
    let is_turned = options.on_cut || options.flipped;
    let mut side = Object {
        id: if is_first { object.id } else { ObjectId::default() },
        parts: parts.into_iter().collect(),
        // Heights only mean the same on the piece that still starts at the bottom.
        layer_heights: if is_upper || is_turned { Default::default() } else { object.layer_heights.clone() },
        height_ranges: if is_upper || is_turned { Vec::new() } else { object.height_ranges.clone() },
        brim_ears: Vec::new(),
        ..object.clone()
    };
    if !is_first {
        side.instances.edit_where(|_| true, |i| i.id = InstanceId::default());
    }
    side.sort_parts();
    side.recenter_in_place();
    // The cut face as seen in each copy.
    let face = if is_upper { -frame.matrix3.z_axis } else { frame.matrix3.z_axis };
    let normal = seen_in.matrix3.transpose() * face;
    let shape = side.clone();
    side.instances.edit_where(
        |_| true,
        |instance| {
            if options.on_cut {
                instance.transform = place_on_face(&shape, &instance.transform, normal);
            }
            if options.flipped {
                let center = shape.bounds(&instance.transform).center();
                instance.transform = about(center, DMat3::from_rotation_x(PI)) * instance.transform;
            }
            if is_upper || is_turned {
                shape.rest(&mut instance.transform);
            }
        },
    );
    if !is_turned && !is_upper {
        let reach = side.bounds(&DAffine3::IDENTITY);
        side.brim_ears = kept_ears(object, &side, reach);
    }
    side
}

/// The ears of the object that are still under the lower piece.
fn kept_ears(object: &Object, side: &Object, reach: Aabb<DVec3>) -> Vec<BrimEar> {
    let Some((old, new)) = object.instances.first().zip(side.instances.first()) else { return Vec::new() };
    let shift = new.transform.inverse() * old.transform;
    let ears =
        object.brim_ears.iter().map(|e| BrimEar { position: shift.transform_point3(e.position), ..*e });
    ears.filter(|e| reach.inflated(e.radius).contains(e.position)).collect()
}

/// Moves the pieces of each copy side by side along X.
fn lay_out(pieces: &mut [Object]) {
    let Some((first, others)) = pieces.split_first_mut() else { return };
    for (index, instance) in first.instances.iter().enumerate() {
        let mut edge = first.bounds(&instance.transform).max.x + GAP;
        for piece in others.iter_mut() {
            // Dowels have several copies for each copy of the object.
            let per_copy = (piece.instances.len() / first.instances.len()).max(1);
            let copies = index * per_copy..((index + 1) * per_copy).min(piece.instances.len());
            let mut bounds = Aabb::EMPTY;
            for copy in copies.clone() {
                bounds = bounds.union(piece.bounds(&piece.instances[copy].transform));
            }
            if bounds.is_empty() {
                continue;
            }
            for copy in copies {
                piece.instances.at_mut(copy).transform.translation.x += edge - bounds.min.x;
            }
            edge += bounds.size().x + GAP;
        }
    }
}
