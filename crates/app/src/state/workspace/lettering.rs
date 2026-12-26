//! Text and drawings raised from a model, cut into it, or standing on their own. They are parts that remember how they were
//! made. While the tool is open the document follows every change, made by a worker.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, PoisonError};

use rslicer_emboss::{
    Drawing, Emboss, EmbossError, Face, Font, Fonts, Ignored, Relief, SVG_TOLERANCE, Surface, Svg,
    TEXT_TOLERANCE, TextSource, emboss, lay_out, place as put,
};
use rslicer_mesh::Monitor;
use rslicer_model::{Emboss as Record, Part, PartKind, Shared, SharedMesh, SvgFile};

use super::*;
use crate::engine::with_monitor;

/// The fonts of this computer. Finding them takes a moment, so a worker does it when the first text is made.
pub(super) type Typefaces = Arc<Mutex<Option<Fonts>>>;

fn with_fonts<R>(typefaces: &Typefaces, run: impl FnOnce(&mut Fonts) -> R) -> R {
    // A font that brought the reader down does not harm the list.
    let mut fonts = typefaces.lock().unwrap_or_else(PoisonError::into_inner);
    run(fonts.get_or_insert_with(Fonts::system))
}

/// What is raised or cut.
#[derive(Clone, Debug)]
pub enum Motif {
    Text(Box<TextSource>),
    Drawing(Arc<Sketch>),
}

/// An SVG file.
#[derive(Debug)]
pub struct Sketch {
    pub name: String,
    svg: Svg,
    file: SvgFile,
}

impl Sketch {
    /// What of the drawing is not in the shape.
    fn left_out(&self) -> Option<String> {
        let words: Vec<_> = self.svg.ignored().iter().map(|what| in_words(*what).to_owned()).collect();
        match &words[..] {
            [] => None,
            [text] if text == TEXT => Some("Its text was skipped: convert it to paths first".into()),
            words => Some(format!("Skipped in this file: {}.", listed(words))),
        }
    }
}

const TEXT: &str = "text";

fn in_words(what: Ignored) -> &'static str {
    match what {
        Ignored::Text => TEXT,
        Ignored::Image => "pictures",
        Ignored::Gradient => "gradients",
        Ignored::Pattern => "patterns",
        Ignored::Transparency => "transparency",
        Ignored::Mask => "masks",
        Ignored::Filter => "effects",
    }
}

/// Everything that decides about the part.
#[derive(Clone, Debug)]
pub struct Recipe {
    pub motif: Motif,
    pub how: Emboss,
    pub kind: PartKind,
    /// On the surface, in the object.
    pub placement: DAffine3,
}

impl Recipe {
    /// Where the part goes.
    fn transform(&self) -> DAffine3 {
        if self.how.per_glyph || self.how.on_surface {
            self.placement
        } else {
            put::raised(&self.placement, self.how.distance)
        }
    }

    /// Whether the shape depends on where it is.
    fn bends(&self) -> bool {
        self.how.per_glyph || self.how.on_surface
    }

    fn name(&self) -> String {
        let name = match &self.motif {
            Motif::Text(text) => text.part_name(),
            Motif::Drawing(sketch) => sketch.name.clone(),
        };
        if name.trim().is_empty() { "Text".into() } else { name }
    }
}

/// A text or drawing that is being changed.
pub struct Lettering {
    /// The object it is on. `None` for one that becomes an object of its own, until it is there.
    pub object: Option<ObjectId>,
    pub part: Option<PartId>,
    /// Whether the object is nothing but this.
    pub is_alone: bool,
    pub recipe: Recipe,
    /// Names of all fonts, once they are known.
    pub families: Arc<[String]>,
    /// The styles of the font in use.
    pub faces: Arc<[Face]>,
    /// Why there is no shape, or what is missing from it.
    pub trouble: Option<String>,
    /// The font that the project asks for is not there; this one takes its place on the next change.
    pub stand_in: Option<String>,
    font: Option<Font>,
    surface: Option<Arc<Surface>>,
    surface_key: Option<u64>,
    /// Counts the changes of the recipe that need a new shape, and which of them the last shape was for.
    wanted: u64,
    made: u64,
    /// The mesh and the place of the part as this last left them.
    written: Option<(u64, DAffine3)>,
}

/// What a worker found out.
pub(super) enum Lettered {
    Ready {
        surface: Option<Arc<Surface>>,
        surface_key: Option<u64>,
        distance: Option<f64>,
        fonts: Option<Box<Typography>>,
    },
    Faces(Option<Box<Typography>>),
    Made {
        wanted: u64,
        shape: Result<(SharedMesh, Shared<Record>, Vec<char>), EngineError>,
    },
}

pub(super) struct Typography {
    families: Arc<[String]>,
    faces: Arc<[Face]>,
    /// The font, and how to find it again.
    font: Font,
    reference: rslicer_emboss::FontRef,
    is_exact: bool,
}

/// The face that suits best among those of a family.
fn plainest(faces: &[Face]) -> Option<&Face> {
    let distance = |f: &&Face| (f.weight - 400.0).abs() + if f.italic { 1000.0 } else { 0.0 };
    faces.iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

fn typography(fonts: &mut Fonts, source: &TextSource) -> Option<Box<Typography>> {
    let families: Arc<[String]> = fonts.families().into();
    let is_new = source.font == Default::default();
    if !is_new && let Some(found) = fonts.find(&source.font) {
        let family = found.font.family().or_else(|| source.font.family.clone()).unwrap_or_default();
        let faces = fonts.faces(&family).into();
        let (font, reference) = (found.font, source.font.clone());
        return Some(Box::new(Typography { families, faces, font, reference, is_exact: found.exact }));
    }
    let face = fonts.default_face()?;
    let font = fonts.open(&face).ok()?;
    let faces = fonts.faces(&face.family).into();
    Some(Box::new(Typography { families, faces, font, reference: face.reference(), is_exact: is_new }))
}

fn make(
    recipe: &Recipe,
    font: Option<&Font>,
    surface: Option<&Surface>,
    monitor: Monitor,
) -> Result<(SharedMesh, Shared<Record>, Vec<char>), EmbossError> {
    // Placements may enlarge what they place.
    let x = recipe.placement.matrix3.x_axis.length().max(1e-6);
    let (drawing, missing): (Drawing, Vec<char>) = match &recipe.motif {
        Motif::Text(source) => {
            let text =
                lay_out(font.ok_or(EmbossError::BadFont)?, &source.text, &source.style, TEXT_TOLERANCE / x)?;
            (text.drawing, text.missing)
        }
        Motif::Drawing(sketch) => (sketch.svg.drawing(SVG_TOLERANCE / x, monitor)?, Vec::new()),
    };
    let target = surface.map(|surface| (surface, &recipe.placement));
    let mesh = SharedMesh::new(emboss(&drawing, &recipe.how, target, monitor)?);
    mesh.hull();
    crate::state::picking::warm(&mesh);
    let record = match &recipe.motif {
        Motif::Text(source) => Record {
            shape: recipe.how.to_model(None, font.map(|font| (&source.style, font))),
            text: Some(source.to_model(&recipe.how)),
        },
        Motif::Drawing(sketch) => {
            Record { shape: recipe.how.to_model(Some(sketch.file.clone()), None), text: None }
        }
    };
    Ok((mesh, Shared::new(record), missing))
}

/// What the solids of an object look like without one part. `None` if there are no others.
fn surroundings(object: &Object, without: Option<PartId>) -> (Vec<(Arc<rslicer_mesh::Mesh>, DAffine3)>, u64) {
    let mut hash = DefaultHasher::new();
    let parts = object.solids().filter(|part| Some(part.id) != without).map(|part| {
        part.mesh.version().hash(&mut hash);
        part.transform.to_cols_array().map(f64::to_bits).hash(&mut hash);
        (part.mesh.mesh().clone(), part.transform)
    });
    let parts = parts.collect();
    (parts, hash.finish())
}

impl Workspace {
    /// Begins a new text or drawing: on the selected object where the ray meets it, given in the world, or standing alone.
    fn letter(&mut self, motif: Motif, ray: Option<(DVec3, DVec3)>) {
        let on = self.selected().next().filter(|_| self.selection.copies.len() == 1);
        let on = on.and_then(|id| self.document().instance(id)).map(|(o, c)| (o.clone(), self.placement(c)));
        let mut recipe = Recipe {
            motif,
            how: self.prefs.text.as_ref().map(|preset| preset.emboss).unwrap_or_default(),
            kind: PartKind::Solid,
            placement: DAffine3::IDENTITY,
        };
        let mut object = None;
        if let Some((target, place)) = on
            && let Some((origin, direction)) = ray
        {
            let back = place.inverse();
            let (origin, direction) = (back.transform_point3(origin), back.transform_vector3(direction));
            let mut hits = Vec::new();
            for part in target.solids() {
                let one = Surface::new([(part.mesh.mesh().clone(), part.transform)], Monitor::default());
                hits.extend(one.ok().and_then(|surface| surface.hit(origin, direction)));
            }
            let near = |p: &rslicer_emboss::SurfacePoint| p.point.distance_squared(origin);
            if let Some(hit) = hits.into_iter().min_by(|a, b| near(a).total_cmp(&near(b))) {
                recipe.placement = put::on_surface(&hit);
                object = Some(target.id);
            }
        }
        if object.is_none() {
            recipe.how = Emboss { on_surface: false, per_glyph: false, distance: 0.0, ..recipe.how };
        }
        self.show_lettering(recipe, object, None, object.is_none());
    }

    fn show_lettering(
        &mut self,
        recipe: Recipe,
        object: Option<ObjectId>,
        part: Option<PartId>,
        is_alone: bool,
    ) {
        self.matching = None;
        self.stage.go(Place::Prepare);
        self.tool = Tool::Emboss;
        self.jobs.cancel(JobKey::Letter);
        self.lettering = Some(Lettering {
            object,
            part,
            is_alone,
            recipe,
            families: Arc::default(),
            faces: Arc::default(),
            trouble: None,
            stand_in: None,
            font: None,
            surface: None,
            surface_key: None,
            wanted: u64::from(part.is_none()),
            made: 0,
            written: None,
        });
        if let Some(part) = part.and_then(|id| self.document().part(id)).map(|(_, part)| part) {
            let written = Some((part.mesh.version(), part.transform));
            if let Some(lettering) = &mut self.lettering {
                lettering.written = written;
            }
        }
    }

    pub fn begin_text(&mut self, ray: Option<(DVec3, DVec3)>) {
        if self.selected_lettering().is_some_and(|part| self.edit_lettering(part)) {
            return;
        }
        let mut source = TextSource { text: "Text".into(), ..TextSource::default() };
        if let Some(preset) = &self.prefs.text {
            (source.font, source.style) = (preset.font.clone(), preset.style.clone());
        }
        self.letter(Motif::Text(Box::new(source)), ray);
    }

    pub fn begin_drawing(&mut self, path: &Path, ray: Option<(DVec3, DVec3)>) {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(error) => return self.fail(format!("Cannot read {}: {error}", file_name(path))),
        };
        let svg = match Svg::parse(&data) {
            Ok(svg) => svg,
            Err(error) => return self.fail(sentence(error.to_string())),
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // The path stays here: where files lie on this computer is not for those who get the project.
        let file = SvgFile { path: file_name(path), entry: String::new(), data: Some(data.into()) };
        self.letter(Motif::Drawing(Arc::new(Sketch { name, svg, file })), ray);
    }

    /// Opens a part that was made with this tool. Returns false for all others.
    pub fn edit_lettering(&mut self, id: PartId) -> bool {
        let document = self.document().clone();
        let Some(object) = document.objects.iter().find(|object| object.parts.contains(id)) else {
            return false;
        };
        let Some(part) = object.parts.get(id) else { return false };
        let Some(record) = &part.emboss else { return false };
        let motif = match (&record.text, &record.shape.file) {
            (Some(text), _) => Motif::Text(Box::new(TextSource::from_model(text))),
            (None, Some(file)) => {
                let Some(svg) = file.data.as_ref().and_then(|data| Svg::parse(data).ok()) else {
                    self.fail("The drawing is not in this project any more, so it cannot be changed.");
                    return false;
                };
                Motif::Drawing(Arc::new(Sketch { name: part.name.clone(), svg, file: file.clone() }))
            }
            (None, None) => return false,
        };
        let recipe = Recipe {
            motif,
            how: Emboss::from_model(record, part.kind),
            kind: part.kind,
            placement: rslicer_emboss::placement(&part.transform, &record.shape),
        };
        let is_alone = object.parts.len() == 1;
        if is_alone {
            if self.selected_lettering() != Some(id) {
                self.select_object(object.id, false);
            }
        } else {
            self.select_part(id);
        }
        self.show_lettering(recipe, Some(object.id), Some(id), is_alone);
        true
    }

    /// The selected part, or the only one of the selected object, if it was made with this tool.
    pub fn selected_lettering(&self) -> Option<PartId> {
        let part = match self.selection.part {
            Some(part) => self.document().part(part)?.1,
            None => match &self.selected_objects()[..] {
                [object] if self.document().object(*object)?.parts.len() == 1 => {
                    self.document().object(*object)?.parts.first()?
                }
                _ => return None,
            },
        };
        part.emboss.as_ref().map(|_| part.id)
    }

    pub(super) fn sync_lettering(&mut self) {
        let Some(lettering) = &self.lettering else {
            if self.tool == Tool::Emboss {
                self.tool = Tool::Select;
            }
            return;
        };
        let is_chosen = match lettering.is_alone {
            true => lettering.part.is_none() || self.selected_lettering() == lettering.part,
            false => lettering.part.is_none() || self.selection.part == lettering.part,
        };
        if self.tool == Tool::Emboss && !is_chosen {
            self.tool = Tool::Select;
        }
        // What was typed last still has to get into the document.
        let is_finished = lettering.wanted == lettering.made && self.jobs.get(JobKey::Letter).is_none();
        if self.tool != Tool::Emboss && is_finished {
            self.lettering = None;
            self.seal();
            return;
        }
        let document = self.document().clone();
        let Some(lettering) = &mut self.lettering else { return };
        if let Some(id) = lettering.part {
            let Some((_, part)) = document.part(id) else {
                // Deleted, or undone to before it was there.
                self.jobs.cancel(JobKey::Letter);
                self.lettering = None;
                return;
            };
            if lettering.written != Some((part.mesh.version(), part.transform)) {
                // Undone, or moved with another tool.
                self.edit_lettering(id);
                return;
            }
        }
        if self.jobs.get(JobKey::Letter).is_some() {
            return;
        }
        let Some(lettering) = &self.lettering else { return };
        let object = lettering.object.and_then(|id| document.object(id));
        let around = object.map(|object| surroundings(object, lettering.part));
        let key = around.as_ref().filter(|(parts, _)| !parts.is_empty()).map(|(_, key)| *key);
        let wants_fonts = matches!(lettering.recipe.motif, Motif::Text(_)) && lettering.font.is_none();
        if key != lettering.surface_key || wants_fonts && lettering.trouble.is_none() {
            let typefaces = self.typefaces.clone();
            let recipe = lettering.recipe.clone();
            let is_old = lettering.part.is_some() && lettering.made == 0 && !recipe.bends();
            self.jobs.start(JobKey::Letter, "Looking at the surface", move |ctx| {
                let parts = around.map(|(parts, _)| parts).filter(|parts| !parts.is_empty());
                let surface =
                    parts.and_then(|parts| with_monitor(ctx, |monitor| Surface::new(parts, monitor).ok()));
                let surface = surface.map(Arc::new);
                if let Some(surface) = &surface {
                    surface.index();
                }
                let distance = surface.as_ref().filter(|_| is_old);
                let distance = distance.and_then(|s| put::distance(s, &recipe.placement, recipe.how.depth));
                let fonts = match &recipe.motif {
                    Motif::Text(source) if wants_fonts => with_fonts(&typefaces, |f| typography(f, source)),
                    _ => None,
                };
                Done::Lettered(Lettered::Ready { surface, surface_key: key, distance, fonts })
            });
            return;
        }
        if lettering.wanted == lettering.made {
            return;
        }
        let (recipe, wanted) = (lettering.recipe.clone(), lettering.wanted);
        let (font, surface) = (lettering.font.clone(), lettering.surface.clone());
        let engine = self.engine.clone();
        self.jobs.start(JobKey::Letter, "Making the shape", move |ctx| {
            let shape = engine.guarded(ctx, |ctx| {
                let shape = with_monitor(ctx, |m| make(&recipe, font.as_ref(), surface.as_deref(), m));
                shape.map_err(|e| match e.is_cancelled() {
                    true => crate::jobs::Cancelled.into(),
                    false => EngineError::Other(sentence(e.to_string())),
                })
            });
            Done::Lettered(Lettered::Made { wanted, shape })
        });
    }

    pub(super) fn lettered(&mut self, lettered: Lettered) {
        let Some(lettering) = &mut self.lettering else { return };
        match lettered {
            Lettered::Ready { surface, surface_key, distance, fonts } => {
                (lettering.surface, lettering.surface_key) = (surface, surface_key);
                if let Some(distance) = distance {
                    lettering.recipe.placement = put::raised(&lettering.recipe.placement, -distance);
                    lettering.recipe.how.distance = distance;
                }
                if let Some(fonts) = fonts {
                    lettering.use_fonts(*fonts);
                } else if lettering.font.is_none() && matches!(lettering.recipe.motif, Motif::Text(_)) {
                    lettering.trouble = Some("There are no fonts on this computer.".into());
                }
            }
            Lettered::Faces(Some(fonts)) => {
                lettering.use_fonts(*fonts);
                lettering.wanted += 1;
            }
            Lettered::Faces(None) => lettering.trouble = Some("This font cannot be read.".into()),
            Lettered::Made { wanted, shape } => {
                lettering.made = wanted;
                match shape {
                    Ok((mesh, record, missing)) => {
                        let missing: String = missing.iter().take(12).collect();
                        let text = format!("This font has no {missing}");
                        lettering.trouble = (!missing.is_empty()).then_some(text);
                        self.write_lettering(mesh, record);
                    }
                    Err(EngineError::Cancelled(_)) => {}
                    Err(error) => lettering.trouble = Some(error.to_string()),
                }
            }
        }
    }

    fn write_lettering(&mut self, mesh: SharedMesh, record: Shared<Record>) {
        let Some(Lettering { recipe, object, part, is_alone, .. }) = &self.lettering else { return };
        let (recipe, object, part, is_alone) = (recipe.clone(), *object, *part, *is_alone);
        let new = Part {
            kind: recipe.kind,
            transform: recipe.transform(),
            emboss: Some(record),
            ..Part::new(recipe.name(), mesh)
        };
        let Some(id) = part else {
            // The first shape: there is nothing to change yet.
            let id = match object {
                Some(object) => self.edit("Add text or drawing", None, |d| d.add_part(object, new)),
                None => {
                    let ids = self.place(vec![Object::new(new.name.clone(), [new])], None);
                    ids.first().and_then(|id| Some(self.document().object(*id)?.parts.first()?.id))
                }
            };
            if let Some(id) = id {
                if !is_alone {
                    self.select_part(id);
                }
                self.note_written(id);
            }
            return;
        };
        self.edit("Change text or drawing", Some(tag(id)), |document| {
            let Some(old) = document.part_mut(id) else { return };
            // Its own settings stay.
            *old = Part { id, settings: old.settings.clone(), origin: old.origin.clone(), ..new };
            if is_alone && let Some(object) = object.and_then(|id| document.object_mut(id)) {
                object.recenter_in_place();
                let still = object.clone();
                object.instances.edit_where(|_| true, |copy| still.rest(&mut copy.transform));
            }
        });
        self.note_written(id);
    }

    /// Remembers what the part looks like now, to tell changes by others from ours.
    fn note_written(&mut self, id: PartId) {
        let document = self.document();
        let owner = document.objects.iter().find(|object| object.parts.contains(id)).map(|object| object.id);
        let written = document.part(id).map(|(_, part)| (part.mesh.version(), part.transform));
        if let (Some(lettering), Some(written)) = (&mut self.lettering, written) {
            // The document may have moved the origin of the object.
            let moved = written.1.translation - lettering.recipe.transform().translation;
            lettering.recipe.placement.translation += moved;
            (lettering.object, lettering.part, lettering.written) = (owner, Some(id), Some(written));
        }
    }

    // ---- Changing the recipe ----

    /// Changes what decides about the shape.
    pub fn change_lettering(&mut self, change: impl FnOnce(&mut Recipe)) {
        let Some(lettering) = &mut self.lettering else { return };
        change(&mut lettering.recipe);
        lettering.recipe.how.relief = Relief::of(lettering.recipe.kind);
        lettering.wanted += 1;
        lettering.stand_in = None;
        if let Motif::Text(source) = &lettering.recipe.motif {
            // What was last used is what the next one starts with.
            self.prefs.text = Some(rslicer_emboss::Preset {
                name: String::new(),
                font: source.font.clone(),
                style: source.style.clone(),
                emboss: Emboss { distance: 0.0, ..lettering.recipe.how },
                angle: 0.0,
            });
        }
    }

    fn save_text_style(&mut self, style: rslicer_emboss::Preset) {
        let styles = &mut self.prefs.text_styles;
        match styles.iter_mut().find(|known| known.name == style.name) {
            Some(known) => *known = style,
            None => styles.push(style),
        }
    }

    /// Keeps the look of the text on show under a name.
    pub fn keep_text_style(&mut self, name: &str) {
        let Some(lettering) = &mut self.lettering else { return };
        let how = lettering.recipe.how;
        let Motif::Text(source) = &mut lettering.recipe.motif else { return };
        source.preset = name.to_owned();
        let style = rslicer_emboss::Preset {
            name: name.to_owned(),
            font: source.font.clone(),
            style: source.style.clone(),
            emboss: Emboss { distance: 0.0, ..how },
            angle: 0.0,
        };
        self.save_text_style(style);
    }

    /// Gives the text on show the look of a style.
    pub fn take_text_style(&mut self, style: &rslicer_emboss::Preset) {
        let Some(mut recipe) = self.lettering.as_ref().map(|work| work.recipe.clone()) else { return };
        let Motif::Text(source) = &mut recipe.motif else { return };
        self.use_text_style(style, source, &mut recipe.how);
        self.change_lettering(|old| *old = recipe);
    }

    pub fn delete_text_style(&mut self, name: &str) {
        self.prefs.text_styles.retain(|style| style.name != name);
    }

    /// Gives the text the look of a style. Its font is found by a worker.
    fn use_text_style(&mut self, style: &rslicer_emboss::Preset, source: &mut TextSource, how: &mut Emboss) {
        source.preset.clone_from(&style.name);
        source.style.clone_from(&style.style);
        let stands_alone = self.lettering.as_ref().is_none_or(|work| !work.has_surface());
        *how = Emboss { distance: how.distance, ..style.emboss };
        if stands_alone {
            (how.on_surface, how.per_glyph) = (false, false);
        }
        if source.font != style.font {
            source.font.clone_from(&style.font);
            if let Some(work) = &mut self.lettering {
                (work.font, work.trouble) = (None, None);
            }
        }
    }

    pub fn choose_family(&mut self, family: &str) {
        let (typefaces, family) = (self.typefaces.clone(), family.to_owned());
        self.jobs.start(JobKey::Letter, "Opening the font", move |_| {
            Done::Lettered(Lettered::Faces(with_fonts(&typefaces, |fonts| {
                let faces: Arc<[Face]> = fonts.faces(&family).into();
                let face = plainest(&faces)?.clone();
                let font = fonts.open(&face).ok()?;
                let families = fonts.families().into();
                Some(Box::new(Typography {
                    families,
                    faces,
                    font,
                    reference: face.reference(),
                    is_exact: true,
                }))
            })))
        });
    }

    pub fn choose_face(&mut self, face: Face) {
        let Some(faces) = self.lettering.as_ref().map(|l| l.faces.clone()) else { return };
        let typefaces = self.typefaces.clone();
        self.jobs.start(JobKey::Letter, "Opening the font", move |_| {
            Done::Lettered(Lettered::Faces(with_fonts(&typefaces, |fonts| {
                let font = fonts.open(&face).ok()?;
                let families = fonts.families().into();
                Some(Box::new(Typography {
                    families,
                    faces,
                    font,
                    reference: face.reference(),
                    is_exact: true,
                }))
            })))
        });
    }

    /// How far the shape is turned from upright, in degrees.
    pub fn lettering_angle(&self) -> f64 {
        self.lettering.as_ref().map_or(0.0, |l| put::angle(&l.recipe.placement).to_degrees())
    }

    pub fn turn_lettering(&mut self, degrees: f64) {
        let by = (degrees - self.lettering_angle()).to_radians();
        self.change_lettering(|recipe| recipe.placement = put::turned(&recipe.placement, by));
    }

    /// Moves the shape to where a ray in the world meets the model. `from` is the placement at the start of the drag.
    pub fn slide_lettering(&mut self, from: &DAffine3, ray: (DVec3, DVec3)) {
        let Some(lettering) = &self.lettering else { return };
        let (Some(surface), Some(id)) = (&lettering.surface, lettering.object) else { return };
        let on = self.selected().next().and_then(|copy| self.document().instance(copy));
        let copy = on.filter(|(object, _)| object.id == id).map(|(_, copy)| copy);
        let Some(copy) = copy.or_else(|| self.document().object(id)?.instances.first()) else { return };
        let back = self.placement(copy).inverse();
        let hit = surface.hit(back.transform_point3(ray.0), back.transform_vector3(ray.1));
        let Some(hit) = hit else { return };
        let placement = put::moved(from, &hit);
        let (bends, part) = (lettering.recipe.bends(), lettering.part);
        if bends || lettering.wanted != lettering.made {
            return self.change_lettering(|recipe| recipe.placement = placement);
        }
        // The shape stays the same, so there is no need to wait for a worker.
        let Some(part) = part else { return };
        let Some(lettering) = &mut self.lettering else { return };
        lettering.recipe.placement = placement;
        let transform = lettering.recipe.transform();
        self.edit("Change text or drawing", Some(tag(part)), |document| {
            if let Some(part) = document.part_mut(part) {
                part.transform = transform;
            }
        });
        self.note_written(part);
    }
}

fn tag(part: PartId) -> u64 {
    let mut hash = DefaultHasher::new();
    ("lettering", part).hash(&mut hash);
    hash.finish()
}

impl Lettering {
    /// Whether nothing of it is in the project yet.
    pub fn is_new(&self) -> bool {
        self.part.is_none()
    }

    /// What the user should know about the shape: why there is none, or what it is without.
    pub fn concern(&self) -> Option<String> {
        let stand_in =
            |name: &String| format!("The font of this text is not on this computer. Changes use {name}.");
        let left_out = match &self.recipe.motif {
            Motif::Drawing(sketch) => sketch.left_out(),
            Motif::Text(_) => None,
        };
        self.trouble.clone().or(self.stand_in.as_ref().map(stand_in)).or(left_out)
    }

    /// Units of the font for its size.
    pub fn units(&self) -> f64 {
        self.font.as_ref().map_or(1000.0, |font| font.metrics().units_per_em)
    }

    /// Whether it is on a model.
    pub fn has_surface(&self) -> bool {
        self.surface_key.is_some()
    }

    fn use_fonts(&mut self, fonts: Typography) {
        let Typography { families, faces, font, reference, is_exact } = fonts;
        self.stand_in = (!is_exact).then(|| font.family()).flatten();
        self.trouble = None;
        (self.families, self.faces, self.font) = (families, faces, Some(font));
        if let Motif::Text(source) = &mut self.recipe.motif {
            source.font = reference;
        }
    }

    /// The name of the font in use, and which of its styles it is.
    pub fn face(&self) -> (Option<String>, Option<usize>) {
        let Some(font) = &self.font else { return (None, None) };
        let style = font.style();
        let is_it = |face: &Face| face.variations == font.variations() && Some(&face.style) == style.as_ref();
        let same = |face: &Face| face.variations == font.variations();
        let index = self.faces.iter().position(is_it).or_else(|| self.faces.iter().position(same));
        (font.family(), index)
    }

    /// Width and height of the shape in mm.
    pub fn size(&self, document: &Document) -> Option<DVec2> {
        let (_, part) = document.part(self.part?)?;
        let size = part.mesh.bounds().size().as_dvec3();
        let [x, y, _] =
            [part.transform.matrix3.x_axis, part.transform.matrix3.y_axis, DVec3::Z].map(DVec3::length);
        Some(DVec2::new(size.x * x, size.y * y))
    }
}
