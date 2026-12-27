//! The pages of the preferences: what is on each, and how it was in the beginning.

use std::path::{Path, PathBuf};

use rslicer_ui::{Icon, fuzzy};

use super::catalog::Setting;
use super::customizing::DockItem;
use super::prefs::Prefs;
use super::stage::{Sheet, Surface};
use super::workspace::{NoteKind, REPOSITORY, Workspace};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PreferencesPage {
    #[default]
    General,
    Appearance,
    Scene,
    Mouse,
    Dock,
    Pins,
    Shortcuts,
    About,
}

/// What is on show in the preferences.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PreferencesView {
    pub page: PreferencesPage,
    /// What is looked for among them.
    pub query: String,
    /// The one that was found and is shown now.
    pub sought: Option<&'static str>,
}

/// A line on one of the pages, to be found by its name or by other words.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Preference {
    pub page: PreferencesPage,
    pub name: &'static str,
    words: &'static str,
}

const fn on(page: PreferencesPage, name: &'static str, words: &'static str) -> Preference {
    Preference { page, name, words }
}

/// Everything that can be found, by page.
pub const PREFERENCES: [Preference; 29] = {
    use PreferencesPage::*;
    [
        on(General, "Slice automatically", "auto background live"),
        on(General, "Currency", "cost price money unit"),
        on(General, "Check for updates", "new version release upgrade automatic internet"),
        on(General, "Recent files", "history clear"),
        on(General, "Trusted files", "security safety G-code"),
        on(General, "Presets from an earlier version", "import migrate"),
        on(General, "Maximum deviation", "step cad import tolerance linear"),
        on(General, "Maximum angle", "step cad import tolerance angular"),
        on(General, "Split solids into parts", "step cad import"),
        on(Appearance, "Theme", "dark light mode color"),
        on(Appearance, "Accent", "color highlight"),
        on(Appearance, "Contrast", "accessibility"),
        on(Appearance, "Reduce transparency", "solid panels glass accessibility"),
        on(Appearance, "Row height", "density compact comfortable"),
        on(Appearance, "Interface scale", "zoom size font text larger smaller"),
        on(Appearance, "Animation", "motion"),
        on(Scene, "Projection", "camera perspective parallel orthographic"),
        on(Scene, "Toolpath colors", "features palette color blind"),
        on(Scene, "Scale colors", "speed flow temperature ramp viridis color blind"),
        on(Mouse, "Works like", "navigation camera orca bambu cura blender fusion solidworks"),
        on(Mouse, "Zoom to the pointer", "cursor"),
        on(Mouse, "Reverse zoom", "scroll wheel direction invert"),
        on(Mouse, "Zoom with two fingers", "trackpad scroll"),
        on(Dock, "In the dock", "tools toolbar order customize"),
        on(Dock, "Under More", "tools toolbar hidden"),
        on(Pins, "Pinned settings", "favorites essentials"),
        on(Shortcuts, "Keyboard shortcuts", "keys hotkeys bindings"),
        on(About, "Version", "about license open source agpl orcaslicer"),
        on(About, "Data folder", "profiles presets configuration where"),
    ]
};

impl PreferencesPage {
    pub const ALL: [Self; 8] = [
        Self::General,
        Self::Appearance,
        Self::Scene,
        Self::Mouse,
        Self::Dock,
        Self::Pins,
        Self::Shortcuts,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Scene => "Scene",
            Self::Mouse => "Mouse and navigation",
            Self::Dock => "Tool dock",
            Self::Pins => "Pinned settings",
            Self::Shortcuts => "Keyboard shortcuts",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Palette,
            Self::Scene => Icon::Orbit,
            Self::Mouse => Icon::Mouse,
            Self::Dock => Icon::Hammer,
            Self::Pins => Icon::Pin,
            Self::Shortcuts => Icon::Keyboard,
            Self::About => Icon::Info,
        }
    }

    /// Takes what is on this page from other preferences.
    fn copy(self, from: &Prefs, to: &mut Prefs) {
        match self {
            // What was collected about files is forgotten one by one, and nothing about it is a choice.
            Self::General => {
                to.auto_slice = from.auto_slice;
                to.currency.clone_from(&from.currency);
                to.step = from.step;
                to.checks_for_updates = from.checks_for_updates;
            }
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
            Self::Dock => to.dock.clone_from(&from.dock),
            Self::Pins => to.pins.clone_from(&from.pins),
            Self::Shortcuts => to.shortcuts.clone_from(&from.shortcuts),
            Self::About => {}
        }
    }

    /// Whether there is something to reset.
    pub fn is_changed(self, prefs: &Prefs) -> bool {
        let mut usual = prefs.clone();
        self.copy(&Prefs::default(), &mut usual);
        usual != *prefs
    }

    fn reset(self, prefs: &mut Prefs) {
        self.copy(&Prefs::default(), prefs);
    }
}

/// Something to read about the app.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reading {
    File(PathBuf),
    Web(&'static str),
}

/// The source, the license and those of the parts. The files are not there when the app runs from its
/// sources: the license is on the web as well.
pub fn readings() -> Vec<(&'static str, Reading)> {
    let app = std::env::current_exe().ok();
    let folder = app.as_deref().and_then(Path::parent);
    let find = |file: &str| {
        let folder = folder?;
        let mut places = [folder.join("../Resources").join(file), folder.join(file)].into_iter();
        places.find(|path| path.is_file()).map(Reading::File)
    };
    let license = find("LICENSE").unwrap_or(Reading::Web("https://www.gnu.org/licenses/agpl-3.0.html"));
    let parts = find("THIRD-PARTY.txt").map(|file| ("Licenses of the parts", file));
    let source = Reading::Web(REPOSITORY);
    [Some(("Source code", source)), Some(("License", license)), parts].into_iter().flatten().collect()
}

impl PreferencesView {
    /// What matches, the best first.
    pub fn found(&self) -> Vec<Preference> {
        let score = |one: &Preference| fuzzy::score_with(&self.query, one.name, one.words);
        let mut found: Vec<_> = PREFERENCES.into_iter().filter_map(|one| Some((score(&one)?, one))).collect();
        found.sort_by_key(|(score, _)| -score);
        found.into_iter().map(|(_, one)| one).collect()
    }

    pub fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }
}

impl Workspace {
    /// Opens a page of the preferences.
    pub fn show_preferences(&mut self, page: PreferencesPage) {
        self.stop_recording();
        self.preferences = PreferencesView { page, ..PreferencesView::default() };
        self.show(Surface::Sheet(Sheet::Preferences));
    }

    /// Shows what the search found, by its place in the list: the best at once, any other when it is chosen.
    pub fn show_found_preference(&mut self, index: usize) {
        let found = if self.preferences.is_searching() { self.preferences.found() } else { Vec::new() };
        self.preferences.sought = found.get(index).map(|one| one.name);
        if let Some(one) = found.get(index) {
            self.stop_recording();
            self.preferences.page = one.page;
        }
    }

    pub fn reset_preferences(&mut self, page: PreferencesPage) {
        if page == PreferencesPage::Shortcuts {
            self.stop_recording();
            self.restore_shortcuts();
        }
        let mut prefs = self.prefs.clone();
        page.reset(&mut prefs);
        self.set_prefs(prefs);
    }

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
    use crate::state::catalog::catalog;
    use crate::state::customizing::{Accent, Contrast, Density, Dock, Pins};
    use crate::state::navigation::{Mouse, Scheme};
    use crate::state::prefs::{Motion, RampChoice, StepDetail, ThemeChoice};
    use crate::state::workspace::tests::workspace;

    fn changed() -> Prefs {
        let (mut dock, mut pins) = (Dock::default(), Pins::default());
        dock.toggle(DockItem::Paint);
        pins.toggle(catalog().get("wall.loops").unwrap());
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
            checks_for_updates: false,
            step: StepDetail { split: true, ..StepDetail::default() },
            ..Prefs::default()
        }
    }

    #[test]
    fn pins_and_tools_move_one_place_at_a_time() {
        let mut w = workspace();
        let settings = ["wall.loops", "layer.height"].map(|name| catalog().get(name).unwrap());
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
    fn preferences_are_found_by_other_words() {
        let mut w = workspace();
        w.show_preferences(PreferencesPage::About);
        for (query, name, page) in [
            ("dark", "Theme", PreferencesPage::Appearance),
            ("invert", "Reverse zoom", PreferencesPage::Mouse),
            ("cost", "Currency", PreferencesPage::General),
            ("hotkeys", "Keyboard shortcuts", PreferencesPage::Shortcuts),
        ] {
            w.preferences.query = query.into();
            w.show_found_preference(0);
            assert_eq!((w.preferences.sought, w.preferences.page), (Some(name), page));
        }
        w.preferences.query = "zebra".into();
        w.show_found_preference(0);
        assert_eq!((w.preferences.sought, w.preferences.page), (None, PreferencesPage::Shortcuts), "stays");
        for page in PreferencesPage::ALL {
            assert!(PREFERENCES.iter().any(|one| one.page == page), "{}", page.label());
        }
    }

    #[test]
    fn looking_for_old_presets_always_has_an_answer() {
        let mut w = workspace();
        w.look_for_old_presets();
        assert_eq!(w.notes.len(), 1);
    }

    #[test]
    fn each_page_resets_its_own_and_all_of_them_everything() {
        // Without the shortcuts, which have their own test, and the page about the app.
        const CHOICES: usize = PreferencesPage::ALL.len() - 2;
        let mut prefs = changed();
        for (count, page) in PreferencesPage::ALL.into_iter().enumerate().take(CHOICES) {
            assert!(page.is_changed(&prefs), "{}", page.label());
            page.reset(&mut prefs);
            assert!(!page.is_changed(&prefs));
            let others = &PreferencesPage::ALL[count + 1..CHOICES];
            assert!(others.iter().all(|page| page.is_changed(&prefs)), "{}", page.label());
        }
        assert_eq!(prefs, Prefs::default());
    }
}
