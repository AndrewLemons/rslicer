//! The pages of the preferences: what is on each, and how it was in the beginning.

use std::path::{Path, PathBuf};

use rslicer_ui::Icon;

use super::catalogue::Setting;
use super::customizing::DockItem;
use super::prefs::Prefs;
use super::workspace::{NoteKind, Workspace};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PreferencesPage {
    #[default]
    Appearance,
    Scene,
    Mouse,
    Slicing,
    Dock,
    Pins,
    Costs,
    Files,
    About,
}

/// What is on show in the preferences.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PreferencesView {
    pub page: PreferencesPage,
}

impl PreferencesPage {
    pub const ALL: [Self; 9] = [
        Self::Appearance,
        Self::Scene,
        Self::Mouse,
        Self::Slicing,
        Self::Dock,
        Self::Pins,
        Self::Costs,
        Self::Files,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Scene => "Scene",
            Self::Mouse => "Mouse and navigation",
            Self::Slicing => "Slicing",
            Self::Dock => "Tool dock",
            Self::Pins => "Pinned settings",
            Self::Costs => "Units and cost",
            Self::Files => "Files and safety",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Appearance => Icon::Palette,
            Self::Scene => Icon::Box,
            Self::Mouse => Icon::MousePointer,
            Self::Slicing => Icon::Layers,
            Self::Dock => Icon::Wrench,
            Self::Pins => Icon::Pin,
            Self::Costs => Icon::Tag,
            Self::Files => Icon::Folder,
            Self::About => Icon::Info,
        }
    }

    /// Takes what is on this page from other preferences.
    fn copy(self, from: &Prefs, to: &mut Prefs) {
        match self {
            Self::Appearance => {
                (to.theme, to.accent, to.contrast) = (from.theme, from.accent, from.contrast);
                (to.density, to.scale, to.motion) = (from.density, from.scale, from.motion);
                to.reduce_transparency = from.reduce_transparency;
            }
            Self::Scene => {
                to.orthographic = from.orthographic;
                (to.classic_features, to.ramp) = (from.classic_features, from.ramp);
            }
            Self::Mouse => to.mouse = from.mouse,
            Self::Slicing => (to.auto_slice, to.step) = (from.auto_slice, from.step),
            Self::Dock => to.dock.clone_from(&from.dock),
            Self::Pins => to.pins.clone_from(&from.pins),
            Self::Costs => to.currency.clone_from(&from.currency),
            // What was collected there is forgotten one by one, and nothing about it is a choice.
            Self::Files | Self::About => {}
        }
    }

    /// Whether there is something to reset.
    pub fn is_changed(self, prefs: &Prefs) -> bool {
        let mut usual = prefs.clone();
        self.copy(&Prefs::default(), &mut usual);
        usual != *prefs
    }

    pub fn reset(self, prefs: &mut Prefs) {
        self.copy(&Prefs::default(), prefs);
    }
}

/// The texts that come with the app, as far as they do: they are not there when it runs from its sources.
pub fn license_files() -> Vec<(&'static str, PathBuf)> {
    let Ok(app) = std::env::current_exe() else { return Vec::new() };
    let Some(folder) = app.parent() else { return Vec::new() };
    let folders = [folder.join("../Resources"), folder.to_owned()];
    let files = [("License", "LICENSE"), ("Licenses of the parts", "THIRD-PARTY.txt")];
    files
        .into_iter()
        .filter_map(|(name, file)| {
            let path = folders.iter().map(|folder| folder.join(file)).find(|path| path.is_file())?;
            Some((name, path))
        })
        .collect()
}

impl Workspace {
    /// Where preferences and presets are.
    pub fn data_folder(&self) -> &Path {
        self.shelf.data()
    }

    pub fn forget_known_files(&mut self) {
        self.prefs.known_files.clear();
    }

    /// Asks once more about presets of an earlier version.
    pub fn look_for_old_presets(&mut self) {
        let before = self.notes.len();
        self.prefs.asked_about_old_presets = false;
        self.offer_old_presets();
        if self.notes.len() == before {
            self.note(NoteKind::Info, "There are no presets of an earlier version", None);
        }
    }

    /// Moves a pinned setting by one place.
    pub fn step_pin(&mut self, setting: &Setting, by: isize) {
        let pins: Vec<_> = self.prefs.pins.settings().collect();
        let Some(at) = pins.iter().position(|one| one.id == setting.id && one.scope == setting.scope) else {
            return;
        };
        match at.checked_add_signed(by).filter(|to| *to < pins.len()) {
            Some(to) if to > at => self.prefs.pins.put_before(setting, pins.get(to + 1).copied()),
            Some(to) => self.prefs.pins.put_before(setting, Some(pins[to])),
            None => {}
        }
    }

    /// Moves something in a list by one place, for those who do not drag.
    pub fn step_dock_item(&mut self, item: DockItem, by: isize) {
        let at = self.prefs.dock.items().position(|one| one == item);
        if let Some(to) = at.and_then(|at| at.checked_add_signed(by)) {
            self.prefs.dock.put(item, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::catalogue::catalogue;
    use crate::state::customizing::{Accent, Contrast, Density, Dock, Pins};
    use crate::state::navigation::{Mouse, Scheme};
    use crate::state::prefs::{Motion, RampChoice, StepDetail, ThemeChoice};
    use crate::state::workspace::tests::workspace;

    fn changed() -> Prefs {
        let (mut dock, mut pins) = (Dock::default(), Pins::default());
        dock.toggle(DockItem::Paint);
        pins.toggle(catalogue().get("wall.loops").unwrap());
        Prefs {
            theme: ThemeChoice::Dark,
            accent: Accent::Teal,
            contrast: Contrast::Increased,
            density: Density::Compact,
            scale: 1.5,
            motion: Motion::Reduced,
            reduce_transparency: true,
            mouse: Mouse::like(Scheme::Blender),
            pins,
            dock,
            currency: "kr".into(),
            orthographic: true,
            classic_features: true,
            ramp: RampChoice::Cividis,
            auto_slice: true,
            step: StepDetail { split: true, ..StepDetail::default() },
            ..Prefs::default()
        }
    }

    #[test]
    fn pins_and_tools_move_one_place_at_a_time() {
        let mut w = workspace();
        let settings = ["wall.loops", "layer.height"].map(|name| catalogue().get(name).unwrap());
        settings.into_iter().for_each(|setting| w.prefs.pins.toggle(setting));
        let names = |w: &Workspace| w.prefs.pins.settings().map(|one| one.name).collect::<Vec<_>>();
        w.step_pin(settings[0], 1);
        assert_eq!(names(&w), ["layer.height", "wall.loops"]);
        w.step_pin(settings[0], 1);
        w.step_pin(settings[0], -1);
        assert_eq!(names(&w), ["wall.loops", "layer.height"]);
        let first = w.prefs.dock.items().next().unwrap();
        w.step_dock_item(first, -1);
        w.step_dock_item(first, 1);
        assert_eq!(w.prefs.dock.items().nth(1), Some(first));
    }

    #[test]
    fn looking_for_old_presets_always_has_an_answer() {
        let mut w = workspace();
        w.look_for_old_presets();
        assert_eq!(w.notes.len(), 1);
    }

    #[test]
    fn each_page_resets_its_own_and_all_of_them_everything() {
        let mut prefs = changed();
        for (count, page) in PreferencesPage::ALL.into_iter().enumerate().take(7) {
            assert!(page.is_changed(&prefs), "{}", page.label());
            page.reset(&mut prefs);
            assert!(!page.is_changed(&prefs));
            let others = &PreferencesPage::ALL[count + 1..7];
            assert!(others.iter().all(|page| page.is_changed(&prefs)), "{}", page.label());
        }
        assert_eq!(prefs, Prefs::default());
    }
}
