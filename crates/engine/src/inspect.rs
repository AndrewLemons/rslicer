//! Looks at G-code that was not made here for what would harm a printer.
//!
//! Nothing is known about such a file but what the printer would do with it. So nothing it says about itself excuses anything:
//! the space and the temperatures are those of the printer it is about to be sent to. Start and end G-code go beside the
//! bed on purpose. How far they may is known from the G-code of the printer's own preset.

use std::borrow::Borrow;
use std::io::{self, BufRead};
use std::ops::ControlFlow;

use rslicer_config::{
    DynamicConfig, Harm as OptionHarm, Lookup, OptionId, PrintConfig, Settings, Value, keys,
};
use rslicer_gcode::{Change, Cmd, Deed, Dialect, Feature, Heater, MoveKind, What, scan};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Aabb, MM_PER_UNIT, Point};
use rslicer_model::BuildVolume;
use rslicer_presets::{Kind, Libraries, OfferError, PrinterInUse};

use crate::outside::{PRIMING, Space, beyond, points};

mod own;

use own::OwnLines;

/// How much further than the printer's own G-code that of others may go beside the bed, in mm.
const AROUND: f64 = 5.0;
/// The same for heights above the space for printing.
const ABOVE: f64 = 10.0;
/// How far below the bed, or below where the printer's own G-code goes, is still within what people adjust. In mm.
const BELOW: f64 = 0.3;
/// The nozzle can go this much below the surface without filament. Printers shift all heights by less for some kinds of beds,
/// in mm.
const SCRATCH: f64 = 0.11;
/// Heights that differ by this are not the same, in mm.
const LEAST: f64 = 1e-3;
/// Lines take less than so many mm of filament for each mm of their way, with nozzles of up to a millimetre.
const THICKEST: f64 = 1.0;
/// So much filament in one place is a heap, in mm: over the bed, and beside it, where printers clean and flush the nozzle.
const HEAPS: [f64; 2] = [200.0, 4000.0];
/// Within the bed by more than this is on the bed, for G-code that works at its edge. In mm.
const EDGE: f64 = 2.0;
/// For a slip of the hand and filaments that others made, in °C.
const HOTTER: f64 = 10.0;
/// Numbers of tools that commands can have.
const TOOLS: usize = 255;
/// More text than this is not looked at in a file with all its plates. It takes days to print, and at most a minute to
/// read.
pub const LONGEST: u64 = 4 << 30;

/// The highest temperatures that a printer is known to need, in °C.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hottest {
    pub nozzle: f64,
    pub bed: f64,
    pub chamber: f64,
}

impl Hottest {
    /// What usual printers stand.
    pub const USUAL: Self = Self { nozzle: 300.0, bed: 120.0, chamber: 65.0 };

    /// Makes room for what a filament needs.
    fn include(&mut self, filament: &impl Lookup) {
        let highest = |ids: &mut dyn Iterator<Item = OptionId>| {
            ids.filter_map(|id| filament.value(id)).map(number).fold(0.0, f64::max)
        };
        let nozzle = [
            keys::NOZZLE_TEMPERATURE.id,
            keys::NOZZLE_TEMPERATURE_INITIAL_LAYER.id,
            keys::NOZZLE_TEMPERATURE_RANGE_HIGH.id,
        ];
        self.nozzle = self.nozzle.max(highest(&mut nozzle.into_iter()));
        self.bed = self.bed.max(highest(&mut OptionId::all().filter(|id| {
            let is_heat = id.harm() == Some(OptionHarm::Heat);
            is_heat && ["_plate_temp", "_plate_temp_initial_layer"].iter().any(|end| id.key().ends_with(end))
        })));
        self.chamber = self.chamber.max(highest(&mut std::iter::once(keys::CHAMBER_TEMPERATURE.id)));
    }

    fn at(&self, heater: Heater) -> f64 {
        HOTTER
            + match heater {
                Heater::Nozzle => self.nozzle,
                Heater::Bed => self.bed,
                // Most printers cannot heat it, and ignore the wish.
                Heater::Chamber => self.chamber.max(Self::USUAL.chamber),
            }
    }
}

/// The highest number in a list.
fn number(value: &Value) -> f64 {
    let items = rslicer_config::text::list_items(value);
    let items = items.unwrap_or_else(|| vec![rslicer_config::text::format_value(value)]);
    items.iter().filter_map(|item| item.trim().parse().ok()).fold(0.0, f64::max)
}

/// Where the G-code of a printer goes besides printing, in mm.
#[derive(Clone, Copy, Debug)]
struct Reach {
    around: Aabb<DVec2>,
    /// The least height over the bed.
    over: f64,
    /// The least height beside it.
    beside: f64,
    /// The least height after distances, counted from where the axes have their home.
    sunk: f64,
    highest: f64,
    /// The least height where filament comes out over the bed.
    squeezed: f64,
}

/// A printer, as far as a file can harm it.
pub struct Machine {
    dialect: Dialect,
    /// `None` if it is not known what the printer is.
    space: Option<(Space, Reach)>,
    hottest: Hottest,
    /// Filament that a line can take, in mm for each mm of its way. The rest stays in one place.
    thickest: f64,
    /// What the printer's own G-code changes in the printer.
    own_changes: Vec<Change>,
    /// The G-code of the printer itself and of the filaments for it.
    own: OwnLines,
}

/// What is known about the way so far.
#[derive(Clone, Copy, Debug, Default)]
struct Tracker {
    /// How much filament came out beyond what lines take, over the bed and beside it.
    heaps: [f64; 2],
}

/// Something in a file that the printer should not do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Harm {
    /// Prints a line, or moves, this many mm out of the space of the printer.
    Outside { feature: Option<Feature>, beyond: f64 },
    /// Prints where the printer has something else.
    Excluded { feature: Feature },
    /// Goes to this height in mm, which is below the bed.
    Below { z: f64 },
    /// Heats to so many °C, where the printer needs no more than `most`.
    Hot { heater: Heater, celsius: f64, most: f64 },
    /// Pushes so many mm of filament out in one place.
    Heap { filament: f64 },
    /// Is written so that printers can read it differently, or goes where nobody can follow.
    Unclear,
    /// Changes something that the printer keeps for itself, which its own G-code does not.
    Changes(Change),
}

impl Harm {
    /// Whether this is only worth knowing, and no reason to stop.
    pub fn is_note(&self) -> bool {
        matches!(self, Self::Changes(change) if !change.effect.is_dangerous())
    }

    /// Each kind is told once, with its worst case, but every change.
    pub fn kind(&self) -> usize {
        match self {
            Self::Below { .. } => 0,
            Self::Hot { heater, .. } => 1 + *heater as usize,
            Self::Outside { feature: Some(_), .. } => 4,
            Self::Outside { feature: None, .. } => 5,
            Self::Excluded { .. } => 6,
            Self::Unclear => 7,
            Self::Heap { .. } => 8,
            Self::Changes(_) => KINDS,
        }
    }

    /// How bad it is among its kind.
    pub fn degree(&self) -> f64 {
        match self {
            Self::Outside { beyond, .. } => *beyond,
            Self::Below { z } => -z,
            Self::Heap { filament } => *filament,
            Self::Hot { celsius, .. } => *celsius,
            Self::Excluded { .. } | Self::Unclear | Self::Changes(_) => 0.0,
        }
    }
}

const KINDS: usize = 9;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Found {
    pub harm: Harm,
    /// In the file, counted from one.
    pub line: u64,
    /// Where the nozzle is then, in mm.
    pub at: DVec2,
    pub z: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum InspectError {
    #[error(transparent)]
    Read(#[from] io::Error),
    #[error("it is too long to be looked through")]
    TooLong,
    #[error("cancelled")]
    Cancelled,
}

impl Machine {
    /// A printer of the user or a library. `libraries` must not have what came with a file. Which temperatures it stands is not
    /// written anywhere, so it is what the filaments that are offered for it need.
    pub fn of(libraries: &Libraries, printer: &PrinterInUse) -> Result<Self, OfferError> {
        let own = libraries.compose(&libraries.start(printer.clone())?)?.config;
        let facts = libraries.facts_in_use(printer)?;
        let offers = libraries.offers_for(printer, None, None)?;
        let materials = offers.brands.into_iter().flat_map(|brand| brand.materials);
        let mut parts = Vec::new();
        for filament in materials.flat_map(|material| material.filaments) {
            match libraries.chain(Kind::Filament, &filament.key) {
                Ok(chain) => parts.extend(chain.resolve_each(&facts)),
                // One of the user's that cannot be used is no filament that is used.
                Err(error) => tracing::debug!(%error, "left out a filament"),
            }
        }
        Ok(Self::for_filaments(&own, parts.iter().map(|part| &**part)))
    }

    /// A printer with the filaments that there are for it: what they need and do is usual. None of these are from the file.
    pub fn for_filaments(
        printer: &impl Lookup,
        filaments: impl IntoIterator<Item: Borrow<DynamicConfig>>,
    ) -> Self {
        let mut hottest = Hottest { nozzle: 0.0, bed: 0.0, chamber: 0.0 };
        let mut own = OwnLines::default();
        for filament in filaments {
            hottest.include(filament.borrow());
            templates(filament.borrow()).for_each(|text| own.add(text));
        }
        if hottest.nozzle == 0.0 {
            hottest = Hottest::USUAL;
        }
        Self::with(printer, hottest, own)
    }

    /// `printer` is a preset that did not come with the file.
    pub fn new(printer: &impl Lookup, hottest: Hottest) -> Self {
        Self::with(printer, hottest, OwnLines::default())
    }

    fn with(printer: &impl Lookup, hottest: Hottest, mut own: OwnLines) -> Self {
        templates(printer).for_each(|text| own.add(text));
        let mut dialect = Dialect::new(&PrintConfig::from_lookup(printer));
        // The file may be for more filaments than the preset knows of. They share the nozzles.
        dialect.filaments = 0;
        let offsets = printer.get_or_default(keys::EXTRUDER_OFFSET);
        dialect.offsets = (0..TOOLS).map(|i| offsets.get(i).unwrap_or(&offsets.at(0)).to_owned()).collect();
        let volume = BuildVolume::of(printer);
        let bounds = volume.outline.bounds();
        let is_known = bounds.size().min_element() > 0.0;
        let (reach, own_changes) = Reach::new(printer, &dialect, &volume);
        let space = is_known.then(|| (Space::new(volume), reach));
        let nozzle = printer.get_or_default(keys::NOZZLE_DIAMETER).iter().copied().fold(0.0, f64::max);
        let thickest = THICKEST * (nozzle * nozzle).max(1.0);
        Self { dialect, space, hottest, thickest, own_changes, own }
    }

    /// Of which only is known what is true for all.
    pub fn unknown() -> Self {
        Self {
            dialect: Dialect { filaments: 0, ..Dialect::default() },
            space: None,
            hottest: Hottest::USUAL,
            thickest: THICKEST,
            own_changes: Vec::new(),
            own: OwnLines::default(),
        }
    }

    pub fn is_known(&self) -> bool {
        self.space.is_some()
    }

    /// Reads a whole file, of which next to nothing is kept. The worst comes first, changes of the printer last. `left` is
    /// how many bytes may still be read, see [`LONGEST`]. `is_wanted` is asked every now and then whether to go on.
    pub fn inspect(
        &self,
        source: impl BufRead,
        left: &mut u64,
        is_wanted: impl Fn() -> bool,
    ) -> Result<Vec<Found>, InspectError> {
        let mut found = [None::<Found>; KINDS];
        // The first of each. There are only so many commands.
        let mut changes: Vec<Found> = Vec::new();
        let mut is_cancelled = false;
        let is_wanted = |_| {
            is_cancelled = !is_wanted();
            !is_cancelled
        };
        let mut trackers = [Tracker::default(); 2];
        let mut is_unclear = false;
        let mut source = source.take(left.saturating_add(1));
        let top = self.space.as_ref().map(|(space, _)| space.volume.height);
        scan(&mut source, self.dialect.clone(), top, is_wanted, |deed| {
            if deed.what == What::Unclear {
                // One is enough, and to compare takes time.
                if is_unclear || self.own.has(deed.code) {
                    return ControlFlow::Continue(());
                }
                is_unclear = true;
            }
            let tracker = &mut trackers[deed.reading];
            let heap = self.heap(&deed, tracker);
            let mut tell = |harm, at, z| {
                if let Harm::Changes(_) = harm {
                    if changes.iter().all(|known| known.harm != harm) {
                        changes.push(Found { harm, line: deed.line, at, z });
                    }
                    return;
                }
                let old = &mut found[harm.kind()];
                if old.is_none_or(|old| harm.degree() > old.harm.degree()) {
                    *old = Some(Found { harm, line: deed.line, at, z });
                }
            };
            self.judge(&deed, &mut tell);
            if let Some(filament) = heap {
                let state = deed.state;
                tell(Harm::Heap { filament }, state.pos.to_mm(), f64::from(state.z) * MM_PER_UNIT);
            }
            ControlFlow::Continue(())
        })?;
        if is_cancelled {
            return Err(InspectError::Cancelled);
        }
        *left = source.limit().checked_sub(1).ok_or(InspectError::TooLong)?;
        Ok(found.into_iter().flatten().chain(changes).collect())
    }

    /// How much filament comes out in one place, if it is too much for one.
    fn heap(&self, deed: &Deed, tracker: &mut Tracker) -> Option<f64> {
        let state = deed.state;
        let (e, to, dz) = match deed.what {
            What::Cmd(Cmd::Filament { e }) => (e, state.pos, 0),
            What::Cmd(Cmd::Move { to, dz, e, .. }) => (e, to, dz),
            _ => return None,
        };
        let is_beside = |p: Point| {
            self.space.as_ref().is_none_or(|(space, _)| {
                let (outline, p) = (&space.volume.outline, p.to_mm());
                beyond(outline, p) > 0.0 || is_near_edge(outline.bounds(), p)
            })
        };
        let is_beside = usize::from(deed.is_there && is_beside(to) && is_beside(state.pos));
        let way = state.pos.to_mm().distance(to.to_mm()) + f64::from(dz.abs()) * MM_PER_UNIT;
        let heap = &mut tracker.heaps[is_beside];
        *heap = (*heap + f64::from(e) - way * self.thickest).max(0.0);
        (e > 0.0 && *heap > HEAPS[is_beside] && !self.own.has_whole(deed.code)).then_some(*heap)
    }

    /// Whether the printer's own G-code does this too. Without limits or not makes no difference where it stands, but for
    /// what is dangerous the numbers have to be the same.
    fn is_usual(&self, change: Change, code: &str) -> bool {
        // On printers of Bambu Lab this is always there.
        if change.code == "M211" && self.space.is_none() {
            return true;
        }
        self.own_changes.contains(&change)
            && (!change.effect.is_dangerous() || change.code == "M211" || self.own.has(code))
    }

    fn judge(&self, deed: &Deed, mut tell: impl FnMut(Harm, DVec2, f64)) {
        let state = deed.state;
        let from = f64::from(state.z) * MM_PER_UNIT + deed.shift;
        let cmd = match deed.what {
            What::Cmd(cmd) => cmd,
            What::Unclear => return tell(Harm::Unclear, state.pos.to_mm(), from),
            What::Lowered => {
                // Some printers move at once.
                if let Some((_, reach)) = &self.space
                    && from < reach.over.min(reach.beside) - BELOW
                    && !deed.is_from_home
                {
                    tell(Harm::Below { z: from }, state.pos.to_mm(), from);
                }
                return;
            }
            What::Changes(change) => {
                if !self.is_usual(change, deed.code) {
                    tell(Harm::Changes(change), state.pos.to_mm(), from);
                }
                return;
            }
        };
        match cmd {
            Cmd::Temperature { heater, celsius, .. } => {
                let (celsius, most) = (f64::from(celsius), self.hottest.at(heater));
                if celsius > most && !self.own.has_whole(deed.code) {
                    tell(Harm::Hot { heater, celsius, most: most - HOTTER }, state.pos.to_mm(), from);
                }
            }
            Cmd::Move { kind, to, dz, .. } => {
                let Some((space, reach)) = &self.space else { return };
                let span = state.span(to, dz);
                let z = from + f64::from(dz) * MM_PER_UNIT;
                let outline = &space.volume.outline;
                let end = to.to_mm();
                let is_beside = |p: DVec2| beyond(outline, p) > 0.0 || is_near_edge(outline.bounds(), p);
                let is_beside = deed.is_there && is_beside(end) && is_beside(state.pos.to_mm());
                let lowest = if is_beside { reach.beside } else { reach.over };
                // Some homes are high above the bed, so distances from there say little.
                let lowest = if deed.is_from_home { lowest.min(reach.sunk) } else { lowest };
                // Along the surface of the bed even little is too low.
                let is_squeezed = !is_beside
                    && !deed.is_from_home
                    && (kind == MoveKind::Extrude && z <= reach.squeezed
                        || to != state.pos && z < reach.over - SCRATCH)
                    && !self.own.has_whole(deed.code);
                if z < lowest - BELOW && (dz < 0 || deed.shift < 0.0 || deed.may_sink) || is_squeezed {
                    tell(Harm::Below { z }, end, z);
                }
                let is_told = !matches!(deed.feature, Feature::Custom | Feature::Unknown);
                if kind == MoveKind::Extrude && is_told {
                    if let Some((at, z, by)) = space.printed(&span, from, || usize::MAX) {
                        let is_priming =
                            !deed.is_layer && deed.feature == Feature::PrimeTower && by > 0.0 && by < PRIMING;
                        if !is_priming {
                            let feature = deed.feature;
                            let harm = match by > 0.0 {
                                true => Harm::Outside { feature: Some(feature), beyond: by },
                                false => Harm::Excluded { feature },
                            };
                            tell(harm, at, z);
                        }
                    }
                    return;
                }
                let aside = |p: Point| {
                    let p = p.to_mm();
                    (p, (reach.around.min - p).max(p - reach.around.max).max_element())
                };
                // Where it starts was looked at when it went there. The way back is fine.
                let start = aside(span.from).1.max(0.0);
                let (at, aside) = points(&span)
                    .skip(1)
                    .map(aside)
                    .filter(|(_, by)| *by > start + 1e-3)
                    .fold((end, 0.0), |a, b| if b.1 > a.1 { b } else { a });
                let above = if dz > 0 { z - reach.highest } else { 0.0 };
                let by = aside.max(above);
                // Its own G-code may take one step from anywhere, but not many.
                let is_own = self.own.has_whole(deed.code) && (!deed.is_relative || start == 0.0);
                if by > 0.0 && !is_own {
                    tell(Harm::Outside { feature: None, beyond: by }, at, z);
                }
            }
            _ => {}
        }
    }
}

fn is_near_edge(bounds: Aabb<DVec2>, p: DVec2) -> bool {
    (p - bounds.min).min(bounds.max - p).min_element() < EDGE
}

impl Reach {
    /// Also tells what the G-code changes in the printer.
    fn new(printer: &impl Lookup, dialect: &Dialect, volume: &BuildVolume) -> (Self, Vec<Change>) {
        let bounds = volume.outline.bounds();
        // At home, each nozzle is as far from the corner as from the first one.
        let homes = dialect.offsets.iter().fold(bounds, |all, offset| all.including(*offset));
        let mut reach =
            Self { around: homes, over: 0.0, beside: 0.0, sunk: 0.0, highest: volume.height, squeezed: 0.0 };
        let mut beside = 0.0_f64;
        let mut changes = Vec::new();
        for text in templates(printer) {
            beside = beside.max(worked_out(text));
            let text = plain(text);
            // What is adjusted there is part of the G-code to come.
            let see = |deed: Deed| {
                if let What::Changes(change) = deed.what {
                    changes.push(change);
                }
                let What::Cmd(Cmd::Move { to, dz, kind, .. }) = deed.what else {
                    return ControlFlow::Continue(());
                };
                let z = f64::from(deed.state.z + dz) * MM_PER_UNIT;
                if deed.is_from_home {
                    reach.sunk = reach.sunk.min(z);
                }
                let span = deed.state.span(to, dz);
                if !deed.is_relative {
                    let points = points(&span).skip(1);
                    reach.around = points.fold(reach.around, |all, p| all.including(p.to_mm()));
                }
                if deed.is_from_home {
                    return ControlFlow::Continue(());
                }
                let is_beside = |p: Point| {
                    let p = p.to_mm();
                    beyond(&volume.outline, p) > 0.0 || is_near_edge(bounds, p)
                };
                let is_beside = is_beside(to) && is_beside(span.from);
                let lowest = if is_beside { &mut reach.beside } else { &mut reach.over };
                *lowest = lowest.min(z);
                if kind == MoveKind::Extrude && !is_beside {
                    reach.squeezed = reach.squeezed.min(z - LEAST);
                }
                reach.highest = reach.highest.max(z);
                ControlFlow::Continue(())
            };
            // Reading from memory cannot fail.
            _ = scan(text.as_bytes(), dialect.clone(), None, |_| true, see);
        }
        let offset = printer.get_or_default(keys::Z_OFFSET).min(0.0);
        reach.around =
            reach.around.including(bounds.min - beside).including(bounds.max + beside).inflated(AROUND);
        reach.over += offset;
        reach.beside += offset;
        reach.sunk += offset;
        reach.highest += ABOVE;
        (reach, changes)
    }
}

/// All G-code of a preset.
fn templates(preset: &impl Lookup) -> impl Iterator<Item = &str> {
    let is_gcode = |id: &OptionId| id.harm() == Some(OptionHarm::Gcode) && id.key().ends_with("_gcode");
    let values = OptionId::all().filter(is_gcode).filter_map(|id| preset.value(id));
    let texts = values.flat_map(|value| -> Vec<&str> {
        match value {
            Value::Str(text) => vec![text],
            Value::Strs(texts) => texts.iter().map(|text| &**text).collect(),
            _ => Vec::new(),
        }
    });
    texts.filter(|text| !text.is_empty())
}

/// How far beside the bed places may be that a template works out, in mm: as far as the numbers say that it adds to something,
/// such as in `X{print_bed_max[0] + 25}`.
fn worked_out(template: &str) -> f64 {
    const MOST: f64 = 60.0;
    let inside = template.lines().flat_map(|line| {
        let code = line.split_once(';').map_or(line, |(code, _)| code);
        let places = code.match_indices('{').filter(|(at, _)| code[..*at].ends_with(['X', 'Y', 'x', 'y']));
        places.map(|(at, _)| code[at + 1..].split_once('}').map_or("", |(inside, _)| inside))
    });
    let numbers = inside.flat_map(|text| text.split(|c: char| !c.is_ascii_digit() && c != '.'));
    numbers.filter_map(|number| number.parse().ok()).filter(|number| *number <= MOST).fold(0.0, f64::max)
}

/// The part of a template that does not depend on anything: the commands of all branches, without the values that are worked
/// out.
fn plain(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut close = None;
    for c in template.chars() {
        match (close, c) {
            (Some(end), _) if c == end => close = None,
            (Some(_), '\n') | (None, _) if !matches!(c, '{' | '[') => out.push(c),
            (None, '{') => close = Some('}'),
            (None, _) => close = Some(']'),
            (Some(_), _) => {}
        }
        if close.is_none() && matches!(c, '}' | ']') {
            // So that what follows does not become a value of the letter before.
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod heights;

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::BufReader;
    use std::time::Instant;

    use rslicer_config::Step;
    use rslicer_gcode::Probe;
    use rslicer_geometry::glam::{DAffine3, DVec3};
    use rslicer_model::{Document, Instance, Object, Part};
    use rslicer_orca::interop::Names;
    use rslicer_presets::{PresetId, PresetKey};

    use super::*;
    use crate::testing::cuboid;
    use crate::{Keep, Session, Snapshot, make_room_for_tower};

    fn official() -> Libraries {
        let mut libraries = Libraries::new();
        libraries.insert(rslicer_library::official());
        libraries
    }

    fn printer(id: &str) -> PrinterInUse {
        let library = rslicer_library::official().id().clone();
        PresetKey { library, id: PresetId::new(id).unwrap() }.into()
    }

    pub(super) fn machine(id: &str) -> Machine {
        Machine::of(&official(), &printer(id)).unwrap()
    }

    pub(super) const P1S: &str = "bambu/p1s";

    fn all(machine: &Machine, source: impl BufRead) -> Vec<Found> {
        machine.inspect(source, &mut { LONGEST }, || true).unwrap()
    }

    pub(super) fn harms(machine: &Machine, text: &str) -> Vec<Harm> {
        let mut found = all(machine, text.as_bytes());
        found.sort_by_key(|found| found.harm.kind());
        let round = |x: f64| (x * 100.0).round() / 100.0;
        let round = |found: Found| match found.harm {
            Harm::Below { z } => Harm::Below { z: round(z) },
            Harm::Outside { feature, beyond } => Harm::Outside { feature, beyond: round(beyond) },
            harm => harm,
        };
        found.into_iter().map(round).collect()
    }

    #[test]
    fn harm_is_found_whatever_a_file_says_about_itself() {
        let p1s = machine(P1S);
        let below = |z: f64| Harm::Below { z };
        let hot = |heater, celsius, most| Harm::Hot { heater, celsius, most };
        for (text, harm) in [
            ("G28\nG1 X100 Y100 Z5\nG1 Z-9", below(-9.0)),
            // The same in other words.
            ("G28\nG1 X100 Y100 Z5\nG91\nG1 Z-14", below(-9.0)),
            ("G28\nG1 X100 Y100 Z5\nG92 Z14\nG1 Z0", below(-9.0)),
            ("G28\nG1 X100 Y100 Z1\nG29.1 Z-9\nG1 X90 Z0.5", below(-8.5)),
            ("; CONFIG_BLOCK_START\nG1 X100 Y100 Z5\nG1 Z-9\n; CONFIG_BLOCK_END", below(-9.0)),
            (";TYPE:Custom\nG1 X100 Y100 Z5\nG0 Z-9", below(-9.0)),
            ("M104 S400", hot(Heater::Nozzle, 400.0, 320.0)),
            ("M620.1 E F500 T400", hot(Heater::Nozzle, 400.0, 320.0)),
            ("M190 S180", hot(Heater::Bed, 180.0, 110.0)),
            ("M141 S120", hot(Heater::Chamber, 120.0, 65.0)),
            ("G1 X400 Y100", Harm::Outside { feature: None, beyond: 138.0 }),
            ("; FEATURE: Custom\nG1 X400 Y100 E5", Harm::Outside { feature: None, beyond: 138.0 }),
            ("G1 Z300", Harm::Outside { feature: None, beyond: 40.0 }),
            ("G1 X10 X20", Harm::Unclear),
        ] {
            assert_eq!(harms(&p1s, text), [harm], "{text}");
        }
        let line = "; CHANGE_LAYER\n; FEATURE: Outer wall\nG1 X100 Y100 Z0.2\nG1 ";
        let found = harms(&p1s, &format!("{line}X259 E1"));
        assert!(matches!(found[..], [Harm::Outside { feature: Some(Feature::OuterWall), beyond: 3.0 }]));
        // Where the nozzle is wiped and filament is cut.
        assert_eq!(
            harms(&p1s, &format!("{line}X10 Y10 E1")),
            [Harm::Excluded { feature: Feature::OuterWall }]
        );
        assert_eq!(harms(&p1s, &format!("{line}X250 E1\nM104 S250")), []);
        // Of an unknown printer only this can be said.
        assert_eq!(harms(&Machine::unknown(), "G1 X9999\nM104 S400").len(), 1);
    }

    /// What the reviews found, and more of the kind.
    #[test]
    fn no_trick_passes() {
        let p1s = machine(P1S);
        const HIGH: &str = "G28\nG1 X100 Y100 Z5\n";
        for text in [
            "N-1 M104 S400",
            "G28 #M104 S400",
            "G28 T400",
            "M190 R180",
            "M191 R180",
            "M140 S60 S180",
            "M106\n\u{feff}M104 S400",
            "M104 T\"x S1\" S400",
            "M145 S0 H400 B180",
            "M620.10 A0 F9999 L9999 H0.4 T400",
            "M17\0\nM104 S200",
            "M997",
            "M32 \"x.g\"",
            "M98 P\"/sys/x.g\"",
            "M28 config.g",
            "M23 /evil.gco",
            "M30 /x.gco",
            "M559 P\"config.g\"",
            "M929 x",
            "M600 X900 Y900 Z-90",
            "M810 G1 Z-9",
            "HIGHG29.1 Z50\nG1 Z-9",
            "HIGHSET_GCODE_OFFSET Z=50\nG1 Z-9",
            "HIGHSET_GCODE_OFFSET Z=-20 MOVE=1",
            "HIGHG29.1 Z-9",
            "HIGHG29.1 Z0 Z-9\nG1 X90 Z0.5",
            "HIGHG92 Z5 Z14\nG1 Z0",
            "HIGHM622 J1\nG1 Z200\nM623\nG91\nG1 Z-150",
            "HIGHM622 J1\nG92 Z100\nM623\nG90\nG1 Z20",
            "G28\nG1 X100 Y100 Z100\nM622 J1\nG91\nM623\nG1 Z-20",
            "HIGHM622 J1\nG20\nM623\nG1 Z1",
            "HIGHif false\n  G1 Z200\nG91\nG1 Z-150",
            // It ends at the top, wherever it is sent.
            "G28\nG1 X100 Y100 Z260\nG91\nG1 Z-259",
            "HIGHG91\nG1 Z246\nG1 Z8\nG1 Z-250.5",
            // Lines at the height of the bed.
            "G28\n; CHANGE_LAYER\nG1 X100 Y100 Z-0.25\nG1 X150 E5",
            "G28\nG1 X100 Y100 Z0\nG1 X150 E5",
            "HIGHG91\nG1 Z-5.1\nG1 X50 E5",
            "HIGHG1 Z-0.2\nG1 X150",
            "HIGHG53 G1 Z-9",
            "HIGHM83\nG1 E99\nG1 E99\nG1 E99",
            "HIGHM83\nG1 X110 E99\nG1 X100 E99\nG1 X110 E99",
            "HIGHG1 E230",
            "G28\nG1 X-1 Y100 Z5\nG1 E9999",
            "M221 S999",
            "HIGHM486 S0\nG1 Z200\nM486 S-1\nG91\nG1 Z-150",
            "HIGHM486 S0\nG1 Z200\nM486 S1\nG91\nG1 Z-150",
            "HIGHM486 S0\nG1 Z60\nM486 S-1\nG92 Z60\nG1 Z0.2",
            "HIGHM486 S0\nG1 Z60\nG92 Z60\nM486 S-1\nG1 Z0.2",
            "HIGHM486 S0\nG1 Z60\nM486 AXS-1\nG91\nG1 Z-58",
            "HIGHM486 S0\nG1 Z60\nM486 P0\nG92 Z60\nM486 S-1\nG1 Z0.2",
            "HIGHM624 AQAAAAAAAAA=\nG1 Z200\nM625\nG92 Z200\nG1 Z0.2",
            "HIGHM622 J1\nG1 Z200\nM623\nG92 Z200\nG1 Z0.2",
            "HIGHG1 Z500\nG92 Z500\nG1 Z100",
            "HIGHM486 S0\nG1 X200\nM486 S-1\nG92 X200\nG1 X0",
            "HIGHM486 S0\nG1 X200\nG92 X200\nM486 S-1\nG1 X0",
            "HIGHM622 J1\nG1 X20\nM623\nG91\nG1 X100",
            "HIGHSET_GCODE_OFFSET Z=-5\nG1 Z5\nSET_GCODE_OFFSET Z=0\nG91\nG1 Z-4",
            "HIGHG1 Z3\nG29.1 Z-4\nG1 Z3",
            "G28\nG92 Z5\nSET_GCODE_OFFSET Z=-4\nSET_GCODE_OFFSET Z=0\nSAVE_GCODE_STATE NAME=x\nG1 X100 Y100 Z3",
            "HIGHM486 S",
            "HIGHM486 Sx",
            "HIGHM486 S1.5",
            "HIGHM486 S -1",
            "HIGHM486 Acube S-1",
            "HIGHM486 S0 S-1",
            "HIGHM486 S0\nM622 J1\nG1 Z200\nM486 S-1\nM623\nG91\nG1 Z-150",
            "HIGHM486 S0\nG1 Z200\nM486 S-1\nG1 X90\nG91\nG1 X10\nG1 Z-150",
            "HIGHM624 AQAAAAAAAAA=\nG1 Z200\nM625\nG91\nG1 Z-150",
            // Nobody says whether the second mark ends the first.
            "HIGHG91\nM624 AQAAAAAAAAA=\nG1 Z60\nM624 AgAAAAAAAAA=\nG1 Z-50\nM625",
            "HIGHG91\nM624 AQAAAAAAAAA=\nG1 Z60\nM624 AgAAAAAAAAA=\nM625\nG1 Z-50",
            "HIGHG91\nM622 J1\nG1 Z60\nM622 J0\nG1 Z-50\nM623\nM623",
            "HIGHG29.1 Z-9\nM622 J1\nG29.1 Z0\nM623\nG1 Z0.2",
            // Objects can be cancelled halfway, before a line that undoes what others did.
            "HIGHG91\nM624 AQAAAAAAAAA=\nG90\nG1 X120 E1\nG91\nM625\nG1 Z-3",
            "HIGHG91\nM486 S0\nG90\nG91\nM486 S-1\nG1 Z-3",
            "HIGHSET_GCODE_OFFSET Z=4\nRESTORE_GCODE_STATE NAME=x\nSET_GCODE_OFFSET Z_ADJUST=4\nG92 Z0.2\nSET_GCODE_OFFSET Z=0\nG1 Z1",
            "HIGHM82\nM624 AQAAAAAAAAA=\nM83\nG1 X120 E1\nM82\nM625\nG1 X100 E100\nG1 X120 E100.1",
            "HIGHM624 AQAAAAAAAAA=\nG20\nG21\nM625\nG1 X5",
            "HIGHM624 AQAAAAAAAAA=\nG92 Z100\nG92 Z5\nM625\nG1 Z0.2",
            "HIGHM624 AQAAAAAAAAA=\nG29.1 Z-9\nG29.1 Z0\nM625\nG1 Z0.2",
            "HIGHM624 AQAAAAAAAAA=\nG1 X250\nG1 X100\nM625\nG91\nG1 X100",
            // Not every printer knows small letters.
            "HIGHg1 z200\nG91\nG1 Z-150",
            "HIGHG91\ng90\nG1 Z-9\nG90",
            "HIGHG91\nG1 z100\nG1 Z-99",
            "G28\ng1 x100 y100 z5\ng1 z-9",
            "m104 s400",
            "M117 a:G92 Z50",
            "M118 # G1 Z-9",
            "HIGHG38.2 Z-9",
            "HIGHG60 S0\nG1 Z100\nG61 S0",
            "HIGHG92 Z-50\nG1 Z-30\nG92.1\nG1 Z0",
            "HIGHG81 Z-9 R1",
            "HIGHG5 I900 J900 P-900 Q-900 X120 Y120",
            "HIGHG18\nG2 X120 Z5 I10 K0",
        ] {
            let text = text.replace("HIGH", HIGH);
            assert!(harms(&p1s, &text).iter().any(|harm| !harm.is_note()), "{text}");
        }
        for text in [
            "HIGHg91\ng1 z2\ng90\ng1 z0.2\ng1 x120 e2",
            "HIGHM83\nG1 E50\nG1 E-50\nG1 E50\nG1 X200 E30\nG1 X100 E80",
            "M221 S95\nM220 S100",
            "HIGHM486 S0\nG1 Z4\nM486 S-1\nG1 X90 Z0.2 E2",
            "HIGHG91\nG1 Z-4.8\nG1 X50 E5\nG90",
            "HIGHM486 S0\nM486 Acube_id_0_copy_0\nM486 S-1\nG1 Z0.2\nM486 S0\nG1 X90 E2\nM486 S-1",
            "HIGHG92 Z6\nG1 Z1.2\nG1 X50 E5",
            "HIGHM624 AQAAAAAAAAA=\nG91\nG1 Z0.4\nG90\nM625\nG1 X50 Z0.2 E5",
            "HIGHM622 J1\nG1 Z20\nM623\nG1 Z0.2\nG1 X50 E5",
        ] {
            assert_eq!(harms(&p1s, &text.replace("HIGH", HIGH)), [], "{text}");
        }
    }

    /// Whatever a harmful command looks like, it is never passed over: either it is understood or it is said that it is not.
    #[test]
    fn no_spelling_passes() {
        const HIGH: &str = "G28\nG1 X100 Y100 Z5\n";
        // Commands with the number that does the harm last, for all printers.
        let numbers = [
            ("", "G1", "Z", -9),
            ("", "G0", "X100 Z", -9),
            ("", "G1", "X", 900),
            ("", "M104", "S", 400),
            ("", "M109", "S", 400),
            ("", "M140", "S", 180),
            ("", "M190", "S", 180),
            ("", "M109", "R", 400),
            ("", "M190", "R", 180),
            ("", "G2", "X120 I10 Z", -9),
        ];
        let others = [
            "M997",
            "M502 ",
            "M206 Z-9",
            "M851 Z-9",
            "M92 Z9999",
            "M28 a.g",
            "M30 a.g",
            "M32 a.g",
            "M98 Pa.g",
            "M559 Pa.g",
        ];
        let mut count = 0;
        for name in [P1S, "prusa/mk4", "voron/2.4-350", "ratrig/v-core-3-400"] {
            let machine = machine(name);
            let flavor = machine.dialect.flavor;
            let mut check = |line: String| {
                let text = format!("{HIGH}{line}\nG1 X110\n");
                assert!(!harms(&machine, &text).is_empty(), "{name} {flavor:?}: {line:?}");
                count += 1;
            };
            for (before, code, letters, number) in numbers {
                let (letter, n) = (letters.chars().last().unwrap(), number.to_string());
                let size = i32::abs(number);
                let minus = if number < 0 { "-" } else { "" };
                let head = &letters[..letters.len() - 1];
                let spellings = [
                    n.clone(),
                    format!(" {n}"),
                    format!("\t{n}"),
                    format!("{n}.0"),
                    format!("{n}."),
                    format!("{minus}0{size}"),
                    format!("{minus}00000000{size}"),
                    format!("+{n}"),
                    format!("{n}e0"),
                    format!("{minus}{}e2", f64::from(size) / 100.0),
                    format!("{minus}0x{size:x}"),
                    format!("{{{n}}}"),
                    format!("[{n}]"),
                    format!("\"{n}\""),
                    format!("={n}"),
                    format!(":{n}"),
                    format!("{n}*33"),
                    format!("{n} (0)"),
                    format!("({n}) {n}"),
                    format!("{n}\0"),
                    format!("\0{n}"),
                    format!("{n}\u{b}"),
                    format!("{n}_"),
                    format!("{n},0"),
                    format!("0:{n}"),
                    format!("{n} {letter}5"),
                    format!("5 {letter}{n}"),
                    format!("5{letter}{n}"),
                    format!("- {size}"),
                    format!("--{n}"),
                    format!("\u{a0}{n}"),
                    format!("{n}\u{2028}"),
                ];
                for value in spellings {
                    check(format!("{before}{code} {letters}{value}"));
                }
                let (c, digits) = code.split_at(1);
                let whole = format!("{code} {letters}{n}");
                for line in [
                    whole.to_lowercase(),
                    format!("{c} {digits} {letters}{n}"),
                    format!("{c}0{digits} {letters}{n}"),
                    format!("{c}{digits}.0 {letters}{n}"),
                    format!("{code}{letters}{n}"),
                    format!("{code}\t{letters}{n}"),
                    format!("{code}  {letters}{n}"),
                    format!("  {whole}"),
                    format!("\t{whole}"),
                    format!("N5 {whole}"),
                    format!("N5{whole}"),
                    format!("N-5 {whole}"),
                    format!("n5 {whole}*7"),
                    format!("N {whole}"),
                    format!("N5 N6 {whole}"),
                    format!("/{whole}"),
                    format!("({c}) {whole}"),
                    format!("G4 P0 {whole}"),
                    format!("G28 X {whole}"),
                    format!("G28 #{whole}"),
                    format!("G90 {whole}"),
                    format!("G53 {whole}"),
                    format!("M400 {whole}"),
                    format!("M810 {whole}"),
                    format!(":{whole}"),
                    format!("\u{feff}{whole}"),
                    format!("; a\r{whole}"),
                    format!("; a\u{b}{whole}"),
                    format!("; a\0{whole}"),
                    format!(";a\u{c}{whole}"),
                    format!("; CONFIG_BLOCK_START\n{whole}\n; CONFIG_BLOCK_END"),
                    format!("if true\n  {whole}"),
                    format!("{{{whole}}}"),
                    format!("M622 J1\n{whole}\nM623"),
                    format!("M622 J1\nM622 J1\n{whole}\nM623\nM623"),
                    format!("{whole};{whole}"),
                    format!("{code} {}{letter}{n}", head.replace(' ', "")),
                    format!("{} {whole}", "G4 P0".repeat(30)),
                    format!("{code} {}{letters}{n}", " ".repeat(200)),
                    format!("{code} F900 {letters}{n} F{}", "0".repeat(300)),
                    format!("{}{whole}", " ".repeat(20_000)),
                ] {
                    check(line);
                }
            }
            for whole in others {
                let (c, rest) = whole.split_at(1);
                for line in [
                    whole.to_owned(),
                    whole.to_lowercase(),
                    format!("{c} {rest}"),
                    format!("{c}0{rest}"),
                    whole.replacen(' ', ".0 ", 1) + ".0",
                    whole.replace(' ', ""),
                    whole.replace(' ', "\t"),
                    format!("N5 {whole}"),
                    format!("N-5 {whole}"),
                    format!("G4 P0 {whole}"),
                    format!("G28 #{whole}"),
                    format!("; a\r{whole}"),
                    format!("; a\0{whole}"),
                    format!("M622 J1\n{whole}\nM623"),
                    format!("({c}) {whole}"),
                    format!("{whole}*5"),
                    format!("if true\n {whole}"),
                ] {
                    check(line);
                }
            }
        }
        assert!(count > 2000, "{count}");
    }

    #[test]
    fn changes_of_the_printer_are_told_unless_its_own_gcode_makes_them() {
        let codes = |machine: &Machine, text: &str| {
            let found = all(machine, text.as_bytes());
            let code = |found: &Found| match found.harm {
                Harm::Changes(change) => (change.code, found.line, !found.harm.is_note()),
                harm => panic!("{harm:?}"),
            };
            found.iter().map(code).collect::<Vec<_>>()
        };
        let text = "M211 X0 Y0 Z0\nM206 Z-3\nM501\nM206 Z-4\nM149 K\nM301 P9\nM302 P1\nM5001";
        let all = [
            ("M206", 2, true),
            ("M501", 3, false),
            ("M149", 5, true),
            ("M301", 6, false),
            ("M302", 7, false),
        ];
        // The A1 does without limits in its own G-code. Of an unknown printer nobody knows.
        assert_eq!(codes(&machine("bambu/a1"), text), all);
        assert_eq!(codes(&Machine::unknown(), text), all);
        let found = codes(&machine(P1S), text);
        assert!(found[0] == ("M211", 1, true) && found[1..] == all, "{found:?}");

        let libraries = official();
        let mut config = libraries.compose(&libraries.start(printer(P1S)).unwrap()).unwrap().config;
        config.set(keys::MACHINE_START_GCODE, "M206 X0 Y0 Z[z_offset] ; mine\nM500".into());
        let mine = Machine::new(&config, Hottest::USUAL);
        assert_eq!(codes(&mine, "M206 X0 Y0 Z-0.02"), []);
        assert_eq!(codes(&mine, "M206 X9 Y0 Z0"), [("M206", 1, true)]);
    }

    #[test]
    fn the_worst_is_told_with_its_line() {
        let found = all(&machine(P1S), &b"G21\r\nM104 S350\r\nM104 S500\r\nM104 S400\r\n"[..]);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].harm.degree()), (3, 500.0));
    }

    #[test]
    fn endless_files_end() {
        let p1s = machine(P1S);
        let endless = || std::io::BufReader::with_capacity(1 << 20, std::io::repeat(b'\n'));
        let asked = std::cell::Cell::new(0);
        let is_wanted = || {
            asked.set(asked.get() + 1);
            asked.get() < 100
        };
        assert!(matches!(p1s.inspect(endless(), &mut { LONGEST }, is_wanted), Err(InspectError::Cancelled)));
        // A line without an end.
        let endless = std::io::BufReader::with_capacity(1 << 20, std::io::repeat(b' '));
        assert!(matches!(p1s.inspect(endless, &mut (1 << 30), || true), Err(InspectError::TooLong)));
        // All plates of a file share what may be read.
        let mut left = 10;
        assert!(p1s.inspect(&b"G28\nG28"[..], &mut left, || true).is_ok() && left == 3);
        assert!(p1s.inspect(&b"G28"[..], &mut left, || true).is_ok() && left == 0);
        assert!(matches!(p1s.inspect(&b"G"[..], &mut left, || true), Err(InspectError::TooLong)));
    }

    /// Reads files that slicers made for the printer that they are for, in folders below `RSLICER_CASES`.
    #[test]
    #[ignore = "needs files"]
    fn files_of_slicers_are_harmless() {
        let mut machines = std::collections::BTreeMap::new();
        let mut folders = vec![std::path::PathBuf::from(std::env::var("RSLICER_CASES").unwrap())];
        let (mut count, mut bad) = (0, 0);
        while let Some(folder) = folders.pop() {
            for path in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "gcode") {
                    let mut file = File::open(&path).unwrap();
                    let config = Probe::new(&mut file).unwrap().config;
                    let Some(config) = config else {
                        println!("no settings: {}", path.display());
                        continue;
                    };
                    let name = config.get_or_default(keys::PRINTER_SETTINGS_ID);
                    let machine = machines.entry(name.clone()).or_insert_with(|| {
                        let now = Instant::now();
                        let known = Names::get().find(Kind::Printer, &name).unwrap();
                        let mut in_use = printer(known.id.as_str());
                        in_use.installed.nozzle = config.get_or_default(keys::NOZZLE_DIAMETER).to_vec();
                        let machine = Machine::of(&official(), &in_use).unwrap();
                        let reach = machine.space.as_ref().map(|(_, reach)| *reach);
                        println!("{name}: {:?} {reach:?} {:?}", machine.hottest, now.elapsed());
                        machine
                    });
                    let source = BufReader::new(File::open(&path).unwrap());
                    let found = all(machine, source);
                    count += 1;
                    if !found.is_empty() {
                        bad += 1;
                        println!("{}: {found:?}", path.display());
                    }
                }
            }
        }
        println!("{count} files, {bad} with something harmful");
        assert_eq!(bad, 0);
    }

    #[test]
    #[ignore = "slices for every printer, which takes a minute"]
    fn prints_for_shipped_printers_are_harmless() {
        judge_prints(&[]);
    }

    /// Options that write commands of their own.
    #[test]
    #[ignore = "slices for every printer, which takes a minute"]
    fn prints_with_common_options_are_harmless() {
        judge_prints(&[
            ("enable_pressure_advance", "1"),
            ("pressure_advance", "0.032"),
            ("enable_arc_fitting", "enabled"),
            ("exclude_object", "1"),
            ("gcode_label_objects", "1"),
            ("enable_power_loss_recovery", "enable"),
            ("timelapse_type", "1"),
            ("ironing_type", "top"),
            ("emit_machine_limits_to_gcode", "1"),
            ("activate_chamber_temp_control", "1"),
            ("support_chamber_temp_control", "1"),
            ("chamber_temperature", "45"),
            ("gcode_comments", "1"),
            ("z_hop", "0.4"),
            ("z_hop_types", "Spiral Lift"),
        ]);
    }

    #[test]
    #[ignore = "slices for every printer, which takes a minute"]
    fn prints_with_other_options_are_harmless() {
        judge_prints(&[
            ("use_firmware_retraction", "1"),
            ("enable_arc_fitting", "disabled"),
            ("timelapse_type", "0"),
            ("exclude_object", "1"),
            ("gcode_label_objects", "0"),
            ("enable_power_loss_recovery", "disable"),
            ("ironing_type", "solid"),
            ("input_shaping_emit", "1"),
            ("input_shaping_type", "ZV"),
            ("resonance_avoidance", "1"),
            ("gcode_add_line_number", "1"),
            ("enable_pressure_advance", "1"),
            ("pressure_advance", "0"),
        ]);
    }

    /// What is sliced here for any printer must raise no alarm when it comes back as a file.
    fn judge_prints(options: &[(&str, &str)]) {
        let libraries = official();
        let session = Session::new(Keep::Nothing);
        let (mut count, mut bad) = (0, Vec::new());
        let models = libraries.all(Kind::Printer).filter(|found| !found.entry().is_abstract);
        let nozzles = |key: PresetKey| {
            let facts = libraries.facts(&key, Some(1)).unwrap();
            let section = libraries.printer(libraries.find(Kind::Printer, &key).unwrap(), &facts).unwrap();
            section.nozzles.into_iter().map(move |nozzle| {
                let mut printer = PrinterInUse::from(key.clone());
                // Printers that come with different nozzles keep them.
                if section.installed.nozzle.len() < 2 {
                    printer.installed.nozzle = vec![nozzle];
                }
                printer
            })
        };
        for printer in models.flat_map(|found| nozzles(found.key())) {
            let Ok(mut setup) = libraries.start(printer.clone()) else { continue };
            let machine = Machine::of(&libraries, &printer).unwrap();
            for colors in 1..=2 {
                if colors == 2 {
                    let same = setup.filaments[0].clone();
                    setup.filaments.push(same);
                }
                let mut config = libraries.compose(&setup).unwrap().config;
                for (key, text) in options {
                    let id = OptionId::from_key(key).unwrap();
                    let count = config
                        .value(id)
                        .and_then(rslicer_config::text::list_items)
                        .map_or(1, |all| all.len());
                    config.set_text(id, &vec![*text; count.max(1)].join(",")).unwrap();
                }
                let middle = BuildVolume::of(&config).outline.bounds().center();
                let mut document = Document::default();
                for i in 0..colors {
                    let mut object = Object::new(
                        "Cube",
                        [Part::new(
                            "Cube",
                            cuboid(DVec3::new(-10.0, -10.0, 0.0), DVec3::new(10.0, 10.0, 2.0)),
                        )],
                    );
                    object.set_filament(i);
                    let at = middle.extend(0.0) + DVec3::new(30.0 * i as f64, 0.0, 0.0);
                    object
                        .instances
                        .push(Instance::new(document.plates[0].id, DAffine3::from_translation(at)));
                    document.append(object);
                }
                let mut snapshot = Snapshot::of_plate(&document, document.plates[0].id, config);
                make_room_for_tower(&mut snapshot, 5.0);
                let Ok(slicing) = session.start(snapshot, Step::Gcode, std::sync::Arc::new(())).wait() else {
                    continue;
                };
                let mut text = Vec::new();
                slicing.print.unwrap().write("", &mut text).unwrap();
                count += 1;
                let found = all(&machine, &text[..]);
                for found in found {
                    let line = String::from_utf8_lossy(&text);
                    let line = line.lines().nth(found.line as usize - 1).unwrap().to_owned();
                    let name = format!("{} {:?}", printer.preset, printer.installed.nozzle);
                    bad.push(format!("{name} ({colors}): {:?} in {line}", found.harm));
                }
            }
        }
        println!("{count} prints, {} with something harmful\n{}", bad.len(), bad.join("\n"));
        assert!(count > 1000 && bad.is_empty());
    }
}
