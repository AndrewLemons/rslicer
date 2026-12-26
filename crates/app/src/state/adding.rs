//! Choosing a printer to have: its maker, its model, and what is installed in it. The first run is the same.

use rslicer_presets::{Installed, Kind, PresetKey};
use rslicer_ui::fuzzy;

use super::models::{Model, Models, with_nozzle};
use super::prefs::parse_key;
use super::stage::{LibraryTab, PrinterPage, Sheet, Surface};
use super::workspace::Workspace;

/// The makers that most people look for, and the printer that stands for each.
const COMMON: [(&str, &str); 8] = [
    ("Bambu Lab", "bambu/p1s"),
    ("Creality", "creality/k1c"),
    ("Prusa", "prusa/core-one"),
    ("Elegoo", "elegoo/centauri-carbon"),
    ("Anycubic", "anycubic/kobra-s1"),
    ("Qidi", "qidi/q1-pro"),
    ("Flashforge", "flashforge/adventurer-5m-pro"),
    ("Sovol", "sovol/sv08"),
];

/// What stands for a printer until the user says which one they have.
const LATER: &str = "rslicer:generic/marlin-printer";
/// The maker of printers that could be anybody's.
const GENERIC: &str = "Generic";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Step {
    Maker,
    Model,
    Details,
}

impl Step {
    pub const ALL: [Self; 3] = [Self::Maker, Self::Model, Self::Details];

    pub fn label(self) -> &'static str {
        match self {
            Self::Maker => "Maker",
            Self::Model => "Model",
            Self::Details => "Nozzle and name",
        }
    }
}

/// How far the user is.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Adding {
    pub query: String,
    /// The one whose printers are listed.
    pub maker: Option<String>,
    pub new: Option<NewPrinter>,
    /// The way leads back to the library.
    is_from_library: bool,
}

/// A printer about to be added.
#[derive(Clone, PartialEq, Debug)]
pub struct NewPrinter {
    pub model: PresetKey,
    pub name: String,
    /// In mm.
    pub nozzle: f64,
    /// Which kind of nozzle, if there are several.
    pub flow: Option<String>,
}

/// A maker to choose.
#[derive(Clone, PartialEq, Debug)]
pub struct Maker {
    pub name: String,
    /// How many printers there are of it.
    pub count: usize,
    /// The printer whose picture it has.
    pub picture: Option<PresetKey>,
}

impl Maker {
    pub fn label(&self) -> &str {
        if self.name.is_empty() { "Others" } else { &self.name }
    }
}

impl Adding {
    pub fn step(&self) -> Step {
        match (&self.new, &self.maker) {
            (Some(_), _) => Step::Details,
            (None, Some(_)) => Step::Model,
            (None, None) => Step::Maker,
        }
    }

    /// Goes one step back. Returns false if this is the first.
    pub fn back(&mut self) -> bool {
        self.new.take().is_some() || self.maker.take().is_some()
    }

    pub fn choose(&mut self, model: &Model) {
        self.new = Some(NewPrinter {
            model: model.key.clone(),
            name: model.name.clone(),
            nozzle: model.usual_nozzle(),
            flow: model.section.nozzle_flows.first().cloned(),
        });
    }

    /// The printers that are listed: those that match what was typed, or those of the maker.
    pub fn listed<'a>(&self, models: &'a Models) -> Vec<&'a Model> {
        let query = self.query.trim();
        if query.is_empty() {
            return models.iter().filter(|model| Some(&model.maker) == self.maker.as_ref()).collect();
        }
        let score = |model: &Model| fuzzy::score_with(query, &model.name, &model.maker);
        let mut found: Vec<_> = models.iter().filter_map(|model| Some((score(model)?, model))).collect();
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        found.into_iter().map(|(_, model)| model).collect()
    }
}

/// The most common makers, and all of them by name. Those that nobody signed go last.
pub fn makers(models: &Models) -> (Vec<Maker>, Vec<Maker>) {
    let mut all: Vec<Maker> = Vec::new();
    for model in models.iter() {
        match all.last_mut().filter(|maker| maker.name == model.maker) {
            Some(maker) => maker.count += 1,
            None => all.push(Maker { name: model.maker.clone(), count: 1, picture: Some(model.key.clone()) }),
        }
    }
    all.sort_by_key(|maker| (maker.name.is_empty(), maker.name == GENERIC));
    let common = COMMON.iter().filter_map(|(name, key)| {
        let maker = all.iter().find(|maker| maker.name == *name)?;
        let picture =
            models.iter().find(|model| model.key.id.as_str() == *key).map(|model| model.key.clone());
        Some(Maker { picture: picture.or(maker.picture.clone()), ..maker.clone() })
    });
    (common.collect(), all)
}

impl Workspace {
    /// Shows the printers that can be added.
    pub fn begin_adding(&mut self) {
        let is_from_library = matches!(self.stage().sheet(), Some(Sheet::Library(_)));
        self.adding = Adding { is_from_library, ..Adding::default() };
        self.show(Surface::Sheet(self.adding_sheet()));
    }

    /// Goes on with a printer that was found by its name somewhere else.
    pub fn begin_adding_model(&mut self, model: &Model) {
        self.begin_adding();
        self.adding.choose(model);
    }

    fn adding_sheet(&self) -> Sheet {
        if self.needs_printer() { Sheet::FirstRun } else { Sheet::AddPrinter }
    }

    /// Whether another printer of the user has the name that was typed.
    pub fn is_name_taken(&self) -> bool {
        self.adding.new.as_ref().is_some_and(|new| self.has_own_preset(Kind::Printer, &new.name))
    }

    /// Notes down the printer that was chosen and uses it.
    pub fn finish_adding(&mut self) {
        let Some(new) = self.adding.new.clone() else { return };
        let is_taken = self.is_name_taken();
        let name = Some(new.name.trim()).filter(|name| !name.is_empty() && !is_taken);
        let installed = Installed { nozzle_flow: new.flow.into_iter().collect(), ..with_nozzle(new.nozzle) };
        if self.add_printer(&new.model, name, &installed).is_none() {
            return;
        }
        self.leave_choice();
    }

    /// One step back, or out of it.
    pub fn back_from_step(&mut self) {
        if !self.adding.back() {
            self.leave_choice();
        }
    }

    fn leave_choice(&mut self) {
        let is_from_library = std::mem::take(&mut self.adding).is_from_library;
        if is_from_library {
            self.show(Surface::Sheet(Sheet::Library(LibraryTab::Printers)));
        } else {
            self.close_sheet();
        }
    }

    /// Begins without saying which printer it is, with one that has nothing special.
    pub fn decide_later(&mut self) {
        if self.needs_printer() {
            parse_key(LATER).iter().for_each(|key| self.choose_printer(key));
        }
        self.close_sheet();
    }

    /// Looks for the printer on the network instead, where Printers does.
    pub fn find_on_network(&mut self) {
        let is_first = self.needs_printer();
        self.show(Surface::Printer(PrinterPage::Adding));
        self.stage.is_first_run = is_first;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::prefs::Prefs;
    use crate::state::project::tests::libraries;
    use crate::state::stage::Place;
    use crate::state::workspace::tests::{with_prefs, workspace};

    #[test]
    fn common_makers_come_first_and_everyone_is_in_the_list() {
        let models = Models::of(&libraries());
        let (common, all) = makers(&models);
        assert_eq!(common.len(), COMMON.len(), "all of them exist");
        for (maker, (_, key)) in common.iter().zip(COMMON) {
            assert_eq!(maker.picture.as_ref().unwrap().id.as_str(), key);
        }
        assert_eq!(all.iter().map(|maker| maker.count).sum::<usize>(), models.iter().count());
        assert_eq!(all.last().unwrap().name, GENERIC);
        let names: Vec<_> = all.iter().map(|maker| maker.name.to_lowercase()).collect();
        assert!(names[..names.len() - 1].is_sorted(), "{names:?}");
    }

    #[test]
    fn the_first_run_is_three_steps_that_lead_back() {
        let mut w = with_prefs(Prefs::default());
        assert_eq!(w.stage().sheet(), Some(Sheet::FirstRun));
        let models = w.shelf.models().clone();
        assert_eq!(w.adding.step(), Step::Maker);
        w.adding.maker = Some("Prusa".into());
        let listed = w.adding.listed(&models);
        assert!(w.adding.step() == Step::Model && listed.iter().all(|model| model.maker == "Prusa"));
        w.adding.choose(listed[0]);
        assert_eq!(w.adding.step(), Step::Details);
        w.back_from_step();
        w.back_from_step();
        assert_eq!((w.adding.step(), w.stage().sheet()), (Step::Maker, Some(Sheet::FirstRun)));

        w.adding.query = "bambu p1s".into();
        let first = w.adding.listed(&models)[0].clone();
        assert_eq!(first.name, "P1S");
        w.adding.choose(&first);
        let new = w.adding.new.as_mut().unwrap();
        (new.name, new.nozzle) = ("Workshop".into(), 0.6);
        w.finish_adding();
        assert_eq!((w.stage().sheet(), w.printer_name().as_str()), (None, "Workshop"));
        assert_eq!(w.installed()[0].nozzle, Some(0.6));
        assert_eq!(w.adding, Adding::default());
    }

    #[test]
    fn one_more_printer_leads_back_to_where_it_began() {
        let mut w = workspace();
        w.show(Surface::Sheet(Sheet::Library(LibraryTab::Printers)));
        w.begin_adding();
        assert_eq!(w.stage().sheet(), Some(Sheet::AddPrinter));
        w.back_from_step();
        assert_eq!(w.stage().sheet(), Some(Sheet::Library(LibraryTab::Printers)));
        w.close_sheet();
        w.begin_adding();
        w.back_from_step();
        assert_eq!(w.stage().sheet(), None);
    }

    #[test]
    fn the_decision_can_wait() {
        let mut w = with_prefs(Prefs::default());
        w.decide_later();
        assert!(!w.needs_printer() && w.stage().sheet().is_none());
        assert!(w.my_printers().is_empty(), "nobody said that they have it");
    }

    #[test]
    fn looking_on_the_network_leads_back_to_the_first_run() {
        let mut w = with_prefs(Prefs::default());
        w.find_on_network();
        assert_eq!((w.stage().place(), w.stage().printer()), (Place::Printers, &PrinterPage::Adding));
        w.leave_adding();
        assert_eq!((w.stage().place(), w.stage().sheet()), (Place::Prepare, Some(Sheet::FirstRun)));
        // Whoever connects one there is done, if the model is known.
        w.find_on_network();
        w.decide_later();
        w.show_connected("new");
        assert_eq!((w.stage().place(), w.stage().sheet()), (Place::Prepare, None));
    }
}
