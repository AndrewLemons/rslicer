//! The interface. [`shell`] says where each region goes; each region lives in its own file and talks to the [`Workspace`]
//! only.

mod dialogs;
mod dock;
mod images;
mod inspector;
mod keys;
mod left;
mod menus;
mod palette;
mod pickers;
mod printers;
mod sheets;
mod shell;
mod stage;
mod top;
mod visit;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Id, Key, Modifiers, Rect, Stroke, Ui, vec2};
use egui_wgpu::RenderState;
use rslicer_presets::sources::NewLibrary;
use rslicer_presets::{Kind, LibraryId, Offers, PresetKey};
use rslicer_ui::theme::{self, Colors, radius, size, space};
use rslicer_ui::{
    Icon, MenuItem, ScrollArea, Surface, Toast, ToastKind, Toasts, Type, icon_button, shortcut_text,
};

use self::shell::{Layout, Slot};
use crate::printers::Printers;
use crate::state::command::Command;
use crate::state::customizing::SystemTaste;
use crate::state::primary::Primary;
use crate::state::stage::Side;
use crate::state::tone::Tone;
pub use crate::state::units::duration;
use crate::state::workspace::{Moment, Note, NoteAction, NoteKind, Pending, Request, Workspace};

/// Jobs for the operating system, done by [`crate::app`].
#[derive(Clone, Debug)]
pub enum SystemRequest {
    Open,
    Import,
    SaveProject,
    SaveGcode,
    /// A file to print.
    PickPrint,
    Drawing,
    /// With `true`, the file needs nothing else.
    ExportPreset(Kind, PresetKey, bool),
    ImportPresets,
    /// The folder of a library that somebody made.
    AddLibrary,
    /// Where to make a library.
    CreateLibrary(NewLibrary),
    /// Where to put the archive of a library.
    PublishLibrary(PathBuf, Option<LibraryId>),
    /// Takes over an installation: one in its usual place, or one the user points at.
    ImportInstallation(Option<&'static str>),
    Minimize,
    FullScreen,
    Quit,
}

/// Where the window buttons of macOS go, which lie in the Project capsule: how far to the right they move, and how far below
/// the top of the window their middle is.
pub const WINDOW_BUTTONS: egui::Vec2 = vec2(space::GAP, space::GAP + size::CAPSULE / 2.0);

/// What F6 goes through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Region {
    Left,
    Stage,
    Dock,
    Inspector,
    Next,
}

pub struct Shell {
    pub workspace: Workspace,
    pub printers: Printers,
    /// Space for the window buttons that macOS draws over the Project capsule.
    pub title_inset: f32,
    /// False where the system shows a menu bar.
    pub menu_button: bool,
    pub taste: SystemTaste,
    pub system: Vec<SystemRequest>,
    /// The window is to be closed, unless something would be lost.
    pub wants_quit: bool,
    /// Chosen in the menu bar.
    commands: Vec<Command>,
    /// What was at the right in the last frame.
    followed: sheets::Followed,
    /// When the panels were last made for another project.
    project: Moment,
    toasts: Toasts<(Moment, NoteAction)>,
    palette: palette::PaletteView,
    viewport: stage::ViewportPanel,
    settings: inspector::SettingsPanel,
    left: left::LeftPanel,
    /// What can be chosen, as lists. Made anew when the offers change.
    rows: (Option<(Arc<Offers>, Vec<PresetKey>)>, Arc<pickers::Rows>),
    sheets: sheets::Sheets,
    /// The name of the project while it is being changed, and whether the field has yet to get the focus.
    renaming: Option<(String, bool)>,
    /// The first control of each [`Region`] that is on show.
    regions: [Option<Id>; 5],
    region: usize,
    /// The strip above the dock, if something is in it.
    strip: Option<Rect>,
    /// What the primary button does in this frame, and since when.
    next: Option<Primary>,
    next_since: f64,
    sheet_visit: visit::Visit,
    page_visit: visit::Visit,
}

impl Shell {
    pub fn new(workspace: Workspace, printers: Printers, render: RenderState) -> Self {
        Self {
            viewport: stage::ViewportPanel::new(render, &workspace),
            workspace,
            printers,
            title_inset: 0.0,
            menu_button: true,
            taste: SystemTaste::default(),
            system: Vec::new(),
            wants_quit: false,
            commands: Vec::new(),
            followed: Default::default(),
            project: Moment::default(),
            toasts: Toasts::default(),
            palette: Default::default(),
            settings: inspector::SettingsPanel::default(),
            left: left::LeftPanel::default(),
            rows: Default::default(),
            sheets: sheets::Sheets::default(),
            renaming: None,
            regions: Default::default(),
            region: 0,
            strip: None,
            next: None,
            next_since: f64::NEG_INFINITY,
            sheet_visit: Default::default(),
            page_visit: Default::default(),
        }
    }

    pub fn viewport(&mut self) -> &mut stage::ViewportPanel {
        &mut self.viewport
    }

    pub fn find_setting(&mut self, query: &str) {
        self.workspace.settings.query = query.into();
    }

    pub fn open_files(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            self.workspace.open(&path, None);
        }
    }

    /// Makes a drawing solid, on the selected model if there is one.
    pub fn draw(&mut self, path: &Path) {
        let sight = self.sight();
        self.workspace.begin_drawing(path, sight);
    }

    /// Whether nothing would be lost, neither unsaved work nor a file on its way.
    pub fn is_safe_to_quit(&self) -> bool {
        self.workspace.is_safe_to_quit(&self.printers)
    }

    /// Runs a command that does not come from the window itself, as soon as what is being typed counts.
    pub fn command(&mut self, command: Command) {
        self.commands.push(command);
    }

    fn run_commands(&mut self, ctx: &egui::Context) {
        if self.commands.is_empty() && !self.wants_quit || rslicer_ui::finish_typing(ctx) {
            return;
        }
        if std::mem::take(&mut self.wants_quit) {
            // Answers itself if nothing would be lost.
            self.workspace.ask(Pending::Quit);
        }
        for command in std::mem::take(&mut self.commands) {
            // A question is about how things are now.
            if !self.workspace.is_asking() && !self.workspace.is_covered(command) {
                if !self.finds_objects(ctx, command) {
                    self.workspace.run(command);
                }
                self.drain();
            }
        }
    }

    /// Whether the next keys are a new shortcut, for no command to take.
    pub fn is_recording(&self) -> bool {
        self.workspace.recording().is_some()
    }

    /// What was open in the panels belongs to a project that is gone. Its numbers now stand for other things.
    fn follow_project(&mut self, ctx: &egui::Context) {
        if !self.workspace.is_open(self.project) {
            self.project = self.workspace.moment();
            rslicer_ui::drop_typing(ctx);
            self.renaming = None;
            self.workspace.calibrating = Default::default();
            self.palette.close();
        }
    }

    /// Instead of [`Shell::ui`] while nobody can see the window: jobs still end, copies of unsaved work are still made, and
    /// files still arrive at printers, but nothing plays and no camera is watched.
    pub fn work_unseen(&mut self, ctx: &egui::Context) {
        self.workspace.is_hidden = true;
        self.workspace.stop_playing();
        if let Some(wait) = self.workspace.tick() {
            ctx.request_repaint_after(wait);
        }
        self.workspace.follow_printers(&mut self.printers);
        if self.printers.is_watching() {
            // Its connection closes a little later.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.workspace.is_hidden = false;
        theme::track_focus_source(&ctx);
        theme::set_reduced_motion(&ctx, self.workspace.prefs.reduces_motion(&self.taste));
        if self.workspace.photographer.is_none() {
            self.workspace.photographer = self.viewport.studio().map(|studio| Arc::new(studio) as _);
        }
        if let Some(wait) = self.workspace.tick() {
            ctx.request_repaint_after(wait);
        }
        self.run_commands(&ctx);
        self.follow_project(&ctx);
        self.workspace.follow_printers(&mut self.printers);
        if self.workspace.shows_printers()
            && let Some(wait) = self.printers.refresh_after()
        {
            ctx.request_repaint_after(wait);
        }
        self.keyboard(ui);
        self.drain();
        self.follow_stage();

        self.regions = Default::default();
        self.strip = None;
        self.follow_next(ui);
        let mut layout = self.lay_out(ui);
        // From back to front, where the pointer finds what was drawn last, and in the order of the Tab key. The scene is first,
        // because everything lies on it.
        self.scene(ui, &mut layout);
        self.title_bar(ui, &layout);
        self.top_row(ui, &layout);
        self.panel(ui, &layout, Side::Left);
        self.stage(ui, &layout);
        self.panel(ui, &layout, Side::Inspector);
        self.sheets(ui, &layout);
        self.overlays(ui, &layout);
        self.drain();
    }

    /// What files over the window are for, where the plate does not say it.
    fn drop_note(&self, ctx: &egui::Context, layout: &Layout) {
        let is_told = self.workspace.stage().sheet().is_none()
            && !self.workspace.is_asking()
            && self.workspace.stage().place() == crate::state::stage::Place::Prepare
            && !self.workspace.is_viewing();
        let Some(files) = dragged_files(ctx).filter(|_| !is_told) else { return };
        let c = theme::current(ctx).colors();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
        let text = painter.layout_no_wrap(self.workspace.drop_hint(&files), Type::Title.font(), c.ink);
        let place = Rect::from_center_size(layout.window.center(), text.size());
        let around = place.expand2(vec2(space::XL, space::L));
        painter.add(c.floating.as_shape(around, radius::PANEL));
        painter.rect(around, radius::PANEL, c.raised, Stroke::new(2.0, c.accent), egui::StrokeKind::Inside);
        painter.galley(place.min, text, c.ink);
    }

    fn overlays(&mut self, ui: &mut Ui, layout: &Layout) {
        let ctx = ui.ctx().clone();
        for Note { kind, text, action, moment } in self.workspace.notes.drain(..) {
            let kind = match kind {
                NoteKind::Info => ToastKind::Info,
                NoteKind::Success => ToastKind::Success,
                NoteKind::Error => ToastKind::Error,
            };
            let action = action.map(|action| (action.label().to_owned(), (moment, action)));
            self.toasts.push(Toast { kind, text, action });
        }
        let workspace = &self.workspace;
        self.toasts.drop_actions(|(moment, action)| !workspace.applies(*moment, action));
        let toasts = layout.toasts(self.strip);
        if let Some((moment, action)) = self.toasts.show(&ctx, toasts.at, toasts.most.x) {
            self.workspace.act(moment, action);
        }
        self.show_palette(ui, layout);
        self.dialogs(ui);
        self.drop_note(&ctx, layout);
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if !dropped.is_empty() {
            let at = ctx.input(|i| i.pointer.latest_pos()).and_then(|p| self.viewport.plate_point(p));
            self.workspace.take_dropped(&dropped, at);
        }
    }

    fn keyboard(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        if self.workspace.is_asking() {
            return;
        }
        if self.is_recording() {
            return self.record_keys(ctx);
        }
        if self.palette.is_open() {
            return;
        }
        self.type_numbers(ui);
        let typing = ctx.text_edit_focused();
        for keys in keys::pressed(ctx, typing) {
            if let Some(command) = self.workspace.shortcuts.command(&keys)
                && !self.workspace.is_covered(command)
                && !self.finds_objects(ctx, command)
            {
                self.workspace.run(self.workspace.meant(command));
            }
        }
        // A menu that is open closes first.
        let is_free = !typing && !egui::Popup::is_any_open(ctx);
        if is_free && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.workspace.escape();
        }
        // Without Shift last, which would also take the key with it.
        for (modifiers, step) in [(Modifiers::SHIFT, self.regions.len() - 1), (Modifiers::NONE, 1)] {
            if ctx.input_mut(|i| i.consume_key(modifiers, Key::F6)) {
                self.next_region(ctx, step);
            }
        }
    }

    /// F6 moves the focus to the first control of the next region, and with Shift to that of the one before.
    fn next_region(&mut self, ctx: &egui::Context, step: usize) {
        if self.workspace.stage().sheet().is_some() {
            return;
        }
        for _ in 0..self.regions.len() {
            self.region = (self.region + step) % self.regions.len();
            if let Some(first) = self.regions[self.region] {
                return ctx.memory_mut(|m| m.request_focus(first));
            }
        }
    }

    fn drain(&mut self) {
        for request in std::mem::take(&mut self.workspace.requests) {
            match request {
                Request::PickOpen => self.system.push(SystemRequest::Open),
                Request::PickImport => self.system.push(SystemRequest::Import),
                Request::PickProject => self.system.push(SystemRequest::SaveProject),
                Request::PickGcode => self.system.push(SystemRequest::SaveGcode),
                Request::PickPrint => self.system.push(SystemRequest::PickPrint),
                Request::PickDrawing => self.system.push(SystemRequest::Drawing),
                Request::Letter => {
                    let sight = self.sight();
                    self.workspace.begin_text(sight);
                }
                Request::Draw(path) => self.draw(&path),
                Request::OpenPage(url) => crate::printers::open_page(&url),
                Request::Palette => self.open_palette(""),
                Request::FindSetting => self.settings.focus_search = true,
                Request::Frame(bounds) => self.viewport.frame(&bounds),
                Request::View(view) => self.viewport.look(view),
                Request::Minimize => self.system.push(SystemRequest::Minimize),
                Request::FullScreen => self.system.push(SystemRequest::FullScreen),
                Request::Quit => self.system.push(SystemRequest::Quit),
            }
        }
    }
}

/// A panel of a tool in `slot`, `width` wide and as high as what is in it. Scrolls where there is not enough room.
fn fitted<R>(ui: &mut Ui, id: Id, slot: Slot, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = egui::Margin { left: 12, right: 2, top: 12, bottom: 12 };
    let shown = slot.show(ui, id, Surface::panel().margin(margin), |ui| {
        // The bar goes in the margin.
        ui.set_width(width - f32::from(margin.left + margin.right));
        let scroll = ScrollArea::vertical().id_salt(id).auto_shrink([false, true]);
        let most = slot.most.y - 2.0 * space::INSET;
        scroll
            .max_height(most)
            .min_scrolled_height(most)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                ui.set_width(width - 2.0 * space::INSET);
                add(ui)
            })
            .inner
    });
    shown.inner
}

/// An icon button that runs a command and explains itself with its shortcut.
fn command_button(ui: &mut Ui, workspace: &mut Workspace, command: Command) {
    let enabled = workspace.can(command);
    let name = tip(ui, workspace, command);
    let response = ui.add_enabled_ui(enabled, |ui| icon_button(ui, command.icon(), &name)).inner;
    if response.clicked() {
        workspace.run(command);
    }
}

/// What an icon stands for, with its shortcut: "Arrange plate (A)".
fn tip(ui: &Ui, workspace: &Workspace, command: Command) -> String {
    let keys = shortcut_text(ui.ctx(), workspace.shortcuts.keys(command));
    let title = command.title().trim_end_matches('…');
    if keys.is_empty() { title.to_owned() } else { format!("{title} ({keys})") }
}

/// A row of a menu that runs a command. Returns whether it was chosen.
fn menu_item(ui: &mut Ui, workspace: &mut Workspace, command: Command) -> bool {
    let keys = workspace.shortcuts.keys(command).to_owned();
    let clicked = menu_row(ui, Some(command.icon()), command.title(), &keys, workspace.can(command));
    if clicked {
        workspace.run(command);
    }
    clicked
}

/// A row of a menu; closes the menu when chosen.
fn menu_row(ui: &mut Ui, icon: Option<Icon>, text: &str, keys: &str, enabled: bool) -> bool {
    let mut item = MenuItem::new(text).shortcut(keys);
    if let Some(icon) = icon {
        item = item.icon(icon);
    }
    let is_chosen = ui.add_enabled_ui(enabled, |ui| item.show(ui).clicked()).inner;
    if is_chosen {
        ui.close();
    }
    is_chosen
}

/// What is held over the window now, as far as the system tells the names.
fn dragged_files(ctx: &egui::Context) -> Option<Vec<PathBuf>> {
    ctx.input(|i| {
        let files = &i.raw.hovered_files;
        (!files.is_empty()).then(|| files.iter().filter_map(|file| file.path.clone()).collect())
    })
}

fn rgb(color: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(color[0], color[1], color[2])
}

fn bytes(color: egui::Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

/// Icon, ink and fill for how serious something is.
fn tone_look(c: &'static Colors, tone: Tone) -> (Icon, egui::Color32, egui::Color32) {
    match tone {
        Tone::Plain => (Icon::Info, c.ink_2, c.sunken),
        Tone::Good => (Icon::CircleCheck, c.success, c.sunken),
        Tone::Active => (Icon::Info, c.accent, c.accent_soft),
        Tone::Warning => (Icon::TriangleAlert, c.warning, c.warning_soft),
        Tone::Danger => (Icon::OctagonX, c.danger, c.danger_soft),
    }
}

fn severity_look(
    c: &'static Colors,
    severity: crate::engine::Severity,
) -> (Icon, egui::Color32, egui::Color32) {
    use crate::engine::Severity;
    match severity {
        Severity::Note => (Icon::Info, c.ink_2, c.sunken),
        Severity::Warning => (Icon::TriangleAlert, c.warning, c.warning_soft),
        Severity::Error => (Icon::OctagonX, c.danger, c.danger_soft),
    }
}
