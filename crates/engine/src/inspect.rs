//! Looks at G-code that was not made here for what would harm a printer.
//!
//! Nothing is known about such a file but what the printer would do with it. So nothing it says about itself excuses anything:
//! the space and the temperatures are those of the printer it is about to be sent to. Start and end G-code go beside the
//! bed on purpose. How far they may is known from the G-code of the printer's own preset.

use std::io::{self, BufRead};
use std::ops::ControlFlow;
use std::sync::Arc;

use rslicer_config::{Harm as OptionHarm, Kind, Lookup, OptionId, PrintConfig, Settings, Value, keys};
use rslicer_gcode::{Change, Cmd, Deed, Dialect, Feature, Heater, MoveKind, What, scan};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{Aabb, MM_PER_UNIT, Point};
use rslicer_model::BuildVolume;
use rslicer_presets::{Catalog, Choice, Library, PackError, Preset, trusted_config};

use crate::outside::{PRIMING, Space, beyond, points};

/// How much further than the printer's own G-code that of others may go beside the bed, in mm.
const AROUND: f64 = 5.0;
/// The same for heights above the space for printing.
const ABOVE: f64 = 10.0;
/// How far below the bed, or below where the printer's own G-code goes, is still within what people adjust. In mm.
const BELOW: f64 = 0.3;
/// Within the bed by more than this is on the bed, for G-code that works at its edge. In mm.
const EDGE: f64 = 2.0;
/// For a slip of the hand and filaments that others made, in °C.
const HOTTER: f64 = 10.0;
/// Numbers of tools that commands can have.
const TOOLS: usize = 255;
/// More text than this is not looked at. It takes days to print, and at most a minute to read.
const LONGEST: u64 = 4 << 30;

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
}

/// A printer, as far as a file can harm it.
pub struct Machine {
    dialect: Dialect,
    /// `None` if it is not known what the printer is.
    space: Option<(Space, Reach)>,
    hottest: Hottest,
    /// What the printer's own G-code changes in the printer, each with the whole command.
    own_changes: Vec<(Change, String)>,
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
    /// Says two things at once.
    Twice(char),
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
            Self::Twice(_) => 7,
            Self::Changes(_) => KINDS,
        }
    }

    /// How bad it is among its kind.
    pub fn degree(&self) -> f64 {
        match self {
            Self::Outside { beyond, .. } => *beyond,
            Self::Below { z } => -z,
            Self::Hot { celsius, .. } => *celsius,
            Self::Excluded { .. } | Self::Twice(_) | Self::Changes(_) => 0.0,
        }
    }
}

const KINDS: usize = 8;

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
    /// The printer of a preset. Nothing counts that came with a file. Which temperatures it stands is not written anywhere, so
    /// it is what the filaments for it need: those that are shipped, and the user's own.
    pub fn of(
        library: &'static Library,
        printer: &Choice,
        own_filaments: &[Arc<Preset>],
    ) -> Result<Self, PackError> {
        let shipped = Catalog::new(library);
        let known = shipped.fit(printer);
        let mut hottest = Hottest { nozzle: 0.0, bed: 0.0, chamber: 0.0 };
        own_filaments.iter().for_each(|own| hottest.include(&own.config));
        for entry in known.filaments(None) {
            hottest.include(&entry.preset()?.config);
        }
        if hottest.nozzle == 0.0 {
            hottest = Hottest::USUAL;
        }
        Ok(Self::new(&*trusted_config(printer), hottest))
    }

    /// `printer` is a preset that did not come with the file.
    pub fn new(printer: &impl Lookup, hottest: Hottest) -> Self {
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
        Self { dialect, space, hottest, own_changes }
    }

    /// Of which only is known what is true for all.
    pub fn unknown() -> Self {
        Self {
            dialect: Dialect { filaments: 0, ..Dialect::default() },
            space: None,
            hottest: Hottest::USUAL,
            own_changes: Vec::new(),
        }
    }

    pub fn is_known(&self) -> bool {
        self.space.is_some()
    }

    /// Reads a whole file, of which next to nothing is kept. The worst comes first, changes of the printer last. `is_wanted` is asked every now and then
    /// whether to go on.
    pub fn inspect(
        &self,
        source: impl BufRead,
        is_wanted: impl Fn() -> bool,
    ) -> Result<Vec<Found>, InspectError> {
        let mut found = [None::<Found>; KINDS];
        // The first of each. There are only so many commands.
        let mut changes: Vec<Found> = Vec::new();
        let mut end = None;
        let is_wanted = |bytes: u64| {
            if bytes > LONGEST {
                end = Some(InspectError::TooLong);
            } else if !is_wanted() {
                end = Some(InspectError::Cancelled);
            }
            end.is_none()
        };
        scan(source, self.dialect.clone(), is_wanted, |deed| {
            self.judge(&deed, |harm, at, z| {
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
            });
            ControlFlow::Continue(())
        })?;
        match end {
            Some(error) => Err(error),
            None => Ok(found.into_iter().flatten().chain(changes).collect()),
        }
    }

    /// Whether the printer's own G-code does this too. Without limits or not makes no difference where it stands, but for
    /// what is dangerous the numbers have to be the same.
    fn is_usual(&self, change: Change, code: &str) -> bool {
        // On printers of Bambu Lab this is always there.
        if change.code == "M211" && self.space.is_none() {
            return true;
        }
        self.own_changes.iter().any(|(own, text)| {
            *own == change && (!change.effect.is_dangerous() || change.code == "M211" || is_like(text, code))
        })
    }

    fn judge(&self, deed: &Deed, mut tell: impl FnMut(Harm, DVec2, f64)) {
        let state = deed.state;
        let from = f64::from(state.z) * MM_PER_UNIT + deed.shift;
        let cmd = match deed.what {
            What::Cmd(cmd) => cmd,
            What::Twice(letter) => return tell(Harm::Twice(letter), state.pos.to_mm(), from),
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
                if celsius > most {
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
                let lowest =
                    if is_beside(end) && is_beside(state.pos.to_mm()) { reach.beside } else { reach.over };
                // Some homes are high above the bed, so distances from there say little.
                let lowest = if deed.is_relative { lowest.min(reach.sunk) } else { lowest };
                if z < lowest - BELOW && (dz < 0 || deed.shift < 0.0) {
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
                if by > 0.0 {
                    tell(Harm::Outside { feature: None, beyond: by }, at, z);
                }
            }
            _ => {}
        }
    }
}

/// Whether a command is one of a template. Where that works out a value, any will do.
fn is_like(template: &str, code: &str) -> bool {
    let (mut wanted, mut words) = (template.split_ascii_whitespace(), code.split_ascii_whitespace());
    loop {
        match (wanted.next(), words.next()) {
            (None, None) => return true,
            (Some(wanted), Some(word)) => {
                let is_open = wanted.ends_with(|c: char| c == '=' || c.is_ascii_alphabetic());
                let start = word.get(..wanted.len());
                let is_same = start.is_some_and(|start| start.eq_ignore_ascii_case(wanted));
                if !is_same || (word.len() > wanted.len() && !is_open) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn is_near_edge(bounds: Aabb<DVec2>, p: DVec2) -> bool {
    (p - bounds.min).min(bounds.max - p).min_element() < EDGE
}

impl Reach {
    /// Also tells what the G-code changes in the printer.
    fn new(printer: &impl Lookup, dialect: &Dialect, volume: &BuildVolume) -> (Self, Vec<(Change, String)>) {
        let bounds = volume.outline.bounds();
        // At home, each nozzle is as far from the corner as from the first one.
        let homes = dialect.offsets.iter().fold(bounds, |all, offset| all.including(*offset));
        let mut reach = Self { around: homes, over: 0.0, beside: 0.0, sunk: 0.0, highest: volume.height };
        let mut beside = 0.0_f64;
        let mut changes = Vec::new();
        let texts = OptionId::all().filter(|id| {
            id.harm() == Some(OptionHarm::Gcode)
                && matches!(id.def().kind, Kind::String)
                && id.key().ends_with("_gcode")
        });
        for text in texts.filter_map(|id| printer.value(id)) {
            let Value::Str(text) = text else { continue };
            beside = beside.max(worked_out(text));
            let text = plain(text);
            // What is adjusted there is part of the G-code to come.
            let see = |deed: Deed| {
                if let What::Changes(change) = deed.what {
                    changes.push((change, deed.code.to_owned()));
                }
                let What::Cmd(Cmd::Move { to, dz, .. }) = deed.what else { return ControlFlow::Continue(()) };
                let z = f64::from(deed.state.z + dz) * MM_PER_UNIT;
                if deed.is_relative {
                    reach.sunk = reach.sunk.min(z);
                    return ControlFlow::Continue(());
                }
                let span = deed.state.span(to, dz);
                reach.around = points(&span).skip(1).fold(reach.around, |all, p| all.including(p.to_mm()));
                let is_beside = |p: Point| {
                    let p = p.to_mm();
                    beyond(&volume.outline, p) > 0.0 || is_near_edge(bounds, p)
                };
                let lowest =
                    if is_beside(to) && is_beside(span.from) { &mut reach.beside } else { &mut reach.over };
                *lowest = lowest.min(z);
                reach.highest = reach.highest.max(z);
                ControlFlow::Continue(())
            };
            // Reading from memory cannot fail.
            _ = scan(text.as_bytes(), dialect.clone(), |_| true, see);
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
mod tests {
    use std::fs::File;
    use std::io::BufReader;
    use std::time::Instant;

    use rslicer_config::Step;
    use rslicer_gcode::Probe;
    use rslicer_geometry::glam::{DAffine3, DVec3};
    use rslicer_model::{Document, Instance, Object, Part};

    use super::*;
    use crate::testing::cuboid;
    use crate::{Keep, Session, Snapshot, make_room_for_tower};

    fn machine(name: &str) -> Machine {
        let catalog = Catalog::new(Library::embedded());
        let printer = catalog.find(rslicer_presets::Kind::Printer, name).unwrap().preset().unwrap();
        Machine::of(Library::embedded(), &printer.into(), &[]).unwrap()
    }

    const P1S: &str = "Bambu Lab P1S 0.4 nozzle";

    fn harms(machine: &Machine, text: &str) -> Vec<Harm> {
        let mut found = machine.inspect(text.as_bytes(), || true).unwrap();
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
            ("G1 X10 X20", Harm::Twice('X')),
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

    #[test]
    fn changes_of_the_printer_are_told_unless_its_own_gcode_makes_them() {
        let codes = |machine: &Machine, text: &str| {
            let found = machine.inspect(text.as_bytes(), || true).unwrap();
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
        assert_eq!(codes(&machine("Bambu Lab A1 0.4 nozzle"), text), all);
        assert_eq!(codes(&Machine::unknown(), text), all);
        let found = codes(&machine(P1S), text);
        assert!(found[0] == ("M211", 1, true) && found[1..] == all, "{found:?}");

        let mut config = trusted_config(&{
            let catalog = Catalog::new(Library::embedded());
            catalog.find(rslicer_presets::Kind::Printer, P1S).unwrap().preset().unwrap().into()
        })
        .into_owned();
        config.set(keys::MACHINE_START_GCODE, "M206 X0 Y0 Z[z_offset] ; mine\nM500".into());
        let mine = Machine::new(&config, Hottest::USUAL);
        assert_eq!(codes(&mine, "M206 X0 Y0 Z-0.02\nM500 R"), []);
        assert_eq!(codes(&mine, "M206 X9 Y0 Z0"), [("M206", 1, true)]);
        assert!(is_like("SET_KINEMATIC_POSITION Z=0", "set_kinematic_position z=0"));
        assert!(!is_like("SET_KINEMATIC_POSITION Z=0", "SET_KINEMATIC_POSITION Z=09"));
    }

    #[test]
    fn the_worst_is_told_with_its_line() {
        let found =
            machine(P1S).inspect(&b"G21\r\nM104 S350\r\nM104 S500\r\nM104 S400\r\n"[..], || true).unwrap();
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
        assert!(matches!(p1s.inspect(endless(), is_wanted), Err(InspectError::Cancelled)));
        // A line without an end.
        let endless = std::io::BufReader::with_capacity(1 << 20, std::io::repeat(b' '));
        assert!(matches!(p1s.inspect(endless, || true), Err(InspectError::TooLong)));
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
                        let machine = machine(&name);
                        let reach = machine.space.as_ref().map(|(_, reach)| *reach);
                        println!("{name}: {:?} {reach:?} {:?}", machine.hottest, now.elapsed());
                        machine
                    });
                    let source = BufReader::new(File::open(&path).unwrap());
                    let found = machine.inspect(source, || true).unwrap();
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

    /// What is sliced here for any printer must raise no alarm when it comes back as a file.
    #[test]
    #[ignore = "slices for every printer, which takes a minute"]
    fn prints_for_shipped_printers_are_harmless() {
        let catalog = Catalog::new(Library::embedded());
        let session = Session::new(Keep::Nothing);
        let (mut count, mut bad) = (0, Vec::new());
        for printer in Library::embedded().presets(rslicer_presets::Kind::Printer) {
            let printer = Preset::from_system(printer).unwrap();
            let Ok(mut selection) = catalog.start(printer) else { continue };
            let machine = Machine::of(Library::embedded(), &selection.printer, &[]).unwrap();
            for colors in 1..=2 {
                if colors == 2 {
                    let same = selection.filaments[0].clone();
                    selection.add_filament(same);
                }
                let config = selection.full_config();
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
                let Ok(slicing) = session.start(snapshot, Step::Gcode, Arc::new(())).wait() else { continue };
                let mut text = Vec::new();
                slicing.print.unwrap().write("", &mut text).unwrap();
                count += 1;
                let found = machine.inspect(&text[..], || true).unwrap();
                for found in found {
                    let line = String::from_utf8_lossy(&text);
                    let line = line.lines().nth(found.line as usize - 1).unwrap().to_owned();
                    let name = &selection.printer.preset.name;
                    bad.push(format!("{name} ({colors}): {:?} in {line}", found.harm));
                }
            }
        }
        println!("{count} prints, {} with something harmful\n{}", bad.len(), bad.join("\n"));
        assert!(count > 1000 && bad.is_empty());
    }
}
