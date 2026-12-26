//! Which test prints there are, when each helps, and what is chosen about them.

use rslicer_model::{Calibration, PlateId, Trial};

use super::workspace::{Workspace, short};
use crate::engine::Wish;

/// What is chosen in the sheet, and what was read off a print.
#[derive(Clone, PartialEq, Debug)]
pub struct CalibrationView {
    pub kind: Calibration,
    pub filament: usize,
    /// `None` for what the printer says.
    pub bowden: Option<bool>,
    pub is_fine: bool,
    /// The height that was measured in mm, or the piece that looked best, on a plate.
    reading: Option<(PlateId, Reading)>,
}

impl Default for CalibrationView {
    fn default() -> Self {
        Self { kind: Calibration::Temperature, filament: 0, bowden: None, is_fine: false, reading: None }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reading {
    /// In mm above the plate.
    Height(f64),
    Piece(usize),
}

/// What there is to say about a kind of test before it is printed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Card {
    pub kind: Calibration,
    /// What it finds out, in a line.
    pub finds: &'static str,
    pub when: &'static str,
    pub prints: &'static str,
}

/// In the order that they are best done in, since each builds on the ones before.
pub const CARDS: [Card; 5] = [
    Card {
        kind: Calibration::Temperature,
        finds: "The best nozzle temperature",
        when: "First with every new filament, and when prints have strings or break between layers.",
        prints: "A tower that gets colder from floor to floor.",
    },
    Card {
        kind: Calibration::FlowRate,
        finds: "The right amount of plastic",
        when: "When top surfaces show gaps or ridges, or parts come out too thick.",
        prints: "Nine small tiles, each with its own flow.",
    },
    Card {
        kind: Calibration::PressureAdvance,
        finds: "Sharp corners at speed",
        when: "When corners bulge, or lines get thin after them.",
        prints: "A tower with corners, whose value grows with the height.",
    },
    Card {
        kind: Calibration::MaxFlow,
        finds: "How fast this filament can go",
        when: "Before you print faster than the preset does, or with a new nozzle.",
        prints: "A thin wall that is printed faster and faster.",
    },
    Card {
        kind: Calibration::Tolerance,
        finds: "The gap that moving parts need",
        when: "Before you design parts that slide, turn or click together.",
        prints: "A plate with holes of different sizes, and a pin.",
    },
];

impl CalibrationView {
    pub fn choose(&mut self, kind: Calibration) {
        self.kind = kind;
    }

    pub fn card(&self) -> &'static Card {
        CARDS.iter().find(|card| card.kind == self.kind).unwrap_or(&CARDS[0])
    }

    /// Another filament can go through another extruder.
    pub fn choose_filament(&mut self, slot: usize) {
        (self.filament, self.bowden) = (slot, None);
    }

    /// What was read off the print on a plate.
    pub fn reading(&self, plate: PlateId) -> Option<Reading> {
        self.reading.filter(|(of, _)| *of == plate).map(|(_, reading)| reading)
    }

    pub fn read(&mut self, plate: PlateId, reading: Reading) {
        self.reading = Some((plate, reading));
    }
}

/// Whether the best value is found with a ruler. Pieces and floors with a number on them are picked by it instead.
pub fn is_measured(kind: Calibration) -> bool {
    matches!(kind, Calibration::PressureAdvance | Calibration::MaxFlow)
}

/// Which of the values a reading stands for.
pub fn best(trial: &Trial, reading: Reading) -> Option<usize> {
    match reading {
        Reading::Height(height) => {
            Some(height).filter(|height| *height > 0.0).and_then(|height| trial.index_at(height))
        }
        Reading::Piece(index) => Some(index).filter(|index| *index < trial.values.len()),
    }
}

impl Workspace {
    /// The test as it is set up now.
    pub fn planned_test(&self) -> Wish {
        let view = &self.calibrating;
        let last = self.document().filament_count().saturating_sub(1);
        let mut wish = self.wish(view.filament.min(last));
        wish.is_bowden = view.bowden.unwrap_or(wish.is_bowden);
        wish.is_fine = view.is_fine;
        wish
    }

    /// Adds the plate with the test, and shows it.
    pub fn add_test(&mut self) {
        let wish = self.planned_test();
        self.close_sheet();
        self.calibrate(self.calibrating.kind, wish);
    }

    /// What to know if the filament is not the one any more that the test was made for.
    pub fn other_filament(&self, trial: &Trial) -> Option<String> {
        let now = self.tested(trial).unwrap_or_default();
        let (made_for, slot) = (short(&trial.material), trial.filament + 1);
        (now != trial.material).then(|| match now.as_str() {
            "" => format!("Made for {made_for}, which is not in this project."),
            now => format!("Made for {made_for}. Filament {slot} is {} now.", short(now)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::stage::{Sheet, Surface};
    use crate::state::workspace::tests::workspace;

    #[test]
    fn every_test_has_a_card() {
        for kind in Calibration::ALL {
            let view = CalibrationView { kind, ..CalibrationView::default() };
            assert_eq!(view.card().kind, kind);
        }
    }

    #[test]
    fn a_test_is_added_beside_the_plates_that_are_there() {
        let mut w = workspace();
        w.add_filament();
        w.show(Surface::Sheet(Sheet::Calibrate));
        w.calibrating.choose(Calibration::PressureAdvance);
        w.calibrating.choose_filament(1);
        w.calibrating.bowden = Some(true);
        let wish = w.planned_test();
        assert_eq!((wish.filament, wish.is_bowden), (1, true));
        let before = w.document().plates.len();
        w.add_test();
        assert_eq!((w.document().plates.len(), w.stage().sheet()), (before + 1, None));
        assert_eq!(w.trial().unwrap().filament, 1);
        w.calibrating.choose_filament(0);
        assert_eq!(w.calibrating.bowden, None, "that was about the other one");
    }

    #[test]
    fn readings_belong_to_their_plate() {
        let mut w = workspace();
        w.calibrating.choose(Calibration::PressureAdvance);
        w.add_test();
        let (plate, trial) = (w.plate(), w.trial().cloned().unwrap());
        w.calibrating.read(plate, Reading::Height(trial.step * 1.5));
        assert_eq!(w.calibrating.reading(plate).and_then(|reading| best(&trial, reading)), Some(1));
        assert_eq!(best(&trial, Reading::Height(0.0)), None, "nothing was measured yet");
        w.add_test();
        assert_eq!(w.calibrating.reading(w.plate()), None);
        assert_eq!(best(&trial, Reading::Piece(trial.values.len())), None);
    }

    #[test]
    fn a_test_for_another_filament_says_so() {
        let mut w = workspace();
        w.add_test();
        let trial = w.trial().cloned().unwrap();
        assert_eq!(w.other_filament(&trial), None);
        w.choose_filament(0, &crate::state::project::tests::key("rslicer:bambu/petg-hf"));
        assert!(w.other_filament(&trial).unwrap().ends_with("is Bambu PETG HF now."));
    }
}
