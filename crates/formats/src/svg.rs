//! SVG drawings, extruded.

use std::io::Read;

use flate2::read::MultiGzDecoder;
use rslicer_emboss::{Drawing, Emboss, EmbossError, Ignored, SVG_TOLERANCE, Svg, emboss};
use rslicer_mesh::{MeshError, Monitor};

use crate::error::{FormatError, Result, check};
use crate::scene::{Body, Group, Notes};

/// How high drawings are made, in mm.
const HEIGHT: f64 = 10.0;

/// Drawings with this much text take minutes and gigabytes to read.
const MAX_SIZE: u64 = 64 << 20;
/// As much as any packed drawing may have, and how many times its size.
const UNPACKED: (u64, u64) = (8 << 20, 20);

fn describe(ignored: Ignored) -> &'static str {
    match ignored {
        Ignored::Text => "text is left out; drawing programs can convert it to paths",
        Ignored::Image => "pictures are left out",
        Ignored::Gradient => "gradients are solid like a single color",
        Ignored::Pattern => "patterns are solid like a single color",
        Ignored::Transparency => "transparent shapes are solid like others",
        Ignored::Mask => "masks hide nothing",
        Ignored::Filter => "effects are left out",
    }
}

/// Makes a solid of each fill and stroke.
// Orca: svg.cpp::load_svg
pub(crate) fn read(data: &[u8], notes: &mut Notes, monitor: Monitor) -> Result<Group> {
    let bad = |error: EmbossError| match error {
        EmbossError::Mesh(error) => FormatError::from(error),
        EmbossError::TooLarge => FormatError::TooLarge("the drawing".into()),
        EmbossError::Empty => FormatError::Empty,
        error => FormatError::damaged("SVG", error.to_string()),
    };
    let limit = (data.len() as u64 * UNPACKED.1).max(UNPACKED.0).min(MAX_SIZE);
    let mut unpacked = Vec::new();
    let data = if data.starts_with(b"\x1f\x8b") {
        let mut source = MultiGzDecoder::new(data).take(limit + 1);
        if source.read_to_end(&mut unpacked)? as u64 > limit {
            return Err(FormatError::TooLarge("the drawing".into()));
        }
        &unpacked
    } else {
        data
    };
    if data.len() as u64 > MAX_SIZE {
        return Err(FormatError::TooLarge("the drawing".into()));
    }
    let svg = Svg::parse(data).map_err(bad)?;
    for ignored in svg.ignored() {
        notes.missing("The drawing has things that cannot be made solid as they are", describe(*ignored));
    }
    let drawing = svg.drawing(SVG_TOLERANCE, monitor).map_err(bad)?;
    let how = Emboss { depth: HEIGHT, ..Emboss::default() };
    let mut group = Group::default();
    for (index, piece) in drawing.pieces.into_iter().filter(|piece| !piece.area.is_empty()).enumerate() {
        check(monitor)?;
        match emboss(&Drawing { pieces: vec![piece], lines: Vec::new() }, &how, None, monitor) {
            Ok(mesh) => group.bodies.push(Body::new(format!("part_{}", index + 1), mesh)),
            Err(EmbossError::Mesh(MeshError::Cancelled)) => return Err(FormatError::Cancelled),
            Err(error) => return Err(bad(error)),
        }
    }
    Ok(group)
}
