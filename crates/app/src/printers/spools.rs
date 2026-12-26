//! Which spool of a printer prints which filament of a plate.

use rslicer_config::color::Lab;
use rslicer_device::{Activity, FilamentSlot, FilamentUnit, PrinterStatus, SlotId, SpoolChoice, UnitKind};

/// A filament that a print needs.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Need {
    /// Its number in the G-code, from 0.
    pub slot: usize,
    pub material: String,
    pub color: [u8; 3],
    pub grams: f32,
    /// The extruder it is printed with as the printer counts them, if it matters and is known.
    pub extruder: Option<usize>,
}

/// A spool in or on a printer.
#[derive(Clone, PartialEq, Debug)]
pub struct Spool {
    pub id: SlotId,
    /// As on the printer's screen: "A1", or "Spool holder".
    pub name: String,
    pub extruder: Option<u8>,
    pub filament: FilamentSlot,
}

/// How well a spool goes with a filament.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fit {
    Good,
    /// The printer does not know what is on the spool.
    Unknown,
    OtherMaterial,
    /// The other nozzle prints this filament.
    OtherNozzle,
    Empty,
}

pub fn unit_name(unit: &FilamentUnit) -> String {
    let kind = match unit.kind {
        UnitKind::ExternalSpool => return "Spool holder".into(),
        UnitKind::ToolHeads => return "Tool heads".into(),
        UnitKind::Ams => "AMS",
        UnitKind::AmsLite => "AMS lite",
        UnitKind::Ams2Pro => "AMS 2 Pro",
        UnitKind::AmsHt => "AMS HT",
        UnitKind::Cfs => "CFS",
        UnitKind::QidiBox => "Qidi Box",
        UnitKind::MaterialStation => "Material station",
        UnitKind::Mmu => "Changer",
    };
    format!("{kind} {}", letter(unit))
}

/// Bambu counts its heated single slot units from 128.
fn letter(unit: &FilamentUnit) -> char {
    char::from(b'A' + (unit.id & 0x7f).min(25))
}

pub fn spool_name(unit: &FilamentUnit, slot: &FilamentSlot) -> String {
    match unit.kind {
        UnitKind::ExternalSpool => "Spool holder".into(),
        UnitKind::ToolHeads => format!("Head {}", slot.index + 1),
        UnitKind::AmsHt => format!("HT {}", letter(unit)),
        _ => format!("{}{}", letter(unit), slot.index + 1),
    }
}

/// The slot that a message of a Bambu Lab printer calls empty or run out: "0700-2100-0002-0001" is about the second one of
/// the first AMS.
fn run_out(code: &str) -> Option<SlotId> {
    let unit = code.strip_prefix("07")?;
    let (unit, rest) = (unit.get(..2)?, unit.get(2..)?);
    let slot = rest.strip_prefix("-2")?;
    let (slot, rest) = (slot.get(..1)?, slot.get(1..)?);
    let is_empty = ["00-0002-0001", "00-0002-0002"].contains(&rest);
    let id = SlotId { unit: u8::from_str_radix(unit, 16).ok()?, slot: slot.parse().ok()? };
    (is_empty && id.slot < 4).then_some(id)
}

/// The slots that a printer says have run out.
pub fn empty_slots(status: &PrinterStatus) -> Vec<SlotId> {
    // Printers go on reporting a fault for a while after it was dealt with.
    let faults = status.faults.iter().filter(|_| status.activity != Activity::Printing);
    faults.filter_map(|fault| run_out(&fault.code)).collect()
}

/// Every spool of a printer, those of changers first. A slot whose filament has run out counts as empty, although the
/// changer still says what was in it.
pub fn spools(status: &PrinterStatus) -> Vec<Spool> {
    let empty = empty_slots(status);
    let of = |unit: &FilamentUnit| {
        let spool = |slot: &FilamentSlot| {
            let id = SlotId { unit: unit.id, slot: slot.index };
            let mut filament = slot.clone();
            filament.loaded &= !empty.contains(&id);
            Spool { id, name: spool_name(unit, slot), extruder: unit.extruder, filament }
        };
        unit.slots.iter().map(spool).collect::<Vec<_>>()
    };
    let mut spools: Vec<Spool> = status.filaments.iter().flat_map(of).collect();
    spools.sort_by_key(|spool| spool.id.is_external());
    spools
}

/// The slot whose filament is in the extruder, unless the printer is just changing it: then it can name any other one.
pub fn slot_in_use(status: &PrinterStatus) -> Option<SlotId> {
    let is_stuck = status.activity == Activity::Paused && !status.faults.is_empty();
    status.active_slot.filter(|_| !status.is_changing_filament && !is_stuck)
}

/// Whether filament from the spool holder is still in the extruder, which a print with these spools cannot begin with.
pub fn is_blocked_by_holder(status: &PrinterStatus, chosen: impl IntoIterator<Item = SlotId>) -> bool {
    slot_in_use(status).is_some_and(SlotId::is_external) && chosen.into_iter().any(|slot| !slot.is_external())
}

pub fn fit(need: &Need, spool: &Spool, extruders: usize) -> Fit {
    let filament = &spool.filament;
    // Holders do not notice whether there is a spool on them.
    if !filament.loaded && !spool.id.is_external() {
        Fit::Empty
    } else if extruders > 1
        && need.extruder.is_some_and(|needed| spool.extruder.is_some_and(|e| usize::from(e) != needed))
    {
        Fit::OtherNozzle
    } else if filament.material.trim().is_empty() || need.material.is_empty() {
        Fit::Unknown
    } else if filament.material.trim().eq_ignore_ascii_case(need.material.trim()) {
        Fit::Good
    } else {
        Fit::OtherMaterial
    }
}

/// Whether a spool looks clearly different from what is on the screen. Not if its color is unknown.
pub fn is_other_color(need: &Need, spool: &Spool) -> bool {
    /// By CIEDE2000: beyond shades of a color and what readers of tags get wrong.
    const CLEAR: f32 = 20.0;
    let wanted = Lab::new(need.color);
    // Without an alpha nobody has said which color it is.
    let mut colors = spool.filament.colors.iter().filter(|c| c[3] > 0).peekable();
    colors.peek().is_some() && colors.all(|[r, g, b, _]| wanted.distance(&Lab::new([*r, *g, *b])) > CLEAR)
}

/// Suggests a spool for each filament: of the same material, as close in color as possible, and not the same one twice
/// unless there are too few.
// Orca: DevMapping.cpp::ams_filament_mapping
pub fn assign(needs: &[Need], spools: &[Spool], extruders: usize) -> Vec<Option<SlotId>> {
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (n, need) in needs.iter().enumerate() {
        let wanted = Lab::new(need.color);
        for (s, spool) in spools.iter().enumerate() {
            // A holder is only suggested to printers without a changer: filaments cannot be changed there.
            let is_reachable = !spool.id.is_external() || spools.iter().all(|s| s.id.is_external());
            if is_reachable && fit(need, spool, extruders) == Fit::Good {
                let color = spool.filament.colors.first().map_or([128; 3], |[r, g, b, _]| [*r, *g, *b]);
                pairs.push((wanted.distance(&Lab::new(color)).into(), n, s));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut choice = vec![None; needs.len()];
    let mut taken = vec![false; spools.len()];
    for shares in [false, true] {
        for (_, n, s) in &pairs {
            if choice[*n].is_none() && (shares || !taken[*s]) {
                (choice[*n], taken[*s]) = (Some(spools[*s].id), true);
            }
        }
    }
    choice
}

/// What the printer is told.
pub fn choice(need: &Need, spool: &Spool) -> SpoolChoice {
    let [r, g, b] = need.color;
    SpoolChoice {
        tool: need.slot.min(255) as u8,
        slot: spool.id,
        material: need.material.clone(),
        color: [r, g, b, 255],
        slot_material: spool.filament.material.clone(),
        slot_color: spool.filament.colors.first().copied().unwrap_or([255; 4]),
        slot_preset_id: spool.filament.preset_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spool(slot: u8, material: &str, color: [u8; 3]) -> Spool {
        let [r, g, b] = color;
        let filament = FilamentSlot {
            index: slot,
            loaded: true,
            material: material.into(),
            colors: vec![[r, g, b, 255]],
            ..FilamentSlot::default()
        };
        Spool { id: SlotId { unit: 0, slot }, name: format!("A{}", slot + 1), extruder: None, filament }
    }

    fn need(slot: usize, material: &str, color: [u8; 3]) -> Need {
        Need { slot, material: material.into(), color, ..Need::default() }
    }

    #[test]
    fn messages_say_which_slot_is_empty() {
        let id = |unit, slot| Some(SlotId { unit, slot });
        assert_eq!(run_out("0700-2000-0002-0001"), id(0, 0));
        assert_eq!(run_out("0702-2300-0002-0002"), id(2, 3));
        for other in ["0700-2000-0002-0003", "0700-2900-0002-0001", "0300-0100-0001-0007", "07", "07é0-2", ""]
        {
            assert_eq!(run_out(other), None, "{other}");
        }
    }

    #[test]
    fn what_is_left_of_a_solved_fault_changes_nothing() {
        let fault = rslicer_device::Fault {
            code: "0700-2000-0002-0001".into(),
            message: None,
            severity: rslicer_device::Severity::Serious,
        };
        let slot = FilamentSlot { loaded: true, ..FilamentSlot::default() };
        let unit = FilamentUnit {
            id: 0,
            kind: UnitKind::Ams,
            extruder: None,
            humidity_percent: None,
            celsius: None,
            drying_left: None,
            slots: vec![slot],
        };
        let mut status = PrinterStatus {
            faults: vec![fault],
            filaments: vec![unit],
            active_slot: Some(SlotId::EXTERNAL),
            ..PrinterStatus::default()
        };
        let ams = SlotId { unit: 0, slot: 0 };
        for (activity, is_loaded, is_certain) in [
            (Activity::Idle, false, true),
            (Activity::Paused, false, false),
            (Activity::Printing, true, true),
        ] {
            status.activity = activity;
            assert_eq!(spools(&status)[0].filament.loaded, is_loaded, "{activity:?}");
            assert_eq!(slot_in_use(&status).is_some(), is_certain, "{activity:?}");
            assert_eq!(is_blocked_by_holder(&status, [ams]), is_certain, "{activity:?}");
        }
        assert!(!is_blocked_by_holder(&status, [SlotId::EXTERNAL]));
        status.is_changing_filament = true;
        assert_eq!(slot_in_use(&status), None);
        assert!(!is_blocked_by_holder(&status, [ams]));
    }

    #[test]
    fn filaments_get_the_closest_spool_of_their_material() {
        let (red, orange, white) = ([250, 20, 20], [240, 120, 30], [255; 3]);
        let spools =
            [spool(0, "PETG", red), spool(1, "PLA", orange), spool(2, "pla", red), spool(3, "PLA", white)];
        let slots = |needs: &[Need]| -> Vec<Option<u8>> {
            assign(needs, &spools, 1).into_iter().map(|id| id.map(|id| id.slot)).collect()
        };
        assert_eq!(slots(&[need(0, "PLA", red)]), [Some(2)], "not the PETG of the same color");
        assert_eq!(slots(&[need(0, "PLA", white), need(3, "PLA", [235, 112, 35])]), [Some(3), Some(1)]);
        // Two reds: the closer one gets the red spool, the other the next best.
        assert_eq!(slots(&[need(0, "PLA", [255, 60, 30]), need(1, "PLA", red)]), [Some(1), Some(2)]);
        assert_eq!(slots(&[need(0, "ASA", red)]), [None]);
        let four = [red; 4].map(|c| need(0, "PLA", c));
        assert!(slots(&four).iter().all(Option::is_some), "sharing is better than nothing");
    }

    #[test]
    fn only_clearly_different_colors_are_remarked_on() {
        let (cream, green, orange) = ([0xe8, 0xe4, 0xd8], [0x2b, 0x8c, 0x5a], [0xd9, 0x54, 0x2b]);
        let is_other = |wanted, there| is_other_color(&need(0, "PLA", wanted), &spool(0, "PLA", there));
        assert!(is_other(cream, green) && is_other(cream, [0; 3]) && is_other(green, orange));
        assert!(!is_other(cream, [255; 3]) && !is_other(orange, [0xe8, 0x4a, 0x27]));
        let mut two = spool(0, "PLA", green);
        two.filament.colors.push([255; 4]);
        assert!(!is_other_color(&need(0, "PLA", cream), &two), "one of its colors is right");
        two.filament.colors = vec![[0; 4]];
        assert!(!is_other_color(&need(0, "PLA", cream), &two), "unknown");
    }

    #[test]
    fn holders_are_for_printers_without_a_changer() {
        let holder = Spool { id: SlotId::EXTERNAL, ..spool(0, "PLA", [255; 3]) };
        let needs = [need(0, "PLA", [255; 3])];
        assert_eq!(assign(&needs, std::slice::from_ref(&holder), 1), [Some(SlotId::EXTERNAL)]);
        assert_eq!(assign(&needs, &[holder, spool(1, "PETG", [255; 3])], 1), [None]);
    }

    #[test]
    fn units_only_feed_their_own_nozzle() {
        let left = Spool { extruder: Some(1), ..spool(0, "PLA", [255; 3]) };
        let mut need = Need { extruder: Some(0), ..need(0, "PLA", [255; 3]) };
        assert_eq!(fit(&need, &left, 2), Fit::OtherNozzle);
        assert_eq!(fit(&need, &left, 1), Fit::Good);
        need.extruder = Some(1);
        assert_eq!(fit(&need, &left, 2), Fit::Good);
    }
}
