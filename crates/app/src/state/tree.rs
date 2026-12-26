//! The list of objects: which rows there are, what each of them says, and how they are chosen, named and put in order.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rslicer_config::DynamicConfig;
use rslicer_model::{Document, InstanceId, Object, ObjectId, PartId, PartKind, PlateId};
use rslicer_ui::{Icon, fuzzy};

use super::catalogue::catalogue;
use super::menus::part_icon;
use super::settings_list::Target;
use super::stage::{InspectorPage, Side, Surface};
use super::workspace::{Moment, Workspace, kind_label};
use crate::engine::Severity;

/// Rows that objects may have below them and still start open: of one, and of all on the plate.
const FEW: [usize; 2] = [5, 12];
/// From so many objects on there is a field to find one.
const MANY: usize = 12;
/// So many objects with a problem are counted above the list, and marked with no more than a dot each.
pub const MANY_TROUBLES: usize = 8;

/// What a row stands for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Node {
    Object(ObjectId),
    Part(PartId),
    /// A height range of an object, by position.
    Range(ObjectId, usize),
    Copy(InstanceId),
    /// The heading above copies that are on no plate: their plate is gone, or a project keeps them beside its plates.
    Parked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Line {
    pub node: Node,
    /// The object that it belongs to, by its place in the document.
    object: usize,
    /// Its place among those of its kind in the object.
    index: usize,
    pub depth: usize,
    /// `None` if there is nothing below it.
    pub is_open: Option<bool>,
    plate: Option<PlateId>,
    /// Settings that rows of the object have for themselves, as far as those are not on show.
    own_below: usize,
}

/// Something with a name that is being changed.
#[derive(Clone, PartialEq, Debug)]
pub struct Renaming {
    pub what: Renamed,
    pub text: String,
    /// The field has yet to get the focus.
    pub is_new: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Renamed {
    Object(ObjectId),
    Part(PartId),
    Plate(PlateId),
}

/// How a row is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Only,
    /// In addition, or no longer.
    Toggle,
    /// Everything from the last one that was picked.
    Through,
}

/// Where a key leads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Go {
    By(isize),
    First,
    Last,
    /// To what it belongs to.
    Parent,
}

/// What a row is held by while it is dragged.
#[derive(Clone, PartialEq, Debug)]
pub enum Held {
    Copies(Vec<InstanceId>),
    Plate(PlateId),
}

/// How far a plate is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PlateNews {
    Idle,
    /// The part of the work that is done.
    Slicing(Option<f32>),
    Sliced,
    /// Sliced, and changed since.
    Stale,
    Warning,
    /// It cannot be printed like this.
    Blocked,
}

#[derive(Default)]
pub struct Tree {
    /// Whether the rows of an object are shown. Decided when it gets some, and after that by the user.
    open: HashMap<ObjectId, bool>,
    /// What the user looks for.
    pub query: String,
    pub renaming: Option<Renaming>,
    /// Where a run of rows begins.
    anchor: Option<Node>,
    /// The row to bring into view.
    wanted: Option<Node>,
    /// The keys mean plates rather than objects.
    pub is_on_plates: bool,
    lines: Option<((Moment, PlateId, String), Arc<Vec<Line>>)>,
}

impl Tree {
    pub(super) fn forget_project(&mut self) {
        *self = Self::default();
    }

    /// Objects start closed where their rows would hide everything else.
    fn begin(&mut self, document: &Document, plate: Option<PlateId>) {
        let rows = |object: &Object| rows_below(object, plate);
        if document.objects.iter().all(|one| rows(one) == 0 || self.open.contains_key(&one.id)) {
            return;
        }
        let is_calm = document.objects.iter().map(|object| rows(object)).sum::<usize>() <= FEW[1];
        for object in document.objects.iter().filter(|object| rows(object) > 0) {
            self.open.entry(object.id).or_insert(is_calm && rows(object) <= FEW[0]);
        }
    }

    /// Has a row brought into view.
    pub fn bring(&mut self, node: Node) {
        self.wanted = Some(node);
    }

    pub fn take_wanted(&mut self) -> Option<Node> {
        self.wanted.take()
    }
}

/// How many rows an object has below its own.
fn rows_below(object: &Object, plate: Option<PlateId>) -> usize {
    let several = |count: usize| if count > 1 { count } else { 0 };
    let copies = object.instances.iter().filter(|copy| copy.plate == plate).count();
    several(object.parts.len()) + several(copies) + object.height_ranges.len()
}

/// How many settings are listed for what has these for itself.
fn own_in(settings: &DynamicConfig) -> usize {
    settings.ids().filter(|id| catalogue().index_of(*id).is_some()).count()
}

/// Adds the rows of an object. A query leaves only what it finds, and shows it wherever it is.
fn add_rows(lines: &mut Vec<Line>, tree: &Tree, at: usize, object: &Object, plate: Option<PlateId>) {
    let is_found = |name: &str| tree.query.trim().is_empty() || fuzzy::score(&tree.query, name).is_some();
    let is_whole = is_found(&object.name);
    let line =
        |node, index, depth| Line { node, object: at, index, depth, is_open: None, plate, own_below: 0 };
    let parts = object.parts.iter().enumerate().filter(|_| object.parts.len() > 1);
    let parts = parts.map(|(index, part)| (line(Node::Part(part.id), index, 1), &part.name));
    if !is_whole {
        let found: Vec<_> = parts.filter(|(_, name)| is_found(name)).map(|(line, _)| line).collect();
        if !found.is_empty() {
            lines.push(Line { is_open: Some(true), ..line(Node::Object(object.id), 0, 0) });
            lines.extend(found);
        }
        return;
    }
    let has_rows = rows_below(object, plate) > 0;
    let is_open = has_rows && tree.open.get(&object.id).copied().unwrap_or(true);
    let mut own_below = 0;
    // The only part has no row in any case.
    if !is_open || object.parts.len() == 1 {
        own_below += object.parts.iter().map(|part| own_in(&part.settings)).sum::<usize>();
    }
    if !is_open {
        own_below += object.height_ranges.iter().map(|range| own_in(&range.settings)).sum::<usize>();
    }
    let is_open_now = has_rows.then_some(is_open);
    lines.push(Line { is_open: is_open_now, own_below, ..line(Node::Object(object.id), 0, 0) });
    if !is_open {
        return;
    }
    lines.extend(parts.map(|(line, _)| line));
    let ranges = 0..object.height_ranges.len();
    lines.extend(ranges.map(|index| line(Node::Range(object.id, index), index, 1)));
    let here = object.instances.iter().filter(|copy| copy.plate == plate);
    let copies = here.enumerate().map(|(index, copy)| line(Node::Copy(copy.id), index, 1));
    let copies: Vec<_> = copies.collect();
    if copies.len() > 1 {
        lines.extend(copies);
    }
}

/// What a row says.
#[derive(Clone, PartialEq, Debug)]
pub struct Facts {
    pub name: String,
    pub icon: Icon,
    /// Small, beside the name: "3 copies", "60% infill".
    pub detail: String,
    pub is_selected: bool,
    /// Whether it is printed. `None` where that is not up to the row.
    pub is_printed: Option<bool>,
    /// The filament that it is printed with, where there are several to choose from.
    pub filament: Option<usize>,
    /// How many settings it has for itself, with those of rows that are not on show.
    pub own_settings: usize,
    pub trouble: Option<Trouble>,
}

const NOT_PRINTED: &str = "Not printed";

/// "61 copies", or which of them are selected: "Copy 23 of 61".
fn copies_in_short(count: usize, chosen: usize, first: Option<usize>) -> String {
    match (count, chosen, first) {
        (0 | 1, ..) => String::new(),
        (_, 1, Some(at)) => format!("Copy {} of {count}", at + 1),
        (_, chosen, _) if chosen > 0 && chosen < count => format!("{chosen} of {count} copies"),
        _ => format!("{count} copies"),
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Trouble {
    pub severity: Severity,
    pub text: String,
}

impl Workspace {
    // ---- Rows ----

    /// All rows of the plate on show, from the top. Kept until something changes, so it can be asked for in every frame.
    pub fn tree_lines(&mut self) -> Arc<Vec<Line>> {
        let plate = self.plate();
        if !self.has_object_filter() {
            self.tree.query.clear();
        }
        let key = (self.moment(), plate, self.tree.query.clone());
        if let Some((of, lines)) = &self.tree.lines
            && *of == key
        {
            return lines.clone();
        }
        let document = self.document().clone();
        self.tree.begin(&document, Some(plate));
        let mut lines = Vec::new();
        let is_here =
            |object: &Object, plate: Option<PlateId>| object.instances.iter().any(|c| c.plate == plate);
        for (at, object) in document.objects.iter().enumerate().filter(|(_, o)| is_here(o, Some(plate))) {
            add_rows(&mut lines, &self.tree, at, object, Some(plate));
        }
        if document.objects.iter().any(|object| is_here(object, None)) {
            self.tree.begin(&document, None);
            let node = Node::Parked;
            lines.push(Line {
                node,
                object: 0,
                index: 0,
                depth: 0,
                is_open: None,
                plate: None,
                own_below: 0,
            });
            for (at, object) in document.objects.iter().enumerate().filter(|(_, o)| is_here(o, None)) {
                add_rows(&mut lines, &self.tree, at, object, None);
            }
        }
        let lines = Arc::new(lines);
        self.tree.lines = Some((key, lines.clone()));
        lines
    }

    /// Whether there are so many objects that finding one takes a field.
    pub fn has_object_filter(&self) -> bool {
        self.document().objects.len() > MANY
    }

    /// The first problem of every object that has one, the worst first.
    pub fn troubles(&self) -> HashMap<ObjectId, Trouble> {
        let mut found: HashMap<ObjectId, Trouble> = HashMap::new();
        for problem in self.problems(self.plate()).filter(|one| one.severity > Severity::Note) {
            let Some(object) = problem.object else { continue };
            let known = found.get(&object).map(|trouble| trouble.severity);
            if known.is_none_or(|known| known < problem.severity) {
                found.insert(object, Trouble { severity: problem.severity, text: problem.text.clone() });
            }
        }
        // What is in the way of something else has a part in that.
        for mark in self.problem_marks() {
            if let Some((object, _)) = self.document().instance(mark.copy) {
                let trouble = Trouble { severity: mark.severity, text: mark.text };
                found.entry(object.id).or_insert(trouble);
            }
        }
        found
    }

    /// What a row says. `None` once it is about something that is gone.
    pub fn facts(&self, line: &Line, troubles: &HashMap<ObjectId, Trouble>) -> Option<Facts> {
        let document = self.document();
        let selection = &self.selection;
        let object = document.objects.iter().as_slice().get(line.object)?;
        let has_several = document.filament_count() > 1;
        let is_whole = selection.part.is_none() && selection.range.is_none();
        let plain = Facts {
            name: String::new(),
            icon: Icon::Box,
            detail: String::new(),
            is_selected: false,
            is_printed: None,
            filament: None,
            own_settings: 0,
            trouble: None,
        };
        Some(match line.node {
            Node::Parked => Facts { name: "On no plate".into(), ..plain },
            Node::Object(id) => {
                let is_open = line.is_open == Some(true);
                let here = || object.instances.iter().filter(|copy| copy.plate == line.plate);
                let count = here().count();
                let chosen = here().filter(|copy| selection.copies.contains(&copy.id)).count();
                let is_printed = here().any(|copy| copy.printable);
                Facts {
                    name: object.name.clone(),
                    icon: match object.parts.first() {
                        Some(part) if object.parts.len() == 1 && part.emboss.is_some() => part_icon(part),
                        _ => Icon::Box,
                    },
                    // Open, its rows say the rest.
                    detail: match (is_printed, is_open) {
                        (false, _) => NOT_PRINTED.into(),
                        (_, true) => String::new(),
                        _ => copies_in_short(
                            count,
                            chosen,
                            here().position(|copy| selection.copies.contains(&copy.id)),
                        ),
                    },
                    // While its rows are hidden, the object stands for them.
                    is_selected: if is_open { chosen == count && count > 0 && is_whole } else { chosen > 0 },
                    is_printed: Some(is_printed),
                    filament: has_several.then(|| object.filament()),
                    own_settings: own_in(&object.settings) + line.own_below,
                    trouble: troubles.get(&id).cloned(),
                }
            }
            Node::Part(id) => {
                let part = object.parts.iter().as_slice().get(line.index).filter(|part| part.id == id)?;
                let own = own_in(&part.settings);
                let role = if part.is_solid() { "" } else { kind_label(part.kind) };
                let in_words = (own == 1).then(|| self.own_in_words(id)).flatten();
                Facts {
                    // The first part of a file has the name of the file, as the object has.
                    name: if part.is_solid() && part.name == object.name {
                        "Body".into()
                    } else {
                        part.name.clone()
                    },
                    icon: part_icon(part),
                    // A number beside the words would say it twice.
                    own_settings: if in_words.is_some() { 0 } else { own },
                    detail: match in_words {
                        Some(text) => text,
                        None if part.name.starts_with(role) => String::new(),
                        None => role.into(),
                    },
                    is_selected: selection.part == Some(id),
                    filament: (has_several && matches!(part.kind, PartKind::Solid | PartKind::Modifier))
                        .then(|| object.filament_of(part)),
                    ..plain
                }
            }
            Node::Range(id, index) => {
                let range = object.height_ranges.get(index)?;
                Facts {
                    name: format!("{:.1} to {:.1} mm", range.from, range.to),
                    icon: Icon::HeightRange,
                    // Its icon says what it is, and its tooltip.
                    detail: String::new(),
                    is_selected: self.selected_range() == Some((id, index)),
                    own_settings: own_in(&range.settings),
                    ..plain
                }
            }
            Node::Copy(id) => {
                let copy = object.instances.get(id)?;
                Facts {
                    name: format!("Copy {}", line.index + 1),
                    icon: Icon::Copy,
                    detail: if copy.printable { String::new() } else { NOT_PRINTED.into() },
                    is_selected: is_whole && selection.copies.contains(&id),
                    is_printed: Some(copy.printable),
                    ..plain
                }
            }
        })
    }

    /// The filament of most objects on the plate.
    pub fn usual_filament(&self) -> Option<usize> {
        let mut counts = BTreeMap::<usize, usize>::new();
        let plate = self.plate();
        for object in &self.document().objects {
            if object.instances.iter().any(|copy| copy.plate == Some(plate)) {
                *counts.entry(object.filament()).or_default() += 1;
            }
        }
        counts.into_iter().max_by_key(|&(slot, count)| (count, std::cmp::Reverse(slot))).map(|(slot, _)| slot)
    }

    /// The one setting that a modifier or a part is there for, such as "60% infill".
    fn own_in_words(&self, part: PartId) -> Option<String> {
        let target = Target::Part(part);
        let editor = self.editor();
        let &[index] = editor.changed(&target).as_slice() else { return None };
        let setting = &self.catalogue.settings[index];
        let value = setting.display(&editor.row(&target, setting).value);
        match setting.name {
            "sparse_infill.density" => Some(format!("{value} infill")),
            "wall.loops" => Some(format!("{value} walls")),
            _ => None,
        }
    }

    // ---- Choosing ----

    pub fn toggle_branch(&mut self, node: Node) {
        if let Node::Object(id) = node {
            let open = self.tree.open.entry(id).or_insert(true);
            *open = !*open;
            self.tree.lines = None;
        }
    }

    /// The copies that a row stands for.
    fn copies_of_line(&self, line: &Line) -> Vec<InstanceId> {
        match line.node {
            Node::Object(id) => {
                let object = self.document().object(id);
                let copies = object.into_iter().flat_map(|object| object.instances.iter());
                copies.filter(|copy| copy.plate == line.plate).map(|copy| copy.id).collect()
            }
            Node::Copy(id) => vec![id],
            Node::Part(_) | Node::Range(..) | Node::Parked => Vec::new(),
        }
    }

    pub fn pick(&mut self, node: Node, how: Pick) {
        let lines = self.tree_lines();
        let at = |node| lines.iter().position(|line| line.node == node);
        let Some(to) = at(node) else { return };
        let how = if self.selection.is_empty() && how == Pick::Through { Pick::Only } else { how };
        match (how, node) {
            (Pick::Through, _) => {
                let from = self.tree.anchor.and_then(at).unwrap_or(to);
                let run = &lines[from.min(to)..=from.max(to)];
                let copies: Vec<_> = run.iter().flat_map(|line| self.copies_of_line(line)).collect();
                if !copies.is_empty() {
                    self.select(copies, false);
                }
                return;
            }
            (_, Node::Part(id)) => self.select_part(id),
            (_, Node::Range(object, index)) => self.select_range(object, index),
            (_, Node::Parked) => return,
            (how, _) => self.select(self.copies_of_line(&lines[to]), how == Pick::Toggle),
        }
        self.tree.anchor = Some(node);
    }

    /// Selects what a right click or a drag is about, unless it is selected already.
    pub fn hold(&mut self, line: &Line) -> Held {
        let copies = self.copies_of_line(line);
        let is_whole = self.selection.part.is_none() && self.selection.range.is_none();
        let is_in =
            is_whole && !copies.is_empty() && copies.iter().all(|copy| self.selection.copies.contains(copy));
        if !is_in {
            self.pick(line.node, Pick::Only);
        }
        Held::Copies(if copies.is_empty() { Vec::new() } else { self.selected().collect() })
    }

    /// The row that a key leads to.
    pub fn neighbor(&mut self, node: Node, go: Go) -> Option<Node> {
        let lines = self.tree_lines();
        let at = lines.iter().position(|line| line.node == node)?;
        let is_real = |line: &&Line| line.node != Node::Parked;
        let found = match go {
            Go::By(by) if by < 0 => {
                let above = lines[..at].iter().rev().filter(is_real);
                above.take(by.unsigned_abs()).last()
            }
            Go::By(by) => lines[at + 1..].iter().filter(is_real).take(by.unsigned_abs()).last(),
            Go::First => lines.iter().find(is_real),
            Go::Last => lines.iter().rev().find(is_real),
            Go::Parent => lines[..at].iter().rev().find(|line| line.depth < lines[at].depth),
        };
        found.map(|line| line.node)
    }

    /// Goes to the problem of an object.
    pub fn show_trouble(&mut self, object: ObjectId) {
        self.look_at(&[object]);
        self.show(Surface::Page(InspectorPage::Problems));
    }

    /// Goes to the settings of a row.
    pub fn show_own_settings(&mut self) {
        self.selection.is_new = false;
        self.edit_whole_print(false);
        self.settings.query.clear();
        self.show(Surface::Page(InspectorPage::Settings));
    }

    // ---- Names ----

    /// What *Rename* is about.
    pub(super) fn to_rename(&self) -> Option<Renamed> {
        match (self.selection.part, &self.selected_objects()[..]) {
            _ if self.selection.range.is_some() => None,
            (Some(part), _) => Some(Renamed::Part(part)),
            (None, [object]) => Some(Renamed::Object(*object)),
            _ => None,
        }
    }

    pub fn begin_renaming(&mut self, what: Renamed) {
        let document = self.document();
        let (text, node) = match what {
            Renamed::Object(id) => (document.object(id).map(|one| one.name.clone()), Some(Node::Object(id))),
            Renamed::Part(id) => {
                let found = document.part(id).map(|(object, part)| (object.id, object.parts.len(), part));
                let Some((object, count, part)) = found else { return };
                if count == 1 {
                    return self.begin_renaming(Renamed::Object(object));
                }
                let name = part.name.clone();
                self.tree.open.insert(object, true);
                (Some(name), Some(Node::Part(id)))
            }
            Renamed::Plate(id) => (Some(document.plate_name(id)), None),
        };
        let Some(text) = text else { return };
        if self.panel(Side::Left).is_none() {
            self.toggle_panel(Side::Left);
        }
        self.tree.query.clear();
        self.tree.lines = None;
        self.tree.wanted = node;
        self.tree.renaming = Some(Renaming { what, text, is_new: true });
    }

    /// Ends renaming, with the new name or as it was.
    pub fn end_renaming(&mut self, is_kept: bool) {
        let Some(Renaming { what, text, .. }) = self.tree.renaming.take() else { return };
        let text = text.trim();
        if !is_kept {
            return;
        }
        match what {
            Renamed::Object(id) => self.rename_object(id, text),
            Renamed::Part(id) => {
                if !text.is_empty() && self.document().part(id).is_some_and(|(_, part)| part.name != text) {
                    self.edit("Rename", None, |document| {
                        if let Some(part) = document.part_mut(id) {
                            part.name = text.into();
                        }
                    });
                }
            }
            // Without a name, a plate is called by its number.
            Renamed::Plate(id) if self.document().plate_name(id) != text => {
                self.edit("Rename plate", None, |document| {
                    if let Some(plate) = document.plates.get_mut(id) {
                        plate.name = text.into();
                    }
                });
            }
            Renamed::Plate(_) => {}
        }
    }

    // ---- Plates ----

    pub fn plate_news(&self, id: PlateId) -> PlateNews {
        if let Some(progress) = self.slicing_progress(id) {
            return PlateNews::Slicing(progress.fraction);
        }
        let worst = self.problems(id).map(|problem| problem.severity).max();
        match worst {
            Some(Severity::Error) => PlateNews::Blocked,
            // Somebody looked at the warnings by then, and many are only advice.
            _ if self.is_sliced(id) => PlateNews::Sliced,
            Some(Severity::Warning) => PlateNews::Warning,
            _ if self.is_stale(id) => PlateNews::Stale,
            _ => PlateNews::Idle,
        }
    }

    /// The same in words.
    pub fn plate_news_text(&self, id: PlateId) -> &'static str {
        match self.plate_news(id) {
            PlateNews::Idle => "Not sliced yet",
            PlateNews::Slicing(_) => "Slicing",
            PlateNews::Sliced if self.problems(id).any(|one| one.severity == Severity::Warning) => {
                "Sliced, with a warning"
            }
            PlateNews::Sliced => "Sliced",
            PlateNews::Stale => "Changed since it was sliced",
            PlateNews::Warning => "Has a warning",
            PlateNews::Blocked => "Cannot be printed like this",
        }
    }

    /// The plate so many places after this one.
    pub fn plate_beside(&self, id: PlateId, by: isize) -> Option<PlateId> {
        let plates = &self.document().plates;
        let to = plates.index_of(id)?.checked_add_signed(by)?;
        plates.iter().nth(to).map(|plate| plate.id)
    }

    // ---- Order ----

    /// Puts the selected objects before another one, or at the end.
    pub fn put_objects(&mut self, before: Option<ObjectId>) {
        let moved = self.selected_objects();
        if moved.is_empty() || before.is_some_and(|id| moved.contains(&id)) {
            return;
        }
        let order: Vec<ObjectId> = {
            let ids = self.document().objects.iter().map(|object| object.id);
            let mut rest: Vec<_> = ids.filter(|id| !moved.contains(id)).collect();
            let at = before.and_then(|id| rest.iter().position(|one| *one == id)).unwrap_or(rest.len());
            rest.splice(at..at, moved);
            rest
        };
        if self.document().objects.iter().map(|object| object.id).eq(order.iter().copied()) {
            return;
        }
        let places: HashMap<_, _> = order.into_iter().enumerate().map(|(at, id)| (id, at)).collect();
        self.edit("Reorder objects", None, |document| {
            document.objects.sort_by_key(|object| places.get(&object.id).copied());
        });
    }

    /// The objects of the plate on show, in order.
    fn listed_objects(&self) -> Vec<ObjectId> {
        let mut ids: Vec<_> = self.document().on_plate(self.plate()).map(|(object, _)| object.id).collect();
        ids.dedup();
        ids
    }

    /// Where the selected objects go when they move by one place. `None` if they are there already.
    fn place_of_step(&self, is_up: bool) -> Option<Option<ObjectId>> {
        let (all, moved) = (self.listed_objects(), self.selected_objects());
        let at = |id: &ObjectId| all.iter().position(|one| one == id);
        if is_up {
            let first = at(moved.first()?)?;
            return Some(Some(*all.get(first.checked_sub(1)?)?));
        }
        let last = at(moved.last()?)?;
        all.get(last + 1)?;
        Some(all.get(last + 2).copied())
    }

    pub(super) fn can_step_objects(&self, is_up: bool) -> bool {
        self.selection.part.is_none() && self.place_of_step(is_up).is_some()
    }

    pub(super) fn step_objects(&mut self, is_up: bool) {
        if let Some(before) = self.place_of_step(is_up) {
            self.put_objects(before);
        }
    }

    /// Puts a plate where another one is; those between make room.
    pub fn put_plate(&mut self, id: PlateId, to: usize) {
        let from = self.document().plates.index_of(id);
        if from.is_none_or(|from| from == to) || to >= self.document().plates.len() {
            return;
        }
        self.edit("Reorder plates", None, |document| document.plates.relocate(id, to));
        self.set_plate(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Shape;
    use crate::state::command::Command;
    use crate::state::workspace::tests::{settle, workspace};

    fn facts(w: &mut Workspace) -> Vec<Facts> {
        let (lines, troubles) = (w.tree_lines(), w.troubles());
        lines.iter().map(|line| w.facts(line, &troubles).unwrap()).collect()
    }

    fn names(w: &mut Workspace) -> Vec<String> {
        facts(w).into_iter().map(|facts| facts.name).collect()
    }

    fn with(shapes: &[Command]) -> Workspace {
        let mut w = workspace();
        shapes.iter().for_each(|command| w.run(*command));
        w
    }

    #[test]
    fn rows_come_from_parts_ranges_and_copies() {
        let mut w = with(&[Command::AddCube]);
        assert_eq!(names(&mut w), ["Cube"]);
        let id = w.document().objects[0].id;
        w.add_part(id, PartKind::Modifier, Shape::Cube);
        assert_eq!(names(&mut w), ["Cube", "Body", "Modifier cube"]);
        w.toggle_branch(Node::Object(id));
        assert_eq!(names(&mut w), ["Cube"]);
        assert!(facts(&mut w)[0].is_selected, "it stands for its part");
        w.toggle_branch(Node::Object(id));
        assert_eq!(facts(&mut w).iter().map(|one| one.is_selected).collect::<Vec<_>>(), [false, false, true]);
    }

    #[test]
    fn settings_of_their_own_are_counted_where_they_can_be_seen() {
        let mut w = with(&[Command::AddCube]);
        let id = w.document().objects[0].id;
        w.set_setting(&Target::Objects(vec![id]), "wall.loops", Some("5"), None);
        w.add_part(id, PartKind::Modifier, Shape::Cube);
        let part = w.selection.part.unwrap();
        w.set_setting(&Target::Part(part), "sparse_infill.density", Some("60%"), None);
        let all = facts(&mut w);
        assert_eq!(all.iter().map(|one| one.own_settings).collect::<Vec<_>>(), [1, 0, 0], "the words say it");
        assert_eq!(all[2].detail, "60% infill");
        w.toggle_branch(Node::Object(id));
        assert_eq!(facts(&mut w)[0].own_settings, 2);
        w.pick(Node::Object(id), Pick::Only);
        w.edit_whole_print(true);
        w.run(Command::OwnSettings);
        assert_eq!(w.settings_target(), Target::Objects(vec![id]));
    }

    #[test]
    fn a_run_of_rows_goes_from_the_last_pick() {
        let mut w = with(&[Command::AddCube, Command::AddSphere, Command::AddCone, Command::AddTorus]);
        let nodes: Vec<_> = w.tree_lines().iter().map(|line| line.node).collect();
        w.pick(nodes[1], Pick::Only);
        w.pick(nodes[3], Pick::Through);
        assert_eq!(w.selected_objects().len(), 3);
        w.pick(nodes[0], Pick::Through);
        assert_eq!(w.selected_objects().len(), 2, "it still begins at the second");
        w.pick(nodes[3], Pick::Toggle);
        assert_eq!(w.selected_objects().len(), 3);
        assert_eq!(w.neighbor(nodes[1], Go::By(1)), Some(nodes[2]));
        assert_eq!(w.neighbor(nodes[1], Go::By(-10)), Some(nodes[0]));
        assert_eq!(w.neighbor(nodes[3], Go::By(1)), None);
        assert_eq!(w.neighbor(nodes[0], Go::Last), Some(nodes[3]));
    }

    #[test]
    fn many_objects_can_be_searched() {
        let mut w = with(&[Command::AddCube; 14]);
        w.run(Command::AddSphere);
        assert!(w.has_object_filter());
        w.tree.query = "sph".into();
        assert_eq!(names(&mut w), ["Sphere"]);
        w.run(Command::New);
        assert_eq!(w.tree.query, "sph", "there is a question first");
    }

    #[test]
    fn objects_change_places() {
        let mut w = with(&[Command::AddCube, Command::AddSphere, Command::AddCone]);
        let ids: Vec<_> = w.document().objects.iter().map(|object| object.id).collect();
        assert!(!w.can(Command::MoveDown) && w.can(Command::MoveUp));
        w.run(Command::MoveUp);
        assert_eq!(names(&mut w), ["Cube", "Cone", "Sphere"]);
        w.run(Command::MoveUp);
        w.run(Command::MoveDown);
        assert_eq!(names(&mut w), ["Cube", "Cone", "Sphere"]);
        w.select_object(ids[0], true);
        w.put_objects(None);
        assert_eq!(names(&mut w), ["Sphere", "Cube", "Cone"]);
        w.run(Command::Undo);
        assert_eq!(names(&mut w), ["Cube", "Cone", "Sphere"]);
    }

    #[test]
    fn names_change_in_place() {
        let mut w = with(&[Command::AddCube]);
        w.run(Command::Rename);
        w.tree.renaming.as_mut().unwrap().text = " Lid ".into();
        w.end_renaming(true);
        assert_eq!(names(&mut w), ["Lid"]);
        w.run(Command::RenamePlate);
        w.tree.renaming.as_mut().unwrap().text = "Small things".into();
        w.end_renaming(true);
        assert_eq!(w.document().plate_name(w.plate()), "Small things");
        w.run(Command::RenamePlate);
        w.tree.renaming.as_mut().unwrap().text = String::new();
        w.end_renaming(true);
        assert_eq!(w.document().plate_name(w.plate()), "Plate 1");
        w.run(Command::Rename);
        w.tree.renaming.as_mut().unwrap().text = "Other".into();
        w.end_renaming(false);
        assert_eq!(names(&mut w), ["Lid"]);
    }

    #[test]
    fn a_plate_moves_with_what_is_on_it() {
        let mut w = with(&[Command::AddCube, Command::NewPlate, Command::AddSphere]);
        let second = w.plate();
        assert!(!w.can(Command::PlateRight));
        w.run(Command::PlateLeft);
        assert_eq!(w.document().plates[0].id, second);
        assert_eq!((w.plate(), names(&mut w)), (second, vec!["Sphere".to_owned()]));
    }

    #[test]
    fn keys_on_a_plate_are_about_the_plate() {
        let mut w = with(&[Command::AddCube, Command::NewPlate]);
        assert_eq!(w.meant(Command::Delete), Command::Delete);
        w.tree.is_on_plates = true;
        assert_eq!(w.meant(Command::Delete), Command::DeletePlate);
        assert_eq!(w.meant(Command::Rename), Command::RenamePlate);
        assert_eq!(w.meant(Command::Move), Command::Move);
        w.run(Command::AddSphere);
        assert_eq!(w.meant(Command::Delete), Command::Delete, "what was selected later comes first");
    }

    #[test]
    fn a_plate_tells_how_far_it_is() {
        let mut w = with(&[Command::AddCube]);
        let plate = w.plate();
        assert_ne!(w.plate_news(plate), PlateNews::Sliced);
        w.run(Command::Slice);
        assert!(matches!(w.plate_news(plate), PlateNews::Slicing(_)));
        settle(&mut w);
        assert_eq!(w.plate_news(plate), PlateNews::Sliced);
        w.run(Command::AddSphere);
        assert_ne!(w.plate_news(plate), PlateNews::Sliced);
        assert_eq!(w.plate_beside(plate, 1), None);
    }

    #[test]
    fn what_goes_to_another_plate_does_not_land_on_something() {
        let mut w = with(&[Command::AddCube, Command::NewPlate, Command::AddCube]);
        let first = w.document().plates[0].id;
        w.move_to_plate(first);
        let document = w.document().clone();
        let bounds: Vec<_> = document.on_plate(first).map(|(o, c)| o.bounds(&c.transform)).collect();
        let [a, b] = &bounds[..] else { panic!("both are there") };
        assert!(a.max.x <= b.min.x || b.max.x <= a.min.x || a.max.y <= b.min.y || b.max.y <= a.min.y);
    }

    #[test]
    fn a_closed_row_says_which_copy_is_selected() {
        let short = |chosen, first| copies_in_short(61, chosen, first);
        assert_eq!([short(0, None), short(61, Some(0))], ["61 copies", "61 copies"]);
        assert_eq!([short(1, Some(22)), short(3, Some(2))], ["Copy 23 of 61", "3 of 61 copies"]);
        assert_eq!(copies_in_short(1, 1, Some(0)), "");
    }
}
