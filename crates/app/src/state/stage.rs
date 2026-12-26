//! What is on show: the place, the page of the inspector, the sheet, and which panels are open. Views draw this; everything
//! else says what it wants to be seen with [`Workspace::show`], never where that is drawn.

use rslicer_config::OptionId;
use serde::{Deserialize, Serialize};

use super::catalogue::Scope;
use super::command::Command;
use super::section::Section;
use super::settings_list::Target;
use super::workspace::{Tool, Workspace};

/// Where the user is. The first two are views of the project; the last one works without any project.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Place {
    #[default]
    Prepare,
    Preview,
    Printers,
}

impl Place {
    pub const ALL: [Self; 3] = [Self::Prepare, Self::Preview, Self::Printers];

    pub fn label(self) -> &'static str {
        match self {
            Self::Prepare => "Prepare",
            Self::Preview => "Preview",
            Self::Printers => "Printers",
        }
    }

    pub fn is_of_project(self) -> bool {
        self != Self::Printers
    }
}

/// What the Library sheet lists.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LibraryTab {
    Printers,
    Filaments,
    Quality,
    /// Those of others.
    Libraries,
}

impl LibraryTab {
    pub const ALL: [Self; 4] = [Self::Printers, Self::Filaments, Self::Quality, Self::Libraries];

    pub fn label(self) -> &'static str {
        match self {
            Self::Printers => "My printers",
            Self::Filaments => "Filaments",
            Self::Quality => "Quality",
            Self::Libraries => "Libraries",
        }
    }

    /// Whose presets it lists.
    pub fn scope(self) -> Option<Scope> {
        match self {
            Self::Printers => Some(Scope::Printer),
            Self::Filaments => Some(Scope::Filament),
            Self::Quality => Some(Scope::Print),
            Self::Libraries => None,
        }
    }

    pub fn of(scope: Scope) -> Self {
        match scope {
            Scope::Printer => Self::Printers,
            Scope::Filament => Self::Filaments,
            Scope::Print => Self::Quality,
        }
    }
}

/// A page that needs room, on top of the place.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sheet {
    Library(LibraryTab),
    Preferences,
    Calibrate,
    /// The G-code of the page of the inspector, with more room.
    Code,
    /// Nothing works before there is a printer.
    FirstRun,
    /// The same for one more printer.
    AddPrinter,
}

impl Sheet {
    pub fn title(self) -> &'static str {
        match self {
            Self::Library(_) => "Library",
            Self::Preferences => "Preferences",
            Self::Calibrate => "Calibrate",
            Self::Code => "Edit G-code",
            Self::FirstRun => "Choose your printer",
            Self::AddPrinter => "Add a printer",
        }
    }
}

/// What the inspector shows on top of its usual content, which is the settings of the project, or the sections of a printer.
/// All but the settings have a title and a way back.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum InspectorPage {
    Settings,
    Problems,
    /// Sending a print.
    Send,
    /// Keeping the changes of a preset as a new one.
    SavePreset(Scope, usize),
    /// Where the value of a setting is from.
    Provenance(Target, OptionId),
    /// A setting with text over several lines.
    Text(Target, OptionId),
    /// The options of the tool in use that its strip has no room for.
    Tool,
}

impl InspectorPage {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Problems => "Problems",
            Self::Send => "Send",
            Self::Tool => "Options",
            Self::SavePreset(..) => "Save as preset",
            Self::Provenance(..) => "Where this value is from",
            Self::Text(_, id) => super::catalogue::catalogue().find(*id).map_or(id.name(), |s| &s.title),
        }
    }

    /// Whether it says something about the plate, which Printers does not show.
    fn needs_project(&self) -> bool {
        matches!(self, Self::Settings | Self::Problems | Self::Send | Self::Tool)
    }
}

/// What Printers shows.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum PrinterPage {
    /// All printers, or the only one.
    #[default]
    Overview,
    /// By [`PrinterEntry::id`](super::workspace::PrinterEntry::id).
    One(String),
    /// Looking for a new one.
    Adding,
    /// Setting up or changing a connection.
    Connection,
}

/// Something the user wants to see.
#[derive(Clone, PartialEq, Debug)]
pub enum Surface {
    Place(Place),
    Page(InspectorPage),
    Sheet(Sheet),
    Printer(PrinterPage),
}

/// See [`Workspace::lasting`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lasting {
    Section(Section),
    Overhangs,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Inspector,
}

/// A panel at the side of the window.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    pub open: bool,
    pub width: f32,
}

impl Default for Panel {
    fn default() -> Self {
        Self { open: true, width: 0.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Panels {
    pub left: Panel,
    pub inspector: Panel,
}

impl Default for Panels {
    fn default() -> Self {
        let panel = |side: Side| Panel { open: true, width: side.usual_width() };
        Self { left: panel(Side::Left), inspector: panel(Side::Inspector) }
    }
}

impl Panels {
    pub fn side(&self, side: Side) -> &Panel {
        match side {
            Side::Left => &self.left,
            Side::Inspector => &self.inspector,
        }
    }

    fn side_mut(&mut self, side: Side) -> &mut Panel {
        match side {
            Side::Left => &mut self.left,
            Side::Inspector => &mut self.inspector,
        }
    }
}

impl Side {
    pub fn usual_width(self) -> f32 {
        match self {
            Self::Left => 248.0,
            Self::Inspector => 320.0,
        }
    }

    pub fn widths(self) -> std::ops::RangeInclusive<f32> {
        match self {
            Self::Left => 200.0..=360.0,
            Self::Inspector => 280.0..=480.0,
        }
    }
}

/// How each place was left, kept between sessions.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub prepare: Panels,
    pub preview: Panels,
    pub printers: Panels,
}

impl Layout {
    pub fn of(&self, place: Place) -> &Panels {
        match place {
            Place::Prepare => &self.prepare,
            Place::Preview => &self.preview,
            Place::Printers => &self.printers,
        }
    }

    pub fn of_mut(&mut self, place: Place) -> &mut Panels {
        match place {
            Place::Prepare => &mut self.prepare,
            Place::Preview => &mut self.preview,
            Place::Printers => &mut self.printers,
        }
    }

    /// Widths that can be used, also if the file with the preferences was edited.
    pub fn mend(&mut self) {
        for place in Place::ALL {
            for side in [Side::Left, Side::Inspector] {
                let panel = self.of_mut(place).side_mut(side);
                let (least, most) = side.widths().into_inner();
                let width = if panel.width.is_finite() { panel.width } else { 0.0 };
                panel.width = if width <= 0.0 { side.usual_width() } else { width.clamp(least, most) };
            }
        }
    }
}

/// In windows narrower than this the G-code takes the place of the inspector.
const CROWDED: f32 = 1300.0;
/// Windows narrower than this fold the left panel by themselves.
const NARROW: f32 = 1180.0;
/// Windows narrower than this have room for one panel only.
const TIGHT: f32 = 780.0;
/// How often a word says how to get back from the focus mode.
const HINTS: u32 = 3;

#[derive(Debug, Default)]
pub struct Stage {
    place: Place,
    /// The view of the project that was last in use, for coming back from Printers.
    view: Place,
    /// Pages on top of the settings, the last one on show: of the project, and of Printers.
    pages: [Vec<InspectorPage>; 2],
    sheet: Option<Sheet>,
    printer: PrinterPage,
    /// What Printers showed before a printer was added or a connection changed.
    before_adding: PrinterPage,
    /// Printers was opened in order to send this print.
    is_for_print: bool,
    /// The first run went to look for the printer on the network.
    pub(super) is_first_run: bool,
    is_focused: bool,
    /// Has no room for the G-code beside an inspector.
    is_crowded: bool,
    is_narrow: bool,
    is_tight: bool,
    /// The user opened the left panel although the window is narrow.
    has_left: bool,
}

impl Stage {
    pub fn place(&self) -> Place {
        self.place
    }

    /// The view of the project: Printers does not change it.
    pub fn view(&self) -> Place {
        self.view
    }

    pub fn page(&self) -> &InspectorPage {
        self.stack().last().unwrap_or(&InspectorPage::Settings)
    }

    pub fn sheet(&self) -> Option<Sheet> {
        self.sheet
    }

    pub fn printer(&self) -> &PrinterPage {
        &self.printer
    }

    /// All panels but the primary button are hidden.
    pub fn is_focused(&self) -> bool {
        self.is_focused
    }

    fn stack(&self) -> &Vec<InspectorPage> {
        &self.pages[usize::from(!self.place.is_of_project())]
    }

    fn stack_mut(&mut self) -> &mut Vec<InspectorPage> {
        &mut self.pages[usize::from(!self.place.is_of_project())]
    }

    pub(super) fn go(&mut self, place: Place) {
        self.place = place;
        if place.is_of_project() {
            self.view = place;
            self.is_for_print = false;
            self.is_first_run = false;
        }
    }

    /// Puts a page on top. One that is there already comes back to the top without what was above it.
    fn push(&mut self, page: InspectorPage) {
        if page.needs_project() && !self.place.is_of_project() {
            self.go(self.view);
        }
        let stack = self.stack_mut();
        if page == InspectorPage::Settings {
            return stack.clear();
        }
        match stack.iter().position(|known| *known == page) {
            Some(at) => stack.truncate(at + 1),
            None => stack.push(page),
        }
    }

    /// What was open about a project that is gone.
    pub(super) fn forget_project(&mut self) {
        self.pages = Default::default();
        self.is_for_print = false;
    }
}

impl Workspace {
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// Whether the project is shown as toolpaths, as far as there are any.
    pub fn shows_toolpaths(&self) -> bool {
        self.stage.view == Place::Preview
    }

    /// Whether the G-code stands beside the toolpaths.
    pub fn shows_code(&self) -> bool {
        self.stage.place == Place::Preview && self.layers.shows_gcode && self.shows_toolpaths()
    }

    /// Whether the curve of layer heights stands beside the plate.
    pub fn shows_curve(&self) -> bool {
        self.tool == Tool::Layers && self.ladder.as_ref().is_some_and(|ladder| ladder.top() > 0.0)
    }

    /// What changes how the scene looks for as long as it is on, whatever else is done.
    pub fn lasting(&self) -> Vec<Lasting> {
        let overhangs =
            self.is_on(Command::Overhangs) && self.stage.place == Place::Prepare && !self.is_viewing();
        let all = [
            self.section().filter(|_| self.stage.place.is_of_project()).map(Lasting::Section),
            overhangs.then_some(Lasting::Overhangs),
        ];
        all.into_iter().flatten().collect()
    }

    /// Whether the toolpaths on show are those of an earlier version, with no newer ones on their way.
    pub fn shows_old_toolpaths(&self) -> bool {
        let plate = self.plate();
        self.stage.place == Place::Preview && self.is_stale(plate) && !self.is_slicing(plate)
    }

    /// Brings something into view, whatever hides it now.
    pub fn show(&mut self, surface: Surface) {
        match surface {
            Surface::Place(place) => {
                self.stage.sheet = None;
                if place == Place::Preview
                    && self.result(self.plate()).is_none()
                    && self.is_blocked(self.plate())
                {
                    // There would be nothing to see. This says why.
                    return self.show(Surface::Page(InspectorPage::Problems));
                }
                if place == Place::Prepare {
                    self.close_view();
                }
                self.stage.go(place);
                if place == Place::Preview && self.result(self.plate()).is_none() {
                    self.run(Command::Slice);
                }
            }
            Surface::Page(page) => {
                self.stage.sheet = None;
                self.stage.push(page);
                self.open_inspector();
            }
            Surface::Sheet(sheet) => {
                // Without a printer there is nothing to list yet.
                let is_first = self.needs_printer() && matches!(sheet, Sheet::Library(LibraryTab::Printers));
                self.stage.sheet = Some(if is_first { Sheet::FirstRun } else { sheet });
            }
            Surface::Printer(page) => {
                let is_for_print = page == PrinterPage::Adding && *self.stage.page() == InspectorPage::Send;
                self.stage.sheet = None;
                self.stage.go(Place::Printers);
                let is_step =
                    |page: &PrinterPage| matches!(page, PrinterPage::Adding | PrinterPage::Connection);
                if is_step(&page) && !is_step(&self.stage.printer) {
                    self.stage.before_adding = self.stage.printer.clone();
                }
                self.stage.printer = page;
                self.stage.is_for_print |= is_for_print;
                self.stage.is_focused = false;
            }
        }
    }

    /// For commands: what opens a sheet also closes it.
    pub(super) fn toggle_sheet(&mut self, sheet: Sheet) {
        if self.stage.sheet == Some(sheet) {
            self.close_sheet();
        } else {
            self.show(Surface::Sheet(sheet));
        }
    }

    /// Makes room for something in the inspector.
    fn open_inspector(&mut self) {
        self.stage.is_focused = false;
        self.stage.has_left &= !self.stage.is_tight;
        self.layers.shows_gcode &= !(self.stage.is_crowded && self.shows_code());
        if self.stage.is_tight && self.shows_curve() {
            self.put_tool_away();
        }
        self.prefs.layout.of_mut(self.stage.place).inspector.open = true;
    }

    /// One page back in the inspector. Returns whether there was one.
    pub fn back(&mut self) -> bool {
        self.stage.stack_mut().pop().is_some()
    }

    /// Returns whether there was one.
    pub fn close_sheet(&mut self) -> bool {
        self.stage.sheet.take().is_some()
    }

    /// Gives up adding a printer or changing its connection, and goes back to where that began.
    pub fn leave_adding(&mut self) {
        self.stage.printer = std::mem::take(&mut self.stage.before_adding);
        if self.stage.is_first_run {
            return self.leave_first_run();
        }
        if std::mem::take(&mut self.stage.is_for_print) {
            self.show(Surface::Page(InspectorPage::Send));
        }
    }

    /// The connection that was being set up works. If that was in order to print, the way leads back there.
    pub fn show_connected(&mut self, id: &str) {
        self.stage.printer = PrinterPage::One(id.into());
        if self.stage.is_first_run {
            return self.leave_first_run();
        }
        if std::mem::take(&mut self.stage.is_for_print) {
            self.show(Surface::Page(InspectorPage::Send));
        }
    }

    /// The first run ends with an empty plate, or with the question which printer it is if the printer did not say.
    fn leave_first_run(&mut self) {
        self.show(Surface::Place(Place::Prepare));
        if self.needs_printer() {
            self.show(Surface::Sheet(Sheet::FirstRun));
        }
    }

    // ---- Panels ----

    /// Tells how wide the window is, in points of the interface as it is scaled.
    pub fn fit_window(&mut self, width: f32) {
        self.leave_tool_page();
        self.stage.is_tight = width < TIGHT;
        self.stage.is_crowded = width < CROWDED;
        let is_narrow = width < NARROW;
        if is_narrow != self.stage.is_narrow {
            (self.stage.is_narrow, self.stage.has_left) = (is_narrow, false);
        }
    }

    /// The options of a tool go with the tool.
    fn leave_tool_page(&mut self) {
        if self.hint().is_none() || self.stage.place != Place::Prepare {
            self.stage.pages[0].retain(|page| *page != InspectorPage::Tool);
        }
    }

    /// How wide a panel is, or `None` while it is folded.
    pub fn panel(&self, side: Side) -> Option<f32> {
        let panel = self.prefs.layout.of(self.stage.place).side(side);
        let is_open = match side {
            Side::Left if self.stage.is_narrow => self.stage.has_left,
            Side::Inspector if self.stage.is_tight && self.stage.has_left => false,
            // The plate would have no room between the two.
            Side::Inspector if self.stage.is_crowded && self.shows_code() => false,
            Side::Inspector if self.stage.is_tight && self.shows_curve() => false,
            _ => panel.open,
        };
        (is_open && !self.stage.is_focused).then_some(panel.width)
    }

    /// Whether the inspector has anything to say here: among the printers it is about one of them.
    pub fn has_inspector(&self) -> bool {
        match self.stage.page() {
            InspectorPage::Settings if self.stage.place.is_of_project() => true,
            InspectorPage::Settings => self.shown_printer().is_some(),
            _ => true,
        }
    }

    /// Whether the inspector begins with what slicing came to, instead of with what to print with.
    pub fn shows_result(&self) -> bool {
        self.stage.place == Place::Preview || self.is_viewing()
    }

    pub fn toggle_panel(&mut self, side: Side) {
        let is_open = self.panel(side).is_none();
        self.stage.is_focused = false;
        if side == Side::Left && self.stage.is_narrow {
            // What fits in a narrow window says nothing about what is wanted in a wide one.
            self.stage.has_left = is_open;
        } else if side == Side::Inspector && is_open {
            self.open_inspector();
        } else {
            self.prefs.layout.of_mut(self.stage.place).side_mut(side).open = is_open;
        }
    }

    pub fn resize_panel(&mut self, side: Side, width: f32) {
        let (least, most) = side.widths().into_inner();
        if width.is_finite() {
            self.prefs.layout.of_mut(self.stage.place).side_mut(side).width = width.clamp(least, most);
        }
    }

    pub(super) fn toggle_focus(&mut self) {
        self.stage.is_focused = !self.stage.is_focused;
        if self.stage.is_focused {
            self.prefs.focus_hints = self.prefs.focus_hints.saturating_add(1).min(HINTS + 1);
        }
    }

    /// Whether to say how to get back.
    pub fn has_focus_hint(&self) -> bool {
        self.stage.is_focused && self.prefs.focus_hints <= HINTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::prefs::Prefs;
    use crate::state::workspace::tests::{settle, with_prefs, workspace};

    #[test]
    fn printers_is_a_place_that_leaves_the_project_as_it_is() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Preview);
        settle(&mut w);
        assert!(w.shows_toolpaths() && w.is_sliced(w.plate()), "Preview slices what is not sliced yet");
        w.run(Command::Printers);
        assert!(w.stage().place() == Place::Printers && w.shows_toolpaths());
        assert!(!w.can(Command::Delete) && !w.can(Command::Move), "nothing is selected there");
        w.run(Command::Print);
        assert_eq!((w.stage().place(), w.stage().page()), (Place::Preview, &InspectorPage::Send));
        w.run(Command::Move);
        assert_eq!((w.stage().place(), w.tool), (Place::Prepare, Tool::Move));
    }

    #[test]
    fn a_plate_that_cannot_be_sliced_shows_why_instead_of_an_empty_preview() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.set_setting(&Target::Print, "layer.height", Some("0"), None);
        settle(&mut w);
        w.run(Command::Preview);
        assert_eq!((w.stage().place(), w.stage().page()), (Place::Prepare, &InspectorPage::Problems));
    }

    #[test]
    fn printers_needs_no_project_and_no_printer_preset() {
        let mut w = with_prefs(Prefs::default());
        assert!(w.can(Command::Printers) && w.can(Command::Preview));
        w.run(Command::Printers);
        assert_eq!(w.stage().place(), Place::Printers);
        w.run(Command::Preview);
        assert_eq!(w.stage().place(), Place::Preview);
        w.run(Command::Library);
        assert_eq!(w.stage().sheet(), Some(Sheet::FirstRun));
    }

    #[test]
    fn pages_lie_on_top_of_each_other_and_open_the_inspector() {
        let mut w = workspace();
        w.toggle_panel(Side::Inspector);
        assert_eq!(w.panel(Side::Inspector), None);
        let id = rslicer_config::keys::WALL_LOOPS.id;
        let origin = InspectorPage::Provenance(Target::Print, id);
        w.show(Surface::Page(InspectorPage::Problems));
        w.show(Surface::Page(origin.clone()));
        assert!(w.panel(Side::Inspector).is_some());
        w.show(Surface::Page(origin));
        assert!(w.back() && *w.stage().page() == InspectorPage::Problems, "shown twice, but there once");
        assert!(w.back() && !w.back());
        assert_eq!(*w.stage().page(), InspectorPage::Settings);
        w.show(Surface::Page(InspectorPage::Send));
        w.run(Command::New);
        assert_eq!(*w.stage().page(), InspectorPage::Settings, "it was about another project");
    }

    #[test]
    fn adding_a_printer_in_order_to_print_leads_back() {
        let mut w = workspace();
        w.show(Surface::Page(InspectorPage::Send));
        w.show(Surface::Printer(PrinterPage::Adding));
        w.show(Surface::Printer(PrinterPage::Connection));
        w.show_connected("new");
        assert_eq!((w.stage().place(), w.stage().page()), (Place::Prepare, &InspectorPage::Send));
        // Also without a printer.
        w.show(Surface::Printer(PrinterPage::Adding));
        w.escape();
        assert_eq!((w.stage().place(), w.stage().page()), (Place::Prepare, &InspectorPage::Send));
        w.show(Surface::Printer(PrinterPage::One("other".into())));
        w.show(Surface::Printer(PrinterPage::Adding));
        w.show(Surface::Printer(PrinterPage::Connection));
        w.leave_adding();
        assert_eq!(*w.stage().printer(), PrinterPage::One("other".into()), "where it began");
        w.show(Surface::Page(InspectorPage::Send));
        // Not if the user went elsewhere in between, or just adds one.
        w.show(Surface::Printer(PrinterPage::Adding));
        w.run(Command::Prepare);
        w.run(Command::Printers);
        w.show_connected("new");
        assert_eq!(w.stage().place(), Place::Printers);
        w.show(Surface::Page(InspectorPage::Settings));
        w.show(Surface::Printer(PrinterPage::Adding));
        w.show_connected("new");
        assert_eq!(
            (w.stage().place(), w.stage().printer()),
            (Place::Printers, &PrinterPage::One("new".into()))
        );
    }

    #[test]
    fn each_place_remembers_its_panels_and_narrow_windows_fold_the_left_one() {
        let mut w = workspace();
        w.run(Command::LeftPanel);
        w.resize_panel(Side::Inspector, 9000.0);
        assert_eq!((w.panel(Side::Left), w.panel(Side::Inspector)), (None, Some(480.0)));
        w.run(Command::Printers);
        assert_eq!((w.panel(Side::Left), w.panel(Side::Inspector)), (Some(248.0), Some(320.0)));
        let before = w.prefs.layout;
        w.fit_window(1100.0);
        assert_eq!(w.panel(Side::Left), None);
        w.run(Command::LeftPanel);
        assert!(w.panel(Side::Left).is_some(), "it can be opened all the same");
        w.fit_window(700.0);
        assert!(w.panel(Side::Left).is_some() && w.panel(Side::Inspector).is_none(), "one at a time");
        w.run(Command::FindSetting);
        assert!(w.panel(Side::Left).is_none() && w.panel(Side::Inspector).is_some());
        w.fit_window(1400.0);
        w.fit_window(1100.0);
        assert_eq!(w.panel(Side::Left), None);
        assert_eq!(w.prefs.layout, before);
    }

    #[test]
    fn in_a_narrow_window_the_code_takes_the_place_of_the_inspector() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Preview);
        settle(&mut w);
        w.fit_window(1400.0);
        w.run(Command::GcodeText);
        assert!(w.shows_code() && w.panel(Side::Inspector).is_some(), "there is room for both");
        w.fit_window(1000.0);
        assert!(w.shows_code() && w.panel(Side::Inspector).is_none());
        w.show(Surface::Page(InspectorPage::Problems));
        assert!(!w.shows_code() && w.panel(Side::Inspector).is_some(), "what was asked for last is there");
        w.run(Command::GcodeText);
        w.run(Command::Prepare);
        assert!(w.panel(Side::Inspector).is_some(), "only beside the code");
    }

    #[test]
    fn focus_hides_the_panels_until_something_has_to_be_seen() {
        let mut w = workspace();
        for time in 1..=5 {
            w.run(Command::Focus);
            assert!(w.panel(Side::Left).is_none() && w.panel(Side::Inspector).is_none());
            assert_eq!(w.has_focus_hint(), time <= HINTS);
            w.escape();
            assert!(!w.stage().is_focused() && w.panel(Side::Left).is_some());
        }
        w.run(Command::Focus);
        w.run(Command::FindSetting);
        assert!(w.panel(Side::Inspector).is_some());
    }

    #[test]
    fn escape_closes_the_most_local_thing() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Move);
        w.show(Surface::Page(InspectorPage::Problems));
        w.run(Command::Preferences);
        w.escape();
        assert_eq!((w.stage().sheet(), w.stage().page()), (None, &InspectorPage::Problems));
        w.escape();
        assert_eq!((w.stage().page(), w.tool), (&InspectorPage::Settings, Tool::Move));
        w.escape();
        assert!(w.tool == Tool::Select && !w.selection.is_empty());
        w.escape();
        assert!(w.selection.is_empty());
    }

    #[test]
    fn widths_from_an_edited_file_are_mended() {
        let mut layout = Layout::default();
        (layout.prepare.left.width, layout.preview.inspector.width) = (9000.0, f32::NAN);
        layout.printers.left.width = 0.0;
        layout.mend();
        assert_eq!((layout.prepare.left.width, layout.preview.inspector.width), (360.0, 320.0));
        assert_eq!(layout.printers.left.width, 248.0);
    }
}
