//! Cubes that follow the surface of the model.

use rslicer_geometry::Keep;

use super::bounce::bounce;
use super::{Request, Scratch, join_cut_strands, make_strands, room};
use crate::connect::connect;
use crate::hooks::hook_ends;
use crate::lines::Lines;

// Orca: FillAdaptive.cpp::Filler::_fill_surface_single
pub(super) fn fill(request: &Request<'_>, scratch: &mut Scratch, out: &mut Lines) {
    let Some(octree) = request.octree else { return };
    let room = room(request);
    let width = request.spacing * f64::from(request.multiline);
    let mut segments = Vec::new();
    octree.lines(request.model_z, room.bounds().inflated(4.0 * width), &mut segments);

    let Scratch { pieces, lines, spare, .. } = scratch;
    lines.clear();
    // Paths turn with the layers, like other patterns of several lines.
    let along = request.thick_layer() % 3;
    let cover = request.area.bounds().inflated(4.0 * width);
    let paths = (request.multiline > 1)
        .then(|| bounce(&segments, width, 0.5 * request.spacing, along, cover))
        .flatten();
    match paths {
        Some(paths) => *lines = paths,
        None => segments.iter().for_each(|s| lines.push(&[s.a, s.b])),
    }
    make_strands(lines, request.multiline, request.spacing);
    spare.clear();
    lines.clip(&mut rslicer_geometry::AreaOps::path_clipper(&room), Keep::Inside, pieces, spare);
    if request.multiline > 1 {
        join_cut_strands(spare, request.multiline);
    } else {
        lines.clear();
        hook_ends(spare, &room, request.spacing, request.anchor, request.anchor_max, lines);
        std::mem::swap(lines, spare);
    }
    if !spare.is_empty() {
        connect(spare, &room, request.links(), out);
    }
}
