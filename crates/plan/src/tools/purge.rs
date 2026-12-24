//! Which lines take up the filament that a change has to flush.
//!
//! Infill, support, or whole objects can print with a filament that is still mixed with the one before it, if the user
//! allows it. Such lines print right after the change, whatever their own filament.

use std::ops::Range;

use rslicer_print::{FilamentId, ObjectContext, Role, Roles, Toolpaths};

use super::{Object, Request, Source, Taker, ToolLayer, is_interface, slot_of};

impl Object<'_> {
    /// The toolpaths of a part of a layer.
    pub(super) fn toolpaths(&self, part: &super::Part, source: Source) -> Option<&Toolpaths> {
        let layers = &self.layers;
        match source {
            Source::Walls => layers.walls.as_ref()?.get(part.layer?),
            Source::Fills => layers.fills.as_ref()?.get(part.layer?),
            Source::Support => Some(&layers.support.as_ref()?.get(part.support? as usize)?.toolpaths),
        }
    }
}

/// Whether lines may print with any filament after a change. `slot` is the filament of their settings.
///
/// Orca: ToolOrdering.cpp::WipingExtrusions::is_overriddable, is_support_overriddable
pub(super) fn can_take(
    object: &ObjectContext,
    source: Source,
    roles: Roles,
    slot: Option<FilamentId>,
) -> bool {
    let purge = &object.config.purge;
    if slot.is_some_and(|s| object.print.filament.filament_soluble.at(s.index())) {
        return false;
    }
    match source {
        Source::Support => purge.flush_into_support && slot.is_none(),
        Source::Walls => purge.flush_into_objects,
        Source::Fills => {
            let is_sparse = roles.within(Roles::of(&[Role::SparseInfill]));
            purge.flush_into_objects || (purge.flush_into_infill && is_sparse)
        }
    }
}

/// Lines that may take up a purge.
struct Candidate {
    taker: Taker,
    volume: f32,
    /// Has to wait until this filament is done, because its walls come first.
    after: Option<FilamentId>,
    /// The filaments that must not be involved in the change.
    never: Option<FilamentId>,
    /// The filament that prints it if no change does.
    fallback: Option<Fallback>,
}

#[derive(Clone, Copy)]
enum Fallback {
    First,
    Last,
}

/// Finds lines for the purges of a layer, and reduces what is left of these.
///
/// Orca: ToolOrdering.cpp::WipingExtrusions::mark_wiping_extrusions, ensure_perimeters_infills_order
pub(super) fn assign(request: &Request, layer: &mut ToolLayer) {
    let mut candidates = candidates(request, layer);
    let filament = &request.config.filament;
    let is_soluble = |f: FilamentId| filament.filament_soluble.at(f.index());
    let is_pure = |f: FilamentId| !is_soluble(f) && !filament.filament_is_support.at(f.index());
    let is_generic = request.tower_type() == rslicer_config::enums::WipeTowerType::Type2;

    let order: Vec<FilamentId> = layer.filaments().collect();
    for visit in &mut layer.visits {
        let Some(change) = &mut visit.change else { continue };
        // Some always goes on the tower, to get the nozzle ready.
        let minimum = if is_generic && change.flushes.is_some() {
            request.config.filament_change.filament_minimal_purge_on_wipe_tower.at(visit.filament.index())
                as f32
        } else {
            0.0
        };
        let mut rest = (change.volume - minimum).max(0.0);
        if is_pure(change.from) && is_pure(visit.filament) {
            for candidate in &mut candidates {
                if rest <= 0.0 {
                    break;
                }
                let comes_after = |f| {
                    let place = |f| order.iter().position(|o| *o == f);
                    place(f).is_some_and(|p| Some(p) < place(visit.filament))
                };
                let is_free = candidate.volume > 0.0
                    && candidate.after.is_none_or(comes_after)
                    && candidate.never.is_none_or(|f| f != change.from && f != visit.filament);
                if is_free {
                    rest -= candidate.volume;
                    // Taken.
                    candidate.volume = 0.0;
                    candidate.taker.filament = visit.filament;
                    layer.takers.push(candidate.taker);
                }
            }
        }
        change.rest = rest.max(0.0) + minimum;
    }

    // Nobody else may print the rest, because their own filament need not be on this layer.
    let first = order.iter().copied().find(|f| !is_soluble(*f)).or(order.first().copied());
    let last = order.iter().copied().rfind(|f| !is_soluble(*f)).or(order.last().copied());
    for candidate in candidates.iter().filter(|c| c.volume > 0.0) {
        let filament = match candidate.fallback {
            Some(Fallback::First) => first,
            Some(Fallback::Last) => last,
            None => None,
        };
        layer.takers.extend(filament.map(|filament| Taker { filament, ..candidate.taker }));
    }
    layer.takers.sort_unstable();
}

/// The lines of a layer that may take up a purge, the best first: whole objects that are meant for it, then those next
/// to each other.
fn candidates(request: &Request, layer: &ToolLayer) -> Vec<Candidate> {
    let mut parts: Vec<_> = layer.parts.iter().map(|p| (p, &request.objects[p.object as usize])).collect();
    parts.sort_by_key(|(_, o)| !o.context.config.purge.flush_into_objects);
    let mut out = Vec::new();
    // Within objects for purging, first all of what prints first.
    for round in 0..2 {
        for (part, object) in &parts {
            let context = object.context;
            let whole = context.config.purge.flush_into_objects;
            for copy in 0..object.copies as u32 {
                for source in [Source::Fills, Source::Walls, Source::Support] {
                    let Some(toolpaths) = object.toolpaths(part, source) else { continue };
                    for unit in toolpaths.units() {
                        let (slot, roles) = slot_of(context, source, toolpaths, unit.clone(), layer.forced);
                        if !can_take(context, source, roles, slot) {
                            continue;
                        }
                        let region = toolpaths.group_at(unit.start).info().region;
                        let infill_first =
                            source != Source::Support && context.region(region).infill.is_infill_first;
                        let prints_first = (source == Source::Fills) == infill_first;
                        let in_round = if whole && source != Source::Support { !prints_first } else { true };
                        if in_round != (round == 1) {
                            continue;
                        }
                        let taker = Taker {
                            object: part.object,
                            copy,
                            source,
                            group: unit.start as u32,
                            filament: FilamentId::default(),
                        };
                        let mut candidate = Candidate {
                            taker,
                            volume: volume(toolpaths, unit),
                            after: None,
                            never: None,
                            fallback: None,
                        };
                        if source == Source::Support {
                            let support = &context.config.support;
                            if support.support_interface_not_for_body && !is_interface(roles) {
                                candidate.never = FilamentId::from_config(support.support_interface_filament);
                            }
                        } else {
                            let walls = layer.wall_filament(context, part.object, region);
                            if !whole && !infill_first {
                                candidate.after = Some(walls);
                            }
                            candidate.fallback = fallback(layer, slot, walls, source, infill_first);
                        }
                        out.push(candidate);
                    }
                }
            }
        }
    }
    out
}

/// Who prints lines that no change needed. Their own filament if possible, which is only sure to be there for a
/// reason other than these lines.
fn fallback(
    layer: &ToolLayer,
    slot: Option<FilamentId>,
    walls: FilamentId,
    source: Source,
    infill_first: bool,
) -> Option<Fallback> {
    let is_here = |f: FilamentId| layer.filaments().any(|v| v == f);
    if source == Source::Walls {
        return Some(if infill_first { Fallback::Last } else { Fallback::First });
    }
    if infill_first {
        return Some(Fallback::First);
    }
    let walls_are_done = is_here(walls) && layer.filaments().last() != Some(walls);
    (walls_are_done || !slot.is_some_and(is_here)).then_some(Fallback::Last)
}

fn volume(toolpaths: &Toolpaths, unit: Range<usize>) -> f32 {
    let groups = unit.map(|g| toolpaths.group_at(g).chains().map(|c| c.volume()).sum::<f64>());
    groups.sum::<f64>() as f32
}

impl ToolLayer {
    /// The filament of the outer walls of a region.
    fn wall_filament(
        &self,
        object: &ObjectContext,
        index: u32,
        region: rslicer_print::RegionId,
    ) -> FilamentId {
        let slot = self.forced.unwrap_or_else(|| object.filament(region, rslicer_print::FlowRole::OuterWall));
        let mix = self.mixes.iter().find(|m| m.object == index && m.slot == slot);
        mix.and_then(|m| m.parts.last()).map_or(slot, |p| p.filament)
    }
}
