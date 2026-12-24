//! Products, how they are put together, and the units of what they are made of.

use rslicer_geometry::glam::DAffine3;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::budget::Share;
use crate::decode::Decoder;
use crate::error::{Problem, StepError, What};
use crate::limits;
use crate::p21::{File, Id, Kind};

/// Sizes of the units of lengths and angles, in mm and radians.
pub type Units = [f64; 2];

/// Something with a shape, which can be in several places.
#[derive(Debug, Default)]
pub struct Item {
    pub name: String,
    pub shapes: Vec<Shape>,
}

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub id: Id,
    pub units: Units,
    pub kind: Kind,
    /// The representation that lists it, which can have a colour.
    pub of: Id,
}

#[derive(Debug)]
pub struct Place {
    pub name: String,
    /// To the assembly around it.
    pub transform: DAffine3,
    pub item: Option<u32>,
    pub inner: Vec<Place>,
}

#[derive(Default)]
pub struct Tree {
    pub items: Vec<Item>,
    pub roots: Vec<Place>,
    pub problems: Vec<Problem>,
}

/// One product used in another.
struct Usage {
    name: String,
    child: Id,
    /// The relation of the shapes, with a transformation.
    relation: Option<Id>,
}

struct Builder<'a> {
    file: &'a File<'a>,
    share: &'a Share<'a>,
    tree: Tree,
    /// Representations of each product.
    shapes_of: FxHashMap<Id, Vec<Id>>,
    is_owned: FxHashSet<Id>,
    /// Representations of the same thing.
    same: FxHashMap<Id, Vec<Id>>,
    /// Representations placed in another without a product.
    placed: FxHashMap<Id, Vec<(Id, Id)>>,
    usages: FxHashMap<Id, Vec<Usage>>,
    item_of: FxHashMap<Id, (Option<u32>, Vec<Id>)>,
    units: FxHashMap<Id, Units>,
    places: usize,
    /// How many items were looked at.
    items: usize,
    is_overrun: bool,
}

type Result<T> = std::result::Result<T, Problem>;

pub fn read(file: &File, share: &Share) -> std::result::Result<Tree, StepError> {
    let mut builder = Builder {
        file,
        share,
        tree: Tree::default(),
        shapes_of: FxHashMap::default(),
        is_owned: FxHashSet::default(),
        same: FxHashMap::default(),
        placed: FxHashMap::default(),
        usages: FxHashMap::default(),
        item_of: FxHashMap::default(),
        units: FxHashMap::default(),
        places: 0,
        items: 0,
        is_overrun: false,
    };
    builder.index();
    builder.products()?;
    if builder.tree.items.iter().all(|item| item.shapes.is_empty()) {
        builder.loose()?;
    }
    if builder.is_overrun {
        return Err(StepError::TooLarge("the number of parts"));
    }
    Ok(builder.tree)
}

impl<'a> Builder<'a> {
    /// Keeps a problem and goes on.
    fn note<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|problem| self.tree.problems.push(problem)).ok()
    }

    fn index(&mut self) {
        let file = self.file;
        for id in file.of_kind(Kind::ShapeDefinitionRepresentation) {
            let read = || -> Result<Option<(Id, Id)>> {
                let args = file.args(id)?;
                let product = self.product_of(args.get(0).reference()?)?;
                Ok(product.zip(args.get(1).reference_opt()))
            };
            if let Some(Some((product, shape))) = self.note(read()) {
                self.shapes_of.entry(product).or_default().push(shape);
                self.is_owned.insert(shape);
            }
        }

        let mut relation_of = FxHashMap::default();
        let mut used = FxHashSet::default();
        for id in file.of_kind(Kind::ContextDependentShapeRepresentation) {
            let read = || -> Result<(Id, Id)> {
                let args = file.args(id)?;
                let shape = args.get(1).reference()?;
                Ok((args.get(0).reference()?, file.args(shape)?.get(2).reference()?))
            };
            if let Some((relation, usage)) = self.note(read()) {
                relation_of.insert(usage, relation);
                used.insert(relation);
            }
        }
        for id in file.of_kind(Kind::NextAssemblyUsageOccurrence) {
            let read = || -> Result<(Id, Usage)> {
                let args = file.args(id)?;
                let relation = relation_of.get(&id).copied();
                let usage = Usage { name: args.get(1).text(), child: args.get(4).reference()?, relation };
                Ok((args.get(3).reference()?, usage))
            };
            if let Some((parent, usage)) = self.note(read()) {
                self.usages.entry(parent).or_default().push(usage);
            }
        }

        let simple = [Kind::ShapeRepresentationRelationship, Kind::RepresentationRelationship];
        for id in simple.into_iter().flat_map(|kind| file.of_kind(kind)) {
            if let Some([a, b]) = self.note(self.related(id)) {
                self.same.entry(a).or_default().push(b);
                self.same.entry(b).or_default().push(a);
            }
        }
        for id in file.of_kind(Kind::Complex) {
            if used.contains(&id) || !file.starts_with(id, b"REPRESENTATION_RELATIONSHIP") {
                continue;
            }
            if let Some([child, parent]) = self.note(self.related(id)) {
                self.placed.entry(parent).or_default().push((child, id));
            }
        }
    }

    /// The product that a `PRODUCT_DEFINITION_SHAPE` is of.
    fn product_of(&self, shape: Id) -> Result<Option<Id>> {
        if self.file.kind(shape)? != Kind::ProductDefinitionShape {
            return Ok(None);
        }
        let Some(product) = self.file.args(shape)?.get(2).reference_opt() else { return Ok(None) };
        let is_product = matches!(
            self.file.kind(product)?,
            Kind::ProductDefinition | Kind::ProductDefinitionWithAssociatedDocuments
        );
        Ok(is_product.then_some(product))
    }

    fn related(&self, relation: Id) -> Result<[Id; 2]> {
        let file = self.file;
        let args = match file.kind(relation)? {
            Kind::Complex => file
                .part(relation, Kind::RepresentationRelationship)?
                .ok_or(What::Expected("two representations").at(relation))?,
            _ => file.args(relation)?,
        };
        Ok([args.get(2).reference()?, args.get(3).reference()?])
    }

    fn products(&mut self) -> std::result::Result<(), StepError> {
        let is_child: FxHashSet<Id> = self.usages.values().flatten().map(|usage| usage.child).collect();
        let kinds = [Kind::ProductDefinition, Kind::ProductDefinitionWithAssociatedDocuments];
        let mut all: Vec<Id> = kinds.into_iter().flat_map(|kind| self.file.of_kind(kind)).collect();
        all.sort_unstable();
        let has_shape = |id: &Id| self.shapes_of.contains_key(id) || self.usages.contains_key(id);
        let mut roots: Vec<Id> =
            all.iter().copied().filter(|id| !is_child.contains(id) && has_shape(id)).collect();
        if roots.is_empty() {
            // Products in a circle.
            roots.extend(all.into_iter().find(has_shape));
        }
        for root in roots {
            let place = self.product(root, String::new(), DAffine3::IDENTITY, limits::LEVELS)?;
            self.tree.roots.push(place);
        }
        Ok(())
    }

    fn count(&mut self) -> std::result::Result<(), StepError> {
        self.places += 1;
        if self.places > limits::PLACES { Err(StepError::TooLarge("the number of parts")) } else { Ok(()) }
    }

    fn product(
        &mut self,
        id: Id,
        usage: String,
        transform: DAffine3,
        depth: usize,
    ) -> std::result::Result<Place, StepError> {
        self.count()?;
        let name = self.note(self.name(id)).unwrap_or_default();
        let name = if name.is_empty() { usage } else { name };
        let mut place = Place { name: name.clone(), transform, item: None, inner: Vec::new() };
        if depth == 0 {
            self.tree.problems.push(What::TooDeep.at(id));
            return Ok(place);
        }
        let shapes = self.shapes_of.get(&id).cloned().unwrap_or_default();
        self.shape(&mut place, id, &shapes, name, depth)?;
        let usages = self.usages.remove(&id).unwrap_or_default();
        for usage in &usages {
            let transform = match usage.relation {
                Some(relation) => {
                    let found = self.placement(relation, Some(usage.child));
                    let Some(transform) = self.note(found) else { continue };
                    transform
                }
                None => DAffine3::IDENTITY,
            };
            let inner = self.product(usage.child, usage.name.clone(), transform, depth - 1)?;
            place.inner.push(inner);
        }
        // Back for the next place. Without it for now, nothing can contain itself.
        self.usages.insert(id, usages);
        Ok(place)
    }

    /// Fills a place with the shapes of representations and of everything that these refer to.
    fn shape(
        &mut self,
        place: &mut Place,
        key: Id,
        representations: &[Id],
        name: String,
        depth: usize,
    ) -> std::result::Result<(), StepError> {
        let all = match self.item_of.get(&key) {
            Some((item, all)) => {
                place.item = *item;
                all.clone()
            }
            None => {
                let mut all = representations.to_vec();
                let mut at = 0;
                while let Some(id) = all.get(at).filter(|_| all.len() < 1000) {
                    let more = self.same.get(id).into_iter().flatten();
                    let more: Vec<Id> =
                        more.filter(|id| !self.is_owned.contains(id) && !all.contains(id)).copied().collect();
                    all.extend(more.into_iter().take(1000));
                    at += 1;
                }
                let mut item = Item { name, shapes: Vec::new() };
                for id in &all {
                    let found = self.shapes(*id);
                    item.shapes.extend(self.note(found).into_iter().flatten());
                }
                self.tree.problems.extend(leave_out_copies(self.file, &mut item.shapes));
                if !item.shapes.is_empty() {
                    place.item = Some(self.tree.items.len() as u32);
                    self.tree.items.push(item);
                }
                self.item_of.insert(key, (place.item, all.clone()));
                all
            }
        };
        for id in all {
            for (child, relation) in self.placed.get(&id).cloned().unwrap_or_default() {
                let found = self.placement(relation, None);
                if let Some(transform) = self.note(found) {
                    let inner = self.representation(child, transform, depth - 1)?;
                    place.inner.push(inner);
                }
            }
            let mapped = self.mapped(id);
            for (child, transform) in self.note(mapped).unwrap_or_default() {
                let inner = self.representation(child, transform, depth - 1)?;
                place.inner.push(inner);
            }
        }
        Ok(())
    }

    fn representation(
        &mut self,
        id: Id,
        transform: DAffine3,
        depth: usize,
    ) -> std::result::Result<Place, StepError> {
        self.count()?;
        let read = || Ok(self.file.args(id)?.get(0).text());
        let name = self.note(read()).unwrap_or_default();
        let mut place = Place { name: name.clone(), transform, item: None, inner: Vec::new() };
        if depth == 0 {
            self.tree.problems.push(What::TooDeep.at(id));
        } else {
            self.shape(&mut place, id, &[id], name, depth)?;
        }
        Ok(place)
    }

    /// Orca: STEP.cpp::getNamedSolids
    fn name(&self, product: Id) -> Result<String> {
        let formation = self.file.args(product)?.get(2).reference()?;
        let product = self.file.args(formation)?.get(2).reference()?;
        let args = self.file.args(product)?;
        let name = args.get(1).text();
        Ok(if name.trim().is_empty() { args.get(0).text() } else { name })
    }

    /// Items and units of a representation.
    fn items(&mut self, id: Id) -> Result<(Vec<Id>, Units)> {
        let args = match self.file.kind(id)? {
            Kind::Complex => {
                let part = self.file.part(id, Kind::Representation)?;
                part.ok_or(What::Expected("a representation").at(id))?
            }
            _ => self.file.args(id)?,
        };
        let units = match args.get(2).reference_opt() {
            Some(context) => self.units_of(context),
            None => [1.0; 2],
        };
        let items = args.get(1).references()?;
        self.items += 1 + items.len();
        if self.items > limits::ITEMS {
            self.is_overrun = true;
            return Err(What::TooLarge("the number of parts").at(id));
        }
        Ok((items, units))
    }

    fn shapes(&mut self, id: Id) -> Result<Vec<Shape>> {
        let (items, units) = self.items(id)?;
        let mut shapes = Vec::new();
        for item in items {
            match self.file.kind(item) {
                Ok(kind) if is_shape(kind) => shapes.push(Shape { id: item, units, kind, of: id }),
                Ok(Kind::Complex) if is_solid(self.file, item) => {
                    shapes.push(Shape { id: item, units, kind: Kind::Complex, of: id });
                }
                Ok(Kind::Other) => {
                    let keyword = self.file.keyword(item);
                    if UNSUPPORTED.contains(&keyword.as_str()) {
                        self.tree.problems.push(What::Unsupported(keyword).at(item));
                    }
                }
                Ok(_) => {}
                Err(problem) => self.tree.problems.push(problem),
            }
        }
        Ok(shapes)
    }

    /// Representations that are part of another as a whole, with where they are.
    fn mapped(&mut self, id: Id) -> Result<Vec<(Id, DAffine3)>> {
        let (items, units) = self.items(id)?;
        let mut all = Vec::new();
        for item in items {
            if self.file.kind(item) != Ok(Kind::MappedItem) {
                continue;
            }
            let mut read = || -> Result<(Id, DAffine3)> {
                let args = self.file.args(item)?;
                let source = self.file.args(args.get(1).reference()?)?;
                let inner = source.get(1).reference()?;
                let inner_units = self.items(inner)?.1;
                let origin = self.decoder(inner_units).operator(source.get(0).reference()?)?;
                let target = self.decoder(units).operator(args.get(2).reference()?)?;
                Ok((inner, target * origin.inverse()))
            };
            let found = read();
            all.extend(self.note(found));
        }
        Ok(all)
    }

    fn decoder(&self, [length, angle]: Units) -> Decoder<'a> {
        Decoder { file: self.file, length, angle, share: self.share }
    }

    /// The transformation of a relation from the child to the assembly around it.
    // Orca: STEPCAFControl_Reader.cxx::Transfer
    fn placement(&mut self, relation: Id, child: Option<Id>) -> Result<DAffine3> {
        let [first, second] = self.related(relation)?;
        let Some(args) = self.file.part(relation, Kind::RepresentationRelationshipWithTransformation)? else {
            return Ok(DAffine3::IDENTITY);
        };
        let by = args.get(0).reference()?;
        if self.file.kind(by)? != Kind::ItemDefinedTransformation {
            let units = self.items(second)?.1;
            return self.decoder(units).operator(by);
        }
        let args = self.file.args(by)?;
        let units = [self.items(first)?.1, self.items(second)?.1];
        let from = self.decoder(units[0]).frame(args.get(2).reference()?)?.affine();
        let to = self.decoder(units[1]).frame(args.get(3).reference()?)?.affine();
        let is_child =
            |id: &Id| child.and_then(|c| self.shapes_of.get(&c)).is_some_and(|all| all.contains(id));
        // The child comes first, but some programs have it the other way around.
        let is_reversed = is_child(&second) && !is_child(&first);
        Ok(if is_reversed { from * to.inverse() } else { to * from.inverse() })
    }

    fn units_of(&mut self, context: Id) -> Units {
        if let Some(units) = self.units.get(&context) {
            return *units;
        }
        let mut units = [None; 2];
        let read = || -> Result<Vec<Id>> {
            match self.file.part(context, Kind::GlobalUnitAssignedContext)? {
                Some(args) => {
                    args.iter().find(|arg| arg.is_list()).map_or(Ok(Vec::new()), |list| list.references())
                }
                None => Ok(Vec::new()),
            }
        };
        for unit in self.note(read()).unwrap_or_default() {
            let found = unit_size(self.file, unit, 4);
            if let Some(Some((kind, size))) = self.note(found) {
                units[kind].get_or_insert(size);
            }
        }
        let units = units.map(|unit| unit.unwrap_or(1.0));
        self.units.insert(context, units);
        units
    }

    /// For files without products, or where they do not lead anywhere.
    fn loose(&mut self) -> std::result::Result<(), StepError> {
        let kinds = [
            Kind::AdvancedBrepShapeRepresentation,
            Kind::FacetedBrepShapeRepresentation,
            Kind::ManifoldSurfaceShapeRepresentation,
            Kind::GeometricallyBoundedSurfaceShapeRepresentation,
            Kind::TessellatedShapeRepresentation,
            Kind::ShapeRepresentation,
            Kind::Representation,
        ];
        let mut all: Vec<Id> = kinds.into_iter().flat_map(|kind| self.file.of_kind(kind)).collect();
        all.sort_unstable();
        let mut inner: FxHashSet<Id> = self.placed.values().flatten().map(|(child, _)| *child).collect();
        for map in self.file.of_kind(Kind::RepresentationMap) {
            inner.extend(self.file.args(map).ok().and_then(|args| args.get(1).reference_opt()));
        }
        self.is_owned.clear();
        self.item_of.clear();
        self.tree.items.clear();
        self.tree.roots.clear();
        let mut seen: FxHashSet<Id> = FxHashSet::default();
        for id in all {
            if inner.contains(&id) || seen.contains(&id) {
                continue;
            }
            let place = self.representation(id, DAffine3::IDENTITY, limits::LEVELS)?;
            seen.extend(self.item_of.get(&id).into_iter().flat_map(|(_, all)| all));
            if place.item.is_some() || !place.inner.is_empty() {
                self.tree.roots.push(place);
            }
        }
        if !self.tree.items.is_empty() {
            return Ok(());
        }
        // Solids that nothing refers to.
        let context = self
            .file
            .of_kind(Kind::Complex)
            .find(|id| matches!(self.file.part(*id, Kind::GlobalUnitAssignedContext), Ok(Some(_))));
        let units = context.map_or([1.0; 2], |context| self.units_of(context));
        for kinds in [
            &[Kind::ManifoldSolidBrep, Kind::BrepWithVoids, Kind::FacetedBrep, Kind::TessellatedSolid][..],
            &[Kind::ShellBasedSurfaceModel, Kind::FaceBasedSurfaceModel, Kind::TessellatedShell],
            &[
                Kind::ClosedShell,
                Kind::OpenShell,
                Kind::TriangulatedSurfaceSet,
                Kind::ComplexTriangulatedSurfaceSet,
            ],
        ] {
            let all = kinds.iter().flat_map(|kind| self.file.of_kind(*kind).map(move |id| (*kind, id)));
            let shapes: Vec<Shape> = all.map(|(kind, id)| Shape { id, units, kind, of: id }).collect();
            if !shapes.is_empty() {
                self.tree.items.push(Item { name: String::new(), shapes });
                let (name, transform) = (String::new(), DAffine3::IDENTITY);
                self.tree.roots.push(Place { name, transform, item: Some(0), inner: Vec::new() });
                break;
            }
        }
        Ok(())
    }
}

/// Solids that are not made of faces.
const UNSUPPORTED: [&str; 18] = [
    "BLOCK",
    "BOOLEAN_CLIPPING_RESULT",
    "BOOLEAN_RESULT",
    "BOXED_HALF_SPACE",
    "CSG_SOLID",
    "EXTRUDED_AREA_SOLID",
    "EXTRUDED_FACE_SOLID",
    "HALF_SPACE_SOLID",
    "REVOLVED_AREA_SOLID",
    "REVOLVED_FACE_SOLID",
    "RIGHT_ANGULAR_WEDGE",
    "RIGHT_CIRCULAR_CONE",
    "RIGHT_CIRCULAR_CYLINDER",
    "SOLID_REPLICA",
    "SPHERE",
    "SWEPT_DISK_SOLID",
    "TORUS",
    "CUBIC_BEZIER_TRIANGULATED_FACE",
];

pub fn is_tessellated(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::TessellatedSolid
            | Kind::TessellatedShell
            | Kind::TriangulatedFace
            | Kind::ComplexTriangulatedFace
            | Kind::TriangulatedSurfaceSet
            | Kind::ComplexTriangulatedSurfaceSet
    )
}

pub fn is_surface(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::RectangularTrimmedSurface
            | Kind::CurveBoundedSurface
            | Kind::BSplineSurfaceWithKnots
            | Kind::BezierSurface
            | Kind::UniformSurface
            | Kind::QuasiUniformSurface
            | Kind::SphericalSurface
            | Kind::ToroidalSurface
    )
}

fn is_shape(kind: Kind) -> bool {
    is_tessellated(kind)
        || is_surface(kind)
        || matches!(
            kind,
            Kind::ManifoldSolidBrep
                | Kind::BrepWithVoids
                | Kind::FacetedBrep
                | Kind::ShellBasedSurfaceModel
                | Kind::FaceBasedSurfaceModel
                | Kind::GeometricSet
                | Kind::ClosedShell
                | Kind::OpenShell
                | Kind::OrientedClosedShell
                | Kind::OrientedOpenShell
                | Kind::ConnectedFaceSet
                | Kind::AdvancedFace
                | Kind::FaceSurface
        )
}

fn is_solid(file: &File, id: Id) -> bool {
    let is_solid =
        |kind: &Kind| matches!(kind, Kind::ManifoldSolidBrep | Kind::BrepWithVoids | Kind::FacetedBrep);
    file.parts(id).is_ok_and(|parts| parts.iter().any(|(kind, _)| is_solid(kind)))
}

/// Triangles in a file that also has the exact shape are only there for a quick look. Returns those that do not say what
/// they are a copy of and have another number of faces than any exact solid, as they could be something else.
fn leave_out_copies(file: &File, shapes: &mut Vec<Shape>) -> Vec<Problem> {
    let mut seen = FxHashSet::default();
    shapes.retain(|shape| seen.insert(shape.id));
    let has_exact = shapes.iter().any(|shape| !is_tessellated(shape.kind));
    let is_solid = |shape: &Shape| matches!(shape.kind, Kind::TessellatedSolid | Kind::TessellatedShell);
    let original = |shape: &Shape| file.args(shape.id).ok()?.get(2).reference_opt();
    if !shapes.iter().any(|shape| is_tessellated(shape.kind)) {
        return Vec::new();
    }
    let faces = |shell: Id| Some(file.args(shell).ok()?.get(1).references().ok()?.len());
    let exact: FxHashSet<usize> = shapes
        .iter()
        .filter(|shape| matches!(shape.kind, Kind::ManifoldSolidBrep | Kind::BrepWithVoids))
        .filter_map(|shape| faces(file.args(shape.id).ok()?.get(1).reference_opt()?))
        .collect();
    let mut unclear = Vec::new();
    shapes.retain(|shape| {
        if !is_tessellated(shape.kind) {
            return true;
        }
        let original = is_solid(shape).then(|| original(shape)).flatten();
        let is_alike = || faces(shape.id).is_some_and(|count| exact.contains(&count));
        if has_exact && is_solid(shape) && original.is_none() && !is_alike() {
            let what = format!("{} next to exact shapes", file.keyword(shape.id));
            unclear.push(What::Unsupported(what).at(shape.id));
        }
        !has_exact && !original.is_some_and(|id| seen.contains(&id))
    });
    unclear
}

/// Whether a unit is of lengths (0) or of angles (1), and its size in mm or radians.
fn unit_size(file: &File, id: Id, depth: usize) -> Result<Option<(usize, f64)>> {
    let depth = depth.checked_sub(1).ok_or(What::TooDeep.at(id))?;
    for (kind, args) in file.parts(id)? {
        match kind {
            Kind::SiUnit => {
                let words: Vec<&[u8]> =
                    args.iter().map(|arg| arg.word()).filter(|word| !word.is_empty()).collect();
                let (axis, base) = match words.last().copied() {
                    Some(b"METRE") => (0, 1000.0),
                    Some(b"RADIAN") => (1, 1.0),
                    _ => return Ok(None),
                };
                let power = match words[0] {
                    b"EXA" => 18,
                    b"PETA" => 15,
                    b"TERA" => 12,
                    b"GIGA" => 9,
                    b"MEGA" => 6,
                    b"KILO" => 3,
                    b"HECTO" => 2,
                    b"DECA" => 1,
                    b"DECI" => -1,
                    b"CENTI" => -2,
                    b"MILLI" => -3,
                    b"MICRO" => -6,
                    b"NANO" => -9,
                    b"PICO" => -12,
                    _ => 0,
                };
                // Dividing is exact where multiplying with a tenth is not.
                let size = if power < 0 { base / 10f64.powi(-power) } else { base * 10f64.powi(power) };
                return Ok(Some((axis, size)));
            }
            Kind::ConversionBasedUnit => {
                let by = args.get(args.len().saturating_sub(1)).reference()?;
                let measure = file.parts(by)?.into_iter().find(|(_, args)| args.len() >= 2);
                let measure = measure.ok_or(What::Expected("a size").at(by))?.1;
                let size = measure.get(0).real()?;
                let unit = unit_size(file, measure.get(1).reference()?, depth)?;
                if !(size > 0.0) {
                    return Err(What::Invalid("the size of the unit is not above zero").at(id));
                }
                return Ok(unit.map(|(axis, unit)| (axis, unit * size)));
            }
            _ => {}
        }
    }
    Ok(None)
}
