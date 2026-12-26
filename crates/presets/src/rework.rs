//! Turning presets into others that say the same: without their parents, with other references, in the same file.

use std::collections::BTreeMap;

use crate::facts::{Conditions, Facts};
use crate::file::{EditError, PresetFile};
use crate::names::{Kind, LibraryId, PresetKey, Reference};
use crate::preset::{Bed, Installed, Preset, PrinterSection, Scope, Section, Selection, Stated, When};

/// Where a preset names another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Extends,
    Replaces,
    /// `[for]`
    For,
    /// The head of a `[[when]]`.
    When,
    /// `[printer]` or `[when.printer]`
    Printer,
}

/// Replaces every reference of a preset by what `change` makes of it. `None` removes it, and with it a table that would ask
/// for less without it. A `[for]` that loses all its tables is gone: the preset is offered where its parent is.
pub(crate) fn change_references(
    preset: &mut Preset,
    mut change: impl FnMut(Place, Kind, &Reference) -> Option<Reference>,
) {
    let kind = preset.kind();
    preset.extends = preset.extends.take().and_then(|one| change(Place::Extends, kind, &one));
    preset.replaces = preset.replaces.take().and_then(|one| change(Place::Replaces, kind, &one));
    if let Some(offers) = &mut preset.offered_for {
        let count = offers.len();
        offers.retain_mut(|conditions| change_conditions(conditions, Place::For, &mut change));
        if count > 0 && offers.is_empty() {
            preset.offered_for = None;
        }
    }
    preset.when.retain_mut(|when| {
        if let Some(section) = &mut when.printer {
            change_section(section, &mut change);
        }
        change_conditions(&mut when.conditions, Place::When, &mut change)
    });
    if let Section::Printer(section) = &mut preset.section {
        change_section(section, &mut change);
    }
}

type ChangeReference<'a> = &'a mut dyn FnMut(Place, Kind, &Reference) -> Option<Reference>;

/// Whether the table still asks for what it did.
fn change_conditions(conditions: &mut Conditions, place: Place, change: ChangeReference) -> bool {
    [(&mut conditions.printer, Kind::Printer), (&mut conditions.process, Kind::Process)]
        .into_iter()
        .filter(|(list, _)| !list.is_empty())
        .fold(true, |holds, (list, kind)| {
            change_list(list, kind, place, change);
            holds && !list.is_empty()
        })
}

fn change_list(list: &mut Vec<Reference>, kind: Kind, place: Place, change: ChangeReference) {
    let mut new: Vec<Reference> = Vec::with_capacity(list.len());
    for one in list.iter().filter_map(|one| change(place, kind, one)) {
        if !new.contains(&one) {
            new.push(one);
        }
    }
    *list = new;
}

fn change_section(section: &mut PrinterSection, change: ChangeReference) {
    let process = section.default.process.take();
    section.default.process = process.and_then(|one| change(Place::Printer, Kind::Process, &one));
    for (list, kind) in [
        (&mut section.default.filaments, Kind::Filament),
        (&mut section.starter_filaments, Kind::Filament),
        (&mut section.runs_gcode_of, Kind::Printer),
    ] {
        let Some(own) = list else { continue };
        let count = own.len();
        change_list(own, kind, Place::Printer, change);
        if count > 0 && own.is_empty() {
            *list = None;
        }
    }
}

/// How a file of the library `home` names a preset.
pub(crate) fn reference(key: PresetKey, home: &LibraryId) -> Reference {
    if key.library == *home { key.id.into() } else { key.into() }
}

/// One preset that says what a line of them says together, the root first. It belongs to the library `home`, has the header
/// of the last one, and extends what the first one does.
///
/// With `facts` it only has the values for that printer. Those for other tools or modes of it stay apart.
pub(crate) fn merge(line: &[(&PresetKey, &Preset)], home: &LibraryId, facts: Option<&Facts>) -> Preset {
    let Some((_, last)) = line.last() else { unreachable!("a line has at least one preset") };
    let mut all = Preset { section: Section::empty(last.kind()), ..Preset::clone(last) };
    all.settings.clear();
    all.when.clear();
    all.offered_for = None;
    all.description = nearest_description(line);
    for (index, (key, preset)) in line.iter().enumerate() {
        let mut preset = Preset::clone(preset);
        change_references(&mut preset, |_, _, one| Some(reference(one.within(&key.library), home)));
        if index == 0 {
            all.extends = preset.extends;
        }
        if index + 1 == line.len() {
            all.replaces = preset.replaces;
        }
        all.offered_for = preset.offered_for.or(all.offered_for);
        match (&mut all.section, preset.section) {
            (Section::Printer(section), Section::Printer(own)) => {
                state_section(section, &mut all.when, &own);
            }
            (Section::Filament(section), Section::Filament(own)) => section.codes.extend(own.codes),
            _ => {}
        }
        state(&mut all, preset.settings);
        for when in preset.when {
            let Some(conditions) = left_of(&when.conditions, facts, home) else { continue };
            if conditions != Conditions::default() {
                all.when.push(When { conditions, ..when });
                continue;
            }
            if let (Section::Printer(section), Some(own)) = (&mut all.section, &when.printer) {
                state_section(section, &mut all.when, own);
            }
            state(&mut all, when.settings);
        }
        all.when.retain(|when| !when.settings.is_empty() || when.printer.is_some());
    }
    all.problems.clear();
    all
}

fn nearest_description(line: &[(&PresetKey, &Preset)]) -> String {
    line.iter()
        .rev()
        .map(|(_, one)| &one.description)
        .find(|text| !text.is_empty())
        .cloned()
        .unwrap_or_default()
}

/// Settings that hold everywhere replace all that came before, also in tables for some printers.
fn state(all: &mut Preset, settings: Vec<Stated>) {
    for one in settings {
        for when in &mut all.when {
            when.settings.retain(|other| other.id != one.id);
        }
        all.settings.retain(|other| other.id != one.id);
        all.settings.push(one);
    }
}

fn state_section(section: &mut PrinterSection, when: &mut [When], own: &PrinterSection) {
    for when in when {
        if let Some(earlier) = &mut when.printer {
            forget(earlier, own);
            if **earlier == PrinterSection::default() {
                when.printer = None;
            }
        }
    }
    section.apply(own.clone());
}

/// Clears the fields that `stated` has.
fn forget(section: &mut PrinterSection, stated: &PrinterSection) {
    fn list<T>(own: &mut Vec<T>, stated: &[T]) {
        if !stated.is_empty() {
            own.clear();
        }
    }
    fn one<T>(own: &mut Option<T>, stated: &Option<T>) {
        if stated.is_some() {
            *own = None;
        }
    }
    // All fields are named here, so that none is forgotten when there are more.
    let PrinterSection {
        maker,
        model: called,
        nozzles,
        default_nozzle,
        default_nozzle_material,
        nozzle_flows,
        tools,
        tags,
        image,
        bed: Bed { model, texture },
        hotend_model,
        default: Selection { process, filaments },
        starter_filaments,
        runs_gcode_of,
        unsupported_plates,
        codes,
        host_type,
        installed: Installed { nozzle, nozzle_flow, nozzle_material },
    } = stated;
    one(&mut section.maker, maker);
    one(&mut section.model, called);
    list(&mut section.nozzles, nozzles);
    one(&mut section.default_nozzle, default_nozzle);
    list(&mut section.default_nozzle_material, default_nozzle_material);
    list(&mut section.nozzle_flows, nozzle_flows);
    one(&mut section.tools, tools);
    one(&mut section.tags, tags);
    one(&mut section.image, image);
    one(&mut section.bed.model, model);
    one(&mut section.bed.texture, texture);
    one(&mut section.hotend_model, hotend_model);
    one(&mut section.host_type, host_type);
    one(&mut section.default.process, process);
    one(&mut section.default.filaments, filaments);
    one(&mut section.starter_filaments, starter_filaments);
    one(&mut section.runs_gcode_of, runs_gcode_of);
    one(&mut section.unsupported_plates, unsupported_plates);
    section.codes.retain(|maker, _| !codes.contains_key(maker));
    list(&mut section.installed.nozzle, nozzle);
    list(&mut section.installed.nozzle_flow, nozzle_flow);
    list(&mut section.installed.nozzle_material, nozzle_material);
}

/// What a table still has to ask on a printer with these facts, which can use other tools and modes. `None` if it never
/// matches there.
fn left_of(conditions: &Conditions, facts: Option<&Facts>, home: &LibraryId) -> Option<Conditions> {
    let Some(facts) = facts else { return Some(conditions.clone()) };
    let fixed = Conditions { tool: Vec::new(), mode: Vec::new(), ..conditions.clone() };
    let left = || Conditions {
        tool: conditions.tool.clone(),
        mode: conditions.mode.clone(),
        ..Conditions::default()
    };
    fixed.hold(facts, home).then(left)
}

/// Changes a file such that it says what `target` does, with as few edits as possible: comments and what this version does
/// not know stay.
pub(crate) fn bring_to(file: &mut PresetFile, target: &Preset) -> Result<(), EditError> {
    if !file.text().contains('#') && file.preset().problems.is_empty() && !is_newer(file.preset()) {
        // There is nothing to keep, and writing it at once is faster.
        let mut target = target.clone();
        target.schema = rslicer_config::SCHEMA;
        *file = PresetFile::new(&target, file.file())?;
        return Ok(());
    }
    file.set_header(|preset| {
        preset.id = target.id.clone();
        preset.name.clone_from(&target.name);
        preset.extends.clone_from(&target.extends);
        preset.is_abstract = target.is_abstract;
        preset.description.clone_from(&target.description);
        preset.replaces.clone_from(&target.replaces);
        preset.formerly.clone_from(&target.formerly);
    })?;
    if file.preset().section != target.section {
        file.set_section(&target.section)?;
    }
    if file.preset().offered_for != target.offered_for {
        file.set_offered_for(target.offered_for.as_deref())?;
    }
    bring_settings(file, Scope::Always, &target.settings)?;

    // The tables that came first can often stay as they are.
    let is_same = |(a, b): &(&When, &When)| a.printer == b.printer && has_same_settings(a, b);
    let same = file.preset().when.iter().zip(&target.when).take_while(is_same).count();
    for index in (same..file.preset().when.len()).rev() {
        file.remove_when(index)?;
    }
    for (index, when) in target.when.iter().enumerate() {
        if index >= same {
            file.add_when(&when.conditions)?;
            if when.printer.is_some() {
                file.set_when_printer(index, when.printer.as_deref())?;
            }
            bring_settings(file, Scope::When(index), &when.settings)?;
        } else if file.preset().when[index].conditions != when.conditions {
            file.set_when(index, &when.conditions)?;
        }
    }
    Ok(())
}

fn is_newer(preset: &Preset) -> bool {
    preset.schema > rslicer_config::SCHEMA
}

fn values(settings: &[Stated]) -> BTreeMap<rslicer_config::OptionId, &rslicer_config::Value> {
    settings.iter().map(|one| (one.id, &one.value)).collect()
}

fn has_same_settings(a: &When, b: &When) -> bool {
    values(&a.settings) == values(&b.settings)
}

fn bring_settings(file: &mut PresetFile, scope: Scope, target: &[Stated]) -> Result<(), EditError> {
    let own = file.preset().stated(scope).to_vec();
    let (own, target) = (values(&own), values(target));
    for id in own.keys().filter(|id| !target.contains_key(id)) {
        file.unset(scope, *id)?;
    }
    for (id, value) in target {
        if own.get(&id) != Some(&value) {
            file.set(scope, id, value)?;
        }
    }
    Ok(())
}
