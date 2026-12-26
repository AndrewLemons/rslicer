//! Which filaments of the project are in the printer already.

use super::catalogue::Scope;
use super::project::color;
use super::workspace::Workspace;
use crate::printers::Printers;
use crate::printers::spools::{Need, Spool, assign, is_other_color, spools};

/// Where a filament will come from.
#[derive(Clone, PartialEq, Debug)]
pub struct Supply {
    /// Counted from 0.
    pub slot: usize,
    pub name: String,
    pub color: [u8; 3],
    /// "A2". `None` if no spool of the material is there.
    pub place: Option<String>,
    /// The spool has another color.
    pub is_other_color: bool,
}

impl Supply {
    /// Whether nobody has to do anything about it.
    pub fn is_ready(&self) -> bool {
        self.place.is_some() && !self.is_other_color
    }

    pub fn text(&self) -> String {
        match &self.place {
            Some(place) if self.is_other_color => format!("{place}, another color"),
            Some(place) => place.clone(),
            None => "Not loaded".into(),
        }
    }
}

fn supplies(needs: &[Need], spools: &[Spool], name: impl Fn(usize) -> String) -> Vec<Supply> {
    let extruders =
        spools.iter().filter_map(|spool| spool.extruder).max().map_or(1, |last| usize::from(last) + 1);
    let chosen = assign(needs, spools, extruders);
    let one = |(need, chosen): (&Need, Option<_>)| {
        let spool = spools.iter().find(|spool| Some(spool.id) == chosen);
        Supply {
            slot: need.slot,
            name: name(need.slot),
            color: need.color,
            place: spool.map(|spool| spool.name.clone()),
            is_other_color: spool.is_some_and(|spool| is_other_color(need, spool)),
        }
    };
    needs.iter().zip(chosen).map(one).collect()
}

impl Workspace {
    /// What the printer of the project has loaded, as far as it is connected and says so.
    fn spools_here(&self, printers: &Printers) -> Vec<Spool> {
        let entries =
            if self.prefs.connections.is_empty() { Vec::new() } else { self.printer_entries(printers) };
        let connection = entries.into_iter().find(|entry| entry.is_in_use).and_then(|entry| entry.connection);
        let status = connection.and_then(|id| printers.status(&id));
        status.map(|status| spools(&status)).unwrap_or_default()
    }

    /// Of every filament of the project. Empty while the printer does not say what it has.
    pub fn supplies(&self, printers: &Printers) -> Vec<Supply> {
        let spools = self.spools_here(printers);
        if spools.is_empty() {
            return Vec::new();
        }
        let need = |slot| Need {
            slot,
            material: self.named(Scope::Filament, slot).material,
            color: color(self.document(), slot),
            ..Need::default()
        };
        let needs: Vec<Need> = (0..self.document().filament_count()).map(need).collect();
        supplies(&needs, &spools, |slot| self.named(Scope::Filament, slot).name)
    }

    /// What the connection to the printer of the project is called.
    pub fn connected_printer(&self, printers: &Printers) -> Option<String> {
        self.printer_entries(printers).into_iter().find(|entry| entry.is_in_use).map(|entry| entry.name)
    }

    /// Of the filaments that the result on show needs.
    pub fn supplies_of_result(&self, printers: &Printers) -> Vec<Supply> {
        let spools = self.spools_here(printers);
        if spools.is_empty() {
            return Vec::new();
        }
        let is_viewing = self.is_viewing();
        let needs = self.needs();
        let name = |slot: usize| match needs.iter().find(|need| need.slot == slot) {
            Some(need) if is_viewing => need.material.clone(),
            _ => self.named(Scope::Filament, slot).name,
        };
        supplies(&needs, &spools, name)
    }
}

#[cfg(test)]
mod tests {
    use rslicer_device::{FilamentSlot, SlotId};

    use super::*;

    #[test]
    fn supplies_say_what_is_missing() {
        let need =
            |slot, material: &str, color| Need { slot, material: material.into(), color, ..Need::default() };
        let spool = |slot: u8, material: &str, [r, g, b]: [u8; 3]| Spool {
            id: SlotId { unit: 0, slot },
            name: format!("A{}", slot + 1),
            extruder: None,
            filament: FilamentSlot {
                index: slot,
                loaded: true,
                material: material.into(),
                colors: vec![[r, g, b, 255]],
                ..FilamentSlot::default()
            },
        };
        let needs = [need(0, "PLA", [255; 3]), need(1, "PLA", [255, 0, 0]), need(2, "PETG", [0; 3])];
        let there = [spool(0, "PLA", [0, 90, 30]), spool(1, "PLA", [250; 3])];
        let found = supplies(&needs, &there, |slot| format!("Filament {slot}"));
        let texts: Vec<String> = found.iter().map(Supply::text).collect();
        assert_eq!(texts, ["A2", "A1, another color", "Not loaded"]);
        assert_eq!(found.iter().filter(|one| one.is_ready()).count(), 1);
        assert_eq!(found[2].name, "Filament 2");
    }
}
