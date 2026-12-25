//! What is printed at each height, and with which filaments.

use std::collections::BTreeSet;
use std::sync::Arc;

use rayon::prelude::*;
use rslicer_config::enums::{
    ExtruderType, FilamentMapMode, NozzleVolumeType, PrimeVolumeMode, TimelapseMode, ToolChangeOrder,
};
use rslicer_config::mixed::MixedFilaments;
use rslicer_config::variants::{parse_ams_count, parse_nozzle_stats};
use rslicer_config::{CustomGcodeKind, Lookup, PrintConfig, ToolMode, color, keys, queries};
use rslicer_geometry::{AreaOps, EPSILON_MM};
use rslicer_print::{FilamentId, RegionId, ToolId, region_filaments};

use super::group::{ChangeTime, Extruder, Filament, Grouping, Nozzle, NozzleMap};
use super::order::{ChangeCosts, Needs, order};
use super::{
    Alternatives, Change, Object, Part, Pass, Request, Source, Stats, ToolError, ToolLayer, ToolPlan,
    TowerSpan, Visit, is_interface, map_mode, mix, purge, slot_of,
};

/// A layer whose filaments are not in order yet.
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub layer: ToolLayer,
    /// The filaments that are needed. Mixed ones until [`mix::resolve`] replaces them.
    pub slots: Vec<u16>,
    /// The objects that print with a mixed filament, and which.
    pub mixed: Vec<(u32, u16)>,
    /// Filaments that have to come before another.
    pub before: Vec<(u16, u16)>,
    /// Something prints that takes any filament.
    any: bool,
    /// Something of an object prints, not only support.
    has_object: bool,
    /// Interfaces of support whose body takes any filament, except if set that of the interface.
    bodies: Vec<(u16, bool)>,
}

/// Orca: PrintConfig.cpp, PrintBase; Print.cpp::Print::has_wipe_tower
pub(super) fn has_tower(request: &Request) -> bool {
    request.config.tower.enable_prime_tower && !request.config.belt.belt_printer && !request.by_object()
}

/// The tower goes on where no filament changes.
fn has_tower_throughout(config: &PrintConfig) -> bool {
    config.output.timelapse_type == TimelapseMode::Smooth
}

pub(super) fn plan(request: &Request) -> Result<ToolPlan, ToolError> {
    let mixed = MixedFilaments::from(&request.config.mixing);
    let has_tower = has_tower(request);
    let scopes: Vec<Vec<u32>> = if request.by_object() {
        (0..request.objects.len() as u32).map(|o| vec![o]).collect()
    } else {
        vec![(0..request.objects.len() as u32).collect()]
    };
    let mut drafts: Vec<Vec<Draft>> =
        scopes.par_iter().map(|scope| collect(request, scope, &mixed, has_tower)).collect();
    let count = filament_count(request.config);
    for draft in &mut drafts {
        mix::resolve(draft, &mixed, request.config.mixing.enable_mixed_color_sublayer);
    }
    let used: BTreeSet<u16> = drafts.iter().flatten().flat_map(|d| &d.slots).copied().collect();
    if let Some(missing) = used.iter().find(|f| usize::from(**f) >= count) {
        return Err(ToolError::NoSuchFilament(FilamentId(*missing)));
    }
    let used: Vec<u16> = used.into_iter().collect();
    for draft in drafts.iter_mut().flatten() {
        give_bodies_a_filament(request, draft, &used);
    }
    let is_lone = used.len() < 2;

    let machine = Machine::new(request, &used, count);
    let mut needs: Vec<Vec<Needs>> =
        drafts.iter().enumerate().map(|(i, d)| needs_of(request, d, i == 0)).collect();
    let all: Vec<Needs> = needs.iter().flatten().cloned().collect();
    let maps = machine.group(request, &all)?;

    let tower_filament = FilamentId::from_config(request.config.tower.wipe_tower_filament)
        .filter(|f| has_tower && !is_lone && f.index() < count);
    if let Some(filament) = tower_filament {
        let sequences = machine.arrange(&needs[0], &maps, 0, None, &mut machine.clean_nozzles());
        let top = last_change(&sequences);
        for needs in needs[0].iter_mut().take(top.map_or(0, |t| t + 1)) {
            if !needs.filaments.contains(&filament.0) {
                needs.filaments.push(filament.0);
            }
        }
    }

    let max_height = max_layer_height(request);
    let mut passes: Vec<Pass> = Vec::new();
    let mut state = State { last: None, nozzles: machine.clean_nozzles() };
    let mut first_layer = 0;
    for (scope, (drafts, needs)) in scopes.iter().zip(drafts.into_iter().zip(&needs)) {
        let copies = if request.by_object() { request.objects[scope[0] as usize].copies } else { 1 };
        for copy in 0..copies as u32 {
            let sequences =
                machine.arrange(needs, &maps, first_layer, state.last, &mut state.nozzles.clone());
            let mut layers: Vec<ToolLayer> = drafts.iter().map(|d| d.layer.clone()).collect();
            for (i, (layer, sequence)) in layers.iter_mut().zip(sequences).enumerate() {
                if !drafts[i].any && drafts[i].slots.is_empty() {
                    // Too thin for a line, like the tip of a cone. The layer is left out.
                    continue;
                }
                let map = map_at(&maps, first_layer + i);
                layer.visits = machine.visits(request, sequence, map, &mut state);
            }
            layers.retain(|l| !l.visits.is_empty());
            if !request.by_object() {
                assign_custom_gcode(request, &mut layers);
                if has_tower {
                    layers.par_iter_mut().for_each(|layer| purge::assign(request, layer));
                }
            }
            mark_skirt(&mut layers, max_height);
            if has_tower
                && (!is_lone || has_tower_throughout(request.config) || detects_clumps(request.config))
            {
                mark_tower(request.config, &mut layers, max_height, min_layer_height(request));
            }
            let object = request.by_object().then_some((scope[0], copy));
            passes.push(Pass { object, layers });
        }
        first_layer += needs.len();
    }

    let stats = stats(passes.iter().flat_map(|p| &p.layers).flat_map(|l| &l.visits), count);
    let alternatives = (request.maps_filaments && machine.nozzles.len() > 1)
        .then(|| machine.alternatives(request, &all, &used));
    Ok(ToolPlan {
        passes,
        nozzle_of: maps[0].1.clone(),
        nozzles: machine.nozzles,
        filaments: used.into_iter().map(FilamentId).collect(),
        stats,
        alternatives,
    })
}

fn filament_count(config: &PrintConfig) -> usize {
    config.filament.filament_diameter.len().max(1)
}

fn detects_clumps(config: &PrintConfig) -> bool {
    config.bed.enable_wrapping_detection
}

/// Orca: ToolOrdering.cpp::calc_max_layer_height
fn max_layer_height(request: &Request) -> f64 {
    let nozzles = request.objects.first().map_or(&[][..], |o| o.context.tools.nozzles());
    let limit = nozzles.iter().map(|n| n.max_layer_height).fold(f64::INFINITY, f64::min);
    let limit = if limit.is_finite() { limit } else { 0.0 };
    request.objects.iter().map(|o| o.context.config.slicing.layer_height).fold(limit, f64::max)
}

fn min_layer_height(request: &Request) -> f64 {
    let nozzles = request.objects.first().map_or(&[][..], |o| o.context.tools.nozzles());
    nozzles.iter().map(|n| n.min_layer_height).fold(f64::INFINITY, f64::min)
}

/// Merges the layers of some objects by height and finds the filaments that each needs.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::initialize_layers, collect_extruders
fn collect(request: &Request, scope: &[u32], mixed: &MixedFilaments, has_tower: bool) -> Vec<Draft> {
    let mut parts: Vec<(f64, f64, Part)> = Vec::new();
    for &index in scope {
        let object = &request.objects[index as usize];
        if object.copies == 0 {
            continue;
        }
        parts.extend(object.context.plan.iter().map(|(id, span)| {
            (span.print_z, span.height, Part { object: index, layer: Some(id), support: None })
        }));
        let supports = object.layers.support.as_ref().map_or(&[][..], |s| s).iter().enumerate();
        parts.extend(supports.filter(|(_, s)| !s.toolpaths.is_empty()).map(|(i, s)| {
            (s.print_z, s.height, Part { object: index, layer: None, support: Some(i as u32) })
        }));
    }
    parts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.object.cmp(&b.2.object)));

    let mut drafts: Vec<Draft> = Vec::new();
    for (z, height, part) in parts {
        if drafts.last().is_none_or(|d| z > d.layer.z + EPSILON_MM) {
            drafts.push(Draft { layer: ToolLayer { z, ..ToolLayer::default() }, ..Draft::default() });
        }
        let Some(Draft { layer, .. }) = drafts.last_mut() else { continue };
        layer.height = layer.height.max(height);
        match layer.parts.iter_mut().find(|p| p.object == part.object) {
            Some(known) => {
                known.layer = known.layer.or(part.layer);
                known.support = known.support.or(part.support);
            }
            None => layer.parts.push(part),
        }
    }
    drafts.iter_mut().for_each(|d| d.layer.parts.sort_by_key(|p| p.object));

    force_filament(request, &mut drafts);
    drafts.par_iter_mut().for_each(|draft| find_needs(request, draft, mixed, has_tower));
    drafts
}

/// Applies tool changes that were set with the layer slider, which have a printer with several filaments print an
/// object of a single one.
fn force_filament(request: &Request, drafts: &mut [Draft]) {
    let count = filament_count(request.config);
    let custom = request.custom_gcode;
    let is_one = !request.by_object() && count > 1 && object_filaments(request).len() == 1;
    if !is_one || custom.effective_mode() != ToolMode::MultiAsSingle {
        return;
    }
    let mut changes = custom.tool_changes(count).peekable();
    let mut forced = None;
    for draft in drafts {
        while let Some((_, filament)) = changes.next_if(|(z, _)| *z < draft.layer.z + EPSILON_MM) {
            forced = Some(FilamentId::from_index(filament));
        }
        draft.layer.forced = forced;
    }
}

/// The filaments that the settings of objects name, support aside.
fn object_filaments(request: &Request) -> Vec<FilamentId> {
    let mut out = Vec::new();
    for object in request.objects {
        for region in &object.context.regions {
            region_filaments(&region.config, &object.context.tools, false, &mut out);
        }
    }
    out
}

fn find_needs(request: &Request, draft: &mut Draft, mixed: &MixedFilaments, has_tower: bool) {
    for part in &draft.layer.parts {
        let object = &request.objects[part.object as usize];
        let context = object.context;
        let mut need = |slot: u16| {
            let is_mixed =
                mixed.is_mixed(usize::from(slot)) && !mixed.components(usize::from(slot)).is_empty();
            if is_mixed && !draft.mixed.contains(&(part.object, slot)) {
                draft.mixed.push((part.object, slot));
            }
            if !draft.slots.contains(&slot) {
                draft.slots.push(slot);
            }
        };
        for source in [Source::Walls, Source::Fills] {
            let Some(toolpaths) = object.toolpaths(part, source) else { continue };
            for unit in toolpaths.units() {
                draft.has_object = true;
                let (slot, roles) = slot_of(context, source, toolpaths, unit, draft.layer.forced);
                match slot {
                    Some(slot) if !(has_tower && purge::can_take(context, source, roles, Some(slot))) => {
                        need(slot.0)
                    }
                    _ => draft.any = true,
                }
            }
        }
        let Some(toolpaths) = object.toolpaths(part, Source::Support) else { continue };
        let (mut has_free_body, mut interface) = (false, None);
        for unit in toolpaths.units() {
            let (slot, roles) = slot_of(context, Source::Support, toolpaths, unit, None);
            match slot {
                Some(slot) => {
                    if is_interface(roles) {
                        interface = Some(slot.0);
                    }
                    need(slot.0);
                }
                None => {
                    draft.any = true;
                    has_free_body |= !is_interface(roles);
                }
            }
        }
        if let Some(interface) = interface.filter(|_| has_free_body) {
            draft.bodies.push((interface, context.config.support.support_interface_not_for_body));
        }
    }
}

/// Where only support prints, its body gets a filament that is easy to change to from that of the interface.
fn give_bodies_a_filament(request: &Request, draft: &mut Draft, used: &[u16]) {
    if draft.has_object {
        return;
    }
    let config = request.config;
    let volumes = queries::flush_volumes(
        &config.flush.flush_volumes_matrix,
        0,
        config.extruders.nozzle_diameter.len().max(1),
    );
    let count = volumes.len().isqrt();
    let volume =
        |from: u16, to: u16| volumes.get(usize::from(from) * count + usize::from(to)).copied().unwrap_or(0.0);
    for (interface, is_apart) in std::mem::take(&mut draft.bodies) {
        let is_fit = |f: &&u16| {
            !config.filament.filament_soluble.at(usize::from(**f)) && !(is_apart && **f == interface)
        };
        let best = used
            .iter()
            .filter(is_fit)
            .min_by(|a, b| volume(interface, **a).total_cmp(&volume(interface, **b)));
        let best = best.copied().unwrap_or(interface);
        if !draft.slots.contains(&best) {
            draft.slots.push(best);
        }
    }
}

/// The filaments of the layers with the order that the user or the first layer asks for.
fn needs_of(request: &Request, drafts: &[Draft], starts_print: bool) -> Vec<Needs> {
    let sequence = &request.config.sequence;
    let count = filament_count(request.config);
    let custom = layer_sequences(request.config);
    let is_cyclic = sequence.toolchange_ordering == ToolChangeOrder::Cyclic;
    let cycle = cyclic_order(&sequence.toolchange_cyclic_order, count);
    let place = |list: &[u16], f: u16| list.iter().position(|x| *x == f).unwrap_or(list.len());

    let mut out = Vec::with_capacity(drafts.len());
    for (i, draft) in drafts.iter().enumerate() {
        let mut needs =
            Needs { filaments: draft.slots.clone(), is_fixed: false, before: draft.before.clone() };
        needs.filaments.sort_unstable();
        if i == 0 {
            if starts_print {
                let by_size = first_layer_order(request, drafts);
                needs.filaments.sort_by_key(|f| place(&by_size, *f));
                needs.is_fixed = true;
            }
            let list: Vec<u16> = to_ids(sequence.first_layer_print_sequence.iter());
            if list.len() >= needs.filaments.len() && !list.is_empty() {
                needs.filaments.sort_by_key(|f| place(&list, *f));
                needs.is_fixed = true;
            }
            if is_cyclic && sequence.toolchange_cyclic_first_layer {
                needs.filaments.sort_by_key(|f| (place(&cycle, *f), *f));
                needs.is_fixed = true;
            }
        } else {
            let number = i as i32 + 1;
            let range = custom.iter().rev().find(|s| (s.first_layer..=s.last_layer).contains(&number));
            if let Some(range) = range {
                let list = to_ids(range.filaments.iter());
                needs.filaments.sort_by_key(|f| place(&list, *f));
                needs.is_fixed = true;
            } else if is_cyclic {
                needs.filaments.sort_by_key(|f| (place(&cycle, *f), *f));
                needs.is_fixed = true;
            }
        }
        if needs.is_fixed {
            // Parts of a split layer cannot follow an order that puts the upper one first.
            sort_topologically(&mut needs.filaments, &needs.before);
        }
        out.push(needs);
    }
    out
}

fn to_ids<'a>(list: impl Iterator<Item = &'a i32>) -> Vec<u16> {
    list.filter_map(|f| FilamentId::from_config(*f)).map(|f| f.0).collect()
}

fn layer_sequences(config: &PrintConfig) -> Vec<queries::LayerSequence> {
    let mut settings = rslicer_config::DynamicConfig::new();
    settings.set(keys::OTHER_LAYERS_PRINT_SEQUENCE_NUMS, config.sequence.other_layers_print_sequence_nums);
    settings.set(keys::OTHER_LAYERS_PRINT_SEQUENCE, config.sequence.other_layers_print_sequence.clone());
    queries::layer_sequences(&settings)
}

/// Reads a list of filament numbers. Anything else in it is ignored.
///
/// Orca: ToolOrdering.cpp::parse_cyclic_order
pub fn cyclic_order(text: &str, filaments: usize) -> Vec<u16> {
    let mut out = Vec::new();
    for number in text.split(',').filter_map(|part| part.trim().parse::<i32>().ok()) {
        let filament = FilamentId::from_config(number).filter(|f| f.index() < filaments);
        if let Some(filament) = filament.filter(|f| !out.contains(&f.0)) {
            out.push(filament.0);
        }
    }
    out
}

/// Moves filaments as little as possible so that each comes after those that precede it.
fn sort_topologically(filaments: &mut Vec<u16>, before: &[(u16, u16)]) {
    if before.is_empty() {
        return;
    }
    let mut left = std::mem::take(filaments);
    while !left.is_empty() {
        let is_ready = |f: u16| !before.iter().any(|(a, b)| *b == f && left.contains(a));
        let next = (0..left.len()).find(|i| is_ready(left[*i])).unwrap_or(0);
        filaments.push(left.remove(next));
    }
}

/// The order of the filaments of outer walls on the first layer: those with the smallest areas last, when the others
/// already hold on to the bed.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::generate_first_layer_tool_order
fn first_layer_order(request: &Request, drafts: &[Draft]) -> Vec<u16> {
    let diameter = request.config.extruders.nozzle_diameter.at(0);
    let width = request.config.first_layer.initial_layer_line_width.over(diameter);
    let inset = -0.2 * width * rslicer_geometry::UNITS_PER_MM;
    let mut objects: Vec<u32> = drafts.iter().flat_map(|d| d.layer.parts.iter().map(|p| p.object)).collect();
    objects.sort_unstable();
    objects.dedup();
    // The smallest area by filament.
    let mut areas: Vec<(u16, f64)> = Vec::new();
    for object in objects.iter().map(|o| &request.objects[*o as usize]) {
        let Some(outlines) = &object.layers.outlines else { continue };
        let printable = outlines.iter().map(|(_, layer)| -> Vec<(RegionId, f64)> {
            let areas = layer.regions().flat_map(|(id, areas)| areas.iter().map(move |a| (id, a)));
            areas
                .filter(|(_, area)| !area.offset(inset).is_empty())
                .map(|(id, area)| (id, area.contour().area().abs()))
                .collect()
        });
        for (region, area) in printable.into_iter().find(|l| !l.is_empty()).unwrap_or_default() {
            let filament = object.context.filament(region, rslicer_print::FlowRole::OuterWall).0;
            match areas.iter_mut().find(|a| a.0 == filament) {
                Some(known) => known.1 = known.1.min(area),
                None => areas.push((filament, area)),
            }
        }
    }
    areas.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    areas.into_iter().map(|a| a.0).collect()
}

/// The nozzles of the printer, and what it takes to change the filament in them.
struct Machine {
    nozzles: Vec<Nozzle>,
    /// By extruder: what an order should keep low, and the volumes that are flushed.
    costs: Vec<ChangeCosts>,
    volumes: Vec<ChangeCosts>,
    extruders: Vec<Extruder>,
    filaments: Vec<Filament>,
    /// Filaments do not share nozzles in a way that matters, or there is a single one: order them all together.
    is_one: bool,
}

struct State {
    last: Option<(u16, u8)>,
    nozzles: Vec<Option<u16>>,
}

/// The nozzle for each filament from a layer on, counted over all passes.
type Maps = Vec<(usize, NozzleMap)>;

fn map_at(maps: &Maps, layer: usize) -> &NozzleMap {
    let next = maps.partition_point(|(start, _)| *start <= layer);
    &maps[next.saturating_sub(1)].1
}

fn last_change(sequences: &[Vec<u16>]) -> Option<usize> {
    let mut last = None;
    let mut top = None;
    for (i, sequence) in sequences.iter().enumerate() {
        if sequence.len() > 1 || (last.is_some() && sequence.first().is_some_and(|f| Some(*f) != last)) {
            top = Some(i);
        }
        last = sequence.last().copied().or(last);
    }
    top
}

impl Machine {
    fn new(request: &Request, used: &[u16], count: usize) -> Self {
        let config = request.config;
        let settings = &config.extruders;
        let tools = settings.nozzle_diameter.len().max(1);
        let is_fast = config.tower.prime_volume_mode == PrimeVolumeMode::Fast;
        let flush = &config.flush;
        let volumes: Vec<ChangeCosts> = (0..tools)
            .map(|tool| {
                let matrix = queries::flush_volumes(&flush.flush_volumes_matrix, tool, tools);
                let size = matrix.len().isqrt();
                let multiplier = if is_fast {
                    flush.flush_multiplier_fast.at(tool)
                } else {
                    flush.flush_multiplier.at(tool)
                };
                ChangeCosts::new(count, |from, to| {
                    let is_known = from < size && to < size;
                    if is_known { matrix[from * size + to] * multiplier } else { 0.0 }
                })
            })
            .collect();
        let costs = if request.flushes() {
            volumes.clone()
        } else {
            vec![ChangeCosts::new(count, |_, _| config.tower.prime_volume); tools]
        };

        let ams = parse_ams_count(&settings.extruder_ams_count);
        let extruders = (0..tools).map(|tool| {
            // The text is from the file, and can have any number.
            let slots = ams.get(tool).into_iter().flatten().map(|(slots, n)| slots.saturating_mul(*n));
            let slots = slots.fold(0, i32::saturating_add);
            Extruder {
                costs: costs[tool].clone(),
                capacity: if request.has_filament_switcher { count } else { slots.max(1) as usize },
                prefers_support: settings.extruder_type.get(tool) == Some(&ExtruderType::Bowden),
                loaded: request.loaded.get(tool).cloned().unwrap_or_default(),
            }
        });
        Self {
            nozzles: nozzles(request, tools),
            extruders: extruders.collect(),
            costs,
            volumes,
            filaments: filaments(request, used, count),
            is_one: !request.maps_filaments,
        }
    }

    fn clean_nozzles(&self) -> Vec<Option<u16>> {
        vec![None; self.nozzles.len()]
    }

    /// Orca: ToolOrdering.cpp::ToolOrdering::get_recommended_filament_maps
    fn group(&self, request: &Request, layers: &[Needs]) -> Result<Maps, ToolError> {
        let sequence = &request.config.sequence;
        let tools = self.extruders.len();
        if self.nozzles.len() == 1 {
            return Ok(vec![(0, vec![0; self.filaments.len()])]);
        }
        if !request.maps_filaments {
            let own = (0..self.filaments.len()).map(|f| if f < tools { f as u8 } else { 0 });
            return Ok(vec![(0, own.collect())]);
        }
        let changes = &request.config.filament_change;
        let main = usize::try_from(request.config.extruders.master_extruder_id - 1).unwrap_or(0);
        let grouping = Grouping {
            layers,
            filaments: &self.filaments,
            extruders: &self.extruders,
            nozzles: &self.nozzles,
            main: ToolId::from_index(main.min(tools - 1)),
            time: ChangeTime {
                load: changes.machine_load_filament_time,
                unload: changes.machine_unload_filament_time,
            },
            has_switcher: request.has_filament_switcher,
            in_nozzles: &[],
        };
        let chosen = |f: u16| {
            let tool = sequence.filament_map.at(usize::from(f)) - 1;
            ToolId::from_index(usize::try_from(tool).ok().filter(|t| *t < tools).unwrap_or(0))
        };
        let has_racks = self.nozzles.len() > tools;
        let map = match map_mode(request) {
            FilamentMapMode::Manual => grouping.for_tools(chosen)?,
            FilamentMapMode::NozzleManual => {
                grouping.for_nozzles(chosen, |f| sequence.filament_nozzle_map.at(usize::from(f)))?
            }
            // Without a connected printer, there is nothing to match.
            FilamentMapMode::AutoForMatch if request.loaded.iter().any(|l| !l.is_empty()) => {
                grouping.for_match()?
            }
            _ if !has_racks && tools == 2 && self.filaments.iter().any(|f| &*f.kind == "TPU") => {
                // Flexible filament only works in the main extruder, which it does not share.
                let is_flexible = |f: u16| &*self.filaments[usize::from(f)].kind == "TPU";
                let other = ToolId(1 - grouping.main.0);
                grouping.for_tools(|f| if is_flexible(f) { grouping.main } else { other })?
            }
            _ => grouping.for_flush(),
        };
        self.check(request, layers, &map)?;
        let is_automatic =
            matches!(map_mode(request), FilamentMapMode::AutoForFlush | FilamentMapMode::AutoForMatch);
        if !(request.regroups && has_racks && is_automatic) {
            return Ok(vec![(0, map)]);
        }

        // Regroup wherever other filaments are needed, with what the nozzles hold at that point.
        let mut maps: Maps = Vec::new();
        let mut contents = self.clean_nozzles();
        let mut start = 0;
        while start < layers.len() {
            let set = |needs: &Needs| needs.filaments.iter().copied().collect::<BTreeSet<_>>();
            let filaments = set(&layers[start]);
            let end = (start..layers.len()).find(|i| set(&layers[*i]) != filaments).unwrap_or(layers.len());
            if !filaments.is_empty() {
                let loaded = std::mem::take(&mut contents);
                let run =
                    Grouping { layers: &layers[start..end], in_nozzles: &loaded, ..grouping }.for_flush();
                contents.clone_from(&loaded);
                self.arrange(&layers[start..end], &vec![(0, run.clone())], 0, None, &mut contents);
                let from = if maps.is_empty() { 0 } else { start };
                maps.push((from, run));
            }
            start = end;
        }
        let fixed = vec![(0, map)];
        if maps.is_empty() {
            return Ok(fixed);
        }
        let waste = |maps: &Maps| self.waste(request, layers, maps).volume();
        Ok(if waste(&maps) < waste(&fixed) { maps } else { fixed })
    }

    /// Orca: ToolOrdering.cpp::check_filament_printable_after_group
    fn check(&self, request: &Request, layers: &[Needs], map: &NozzleMap) -> Result<(), ToolError> {
        for f in layers.iter().flat_map(|l| &l.filaments) {
            let tool = self.nozzles[usize::from(map[usize::from(*f)])].tool;
            let printable =
                request.config.sequence.filament_printable.get(usize::from(*f)).copied().unwrap_or(-1);
            if printable >> tool.0 & 1 == 0 {
                let kind = self.filaments[usize::from(*f)].kind.to_string();
                return Err(ToolError::Unprintable { filament: FilamentId(*f), kind, tool });
            }
        }
        Ok(())
    }

    /// Orders the filaments of each layer. `offset` is the number of the first layer in `maps`. Layers without needs
    /// get the filament that is loaded at that point.
    fn arrange(
        &self,
        layers: &[Needs],
        maps: &Maps,
        offset: usize,
        last: Option<(u16, u8)>,
        contents: &mut [Option<u16>],
    ) -> Vec<Vec<u16>> {
        let nozzle_of = |layer: usize, f: u16| map_at(maps, offset + layer)[usize::from(f)];
        let mut sequences: Vec<Vec<u16>> = if self.is_one {
            order(layers, &self.costs[0], last.map(|l| l.0))
        } else {
            self.interleave(layers, &nozzle_of, last, contents)
        };
        let mut current = last.map(|l| l.0).or_else(|| sequences.iter().flatten().next().copied());
        for sequence in &mut sequences {
            if sequence.is_empty() {
                sequence.extend(current);
            }
            current = sequence.last().copied();
        }
        for (i, sequence) in sequences.iter().enumerate() {
            for f in sequence {
                contents[usize::from(nozzle_of(i, *f))] = Some(*f);
            }
        }
        sequences
    }

    /// Orders the filaments of every nozzle on its own, and has each layer start with the nozzle that is in use, go on
    /// with others of the same extruder, and then those of the next.
    ///
    /// Orca: ToolOrderUtils.cpp::reorder_filaments_for_multi_nozzle_extruder
    fn interleave(
        &self,
        layers: &[Needs],
        nozzle_of: &(dyn Fn(usize, u16) -> u8 + Sync),
        last: Option<(u16, u8)>,
        contents: &[Option<u16>],
    ) -> Vec<Vec<u16>> {
        let by_nozzle: Vec<Vec<Vec<u16>>> = (0..self.nozzles.len())
            .into_par_iter()
            .map(|nozzle| {
                let mine = layers.iter().enumerate().map(|(i, needs)| Needs {
                    filaments: needs
                        .filaments
                        .iter()
                        .copied()
                        .filter(|f| usize::from(nozzle_of(i, *f)) == nozzle)
                        .collect(),
                    is_fixed: needs.is_fixed,
                    before: needs.before.clone(),
                });
                let costs = &self.costs[self.nozzles[nozzle].tool.index()];
                order(&mine.collect::<Vec<_>>(), costs, contents[nozzle])
            })
            .collect();
        let tools = self.extruders.len();
        let mut current = usize::from(last.map_or(0, |l| l.1));
        let mut out = Vec::with_capacity(layers.len());
        for (i, needs) in layers.iter().enumerate() {
            let mut sequence = Vec::with_capacity(needs.filaments.len());
            if needs.is_fixed {
                sequence.extend(&needs.filaments);
            } else {
                let mut nozzles: Vec<usize> =
                    (0..by_nozzle.len()).filter(|n| !by_nozzle[*n][i].is_empty()).collect();
                let in_use = self.nozzles[current].tool.index();
                nozzles.sort_by_key(|n| {
                    let tool = self.nozzles[*n].tool.index();
                    ((tool + tools - in_use) % tools, *n != current, *n)
                });
                sequence.extend(nozzles.iter().flat_map(|n| &by_nozzle[*n][i]));
                sort_topologically(&mut sequence, &needs.before);
            }
            if let Some(last) = sequence.last() {
                current = usize::from(nozzle_of(i, *last));
            }
            out.push(sequence);
        }
        out
    }

    /// Follows a layer's sequence and says what has to be done at each change.
    fn visits(
        &self,
        request: &Request,
        sequence: Vec<u16>,
        map: &NozzleMap,
        state: &mut State,
    ) -> Vec<Visit> {
        let flushes = request.flushes();
        let visit = |f: u16| {
            let nozzle = map[usize::from(f)];
            let held = state.nozzles[usize::from(nozzle)].replace(f);
            let change = state.last.filter(|last| *last != (f, nozzle)).map(|(from, _)| {
                let old = held.filter(|old| *old != f);
                let tool = self.nozzles[usize::from(nozzle)].tool.index();
                let needed = old.map_or(0.0, |old| self.volumes[tool].volume(old, f)) as f32;
                let old = old.filter(|_| flushes).map(FilamentId);
                let volume = if old.is_some() { needed } else { 0.0 };
                Change { from: FilamentId(from), flushes: old, volume, needed, rest: volume }
            });
            state.last = Some((f, nozzle));
            Visit { filament: FilamentId(f), nozzle, change }
        };
        sequence.into_iter().map(visit).collect()
    }

    fn waste(&self, request: &Request, layers: &[Needs], maps: &Maps) -> Stats {
        let sequences = self.arrange(layers, maps, 0, None, &mut self.clean_nozzles());
        let mut state = State { last: None, nozzles: self.clean_nozzles() };
        let visits = sequences.into_iter().enumerate();
        let visits: Vec<Visit> =
            visits.flat_map(|(i, s)| self.visits(request, s, map_at(maps, i), &mut state)).collect();
        stats(visits.iter(), self.filaments.len())
    }

    /// Orca: ToolOrdering.cpp::ToolOrdering::get_filament_change_stats
    fn alternatives(&self, request: &Request, layers: &[Needs], used: &[u16]) -> Alternatives {
        let changes = &request.config.filament_change;
        let main = usize::try_from(request.config.extruders.master_extruder_id - 1).unwrap_or(0);
        let main = main.min(self.extruders.len() - 1);
        let nozzle = self.nozzles.iter().position(|n| n.tool.index() == main).unwrap_or(0);
        let one = vec![(0, vec![nozzle as u8; self.filaments.len()])];
        // Regardless of what is in the printer.
        let extruders: Vec<_> =
            self.extruders.iter().map(|e| Extruder { loaded: Vec::new(), ..e.clone() }).collect();
        let grouping = Grouping {
            layers,
            filaments: &self.filaments,
            extruders: &extruders,
            nozzles: &self.nozzles,
            main: ToolId::from_index(main),
            time: ChangeTime {
                load: changes.machine_load_filament_time,
                unload: changes.machine_unload_filament_time,
            },
            has_switcher: request.has_filament_switcher,
            in_nozzles: &[],
        };
        let best = if used.is_empty() { one.clone() } else { vec![(0, grouping.for_flush())] };
        Alternatives {
            one_nozzle: self.waste(request, layers, &one),
            best: self.waste(request, layers, &best),
        }
    }
}

/// Orca: ToolOrdering.cpp::build_nozzle_groups
fn nozzles(request: &Request, tools: usize) -> Vec<Nozzle> {
    let settings = &request.config.extruders;
    let stats = parse_nozzle_stats(&settings.extruder_nozzle_stats);
    let has_racks = settings.extruder_max_nozzle_count.iter().any(|n| *n > 1);
    let mut out = Vec::new();
    for tool in 0..tools {
        let id = ToolId::from_index(tool);
        let volume = settings.nozzle_volume_type.get(tool).copied().unwrap_or(NozzleVolumeType::Standard);
        let mut push = |volume, count: i32| {
            out.extend((0..count.clamp(1, 64)).map(|_| Nozzle { tool: id, volume }));
        };
        let stats = stats.get(tool).filter(|s| !s.is_empty());
        match stats {
            _ if !has_racks || !request.maps_filaments => push(volume, 1),
            None => push(volume, settings.extruder_max_nozzle_count.get(tool).copied().unwrap_or(1)),
            Some(stats) if volume == NozzleVolumeType::Hybrid => {
                stats.iter().filter(|(_, n)| **n > 0).for_each(|(volume, n)| push(*volume, *n));
            }
            Some(stats) => push(volume, stats.get(&volume).copied().unwrap_or(1)),
        }
    }
    out
}

/// Orca: ToolOrdering.cpp::build_filament_group_context, get_filament_usage_types,
/// Print.cpp::Print::get_physical_unprintable_filaments
fn filaments(request: &Request, used: &[u16], count: usize) -> Vec<Filament> {
    let config = request.config;
    let mixed = MixedFilaments::from(&config.mixing);
    let expand = |slots: Vec<FilamentId>| mixed.expand(slots.into_iter().map(FilamentId::index));
    let of_objects = expand(object_filaments(request));
    let of_support = |o: &Object| {
        let support = &o.context.config.support;
        [support.support_filament, support.support_interface_filament]
            .into_iter()
            .filter_map(FilamentId::from_config)
            .collect::<Vec<_>>()
    };
    let of_support = expand(request.objects.iter().flat_map(of_support).collect());
    let volumes = &config.sequence.filament_volume_map;
    let has_volumes = map_mode(request) != FilamentMapMode::AutoForFlush
        && map_mode(request) != FilamentMapMode::AutoForMatch
        && volumes.len() == count;
    (0..count)
        .map(|f| {
            let settings = &config.filament;
            let printable = config.sequence.filament_printable.get(f).copied().unwrap_or(-1);
            let avoid = request.avoid.get(f).cloned().unwrap_or_default();
            Filament {
                color: color::parse_color(&settings.filament_colour.at(f)),
                kind: settings.filament_type.at(f),
                id: settings.filament_ids.get(f).cloned().unwrap_or_else(|| Arc::from("")),
                is_support: settings.filament_is_support.at(f),
                only_supports: used.contains(&(f as u16))
                    && of_support.contains(&f)
                    && !of_objects.contains(&f),
                avoid_tools: avoid.tools | !printable as u32,
                avoid_volumes: avoid.nozzles,
                volume: has_volumes
                    .then(|| NozzleVolumeType::from_wire_id(volumes[f]))
                    .flatten()
                    .filter(|v| *v != NozzleVolumeType::Hybrid),
            }
        })
        .collect()
}

/// The types of nozzles that a printer can have and for which a filament preset has no settings. `config` holds the
/// lists of all variants, as presets have them.
///
/// Orca: Print.cpp::Print::get_filament_unprintable_flow
pub fn avoided_nozzles(config: &impl Lookup, filament: usize) -> Vec<NozzleVolumeType> {
    let Some(variants) = config.get(keys::FILAMENT_EXTRUDER_VARIANT) else { return Vec::new() };
    let owners = config.get(keys::FILAMENT_SELF_INDEX);
    let volume = |name: &Arc<str>| rslicer_config::variants::nozzle_type_of(name);
    let own: Vec<_> = variants
        .iter()
        .enumerate()
        .filter(|(i, _)| owners.as_ref().map_or(1, |o| o.at(*i)) == filament as i32 + 1)
        .filter_map(|(_, name)| volume(name))
        .collect();
    if own.is_empty() {
        return Vec::new();
    }
    let printer = config.get(keys::PRINTER_EXTRUDER_VARIANT).unwrap_or_default();
    let mut avoided: Vec<_> = printer.iter().filter_map(volume).filter(|v| !own.contains(v)).collect();
    avoided.sort_unstable();
    avoided.dedup();
    avoided
}

fn stats<'a>(visits: impl Iterator<Item = &'a Visit>, count: usize) -> Stats {
    let mut stats = Stats { flushed: vec![0.0; count], ..Stats::default() };
    for visit in visits {
        let Some(change) = visit.change else { continue };
        stats.changes += 1;
        if change.flushes.is_some() {
            stats.flushes += 1;
            stats.flushed[visit.filament.index()] += f64::from(change.rest);
        }
    }
    stats
}

/// Lets the skirt follow the layers of objects, with layers of support in between where these are too far apart.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::mark_skirt_layers
fn mark_skirt(layers: &mut [ToolLayer], max_height: f64) {
    let has_object = |l: &ToolLayer| l.parts.iter().any(|p| p.layer.is_some());
    let Some(top) = layers.iter().rposition(has_object) else {
        layers.iter_mut().take(1).for_each(|l| l.skirt = true);
        return;
    };
    let mut below = f64::NEG_INFINITY;
    for i in 0..=top {
        let is_needed = i == 0 || has_object(&layers[i]);
        if is_needed || layers[i + 1].z - below > max_height + EPSILON_MM {
            layers[i].skirt = true;
            below = layers[i].z;
        }
    }
}

/// Assigns pauses, colour changes and other insertions to layers. Of several that fall on the same layer, the last
/// one counts.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::assign_custom_gcodes
fn assign_custom_gcode(request: &Request, layers: &mut [ToolLayer]) {
    let custom = request.custom_gcode;
    let count = filament_count(request.config);
    let mode = match object_filaments(request).len() {
        _ if count == 1 => ToolMode::SingleExtruder,
        1 => ToolMode::MultiAsSingle,
        _ => ToolMode::MultiExtruder,
    };
    let made_for = custom.effective_mode();
    let fits = (mode == ToolMode::MultiExtruder) == (made_for == ToolMode::MultiExtruder);
    // The highest layer of each filament: a change of colour above it has no effect.
    let mut tops = vec![f64::NEG_INFINITY; count];
    for layer in layers.iter() {
        layer.visits.iter().for_each(|v| tops[v.filament.index()] = layer.z);
    }

    for i in 0..layers.len() {
        let z = layers[i].z;
        let from = 0.5 * (if i == 0 { 0.0 } else { layers[i - 1].z } + z);
        let to = layers.get(i + 1).map_or(f64::INFINITY, |above| 0.5 * (z + above.z));
        let applies = |kind, extruder: i32| match kind {
            CustomGcodeKind::ColorChange => {
                let filament = usize::try_from(extruder - 1).ok();
                let prints_above = filament.and_then(|f| tops.get(f)).is_some_and(|top| *top >= z);
                fits && (mode == ToolMode::SingleExtruder || prints_above)
            }
            // A printer with a single filament has the user change it.
            CustomGcodeKind::ToolChange => {
                mode == ToolMode::SingleExtruder && made_for == ToolMode::MultiAsSingle
            }
            _ => true,
        };
        let here = |item: &rslicer_config::CustomGcodeItem| {
            item.print_z > from && item.print_z <= to && applies(item.kind, item.extruder)
        };
        layers[i].custom = custom.items.iter().rposition(here);
    }
}

/// Finds the layers on which the prime tower prints. It goes from the bed to the last change without a gap.
///
/// Orca: ToolOrdering.cpp::ToolOrdering::fill_wipe_tower_partitions
fn mark_tower(config: &PrintConfig, layers: &mut Vec<ToolLayer>, max_height: f64, min_height: f64) {
    let has_change = |l: &ToolLayer| l.visits.iter().any(|v| v.change.is_some());
    let mut end = layers.iter().rposition(has_change).map_or(0, |i| i + 1);
    if has_tower_throughout(config) {
        end = layers.len();
    }
    if detects_clumps(config) {
        end = end.max(usize::try_from(config.bed.wrapping_detection_layers).unwrap_or(0));
    }
    let end = end.min(layers.len());
    let above = layers.split_off(end);

    // Fill gaps, such as below supports that do not touch the object.
    let mut below: Option<(f64, FilamentId, u8)> = None;
    for layer in std::mem::take(layers) {
        if let Some((z, filament, nozzle)) = below {
            let steps = ((layer.z - z - EPSILON_MM) / max_height).ceil().max(1.0) as u32;
            let height = (layer.z - z) / f64::from(steps);
            layers.extend((1..steps).map(|i| ToolLayer {
                z: z + height * f64::from(i),
                height,
                visits: vec![Visit { filament, nozzle, change: None }],
                ..ToolLayer::default()
            }));
        }
        let last = layer.visits.last();
        below = last.map(|v| (layer.z, v.filament, v.nozzle)).or(below);
        layers.push(layer);
    }

    // Layers of different objects can be so close that the tower cannot follow, so they share a layer of it.
    let min_height = min_height.max(1e-3);
    let mut bottom = 0.0;
    let mut open: Option<usize> = None;
    for i in 0..layers.len() {
        let z = layers[i].z;
        let shared = open.filter(|_| z - bottom + EPSILON_MM < min_height);
        if let Some((first, span)) = shared.and_then(|o| Some((o, layers[o].tower?))) {
            // The last one that changes the filament finishes the layer.
            let takes_over = has_change(&layers[i]) || !has_change(&layers[first]);
            layers[i].tower = Some(TowerSpan { is_end: takes_over, ..span });
            if takes_over {
                layers[first].tower = Some(TowerSpan { is_end: false, ..span });
                open = Some(i);
            }
        } else {
            layers[i].tower = Some(TowerSpan { z, height: z - bottom, is_end: true });
            bottom = z;
            open = Some(i);
        }
    }
    layers.extend(above);
}
