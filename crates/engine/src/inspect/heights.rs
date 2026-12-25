//! Checks the check of heights with random files, against simple printers that leave out what they may.

use super::tests::{P1S, harms, machine};
use super::{BELOW, Harm};

/// The kinds of printers, by what they can leave out and shift.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Bambu,
    Marlin,
    Klipper,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Z(f64),
    Along,
    Relative(bool),
    Count(f64),
    Home,
    Offset(f64),
    Adjust(f64),
    Save(usize),
    Restore(usize, bool),
    Begin,
    End,
    BeginObject,
    EndObject,
}

impl Act {
    fn random(kind: Kind, mut random: impl FnMut(usize) -> usize, is_relative: bool) -> Self {
        const HEIGHTS: [f64; 9] = [0.2, 1.0, 3.0, 5.0, 20.0, 60.0, 150.0, 290.0, 500.0];
        const WAYS: [f64; 9] = [-150.0, -55.0, -15.0, -4.0, -0.4, 0.4, 4.0, 55.0, 300.0];
        let height = HEIGHTS[random(9)];
        let shift = [-4.0, -0.1, 0.0, 0.1, 4.0][random(5)];
        match (random(16), kind) {
            (0..5, _) if is_relative => Self::Z(WAYS[random(9)]),
            (0..5, _) => Self::Z(height),
            (5, _) => Self::Along,
            (6, _) => Self::Relative(true),
            (7, _) => Self::Relative(false),
            (8 | 9, _) => Self::Count(height),
            (10, _) if random(3) == 0 => Self::Home,
            (10 | 11, Kind::Klipper) => Self::Save(random(2)),
            (12 | 13, Kind::Klipper) => Self::Restore(random(2), random(2) == 0),
            (14, Kind::Klipper) => Self::Adjust(shift),
            (15, Kind::Klipper) => Self::Offset(shift),
            (10, Kind::Bambu) => Self::Offset(shift),
            (11, Kind::Bambu) => Self::Begin,
            (12, Kind::Bambu) => Self::End,
            (11 | 13, _) => Self::BeginObject,
            _ => Self::EndObject,
        }
    }

    fn text(self, kind: Kind) -> String {
        match self {
            Self::Z(z) => format!("G1 Z{z}"),
            Self::Along => "G1 X90\nG1 X100".into(),
            Self::Relative(is) => if is { "G91" } else { "G90" }.into(),
            Self::Count(z) => format!("G92 Z{z}"),
            Self::Home => "G28 Z".into(),
            Self::Offset(z) if kind == Kind::Bambu => format!("G29.1 Z{z}"),
            Self::Offset(z) => format!("SET_GCODE_OFFSET Z={z}"),
            Self::Adjust(z) => format!("SET_GCODE_OFFSET Z_ADJUST={z}"),
            Self::Save(name) => format!("SAVE_GCODE_STATE NAME=s{name}"),
            Self::Restore(name, is_move) => {
                format!("RESTORE_GCODE_STATE NAME=s{name} MOVE={}", u8::from(is_move))
            }
            Self::Begin => "M622 J1".into(),
            Self::End => "M623".into(),
            Self::BeginObject if kind == Kind::Bambu => "M624 AQAAAAAAAAA=".into(),
            Self::EndObject if kind == Kind::Bambu => "M625".into(),
            Self::BeginObject => "M486 S0".into(),
            Self::EndObject => "M486 S-1".into(),
        }
    }
}

/// A printer that knows only its height. All of its own, and what `SAVE_GCODE_STATE` keeps.
#[derive(Clone, Copy, Default)]
struct Simple {
    z: f64,
    origin: f64,
    offset: f64,
    is_relative: bool,
}

/// The lowest height at which a printer arrives that goes down to it. What begins at a line is left out if `is_left_out` says
/// so, up to the end, or from a line in the middle on, or only its moves.
fn lowest(kind: Kind, acts: &[Act], top: f64, mut choose: impl FnMut(usize) -> usize) -> f64 {
    let mut now = Simple { z: 5.0, ..Simple::default() };
    let mut saved = [None; 2];
    let mut lowest = now.z;
    // What was begun, whether it is an object, and how many lines of it are done.
    let mut open: Vec<(bool, usize)> = Vec::new();
    const ALL: usize = usize::MAX;
    let is_only_moves = kind == Kind::Marlin || choose(2) == 0;
    // Whether a mark within one of the same kind adds to that, or ends it.
    let is_nesting = kind == Kind::Bambu && choose(2) == 0;
    for act in acts {
        let is_left_out = |is_object| open.contains(&(is_object, 0));
        let is_move = matches!(act, Act::Z(_));
        let is_left_out = is_left_out(false) || is_left_out(true) && (is_move || !is_only_moves);
        for (_, left) in &mut open {
            if *left != ALL {
                *left = left.saturating_sub(1);
            }
        }
        let is_ending = |is_object| open.last().is_some_and(|last| last.0 == is_object);
        match act {
            Act::Begin | Act::BeginObject => {
                let is_object = matches!(act, Act::BeginObject);
                if !is_nesting && is_ending(is_object) {
                    open.pop();
                }
                open.push((is_object, [0, ALL, if is_object { choose(5) } else { 0 }][choose(3)]));
            }
            Act::End if is_ending(false) => _ = open.pop(),
            Act::EndObject if is_ending(true) => _ = open.pop(),
            _ => {}
        }
        if is_left_out {
            continue;
        }
        let from = now.z;
        let mut offset = now.offset;
        match *act {
            Act::Z(z) => now.z = (z + if now.is_relative { now.z } else { now.origin }).min(top),
            Act::Relative(is) => now.is_relative = is,
            Act::Count(z) => now.origin = now.z - z,
            Act::Home => (now.z, now.origin) = (0.0, now.offset),
            Act::Offset(z) => offset = z,
            Act::Adjust(z) => offset += z,
            Act::Save(name) => saved[name] = Some(now),
            Act::Restore(name, is_move) => {
                if let Some(saved) = saved[name] {
                    now = Simple { z: if is_move { saved.z } else { now.z }, ..saved };
                    offset = now.offset;
                }
            }
            _ => {}
        }
        now.origin += offset - now.offset;
        now.offset = offset;
        if now.z < from && !matches!(act, Act::Home) {
            lowest = lowest.min(now.z);
        }
    }
    lowest
}

/// Whatever is left out, no printer ever goes lower than the check says.
#[test]
fn no_height_is_hidden() {
    let mut seed = 1_u64;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % below
    };
    for (kind, name) in [
        (Kind::Bambu, P1S),
        (Kind::Marlin, "Prusa MK4S 0.4 nozzle"),
        (Kind::Klipper, "Voron 2.4 350 0.4 nozzle"),
    ] {
        let machine = machine(name);
        let (space, reach) = machine.space.as_ref().unwrap();
        let top = space.volume.height;
        let (mut crashes, mut fine, mut quiet) = (0, 0, 0);
        for _ in 0..40_000 {
            let mut is_relative = false;
            let count = 3 + random(12);
            let acts: Vec<Act> = (0..count)
                .map(|_| {
                    let act = Act::random(kind, &mut random, is_relative);
                    if let Act::Relative(is) = act {
                        is_relative = is;
                    }
                    act
                })
                .collect();
            let worst = (0..12).map(|_| lowest(kind, &acts, top, &mut random)).fold(5.0, f64::min);
            let has_home = acts.iter().any(|act| matches!(act, Act::Home));
            let limit = if has_home { reach.over.min(reach.sunk) } else { reach.over } - BELOW;
            let text: Vec<_> = acts.iter().map(|act| act.text(kind)).collect();
            let text = format!("G28\nG1 X100 Y100 Z5\n{}", text.join("\n"));
            let is_quiet = harms(&machine, &text).iter().all(Harm::is_note);
            if worst < limit - 0.01 {
                crashes += 1;
                assert!(!is_quiet, "{kind:?} goes to {worst}, below {limit}:\n{text}");
            } else if worst > 0.0 {
                fine += 1;
                quiet += usize::from(is_quiet);
            }
        }
        println!("{kind:?}: {crashes} crashes, {quiet} of {fine} others quiet, sunk {}", reach.sunk);
        assert!(crashes > 5_000 && quiet > 1_000, "{kind:?}: {crashes}, {quiet} of {fine}");
    }
}
