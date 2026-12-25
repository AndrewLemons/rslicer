//! SVG files to outlines.

use std::borrow::Cow;
use std::io::Read;

use flate2::read::GzDecoder;
use rslicer_geometry::glam::{DAffine2, DVec2};
use rslicer_geometry::{AreaOps, FillRule, MultiPolygon, Point, Rect, Workspace};
use rslicer_mesh::Monitor;
use usvg::tiny_skia_path::{Path, PathSegment, Transform};
use usvg::{Group, ImageHrefResolver, Node, Options, Paint, Resolvers, Tree};

use crate::effort::{Effort, MAX_POINTS};
use crate::nesting::is_shallow;
use crate::outline::{Outline, merge, point};
use crate::{Drawing, EmbossError, Piece};

/// An SVG file, read once and turned into outlines as finely as needed.
#[derive(Clone, Debug)]
pub struct Svg {
    tree: Tree,
    ignored: Vec<Ignored>,
}

/// Something in an SVG file that has no counterpart in a solid, for telling the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ignored {
    /// Left out. Drawing programs can convert text to paths.
    Text,
    /// Left out.
    Image,
    /// Extruded as if painted with one colour.
    Gradient,
    /// Extruded as if painted with one colour.
    Pattern,
    /// Extruded like any other shape.
    Transparency,
    /// The shape is there as a whole.
    Mask,
    /// The shape is there without the effect.
    Filter,
}

/// How far outlines of a drawing may be from the true curves by default, in mm.
pub const SVG_TOLERANCE: f64 = 0.0125;

/// How far from the origin anything can be, in mm. No printer is larger, and coordinates have to fit.
const MAX_SIZE: f64 = 10_000.0;

/// The largest number that makes sense in a drawing, in whatever units.
const MAX_NUMBER: f64 = 1e8;

/// The most text a packed drawing can have, in bytes. A few kilobytes can unpack to gigabytes.
const MAX_TEXT: u64 = 64 << 20;

/// SVG has 96 px to the inch.
const MM_PER_PX: f64 = 25.4 / 96.0;

impl Svg {
    /// Reads the content of an `.svg` or `.svgz` file.
    pub fn parse(data: &[u8]) -> Result<Self, EmbossError> {
        let unpacked = unpack(data)?;
        // Some programs write a byte order mark, which the parser takes for text.
        let data = unpacked.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&unpacked);
        let text = std::str::from_utf8(data).map_err(|_| usvg::Error::NotAnUtf8Str)?;
        let found = inspect(text);
        if found.has_huge_numbers {
            return Err(EmbossError::TooLarge);
        }
        if found.is_too_deep {
            return Err(EmbossError::TooDeep);
        }
        let options = Options { dpi: 96.0, ..Options::default() };
        let tree = Tree::from_str(text, &options, &no_images())?;
        let mut ignored = Vec::new();
        find_ignored(tree.root(), &mut ignored);
        if found.has_text {
            ignored.push(Ignored::Text);
        }
        if found.has_images {
            ignored.push(Ignored::Image);
        }
        ignored.sort_unstable();
        ignored.dedup();
        Ok(Self { tree, ignored })
    }

    pub fn ignored(&self) -> &[Ignored] {
        &self.ignored
    }

    /// The visible fills and strokes in their real size, one piece each, with the middle of their bounds at the origin.
    ///
    /// `tolerance` is how far the outlines may be from the true curves, in mm. Divide [`SVG_TOLERANCE`] by the scale if
    /// the placement enlarges the drawing much.
    // Orca: NSVGUtils.cpp::create_shape_with_ids, EmbossShape
    pub fn drawing(&self, tolerance: f64, monitor: Monitor) -> Result<Drawing, EmbossError> {
        let mut painter = Painter {
            tolerance: tolerance.max(1e-4),
            workspace: Workspace::default(),
            pieces: Vec::new(),
            effort: Effort::default(),
        };
        let to_mm = DAffine2::from_scale(DVec2::new(MM_PER_PX, -MM_PER_PX));
        painter.group(self.tree.root(), to_mm, None, monitor)?;
        let mut pieces = painter.pieces;
        let bounds = pieces.iter().map(|p| p.area.bounds()).fold(Rect::EMPTY, Rect::union);
        if !bounds.is_empty() {
            let centre = bounds.center();
            pieces.iter_mut().for_each(|p| p.area.translate(-(centre - rslicer_geometry::Point::ZERO)));
        }
        Ok(Drawing { pieces, lines: Vec::new() })
    }
}

struct Painter {
    tolerance: f64,
    workspace: Workspace,
    pieces: Vec<Piece>,
    effort: Effort,
}

impl Painter {
    /// `to_mm` maps the coordinates of the canvas, or of the clip path that is being collected.
    fn group(
        &mut self,
        group: &Group,
        to_mm: DAffine2,
        clip: Option<&MultiPolygon>,
        monitor: Monitor,
    ) -> Result<(), EmbossError> {
        let own_clip = match group.clip_path() {
            Some(path) => {
                let area = self.clip(path, to_mm * affine(group.abs_transform()), monitor)?;
                Some(match clip {
                    Some(outer) => self.common(&area, outer)?,
                    None => area,
                })
            }
            None => None,
        };
        let clip = own_clip.as_ref().or(clip);
        if group.opacity().get() == 0.0 {
            return Ok(());
        }
        for node in group.children() {
            monitor.check()?;
            match node {
                Node::Group(inner) => self.group(inner, to_mm, clip, monitor)?,
                Node::Path(path) if path.is_visible() => {
                    let place = to_mm * affine(path.abs_transform());
                    // Curves of absurd size take forever to stroke.
                    let bounds = path.data().bounds();
                    let corners = [(bounds.left(), bounds.top()), (bounds.right(), bounds.bottom())];
                    let size = corners.map(|(x, y)| place.transform_point2(point(x, y)).abs().max_element());
                    if size.iter().any(|size| !size.is_finite() || *size > MAX_SIZE) {
                        return Err(EmbossError::TooLarge);
                    }
                    if let Some(fill) = path.fill().filter(|f| f.opacity().get() > 0.0) {
                        let rule = match fill.rule() {
                            usvg::FillRule::NonZero => FillRule::NonZero,
                            usvg::FillRule::EvenOdd => FillRule::EvenOdd,
                        };
                        let area = self.area(path.data(), place, rule)?;
                        self.push(area, clip)?;
                    }
                    if let Some(stroke) = path.stroke().filter(|s| s.opacity().get() > 0.0) {
                        let stroke = stroke.to_tiny_skia();
                        // The stroker works to a quarter of a unit at a scale of 1.
                        let resolution = (0.25 * scale_of(place) / self.tolerance).clamp(1e-3, 1e6) as f32;
                        let dashed = stroke.dash.as_ref().map(|dash| path.data().dash(dash, resolution));
                        let line = match &dashed {
                            Some(Some(dashed)) => dashed,
                            // Nothing but gaps.
                            Some(None) => continue,
                            None => path.data(),
                        };
                        if let Some(outline) = line.stroke(&stroke, resolution) {
                            let area = self.area(&outline, place, FillRule::NonZero)?;
                            self.push(area, clip)?;
                        }
                    }
                }
                Node::Path(_) | Node::Image(_) | Node::Text(_) => {}
            }
        }
        Ok(())
    }

    fn push(&mut self, area: MultiPolygon, clip: Option<&MultiPolygon>) -> Result<(), EmbossError> {
        let area = match clip {
            Some(clip) => self.common(&area, clip)?,
            None => area,
        };
        if !area.is_empty() {
            self.pieces.push(Piece { area, line: 0 });
        }
        Ok(())
    }

    fn common(&mut self, a: &MultiPolygon, b: &MultiPolygon) -> Result<MultiPolygon, EmbossError> {
        self.effort.spend([a, b].into_iter().flat_map(rings))?;
        Ok(a.intersection(b))
    }

    /// Everything the shapes of a clip path cover. Their paint does not matter.
    fn clip(
        &mut self,
        path: &usvg::ClipPath,
        to_mm: DAffine2,
        monitor: Monitor,
    ) -> Result<MultiPolygon, EmbossError> {
        let to_mm = to_mm * affine(path.transform());
        let kept = std::mem::take(&mut self.pieces);
        self.group(path.root(), to_mm, None, monitor)?;
        let areas: Vec<MultiPolygon> =
            std::mem::replace(&mut self.pieces, kept).into_iter().map(|p| p.area).collect();
        self.effort.spend(areas.iter().flat_map(rings))?;
        let area = areas.merged();
        Ok(match path.clip_path() {
            Some(outer) => {
                let outer = self.clip(outer, to_mm, monitor)?;
                self.common(&area, &outer)?
            }
            None => area,
        })
    }

    fn area(&mut self, path: &Path, place: DAffine2, rule: FillRule) -> Result<MultiPolygon, EmbossError> {
        let mut outline = Outline::new(self.tolerance);
        let at = |p: usvg::tiny_skia_path::Point| place.transform_point2(point(p.x, p.y));
        for segment in path.segments() {
            match segment {
                PathSegment::MoveTo(p) => outline.move_to_point(at(p)),
                PathSegment::LineTo(p) => outline.line_to_point(at(p)),
                PathSegment::QuadTo(c, p) => outline.quad(at(c), at(p)),
                PathSegment::CubicTo(c, d, p) => outline.cubic(at(c), at(d), at(p)),
                PathSegment::Close => outline.finish_contour(),
            }
            if self.effort.points + outline.len() > MAX_POINTS {
                return Err(EmbossError::TooLarge);
            }
        }
        self.effort.points += outline.len();
        let rings = outline.take_rings(|p| p);
        self.effort.spend(rings.iter().map(|ring| &ring[..]))?;
        Ok(merge(&rings, rule, &mut self.workspace))
    }
}

fn rings(area: &MultiPolygon) -> impl Iterator<Item = &[Point]> {
    area.rings().map(|ring| &ring[..])
}

fn affine(t: Transform) -> DAffine2 {
    DAffine2::from_cols_array(&[t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from))
}

fn scale_of(place: DAffine2) -> f64 {
    place.matrix2.x_axis.length().max(place.matrix2.y_axis.length())
}

fn find_ignored(group: &Group, found: &mut Vec<Ignored>) {
    if group.mask().is_some() {
        found.push(Ignored::Mask);
    }
    if !group.filters().is_empty() {
        found.push(Ignored::Filter);
    }
    if group.opacity().get() < 1.0 {
        found.push(Ignored::Transparency);
    }
    for node in group.children() {
        match node {
            Node::Group(inner) => find_ignored(inner, found),
            Node::Path(path) if path.is_visible() => {
                let fill = path.fill().map(|f| (f.paint(), f.opacity()));
                let stroke = path.stroke().map(|s| (s.paint(), s.opacity()));
                for (paint, opacity) in fill.into_iter().chain(stroke) {
                    match paint {
                        Paint::Color(_) => {}
                        Paint::LinearGradient(_) | Paint::RadialGradient(_) => found.push(Ignored::Gradient),
                        Paint::Pattern(_) => found.push(Ignored::Pattern),
                    }
                    if opacity.get() < 1.0 {
                        found.push(Ignored::Transparency);
                    }
                }
            }
            Node::Path(_) => {}
            // `inspect` looks for them, since the parser drops them.
            Node::Image(_) | Node::Text(_) => {}
        }
    }
}

/// The text of an `.svgz` file, or `data` as it is.
fn unpack(data: &[u8]) -> Result<Cow<'_, [u8]>, EmbossError> {
    if !data.starts_with(&[0x1f, 0x8b]) {
        return Ok(data.into());
    }
    let mut text = Vec::new();
    let read = GzDecoder::new(data).take(MAX_TEXT + 1).read_to_end(&mut text);
    read.map_err(|_| usvg::Error::MalformedGZip)?;
    if text.len() as u64 > MAX_TEXT { Err(EmbossError::TooLarge) } else { Ok(text.into()) }
}

/// Finds no image of a drawing. The usual resolvers open every file that a drawing names, which strangers can use to read
/// from devices, pipes or other computers, and we have no use for pictures anyway.
fn no_images() -> Resolvers<'static> {
    Resolvers {
        image_href: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    }
}

#[derive(Default)]
struct Found {
    has_text: bool,
    has_images: bool,
    has_huge_numbers: bool,
    is_too_deep: bool,
}

/// Looks for text and images, which the parser drops without a trace as it has neither fonts nor files, and for coordinates
/// so large that it would make millions of pieces of a single arc, and measures how deep it leads.
fn inspect(text: &str) -> Found {
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let Ok(document) = usvg::roxmltree::Document::parse_with_options(text, options) else {
        return Found::default();
    };
    let is = |name| move |n: &usvg::roxmltree::Node| n.has_tag_name(("http://www.w3.org/2000/svg", name));
    let is_place = |name: &str| {
        matches!(
            name,
            "d" | "points" | "transform" | "r" | "rx" | "ry" | "cx" | "cy" | "x" | "y" | "width" | "height"
        )
    };
    let mut attributes = document.descendants().flat_map(|n| n.attributes()).filter(|a| is_place(a.name()));
    Found {
        has_text: document
            .descendants()
            .filter(is("text"))
            .any(|n| n.descendants().any(|t| t.text().is_some_and(|t| !t.trim().is_empty()))),
        has_images: document.descendants().any(|n| is("image")(&n)),
        is_too_deep: !is_shallow(&document),
        has_huge_numbers: attributes.any(|a| has_huge_number(a.value())),
    }
}

fn has_huge_number(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        rest = &rest[start..];
        let digits = |at: usize| at + rest[at..].bytes().take_while(u8::is_ascii_digit).count();
        let mut end = digits(0);
        if rest[end..].starts_with('.') {
            end = digits(end + 1);
        }
        if rest[end..].starts_with(['e', 'E']) {
            let sign = rest[end + 1..].starts_with(['+', '-']) as usize;
            end = digits(end + 1 + sign);
        }
        if rest[..end].parse::<f64>().is_ok_and(|n| n > MAX_NUMBER) {
            return true;
        }
        rest = &rest[end..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> Svg {
        let text = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 400 200">{body}</svg>"#
        );
        Svg::parse(text.as_bytes()).unwrap()
    }

    fn mm2(area: &MultiPolygon) -> f64 {
        area.area() / (rslicer_geometry::UNITS_PER_MM * rslicer_geometry::UNITS_PER_MM)
    }

    #[test]
    fn keeps_size_and_turns_y_up() {
        // 10 by 5 mm, with a notch at the top left.
        let drawing =
            svg(r#"<path d="M20 0H100V50H0V20H20z"/>"#).drawing(SVG_TOLERANCE, Monitor::NONE).unwrap();
        let area = &drawing.pieces[0].area;
        assert!((mm2(area) - (50.0 - 4.0)).abs() < 1e-3, "{}", mm2(area));
        let bounds = area.bounds();
        assert!((bounds.min.to_mm() - DVec2::new(-5.0, -2.5)).length() < 1e-4);
        assert!((bounds.max.to_mm() - DVec2::new(5.0, 2.5)).length() < 1e-4);
        assert!(area.contains(rslicer_geometry::Point::from_mm(DVec2::new(-4.0, -2.0))));
        assert!(!area.contains(rslicer_geometry::Point::from_mm(DVec2::new(-4.0, 2.0))));
    }

    #[test]
    fn strokes_and_fills_are_pieces() {
        let drawing = svg(r##"<rect width="100" height="100" fill="#fff" stroke="red" stroke-width="10"/>
            <path d="M0 0H100" stroke="#000" stroke-width="10" stroke-dasharray="10 10"/>
            <path d="M0 0H100V100" visibility="hidden"/><g display="none"><path d="M0 0H100V100"/></g>"##)
        .drawing(SVG_TOLERANCE, Monitor::NONE)
        .unwrap();
        let areas: Vec<f64> = drawing.pieces.iter().map(|p| mm2(&p.area)).collect();
        assert_eq!(areas.len(), 3);
        for (area, expected) in areas.iter().zip([100.0, 11.0 * 11.0 - 9.0 * 9.0, 5.0]) {
            assert!((area - expected).abs() < 1e-3, "{areas:?}");
        }
    }

    #[test]
    fn fill_rules_curves_and_clips() {
        let nested = "M0 0H100V100H0zM25 25H75V75H25z";
        let drawing = svg(&format!(
            r##"<defs><clipPath id="c" transform="translate(50 0)"><rect width="100" height="200"/></clipPath></defs>
            <path d="{nested}"/><path fill-rule="evenodd" d="{nested}"/>
            <circle cx="50" cy="50" r="50"/>
            <g transform="translate(10 0)"><g clip-path="url(#c)"><rect width="100" height="100"/></g></g>"##
        ))
        .drawing(SVG_TOLERANCE, Monitor::NONE)
        .unwrap();
        let areas: Vec<f64> = drawing.pieces.iter().map(|p| mm2(&p.area)).collect();
        assert!((areas[0] - 100.0).abs() < 1e-3);
        assert!((areas[1] - 75.0).abs() < 1e-3);
        assert!((areas[2] - 25.0 * std::f64::consts::PI).abs() < 0.3 && areas[2] < 78.54, "{}", areas[2]);
        assert!((areas[3] - 50.0).abs() < 1e-3, "{}", areas[3]);
    }

    #[test]
    fn absurd_sizes_are_refused() {
        for path in ["M0 0A5 5 0 0 0 1e38 9Z", "M0 0A5 5 0 0 0-1.5E+38 9Z", "M0 0H1234567890V.1Z"] {
            let text =
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><path d="{path}" stroke="red"/></svg>"#);
            assert!(matches!(Svg::parse(text.as_bytes()), Err(EmbossError::TooLarge)), "{path}");
        }
        assert!(!has_huge_number("M0.123456789012-7.5e3,1e-38 99999999z e9 1.e2"));
        let large = svg(r#"<path transform="scale(1000)" d="M0 0H1000V1000Z"/>"#);
        assert!(matches!(large.drawing(SVG_TOLERANCE, Monitor::NONE), Err(EmbossError::TooLarge)));
    }

    #[test]
    fn tells_what_it_ignores() {
        let svg = svg(
            r##"<defs><linearGradient id="g"><stop stop-color="red"/><stop offset="1"/></linearGradient></defs>
            <text>Hi</text><rect width="9" height="9" fill="url(#g)"/><rect width="9" height="9" opacity="0.5"/>"##,
        );
        assert_eq!(svg.ignored(), [Ignored::Text, Ignored::Gradient, Ignored::Transparency]);
        assert!(Svg::parse(b"<html/>").is_err());
        assert!(Svg::parse(b"").is_err());
        assert!(Svg::parse(&[0x1f, 0x8b, 3, 4]).is_err());
    }

    #[test]
    fn opens_no_other_files() {
        let path = std::env::temp_dir().join(format!("rslicer-{}-linked.svg", std::process::id()));
        let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><rect width="9" height="9" fill="url(#none) red" opacity="0.5"/></svg>"#;
        std::fs::write(&path, inner).unwrap();
        let hex: String = inner.bytes().map(|b| format!("%{b:02x}")).collect();
        for href in [path.display().to_string(), format!("data:image/svg+xml,{hex}")] {
            let svg = svg(&format!(
                r##"<filter id="f"><feImage href="{href}"/></filter><rect width="9" height="9" filter="url(#f)"/>
                <image href="{href}" width="9" height="9"/>"##
            ));
            fn images(group: &Group) -> usize {
                let count = |node: &Node| match node {
                    Node::Group(group) => images(group),
                    node => usize::from(matches!(node, Node::Image(_))),
                };
                group.children().iter().map(count).sum()
            }
            assert_eq!(images(svg.tree.root()), 0, "{href}");
            assert!(svg.ignored().contains(&Ignored::Image));
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn packed_drawings_are_limited() {
        use std::io::Write;
        let pack = |parts: &[&[u8]]| {
            let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            parts.iter().for_each(|part| out.write_all(part).unwrap());
            out.finish().unwrap()
        };
        let (start, end) = (br#"<svg xmlns="http://www.w3.org/2000/svg">"#.as_slice(), b"</svg>".as_slice());
        assert!(Svg::parse(&pack(&[start, end])).is_ok());
        let space = vec![b' '; MAX_TEXT as usize];
        assert!(matches!(Svg::parse(&pack(&[start, &space, end])), Err(EmbossError::TooLarge)));
    }
}
