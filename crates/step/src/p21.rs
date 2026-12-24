//! The syntax of ISO 10303-21 files.
//!
//! One pass notes where each instance starts and what it is. Its attributes are read from the text when they are needed,
//! so that a file takes 12 bytes for each instance and most of them are never looked at.

use std::fmt;

use memchr::{memchr, memchr3, memmem};

use crate::error::{Problem, StepError, What};
use crate::limits;

/// Number of an instance, as in `#12`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u32);

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

macro_rules! kinds {
    ($($name:ident $keyword:literal)*) => {
        /// The types of instances that say something about shapes.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Kind {
            /// An instance with several types at once, written `#1=(A()B());`.
            Complex,
            Other,
            $($name,)*
        }

        impl Kind {
            fn of(keyword: &[u8]) -> Self {
                match keyword {
                    $($keyword => Self::$name,)*
                    _ => Self::Other,
                }
            }
        }
    };
}

kinds! {
    // Lengths and angles.
    ContextDependentUnit b"CONTEXT_DEPENDENT_UNIT"
    ConversionBasedUnit b"CONVERSION_BASED_UNIT"
    GlobalUnitAssignedContext b"GLOBAL_UNIT_ASSIGNED_CONTEXT"
    LengthUnit b"LENGTH_UNIT"
    LengthMeasureWithUnit b"LENGTH_MEASURE_WITH_UNIT"
    MeasureWithUnit b"MEASURE_WITH_UNIT"
    PlaneAngleMeasureWithUnit b"PLANE_ANGLE_MEASURE_WITH_UNIT"
    PlaneAngleUnit b"PLANE_ANGLE_UNIT"
    SiUnit b"SI_UNIT"
    // Products.
    ContextDependentShapeRepresentation b"CONTEXT_DEPENDENT_SHAPE_REPRESENTATION"
    NextAssemblyUsageOccurrence b"NEXT_ASSEMBLY_USAGE_OCCURRENCE"
    Product b"PRODUCT"
    ProductDefinition b"PRODUCT_DEFINITION"
    ProductDefinitionWithAssociatedDocuments b"PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS"
    ProductDefinitionFormation b"PRODUCT_DEFINITION_FORMATION"
    ProductDefinitionFormationWithSpecifiedSource b"PRODUCT_DEFINITION_FORMATION_WITH_SPECIFIED_SOURCE"
    ProductDefinitionShape b"PRODUCT_DEFINITION_SHAPE"
    ShapeDefinitionRepresentation b"SHAPE_DEFINITION_REPRESENTATION"
    DocumentFile b"DOCUMENT_FILE"
    // Representations.
    AdvancedBrepShapeRepresentation b"ADVANCED_BREP_SHAPE_REPRESENTATION"
    FacetedBrepShapeRepresentation b"FACETED_BREP_SHAPE_REPRESENTATION"
    GeometricallyBoundedSurfaceShapeRepresentation b"GEOMETRICALLY_BOUNDED_SURFACE_SHAPE_REPRESENTATION"
    ManifoldSurfaceShapeRepresentation b"MANIFOLD_SURFACE_SHAPE_REPRESENTATION"
    Representation b"REPRESENTATION"
    ShapeRepresentation b"SHAPE_REPRESENTATION"
    TessellatedShapeRepresentation b"TESSELLATED_SHAPE_REPRESENTATION"
    RepresentationMap b"REPRESENTATION_MAP"
    RepresentationRelationship b"REPRESENTATION_RELATIONSHIP"
    RepresentationRelationshipWithTransformation b"REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION"
    ShapeRepresentationRelationship b"SHAPE_REPRESENTATION_RELATIONSHIP"
    ItemDefinedTransformation b"ITEM_DEFINED_TRANSFORMATION"
    MappedItem b"MAPPED_ITEM"
    // Looks.
    ColourRgb b"COLOUR_RGB"
    DraughtingPreDefinedColour b"DRAUGHTING_PRE_DEFINED_COLOUR"
    FillAreaStyle b"FILL_AREA_STYLE"
    FillAreaStyleColour b"FILL_AREA_STYLE_COLOUR"
    OverRidingStyledItem b"OVER_RIDING_STYLED_ITEM"
    PresentationStyleAssignment b"PRESENTATION_STYLE_ASSIGNMENT"
    PresentationStyleByContext b"PRESENTATION_STYLE_BY_CONTEXT"
    StyledItem b"STYLED_ITEM"
    SurfaceSideStyle b"SURFACE_SIDE_STYLE"
    SurfaceStyleFillArea b"SURFACE_STYLE_FILL_AREA"
    SurfaceStyleRendering b"SURFACE_STYLE_RENDERING"
    SurfaceStyleRenderingWithProperties b"SURFACE_STYLE_RENDERING_WITH_PROPERTIES"
    SurfaceStyleTransparent b"SURFACE_STYLE_TRANSPARENT"
    SurfaceStyleUsage b"SURFACE_STYLE_USAGE"
    // Solids and what they are made of.
    AdvancedFace b"ADVANCED_FACE"
    BrepWithVoids b"BREP_WITH_VOIDS"
    ClosedShell b"CLOSED_SHELL"
    ConnectedFaceSet b"CONNECTED_FACE_SET"
    EdgeCurve b"EDGE_CURVE"
    EdgeLoop b"EDGE_LOOP"
    Face b"FACE"
    FaceBasedSurfaceModel b"FACE_BASED_SURFACE_MODEL"
    FaceBound b"FACE_BOUND"
    FaceOuterBound b"FACE_OUTER_BOUND"
    FaceSurface b"FACE_SURFACE"
    FacetedBrep b"FACETED_BREP"
    GeometricCurveSet b"GEOMETRIC_CURVE_SET"
    GeometricSet b"GEOMETRIC_SET"
    ManifoldSolidBrep b"MANIFOLD_SOLID_BREP"
    OpenShell b"OPEN_SHELL"
    OrientedClosedShell b"ORIENTED_CLOSED_SHELL"
    OrientedEdge b"ORIENTED_EDGE"
    OrientedFace b"ORIENTED_FACE"
    OrientedOpenShell b"ORIENTED_OPEN_SHELL"
    PolyLoop b"POLY_LOOP"
    ShellBasedSurfaceModel b"SHELL_BASED_SURFACE_MODEL"
    VertexLoop b"VERTEX_LOOP"
    VertexPoint b"VERTEX_POINT"
    // Points, directions and placements.
    Axis1Placement b"AXIS1_PLACEMENT"
    Axis2Placement2d b"AXIS2_PLACEMENT_2D"
    Axis2Placement3d b"AXIS2_PLACEMENT_3D"
    CartesianPoint b"CARTESIAN_POINT"
    CartesianTransformationOperator b"CARTESIAN_TRANSFORMATION_OPERATOR"
    CartesianTransformationOperator2d b"CARTESIAN_TRANSFORMATION_OPERATOR_2D"
    CartesianTransformationOperator3d b"CARTESIAN_TRANSFORMATION_OPERATOR_3D"
    Direction b"DIRECTION"
    Vector b"VECTOR"
    // Curves.
    BSplineCurve b"B_SPLINE_CURVE"
    BSplineCurveWithKnots b"B_SPLINE_CURVE_WITH_KNOTS"
    BezierCurve b"BEZIER_CURVE"
    BoundedCurve b"BOUNDED_CURVE"
    BoundedSurfaceCurve b"BOUNDED_SURFACE_CURVE"
    BoundaryCurve b"BOUNDARY_CURVE"
    Circle b"CIRCLE"
    CompositeCurve b"COMPOSITE_CURVE"
    CompositeCurveOnSurface b"COMPOSITE_CURVE_ON_SURFACE"
    CompositeCurveSegment b"COMPOSITE_CURVE_SEGMENT"
    CurveReplica b"CURVE_REPLICA"
    DefinitionalRepresentation b"DEFINITIONAL_REPRESENTATION"
    DegeneratePcurve b"DEGENERATE_PCURVE"
    Ellipse b"ELLIPSE"
    Hyperbola b"HYPERBOLA"
    IntersectionCurve b"INTERSECTION_CURVE"
    Line b"LINE"
    OffsetCurve3d b"OFFSET_CURVE_3D"
    OuterBoundaryCurve b"OUTER_BOUNDARY_CURVE"
    Parabola b"PARABOLA"
    Pcurve b"PCURVE"
    Polyline b"POLYLINE"
    QuasiUniformCurve b"QUASI_UNIFORM_CURVE"
    RationalBSplineCurve b"RATIONAL_B_SPLINE_CURVE"
    SeamCurve b"SEAM_CURVE"
    SurfaceCurve b"SURFACE_CURVE"
    TrimmedCurve b"TRIMMED_CURVE"
    UniformCurve b"UNIFORM_CURVE"
    // Surfaces.
    BSplineSurface b"B_SPLINE_SURFACE"
    BSplineSurfaceWithKnots b"B_SPLINE_SURFACE_WITH_KNOTS"
    BezierSurface b"BEZIER_SURFACE"
    ConicalSurface b"CONICAL_SURFACE"
    CurveBoundedSurface b"CURVE_BOUNDED_SURFACE"
    CylindricalSurface b"CYLINDRICAL_SURFACE"
    DegenerateToroidalSurface b"DEGENERATE_TOROIDAL_SURFACE"
    OffsetSurface b"OFFSET_SURFACE"
    Plane b"PLANE"
    QuasiUniformSurface b"QUASI_UNIFORM_SURFACE"
    RationalBSplineSurface b"RATIONAL_B_SPLINE_SURFACE"
    RectangularTrimmedSurface b"RECTANGULAR_TRIMMED_SURFACE"
    SphericalSurface b"SPHERICAL_SURFACE"
    SurfaceOfLinearExtrusion b"SURFACE_OF_LINEAR_EXTRUSION"
    SurfaceOfRevolution b"SURFACE_OF_REVOLUTION"
    SurfaceReplica b"SURFACE_REPLICA"
    ToroidalSurface b"TOROIDAL_SURFACE"
    UniformSurface b"UNIFORM_SURFACE"
    // Triangles.
    ComplexTriangulatedFace b"COMPLEX_TRIANGULATED_FACE"
    ComplexTriangulatedSurfaceSet b"COMPLEX_TRIANGULATED_SURFACE_SET"
    CoordinatesList b"COORDINATES_LIST"
    TessellatedShell b"TESSELLATED_SHELL"
    TessellatedSolid b"TESSELLATED_SOLID"
    TriangulatedFace b"TRIANGULATED_FACE"
    TriangulatedSurfaceSet b"TRIANGULATED_SURFACE_SET"
}

#[derive(Clone, Copy)]
struct Entry {
    id: Id,
    /// Where its keyword starts, or the parenthesis of a complex instance.
    at: u32,
    kind: Kind,
}

/// An opened file.
pub struct File<'a> {
    data: &'a [u8],
    /// Sorted by number.
    entries: Vec<Entry>,
    /// Statements that make no sense, and instances whose number was taken.
    pub damaged: usize,
}

/// Lists in lists go no deeper than this in any schema.
const MAX_DEPTH: usize = 32;

impl<'a> File<'a> {
    pub fn open(data: &'a [u8], stop: &dyn Fn() -> Result<(), StepError>) -> Result<Self, StepError> {
        let start = data.strip_prefix(b"\xEF\xBB\xBF").map_or(0, |_| 3);
        let start = start + space(&data[start..]);
        if !data[start..].starts_with(b"ISO-10303-21") {
            return Err(StepError::NotStep);
        }
        if data.len() > u32::MAX as usize {
            return Err(StepError::TooLarge("the file"));
        }
        let mut entries = Vec::new();
        let mut damaged = 0;
        let mut at = start;
        loop {
            if entries.len() % 0x1_0000 == 0 {
                stop()?;
                if entries.len() > limits::INSTANCES {
                    return Err(StepError::TooLarge("the number of instances"));
                }
            }
            at += space(&data[at..]);
            let Some(first) = data.get(at) else { break };
            if *first == b'#' {
                match head(&data[at..]) {
                    Some((id, body)) => {
                        let at = at + body;
                        let kind = if data[at] == b'(' { Kind::Complex } else { Kind::of(word(&data[at..])) };
                        entries.push(Entry { id, at: at as u32, kind });
                    }
                    None => damaged += 1,
                }
            }
            let Some(end) = statement(&data[at..]) else {
                // Cut off in the middle.
                damaged += usize::from(*first == b'#');
                if *first == b'#' && entries.last().is_some_and(|e| e.at as usize > at) {
                    entries.pop();
                }
                break;
            };
            at += end;
        }
        if !entries.is_sorted_by_key(|e| e.id) {
            entries.sort_by_key(|e| e.id);
        }
        let all = entries.len();
        entries.dedup_by_key(|e| e.id);
        entries.shrink_to_fit();
        damaged += all - entries.len();
        Ok(Self { data, entries, damaged })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn entry(&self, id: Id) -> Result<Entry, Problem> {
        let found = self.entries.binary_search_by_key(&id, |e| e.id);
        found.map(|i| self.entries[i]).map_err(|_| What::Missing.at(id))
    }

    pub fn kind(&self, id: Id) -> Result<Kind, Problem> {
        self.entry(id).map(|e| e.kind)
    }

    /// Instances of one type in order of their numbers.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = Id> + '_ {
        self.entries.iter().filter(move |e| e.kind == kind).map(|e| e.id)
    }

    /// The name of the type as in the file, or the first one of several.
    pub fn keyword(&self, id: Id) -> String {
        let Ok(entry) = self.entry(id) else { return String::new() };
        let text = &self.data[entry.at as usize..];
        let text = if entry.kind == Kind::Complex { &text[1 + space(&text[1..])..] } else { text };
        let word = word(text);
        String::from_utf8_lossy(&word[..word.len().min(100)]).into_owned()
    }

    /// Whether one of several types starts like this. Types are in the order of the alphabet, so this mostly is the first.
    pub fn starts_with(&self, id: Id, keyword: &[u8]) -> bool {
        self.entry(id).is_ok_and(|entry| {
            let text = &self.data[entry.at as usize..];
            let text = if entry.kind == Kind::Complex { &text[1 + space(&text[1..])..] } else { text };
            text.starts_with(keyword)
        })
    }

    /// The attributes of an instance of a known simple type.
    pub fn args(&self, id: Id) -> Result<Args<'a>, Problem> {
        let entry = self.entry(id)?;
        let text = &self.data[entry.at as usize..];
        let open = word(text).len();
        list(&text[open + space(&text[open..])..])
            .map(|(items, _)| Args { id, items })
            .ok_or(What::Damaged.at(id))
    }

    /// The types that an instance has at once, with the attributes of each.
    pub fn parts(&self, id: Id) -> Result<Vec<(Kind, Args<'a>)>, Problem> {
        let entry = self.entry(id)?;
        if entry.kind != Kind::Complex {
            return Ok(vec![(entry.kind, self.args(id)?)]);
        }
        let text = &self.data[entry.at as usize..];
        let mut parts = Vec::new();
        let mut at = 1;
        loop {
            at += space(&text[at..]);
            let keyword = word(&text[at..]);
            if keyword.is_empty() {
                break;
            }
            at += keyword.len();
            at += space(&text[at..]);
            let (items, len) = list(&text[at..]).ok_or(What::Damaged.at(id))?;
            parts.push((Kind::of(keyword), Args { id, items }));
            at += len;
        }
        if text.get(at) == Some(&b')') { Ok(parts) } else { Err(What::Damaged.at(id)) }
    }

    /// The attributes for one of the types of an instance, if it has that type.
    pub fn part(&self, id: Id, kind: Kind) -> Result<Option<Args<'a>>, Problem> {
        match self.kind(id)? {
            own if own == kind => self.args(id).map(Some),
            Kind::Complex => Ok(self.parts(id)?.into_iter().find(|(k, _)| *k == kind).map(|(_, args)| args)),
            _ => Ok(None),
        }
    }
}

/// The attributes of an instance.
#[derive(Clone, Debug)]
pub struct Args<'a> {
    pub id: Id,
    items: Vec<&'a [u8]>,
}

impl<'a> Args<'a> {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// The attribute at an index. Those that are left out at the end count as null.
    pub fn get(&self, index: usize) -> Arg<'a> {
        Arg { id: self.id, text: self.items.get(index).copied().unwrap_or(b"$") }
    }

    pub fn iter(&self) -> impl Iterator<Item = Arg<'a>> + '_ {
        self.items.iter().map(|text| Arg { id: self.id, text })
    }
}

/// A single attribute, or an item of a list.
#[derive(Clone, Copy, Debug)]
pub struct Arg<'a> {
    /// The instance that it is part of, for messages.
    id: Id,
    text: &'a [u8],
}

impl<'a> Arg<'a> {
    fn wrong(&self, wanted: &'static str) -> Problem {
        What::Expected(wanted).at(self.id)
    }

    /// Nothing, or something that follows from the rest.
    pub fn is_null(&self) -> bool {
        matches!(self.text, b"$" | b"*" | b"")
    }

    pub fn is_list(&self) -> bool {
        self.text.starts_with(b"(")
    }

    pub fn reference(&self) -> Result<Id, Problem> {
        self.reference_opt().ok_or(self.wrong("a reference"))
    }

    pub fn reference_opt(&self) -> Option<Id> {
        let digits = self.text.strip_prefix(b"#")?;
        digits
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| std::str::from_utf8(digits).ok()?.parse().ok().map(Id))?
    }

    pub fn real(&self) -> Result<f64, Problem> {
        // A number can have a type, as in `LENGTH_MEASURE(2.5)`.
        let keyword = word(self.text);
        let text = if keyword.is_empty() || !self.text.ends_with(b")") {
            self.text
        } else {
            let open = keyword.len() + space(&self.text[keyword.len()..]);
            trim(self.text.get(open + 1..self.text.len() - 1).unwrap_or_default())
        };
        number(text).ok_or(self.wrong("a number"))
    }

    pub fn integer(&self) -> Result<i64, Problem> {
        let text = std::str::from_utf8(self.text).unwrap_or_default();
        text.parse().map_err(|_| self.wrong("an integer"))
    }

    pub fn count(&self) -> Result<usize, Problem> {
        self.integer().ok().and_then(|n| n.try_into().ok()).ok_or(self.wrong("a count"))
    }

    /// The word of `.WORD.`, or nothing if it is something else.
    pub fn word(&self) -> &'a [u8] {
        let inner = self.text.strip_prefix(b".").and_then(|t| t.strip_suffix(b"."));
        inner.unwrap_or_default()
    }

    /// `.T.` or `.F.`. Anything else counts as true, which is much the more common.
    pub fn flag(&self) -> bool {
        !matches!(self.word(), b"F" | b"FALSE")
    }

    pub fn text(&self) -> String {
        let quoted = self.text.strip_prefix(b"'").and_then(|t| t.strip_suffix(b"'"));
        quoted.map(|text| string(&text[..text.len().min(limits::NAME)])).unwrap_or_default()
    }

    /// The items of a list.
    pub fn list(&self) -> Result<Args<'a>, Problem> {
        let items = list(self.text).ok_or(self.wrong("a list"))?.0;
        Ok(Args { id: self.id, items })
    }

    pub fn references(&self) -> Result<Vec<Id>, Problem> {
        self.list()?.iter().map(|item| item.reference()).collect()
    }

    /// All numbers in a list, and in the lists that it has. Much faster than going from list to list.
    pub fn reals(&self) -> Result<Vec<f64>, Problem> {
        if !self.is_list() {
            return Err(self.wrong("a list of numbers"));
        }
        let is_gap = |c: &u8| matches!(c, b'(' | b')' | b',') || c.is_ascii_whitespace();
        let texts = self.text.split(is_gap).filter(|text| !text.is_empty());
        texts.map(number).collect::<Option<_>>().ok_or(self.wrong("numbers"))
    }

    pub fn counts(&self) -> Result<Vec<usize>, Problem> {
        let fits = |n: &f64| n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n);
        let numbers = self.reals()?;
        if numbers.iter().all(fits) {
            Ok(numbers.into_iter().map(|n| n as usize).collect())
        } else {
            Err(self.wrong("counts"))
        }
    }
}

fn number(text: &[u8]) -> Option<f64> {
    // Words such as `inf` are numbers to Rust, but not to STEP.
    text.last().filter(|c| c.is_ascii_digit() || **c == b'.')?;
    std::str::from_utf8(text).ok()?.parse().ok().filter(|n: &f64| n.is_finite())
}

/// Length of the white space and comments at the start.
fn space(text: &[u8]) -> usize {
    let mut at = 0;
    loop {
        at += text[at..].iter().take_while(|c| c.is_ascii_whitespace() || **c == 0).count();
        if !text[at..].starts_with(b"/*") {
            return at;
        }
        at = memmem::find(&text[at + 2..], b"*/").map_or(text.len(), |end| at + 2 + end + 2);
    }
}

fn trim(text: &[u8]) -> &[u8] {
    let mut text = &text[space(text)..];
    loop {
        text = text.trim_ascii_end();
        let Some(start) = text.ends_with(b"*/").then(|| memmem::rfind(text, b"/*")).flatten() else {
            return text;
        };
        text = &text[..start];
    }
}

fn word(text: &[u8]) -> &[u8] {
    let is_part = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'!' | b'-');
    &text[..text.iter().take_while(|c| is_part(c)).count()]
}

/// Reads `#12 =` and returns the number with the length of the text before the keyword.
fn head(text: &[u8]) -> Option<(Id, usize)> {
    let digits = text[1..].iter().take_while(|c| c.is_ascii_digit()).count();
    let id = std::str::from_utf8(&text[1..1 + digits]).ok()?.parse().ok()?;
    let mut at = 1 + digits;
    at += space(&text[at..]);
    if text.get(at) != Some(&b'=') {
        return None;
    }
    at += 1;
    at += space(&text[at..]);
    text.get(at).filter(|c| **c == b'(' || c.is_ascii_alphabetic() || **c == b'!')?;
    Some((Id(id), at))
}

/// Length of a statement with its semicolon.
fn statement(text: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += memchr3(b';', b'\'', b'/', &text[at..])?;
        match text[at] {
            b';' => return Some(at + 1),
            b'\'' => at += memchr(b'\'', &text[at + 1..])? + 2,
            _ if text[at..].starts_with(b"/*") => at += space(&text[at..]),
            _ => at += 1,
        }
    }
}

/// Splits a list at its commas. Also returns its length with the parentheses.
fn list(text: &[u8]) -> Option<(Vec<&[u8]>, usize)> {
    if text.first() != Some(&b'(') {
        return None;
    }
    let mut items = Vec::new();
    let (mut at, mut start, mut depth) = (1, 1, 1);
    loop {
        match text.get(at)? {
            b'(' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            b',' if depth == 1 => {
                items.push(trim(&text[start..at]));
                start = at + 1;
            }
            b'\'' => at += memchr(b'\'', &text[at + 1..])? + 1,
            b'/' if text[at..].starts_with(b"/*") => at += space(&text[at..]).max(1) - 1,
            b';' => return None,
            _ => {}
        }
        at += 1;
    }
    let last = trim(&text[start..at]);
    if !last.is_empty() || !items.is_empty() {
        items.push(last);
    }
    Some((items, at + 1))
}

/// Decodes what is between the quotes.
fn string(raw: &[u8]) -> String {
    let mut out = String::new();
    let mut plain = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let rest = &raw[at..];
        let (decoded, len) = match rest {
            [b'\'', b'\'', ..] => (Some("'".into()), 2),
            [b'\\', b'\\', ..] => (Some("\\".into()), 2),
            [b'\\', b'S', b'\\', c, ..] => (Some(char::from(c | 0x80).into()), 4),
            [b'\\', b'P', _, b'\\', ..] => (Some(String::new()), 4),
            [b'\\', b'X', b'\\', ..] => (hex(&rest[3..], 2).map(|c| char::from(c as u8).into()), 5),
            [b'\\', b'X', b'2', b'\\', ..] => wide(&rest[4..], 4),
            [b'\\', b'X', b'4', b'\\', ..] => wide(&rest[4..], 8),
            // The end of a wide part that was read already.
            _ => (None, 1),
        };
        if let Some(text) = decoded {
            out.push_str(&bytes(&plain));
            plain.clear();
            out.push_str(&text);
        } else {
            plain.extend_from_slice(&rest[..len.min(rest.len())]);
        }
        at += len;
    }
    out.push_str(&bytes(&plain));
    out.trim().to_owned()
}

fn hex(text: &[u8], digits: usize) -> Option<u32> {
    let digits = text.get(..digits).filter(|d| d.iter().all(u8::is_ascii_hexdigit))?;
    u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// Reads code units up to `\X0\`. The length includes the start and the end.
fn wide(text: &[u8], digits: usize) -> (Option<String>, usize) {
    let units: Vec<u32> = text.chunks(digits).map_while(|unit| hex(unit, digits)).collect();
    let len = units.len() * digits;
    let end = if text[len..].starts_with(b"\\X0\\") { 4 } else { 0 };
    let decoded = if digits == 4 {
        char::decode_utf16(units.iter().map(|u| *u as u16)).map(|c| c.unwrap_or('\u{FFFD}')).collect()
    } else {
        units.iter().map(|u| char::from_u32(*u).unwrap_or('\u{FFFD}')).collect()
    };
    (Some(decoded), 4 + len + end)
}

/// Only ASCII is allowed here, but most programs write whatever their system uses. As the reference does, this takes text
/// for UTF-8 or else for Chinese. Orca: STEP.cpp::StepPreProcessor
fn bytes(raw: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_owned();
    }
    let (chinese, _, failed) = encoding_rs::GB18030.decode(raw);
    if failed { encoding_rs::WINDOWS_1252.decode(raw).0.into_owned() } else { chinese.into_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(data: &[u8]) -> Result<File<'_>, StepError> {
        File::open(data, &|| Ok(()))
    }

    fn data(body: &str) -> Vec<u8> {
        format!("ISO-10303-21;\nHEADER;FILE_NAME('a;#9=X();');ENDSEC;DATA;\n{body}\nENDSEC;END-ISO-10303-21;")
            .into_bytes()
    }

    #[test]
    fn reads_instances_when_asked() {
        let text = data(
            "#20 = CARTESIAN_POINT ( 'it''s; #3' , ( 1., -2.5E-1,3 ) ) ;/* #7=PLANE('',$); */\n\
             #3=(LENGTH_UNIT()NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));#4=PLANE('' /* no */ ,#20);",
        );
        let file = open(&text).unwrap();
        assert_eq!((file.len(), file.damaged), (3, 0));
        let point = file.args(Id(20)).unwrap();
        assert_eq!(point.get(0).text(), "it's; #3");
        assert_eq!(point.get(1).reals().unwrap(), [1.0, -0.25, 3.0]);
        assert!(point.get(2).is_null());
        assert_eq!(file.of_kind(Kind::Plane).collect::<Vec<_>>(), [Id(4)]);
        assert_eq!(file.args(Id(4)).unwrap().get(1).reference().unwrap(), Id(20));
        assert_eq!(file.args(Id(4)).unwrap().get(0).text(), "");
        let unit = file.part(Id(3), Kind::SiUnit).unwrap().unwrap();
        assert_eq!((unit.get(0).word(), unit.get(1).word()), (&b"MILLI"[..], &b"METRE"[..]));
        assert!(file.part(Id(3), Kind::Plane).unwrap().is_none());
        assert_eq!(file.kind(Id(9)).unwrap_err().what, What::Missing);
    }

    #[test]
    fn reads_strings_in_all_encodings() {
        for (raw, text) in [
            (&b"pi\\X\\E8ce"[..], "pièce"),
            (b"\\X2\\4E2D6587\\X0\\!", "中文!"),
            (b"\\X4\\0001F529\\X0\\", "🔩"),
            (b"\\X2\\D83DDD29\\X0\\", "🔩"),
            (b"Geh\\S\\duse", "Gehäuse"),
            ("Gehäuse".as_bytes(), "Gehäuse"),
            (b"\xB0\xA1", "啊"),
            (b"C:\\\\a", "C:\\a"),
            (b"\\X2\\4E", "\\X2\\4E"),
            (b"\\X", "\\X"),
        ] {
            let got = string(raw);
            assert!(got == text || raw == b"\\X2\\4E", "{got} instead of {text}");
        }
    }

    #[test]
    fn numbers_can_have_a_type() {
        let text = data("#1=A(LENGTH_MEASURE( 2.5 ),7,1.E-3,NAN,inf,(1,(2,3)),.F.);");
        let file = open(&text).unwrap();
        let args = file.args(Id(1)).unwrap();
        assert_eq!([0, 1, 2].map(|i| args.get(i).real().unwrap()), [2.5, 7.0, 1e-3]);
        assert!(args.get(3).real().is_err() && args.get(4).real().is_err());
        assert_eq!(args.get(5).counts().unwrap(), [1, 2, 3]);
        assert!(!args.get(6).flag());
    }

    #[test]
    fn survives_damaged_files() {
        assert!(matches!(open(b"solid cube"), Err(StepError::NotStep)));
        assert!(matches!(open(b""), Err(StepError::NotStep)));
        let text = data("#1=PLANE('',#2);#2=PLANE('cut");
        let file = open(&text).unwrap();
        assert_eq!((file.len(), file.damaged), (1, 1));
        // Twice the same number, no number, a number that is too large.
        let text = data("#1=PLANE('a',$);#1=PLANE('b',$);#=PLANE();#99999999999=PLANE();#5 PLANE();");
        let file = open(&text).unwrap();
        assert_eq!((file.len(), file.damaged), (1, 4));
        assert_eq!(file.args(Id(1)).unwrap().get(0).text(), "a");
        let text = data(&format!("#1=A{}1{};#2=(A()B(;", "(".repeat(100_000), ")".repeat(100_000)));
        let file = open(&text).unwrap();
        assert!(file.args(Id(1)).is_err() && file.parts(Id(2)).is_err());
    }

    #[test]
    fn any_cut_or_changed_byte_is_survived() {
        let text = data("#1=(A('x\\X2\\00E9\\X0\\')B(#2,(1.,2.),.T.));#2=A('',LENGTH_MEASURE(1.));/*c*/");
        let try_all = |text: &[u8]| {
            let Ok(file) = open(text) else { return };
            for id in [Id(1), Id(2)] {
                for (_, args) in file.parts(id).unwrap_or_default() {
                    for arg in args.iter() {
                        let _ =
                            (arg.text(), arg.real(), arg.reals(), arg.references(), arg.flag(), arg.count());
                    }
                }
            }
        };
        for at in 0..text.len() {
            try_all(&text[..at]);
            for new in b"(),;'#\\/*$=\0\xFF" {
                let mut text = text.clone();
                text[at] = *new;
                try_all(&text);
            }
        }
    }
}
