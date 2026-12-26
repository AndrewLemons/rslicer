//! The printers that the libraries know, to choose from and to recognize connected ones by.

use std::sync::Arc;

use rslicer_presets::{
    Facts, Installed, Kind, Libraries, Library, LibraryId, OwnLibrary, PresetKey, PrinterSection, Section,
};

/// The maker whose printers introduce themselves by a code. Others may use the same codes.
pub const BAMBU: &str = "Bambu Lab";

#[derive(Clone, Debug)]
pub struct Model {
    pub key: PresetKey,
    /// Without the maker: `P1S`.
    pub name: String,
    pub maker: String,
    /// What G-code and connections call it: `Bambu Lab P1S`.
    pub called: String,
    pub section: PrinterSection,
    /// The library that has the picture, and its path there.
    pub image: Option<(LibraryId, String)>,
}

impl Model {
    /// The nozzles that can be installed, the smallest first.
    pub fn nozzles(&self) -> &[f64] {
        &self.section.nozzles
    }

    /// The nozzle to suggest: 0.4 mm if there is one.
    pub fn usual_nozzle(&self) -> f64 {
        let nozzles = self.nozzles();
        let own = self.section.default_nozzle.or(nozzles.iter().copied().find(|size| *size == 0.4));
        own.or(nozzles.first().copied()).unwrap_or(0.4)
    }

    pub fn tools(&self) -> usize {
        self.section.tools.unwrap_or(1).max(1) as usize
    }

    pub fn is_bambu(&self) -> bool {
        self.maker == BAMBU
    }

    /// With the maker, unless the name begins with it.
    pub fn full_name(&self) -> String {
        full_name(&self.maker, &self.name)
    }

    fn of(libraries: &Libraries, key: PresetKey) -> Option<Self> {
        let found = libraries.find(Kind::Printer, &key)?;
        let Section::Printer(section) = libraries.summary(found).ok()?.section else { return None };
        let line = libraries.ancestry(found).ok()?;
        let image = line.iter().find_map(|one| match &one.entry().section {
            Section::Printer(section) => Some((one.library.id().clone(), section.image.clone()?)),
            _ => None,
        });
        let name = found.entry().name.to_string();
        let maker = section.maker.clone().unwrap_or_default();
        let called = section.model.clone().unwrap_or_else(|| full_name(&maker, &name));
        Some(Self { key, name, maker, called, section: *section, image })
    }
}

fn full_name(maker: &str, name: &str) -> String {
    if maker.is_empty() || name.starts_with(maker) { name.to_owned() } else { format!("{maker} {name}") }
}

/// All models, by maker and name.
#[derive(Clone, Debug, Default)]
pub struct Models(Vec<Model>);

impl Models {
    /// Leaves out those of the user and of projects.
    pub fn of(libraries: &Libraries) -> Self {
        let is_shared = |id: &LibraryId| *id != OwnLibrary::id() && !id.is_project();
        let found = libraries
            .all(Kind::Printer)
            .filter(|one| !one.entry().is_abstract && is_shared(one.library.id()));
        let mut models: Vec<Model> = found.filter_map(|one| Model::of(libraries, one.key())).collect();
        models.sort_by_cached_key(|model| (model.maker.to_lowercase(), natural(&model.name)));
        Self(models)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Model> {
        self.0.iter()
    }

    pub fn get(&self, key: &PresetKey) -> Option<&Model> {
        self.0.iter().find(|model| model.key == *key)
    }

    /// By what G-code or a connection says, which may only know a code such as `C12`.
    pub fn find(&self, model: &str) -> Option<&Model> {
        if model.is_empty() {
            return None;
        }
        let is_named = |one: &&Model| one.called.eq_ignore_ascii_case(model);
        let has_code =
            |one: &&Model| one.is_bambu() && one.section.codes.get("bambu").is_some_and(|code| code == model);
        self.iter().find(is_named).or_else(|| self.iter().find(has_code))
    }

    /// What to show for what a connection says.
    pub fn name(&self, model: &str) -> String {
        self.find(model).map_or_else(|| model.to_owned(), Model::full_name)
    }
}

/// Orders names with numbers in them by these: `Ender-3` before `Ender-10`.
pub fn natural(name: &str) -> Vec<(u64, String)> {
    let mut parts: Vec<(u64, String)> = vec![(0, String::new())];
    for c in name.to_lowercase().chars() {
        match c.to_digit(10) {
            Some(digit) => {
                if !parts.last().is_some_and(|(_, text)| text.is_empty()) {
                    parts.push((0, String::new()));
                }
                let number = &mut parts.last_mut().expect("there is one").0;
                *number = number.saturating_mul(10).saturating_add(digit.into());
            }
            None => parts.last_mut().expect("there is one").1.push(c),
        }
    }
    parts
}

/// The picture of a printer or a bed, if the library has it.
pub fn asset(library: &Arc<Library>, path: &str) -> Option<Vec<u8>> {
    library
        .asset(path)
        .inspect_err(|error| tracing::warn!(%error, path, "no picture"))
        .ok()
        .map(|bytes| bytes.into_owned())
}

/// The nozzles in a printer in words: `0.4 mm`, or `0.4 + 0.6 mm`.
pub fn nozzles_in_words(facts: &[Facts]) -> String {
    let mut sizes: Vec<String> =
        facts.iter().filter_map(|tool| tool.nozzle).map(|size| size.to_string()).collect();
    if sizes.iter().all(|size| *size == sizes[0]) {
        sizes.truncate(1);
    }
    if sizes.is_empty() { String::new() } else { format!("{} mm", sizes.join(" + ")) }
}

/// The same nozzle in every tool.
pub fn with_nozzle(size: f64) -> Installed {
    Installed { nozzle: vec![size], ..Installed::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::project::tests::{key, libraries};

    #[test]
    fn printers_are_found_by_name_and_by_code() {
        let models = Models::of(&libraries());
        assert!(models.iter().count() > 400);
        let p1s = key("rslicer:bambu/p1s");
        for text in ["Bambu Lab P1S", "bambu lab p1s", "C12"] {
            assert_eq!(models.find(text).map(|model| &model.key), Some(&p1s), "{text}");
        }
        assert!(models.find("").is_none() && models.find("Nobody's").is_none());
        let model = models.get(&p1s).unwrap();
        assert_eq!((model.full_name().as_str(), model.usual_nozzle()), ("Bambu Lab P1S", 0.4));
        assert_eq!(models.name("C12"), "Bambu Lab P1S");
    }

    #[test]
    fn numbers_in_names_count() {
        let mut names = ["Ender-10", "Ender-3 V3", "Ender-3"];
        names.sort_by_key(|name| natural(name));
        assert_eq!(names, ["Ender-3", "Ender-3 V3", "Ender-10"]);
    }
}
