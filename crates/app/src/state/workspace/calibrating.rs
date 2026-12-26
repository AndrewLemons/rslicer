//! Plates with test prints, and what becomes of their results.

use rslicer_model::{Placement, Trial};

use super::*;
use crate::engine::{Wish, value_text};

/// What it says on a piece.
pub fn piece_text(trial: &Trial, index: usize) -> String {
    let value = trial.values[index];
    match trial.kind {
        Calibration::FlowRate => {
            let usual = trial.values[trial.values.len() / 2];
            let percent = ((value / usual - 1.0) * 100.0).round();
            if percent == 0.0 { "0".into() } else { format!("{percent:+}") }
        }
        kind => value_text(kind, value),
    }
}

impl Workspace {
    /// The settings without those of the plate that is open, which can be another test.
    fn untouched(&self) -> SliceRequest {
        SliceRequest { config: Arc::new(DynamicConfig::clone(self.config())), ..self.job(self.plate) }
    }

    /// What suits a calibration with the filament in a slot, before the user decides otherwise.
    pub fn wish(&self, filament: usize) -> Wish {
        Wish::new(&self.untouched(), filament)
    }

    /// Adds a plate with a test print.
    pub fn calibrate(&mut self, kind: Calibration, wish: Wish) {
        self.close_view();
        let made = self.engine.calibration(kind, wish, &self.untouched());
        let volume = self.resolved.volume.clone();
        let middle = volume.outline.bounds().center();
        let plate = self.edit(&format!("Add {} calibration", kind.label().to_lowercase()), None, |d| {
            let id = d.add_plate();
            if let Some(plate) = d.plates.get_mut(id) {
                plate.name = kind.label().into();
                plate.settings = made.settings;
                plate.custom_gcode.items = made.events;
                plate.trial = Some(made.trial);
            }
            for (object, place) in made.objects {
                // Pieces keep their order if the bed has room for it.
                let fits = |at: &DVec2| {
                    let transform = DAffine3::from_translation(at.extend(0.0));
                    volume.place(&object, &transform) == Placement::Inside
                };
                let at = place.map(|place| middle + place).filter(fits);
                objects::put(d, object, id, at, &volume);
            }
            id
        });
        self.set_plate(plate);
        self.stage.go(Place::Prepare);
        self.requests.push(Request::Frame(self.plate_bounds(plate)));
        // This goes away, but how to read the print is needed when it is done.
        let text = "Added a plate. How to read the print stays beside it, above the settings.";
        self.note(NoteKind::Info, text, Some(NoteAction::Undo));
    }

    /// How to read the print on this plate, if it is a test.
    pub fn trial(&self) -> Option<&Trial> {
        self.document().plate(self.plate)?.trial.as_ref()
    }

    /// The name of the filament in the slot that a test is for.
    pub fn tested(&self, trial: &Trial) -> Option<String> {
        self.key(Scope::Filament, trial.filament)?;
        Some(self.resolved.filament_name(trial.filament))
    }

    /// Writes the best value into the filament that was tested.
    pub fn use_result(&mut self, trial: &Trial, value: f64) {
        let target = Target::Filament(trial.filament);
        let Some(name) = self.tested(trial) else { return };
        let mut changed = Document::clone(self.document());
        let present = |id: OptionId| self.number(Scope::Filament, trial.filament, id);
        let mut changes = Vec::new();
        let what = match trial.kind {
            Calibration::Temperature => {
                // The first layer keeps its distance, which many filaments need to stick.
                let first = present(keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id);
                let usual = present(keys::TEMPERATURE_NOZZLE.id);
                let first = if first > 0.0 && usual > 0.0 { first + value - usual } else { value };
                changes.push((keys::TEMPERATURE_FIRST_LAYER_NOZZLE.id, first));
                changes.push((keys::TEMPERATURE_NOZZLE.id, value));
                "Nozzle temperature"
            }
            Calibration::FlowRate => {
                changes.push((keys::FLOW_RATIO.id, value));
                "Flow ratio"
            }
            Calibration::PressureAdvance => {
                changes.push((keys::PRESSURE_ADVANCE_ENABLED.id, 1.0));
                // Its table would win over the value.
                changes.push((keys::PRESSURE_ADVANCE_ADAPTIVE_ENABLED.id, 0.0));
                changes.push((keys::PRESSURE_ADVANCE_VALUE.id, value));
                "Pressure advance"
            }
            Calibration::MaxFlow => {
                changes.push((keys::FLOW_MAX_VOLUMETRIC_SPEED.id, value));
                "Maximum flow"
            }
            // This is for the user's own models.
            Calibration::Tolerance => return,
        };
        for (id, value) in changes {
            if !settings_list::write(&mut changed, &self.resolved, &target, id, Some(&value.to_string()), 0) {
                return self.fail(format!("{value} is not a value for {}", id.def().title()));
            }
        }
        self.edit(&format!("Use result for {}", what.to_lowercase()), None, |document| *document = changed);
        let text = format!(
            "{what} of {name} is now {}. Save the filament preset to use it in other projects too.",
            value_text(trial.kind, value)
        );
        self.note(NoteKind::Info, text, Some(NoteAction::Undo));
    }
}

#[cfg(test)]
mod tests {
    use rslicer_formats::StepOptions;

    use super::*;
    use crate::engine::{JobCtx, about};
    use crate::state::workspace::tests::{settle, workspace};

    fn calibrated(kind: Calibration) -> (Workspace, Trial) {
        let mut w = workspace();
        w.calibrate(kind, w.wish(0));
        let trial = w.trial().cloned().unwrap();
        (w, trial)
    }

    #[test]
    fn nothing_is_wrong_with_a_new_test() {
        for kind in Calibration::ALL {
            let (mut w, _) = calibrated(kind);
            settle(&mut w);
            let problems: Vec<_> =
                w.problems(w.plate()).filter(|p| p.severity != Severity::Note).map(|p| &p.text).collect();
            assert!(problems.is_empty(), "{kind:?}: {problems:?}");
        }
    }

    #[test]
    fn a_test_and_how_to_read_it_survive_the_file() {
        for kind in Calibration::ALL {
            let (w, trial) = calibrated(kind);
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("test.3mf");
            let ctx = JobCtx::detached();
            w.engine.save(w.document(), w.presets(), &Default::default(), &path, &ctx).unwrap();
            let read = w.engine.open(&path, false, StepOptions::default(), &ctx).unwrap();
            let Opened::Project(read) = read else { panic!("a project") };
            let (old, new) = (w.document().plate(w.plate()).unwrap(), read.document.plates.last().unwrap());
            assert_eq!(new.trial.as_ref(), Some(&trial));
            assert_eq!(about(&trial), about(new.trial.as_ref().unwrap()));
            assert_eq!(new.settings, old.settings, "{kind:?}");
            assert_eq!(new.custom_gcode.items.len(), old.custom_gcode.items.len());
            for (new, old) in new.custom_gcode.items.iter().zip(&old.custom_gcode.items) {
                assert!((new.print_z - old.print_z).abs() < 1e-6 && new.extra == old.extra);
            }
        }
    }

    #[test]
    fn results_go_into_the_filament_that_was_tested() {
        let number = |w: &Workspace, slot, name| {
            w.number(Scope::Filament, slot, OptionId::from_name_in(Kind::Filament, name).unwrap())
        };
        for (kind, key) in [
            (Calibration::Temperature, "temperature.nozzle"),
            (Calibration::FlowRate, "flow.ratio"),
            (Calibration::PressureAdvance, "pressure_advance.value"),
            (Calibration::MaxFlow, "flow.max_volumetric_speed"),
        ] {
            let mut w = workspace();
            w.add_filament();
            let before = number(&w, 0, key);
            w.calibrate(kind, w.wish(1));
            let trial = w.trial().cloned().unwrap();
            let first = number(&w, 1, "temperature.first_layer_nozzle") - number(&w, 1, "temperature.nozzle");
            assert_eq!(trial.filament, 1);
            assert!(w.document().on_plate(w.plate()).all(|(object, _)| object.filament() == 1));
            let value = trial.values[1];
            w.use_result(&trial, value);
            assert!(
                (number(&w, 1, key) - value).abs() < 1e-9,
                "{kind:?}: {} {value} {:?}",
                number(&w, 1, key),
                w.notes
            );
            assert_eq!(number(&w, 0, key), before, "{kind:?}: the other one stays");
            let now = number(&w, 1, "temperature.first_layer_nozzle") - number(&w, 1, "temperature.nozzle");
            assert_eq!(first, now, "{kind:?}");
            if kind == Calibration::PressureAdvance {
                assert_eq!(number(&w, 1, "pressure_advance.enabled"), 1.0);
            }
            w.undo();
            assert_ne!(number(&w, 1, key), value, "{kind:?}");
        }
    }

    #[test]
    fn a_test_does_not_follow_the_one_before() {
        let (mut w, _) = calibrated(Calibration::MaxFlow);
        w.calibrate(Calibration::MaxFlow, w.wish(0));
        let plates = &w.document().plates;
        let (first, second) = (&plates[plates.len() - 2], &plates[plates.len() - 1]);
        assert_eq!(first.trial, second.trial);
        assert_eq!(first.settings, second.settings);
    }
}
