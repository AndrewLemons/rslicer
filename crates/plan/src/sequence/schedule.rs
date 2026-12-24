//! What is printed at each height, and by which filament.

use std::ops::Range;

use rslicer_config::Step;
use rslicer_config::enums::{PrintOrder, PrintSequence};
use rslicer_geometry::EPSILON_MM;
use rslicer_print::{FilamentId, IslandId, Job, LayerId, Role, SliceError, Toolpaths, Warning};

use super::{Input, Object};
use crate::tools::{Assigned, Part, Source, ToolLayer};
use crate::tower::TowerLayer;

const NOTHING: &str = "there is nothing to print. Models thinner than a line leave none; thinner lines or walls by \
                       Arachne may help";

/// Everything at one height.
#[derive(Clone, Copy, Debug)]
pub(super) struct PrintLayer<'a> {
    pub tools: &'a ToolLayer,
    pub tower: Option<&'a TowerLayer>,
    /// The object and its copy, if objects are finished one by one.
    pub only: Option<(usize, usize)>,
    /// Layers below in the same object, or on the plate.
    pub below: u32,
    /// Lies on the bed.
    pub is_first: bool,
    /// Prints nothing but support, which cools together with the next layer.
    pub joins_next: bool,
}

/// Lines that are placed as a whole.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Unit {
    pub source: Source,
    /// Groups of the toolpaths.
    pub groups: Range<usize>,
    /// The part of the layer's height that the lines have, from the bottom, for a filament that takes turns with
    /// others in each layer.
    pub share: Option<[f32; 2]>,
}

/// The lines that a filament prints on an island.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct IslandLoad {
    /// `None` collects what belongs to no island.
    pub island: Option<IslandId>,
    /// In the order of the walls, and so by region.
    pub walls: Vec<Unit>,
    pub fills: Vec<Unit>,
}

/// The lines that a filament prints of an object on a layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Load {
    /// Sorted, those of no island last.
    pub islands: Vec<IslandLoad>,
    pub support: Vec<Unit>,
}

pub(super) fn toolpaths<'a>(object: &'a Object, part: &Part, source: Source) -> Option<&'a Toolpaths> {
    let layers = &object.layers;
    match source {
        Source::Walls => part.layer.and_then(|id| layers.walls.as_ref()?.get(id)),
        Source::Fills => part.layer.and_then(|id| layers.fills.as_ref()?.get(id)),
        Source::Support => {
            part.support.and_then(|i| Some(&layers.support.as_ref()?.get(i as usize)?.toolpaths))
        }
    }
}

impl Load {
    pub fn is_empty(&self) -> bool {
        self.islands.is_empty() && self.support.is_empty()
    }

    /// Collects the lines of a part that a filament prints for a copy.
    pub fn new(input: &Input, layer: &ToolLayer, part: &Part, copy: usize, filament: FilamentId) -> Self {
        let mut out = Self::default();
        let index = part.object as usize;
        let object = &input.objects[index];
        for source in [Source::Walls, Source::Fills, Source::Support] {
            let Some(toolpaths) = toolpaths(object, part, source) else { continue };
            for groups in toolpaths.units() {
                let assigned =
                    layer.assigned(&object.context, (index, copy), source, toolpaths, groups.clone());
                let mut add = |share| {
                    let unit = Unit { source, groups: groups.clone(), share };
                    if source == Source::Support {
                        out.support.push(unit);
                        return;
                    }
                    let island = out.island(toolpaths.group_at(groups.start).info().island);
                    // Lines that fill the gaps between walls are placed among the infill.
                    let is_wall = source == Source::Walls
                        && !toolpaths.group_at(groups.start).roles().contains(Role::GapFill);
                    if is_wall { island.walls.push(unit) } else { island.fills.push(unit) }
                };
                match assigned {
                    Assigned::One(f) if f == filament => add(None),
                    Assigned::One(_) => {}
                    Assigned::Sublayers(parts) => {
                        let mut bottom = 0.0;
                        for part in parts {
                            if part.filament == filament {
                                add(Some([bottom, bottom + part.share]));
                            }
                            bottom += part.share;
                        }
                    }
                }
            }
        }
        out
    }

    fn island(&mut self, island: Option<IslandId>) -> &mut IslandLoad {
        // `None` goes last.
        let key = |i: Option<IslandId>| i.map_or(u32::MAX, |i| i.0);
        let i = match self.islands.binary_search_by_key(&key(island), |l| key(l.island)) {
            Ok(i) => i,
            Err(i) => {
                self.islands.insert(i, IslandLoad { island, ..IslandLoad::default() });
                i
            }
        };
        &mut self.islands[i]
    }
}

/// Reports heights at which an object prints nothing, although it goes on above.
// Orca: GCode.cpp::GCode::collect_layers_to_print
fn warn_of_gaps(job: &Job, input: &Input, layers: &[ToolLayer]) {
    let mut gaps: Vec<Option<(f64, f64)>> = vec![None; input.objects.len()];
    for layer in layers {
        for part in &layer.parts {
            let object = &input.objects[part.object as usize];
            let sources = [Source::Walls, Source::Fills, Source::Support];
            let is_empty =
                sources.iter().all(|&s| toolpaths(object, part, s).is_none_or(Toolpaths::is_empty));
            let gap = &mut gaps[part.object as usize];
            if is_empty {
                *gap = Some((gap.map_or(layer.bottom_z(), |g| g.0), layer.z));
            } else if let Some((from, to)) = gap.take() {
                job.warn(Warning::EmptyLayers { object: object.context.id, from, to });
            }
        }
    }
}

pub(super) fn schedule<'a>(job: &Job, input: &'a Input) -> Result<Vec<PrintLayer<'a>>, SliceError> {
    let mut out = vec![];
    for pass in &input.plan.passes {
        if pass.object.is_none_or(|(_, copy)| copy == 0) {
            warn_of_gaps(job, input, &pass.layers);
        }
        // The tower has a layer for each of the only pass.
        let tower = input.tower.iter().flat_map(|t| &t.layers).map(Option::as_ref);
        let printed = pass.layers.iter().zip(tower.chain(std::iter::repeat(None)));
        let printed = printed.filter(|(l, _)| !l.visits.is_empty());
        let mut layers = (0..).zip(printed).peekable();
        if let Some((_, (first, _))) = layers.peek()
            && first.bottom_z() > EPSILON_MM
        {
            let reason = format!(
                "nothing is printed below {:.2} mm, so the print would start in the air. Turn on support, or repair the \
                 model if it has gaps",
                first.z
            );
            return Err(failed(Some(LayerId(0)), reason));
        }
        while let Some((below, (tools, tower))) = layers.next() {
            let is_raft = |part: &Part| {
                let supports = input.objects[part.object as usize].layers.support.as_ref();
                part.support.and_then(|i| supports?.get(i as usize)).is_some_and(|s| s.raft)
            };
            let cools_alone = tools.parts.iter().any(|p| p.layer.is_some() || is_raft(p));
            out.push(PrintLayer {
                tools,
                tower,
                only: pass.object.map(|(object, copy)| (object as usize, copy as usize)),
                below,
                is_first: tools.bottom_z() < EPSILON_MM,
                joins_next: !cools_alone && layers.peek().is_some(),
            });
        }
    }
    if out.is_empty() { Err(failed(None, NOTHING)) } else { Ok(out) }
}

pub(super) fn failed(layer: Option<LayerId>, reason: impl ToString) -> SliceError {
    SliceError::Step { step: Step::Gcode, layer, reason: reason.to_string() }
}

/// Whether copies are visited one after the other as listed, instead of island by island.
pub(super) fn goes_by_list(input: &Input) -> bool {
    let sequence = &input.config.sequence;
    sequence.print_sequence == PrintSequence::ByObject || sequence.print_order == PrintOrder::ObjectList
}

/// Whether a unit only irons.
pub(super) fn is_ironing(toolpaths: &Toolpaths, unit: &Unit) -> bool {
    unit.groups.clone().all(|g| toolpaths.group_at(g).roles().iter().all(|r| r == Role::Ironing))
}
