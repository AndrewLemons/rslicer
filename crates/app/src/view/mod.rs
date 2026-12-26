//! The interface. [`Shell`] lays it out; each region lives in its own file and talks to the [`Workspace`] only.

mod bed_print;
mod bottom;
mod calibrating;
mod dialogs;
pub mod gpu;
mod images;
mod keys;
mod left;
mod libraries;
pub mod menus;
mod palette;
mod pickers;
mod pictures;
mod presets;
mod print;
mod printers;
mod provenance;
mod right;
mod setting_row;
mod setup;
mod sheets;
mod skipping;
mod spool_edit;
mod top;
mod viewport;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Id, Key, Modifiers, Rect, Stroke, Ui, vec2};
use egui_wgpu::RenderState;
use rslicer_model::Unit;
use rslicer_presets::sources::NewLibrary;
use rslicer_presets::{Kind, LibraryId, Offers, PresetKey};
use rslicer_ui::theme::{self, Colors, colors};
use rslicer_ui::{Button, CommandPalette, Icon, Toast, ToastKind, Toasts, Type, icon_button, label_color};

use crate::printers::Printers;
use crate::state::command::Command;
use crate::state::prefs::Motion;
use crate::state::workspace::{
    Details, Moment, Note, NoteAction, NoteKind, Pending, Request, Sheet, Workspace,
};

/// Below this width there is room for one side panel only.
const NARROW: f32 = 1100.0;

/// Jobs for the operating system, done by [`crate::app`].
#[derive(Clone, Debug)]
pub enum SystemRequest {
    Open,
    Import,
    SaveProject,
    SaveGcode,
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
    Quit,
}

/// Height of the top bar, which is also the title bar on macOS.
pub const TOP_BAR: f32 = 44.0;

pub struct Shell {
    pub workspace: Workspace,
    pub printers: Printers,
    /// Space for the window buttons that macOS draws over the top bar.
    pub title_inset: f32,
    /// False where the system shows a menu bar.
    pub menu_button: bool,
    pub system_reduces_motion: bool,
    pub system: Vec<SystemRequest>,
    /// The window is to be closed, unless something would be lost.
    pub wants_quit: bool,
    /// Chosen in the menu bar.
    commands: Vec<Command>,
    sheet: Option<Sheet>,
    /// Questions, the first of which is on show.
    confirming: VecDeque<Pending>,
    /// What the user has said about the first question, which stays until it is done.
    answering: dialogs::Answering,
    /// When the panels were last made for another project.
    project: Moment,
    explaining: Option<Details>,
    toasts: Toasts<(Moment, NoteAction)>,
    palette: CommandPalette,
    palette_items: palette::Items,
    viewport: viewport::ViewportPanel,
    settings: right::SettingsPanel,
    left: left::LeftPanel,
    /// What can be chosen, as lists. Made anew when the offers change.
    rows: (Option<(Arc<Offers>, Vec<PresetKey>)>, Arc<pickers::Rows>),
    sheets: sheets::Sheets,
    /// Open the list of problems in the next frame.
    pub problems_open: bool,
    region: usize,
    /// Whether the left panel has room beside the right one.
    narrow: bool,
}

impl Shell {
    pub fn new(workspace: Workspace, printers: Printers, render: RenderState) -> Self {
        let mut shell = Self {
            viewport: viewport::ViewportPanel::new(render, &workspace),
            workspace,
            printers,
            title_inset: 0.0,
            menu_button: true,
            system_reduces_motion: false,
            system: Vec::new(),
            wants_quit: false,
            commands: Vec::new(),
            sheet: None,
            confirming: VecDeque::new(),
            answering: Default::default(),
            project: Moment::default(),
            explaining: None,
            toasts: Toasts::default(),
            palette: CommandPalette::default(),
            palette_items: palette::Items::default(),
            settings: right::SettingsPanel::default(),
            left: left::LeftPanel::default(),
            rows: Default::default(),
            sheets: sheets::Sheets::default(),
            problems_open: false,
            region: 0,
            narrow: false,
        };
        shell.settings.filter.level = shell.workspace.prefs.level;
        // Without a printer nothing else makes sense.
        if shell.workspace.needs_printer() {
            shell.sheet = Some(Sheet::Presets);
            shell.workspace.prefs.right_open = true;
        }
        shell
    }

    pub fn viewport(&mut self) -> &mut viewport::ViewportPanel {
        &mut self.viewport
    }

    pub fn open_sheet(&mut self, sheet: Option<Sheet>) {
        if sheet.is_none() {
            self.close_sheet();
        }
        self.sheets.stop_recording();
        self.sheet = sheet;
        self.workspace.prefs.right_open |= sheet.is_some();
    }

    pub fn open_palette(&mut self, query: &str) {
        let rows = self.rows();
        self.palette_items = palette::Items::build(&self.workspace, &rows, self.settings.slot);
        self.palette.open(query);
    }

    /// The sheet of printers and presets.
    pub fn presets(&mut self) -> &mut presets::PresetSheet {
        &mut self.sheets.presets
    }

    pub fn find_setting(&mut self, query: &str) {
        self.settings.filter.query = query.into();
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
        self.is_moot(&Pending::Quit)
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
            self.ask(Pending::Quit);
        }
        for command in std::mem::take(&mut self.commands) {
            // A question is about how things are now.
            if !self.is_asking() {
                self.workspace.run(command);
                self.drain();
            }
        }
    }

    fn ask(&mut self, pending: Pending) {
        if !self.confirming.contains(&pending) {
            self.confirming.push_back(pending);
        }
    }

    /// Whether the next keys are a new shortcut, for no command to take.
    pub fn is_recording(&self) -> bool {
        self.sheets.is_recording()
    }

    /// Whether something has to be answered before anything else can go on.
    pub fn is_asking(&self) -> bool {
        !self.confirming.is_empty()
            || self.explaining.is_some()
            || self.viewport.asking.is_some()
            || self.workspace.script_question.is_some()
            || self.workspace.risk_question.is_some()
            || !self.workspace.session.found.is_empty()
    }

    /// What was open in the panels belongs to a project that is gone. Its numbers now stand for other things.
    fn follow_project(&mut self, ctx: &egui::Context) {
        if !self.workspace.is_open(self.project) {
            self.project = self.workspace.moment();
            rslicer_ui::drop_typing(ctx);
            self.left.close_editor();
            self.settings.close_editor();
            self.sheets.calibrating = Default::default();
            self.viewport.asking = None;
            self.palette.close();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        theme::track_focus_source(&ctx);
        let still = match self.workspace.prefs.motion {
            Motion::System => self.system_reduces_motion,
            motion => motion == Motion::Reduced,
        };
        theme::set_reduced_motion(&ctx, still);
        if self.workspace.photographer.is_none() {
            self.workspace.photographer = self.viewport.studio().map(|studio| Arc::new(studio) as _);
        }
        if let Some(wait) = self.workspace.tick() {
            ctx.request_repaint_after(wait);
        }
        self.run_commands(&ctx);
        self.follow_project(&ctx);
        self.watch_printers(&ctx);
        self.keyboard(ui);
        self.drain();

        let c = colors(ui);
        let frame = egui::Frame::new().fill(c.panel);
        let line = Stroke::new(1.0, c.line);
        let top = egui::Panel::top("top")
            .exact_size(TOP_BAR)
            .resizable(false)
            .frame(frame)
            .show_separator_line(false);
        let top = top.show(ui, |ui| self.top_bar(ui)).response.rect;
        let bottom = egui::Panel::bottom("bottom")
            .exact_size(50.0)
            .resizable(false)
            .frame(frame)
            .show_separator_line(false);
        let bottom = bottom.show(ui, |ui| self.bottom_bar(ui)).response.rect;

        self.narrow = ui.ctx().content_rect().width() < NARROW;
        if self.left_visible() {
            let panel = egui::Panel::left("left")
                .default_size(self.workspace.prefs.left_width)
                .size_range(210.0..=400.0)
                .frame(frame)
                .show_separator_line(false);
            let rect = panel.show(ui, |ui| self.left_panel(ui)).response.rect;
            self.workspace.prefs.left_width = rect.width();
            ui.painter().vline(rect.right() - 0.5, rect.y_range(), line);
        }
        // Settings do not change a finished file.
        if self.workspace.prefs.right_open && (!self.workspace.is_viewing() || self.sheet.is_some()) {
            let panel = egui::Panel::right("right")
                .default_size(self.workspace.prefs.right_width)
                .size_range(310.0..=520.0)
                .frame(frame)
                .show_separator_line(false);
            let rect = panel.show(ui, |ui| self.right_panel(ui)).response.rect;
            self.workspace.prefs.right_width = rect.width();
            ui.painter().vline(rect.left() + 0.5, rect.y_range(), line);
        }
        let center =
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.viewport_panel(ui));
        ui.painter().hline(top.x_range(), top.bottom() - 0.5, line);
        ui.painter().hline(bottom.x_range(), bottom.top() + 0.5, line);

        self.overlays(ui, center.response.rect);
        self.drain();
    }

    /// Nothing goes on the network before the user first looks at printers. From then on, connections stay.
    fn watch_printers(&mut self, ctx: &egui::Context) {
        let is_shown = matches!(self.sheet, Some(Sheet::Print | Sheet::Printers));
        self.printers.move_logins(&self.workspace.prefs.connections);
        if is_shown {
            self.printers.follow(&self.workspace.prefs.connections);
        }
        for event in self.printers.poll(is_shown) {
            self.printer_event(event);
        }
        for parcel in std::mem::take(&mut self.workspace.parcels) {
            if !self.printers.send(parcel) {
                self.workspace.fail("The file was not sent: there is no connection to the printer.");
            }
        }
        if let Some(wait) = self.printers.refresh_after().filter(|_| is_shown) {
            ctx.request_repaint_after(wait);
        }
    }

    fn left_visible(&self) -> bool {
        let prefs = &self.workspace.prefs;
        prefs.left_open && !(self.narrow && prefs.right_open)
    }

    fn overlays(&mut self, ui: &mut Ui, viewport: Rect) {
        let ctx = ui.ctx().clone();
        for Note { kind, text, action, moment } in self.workspace.notes.drain(..) {
            let kind = match kind {
                NoteKind::Info => ToastKind::Info,
                NoteKind::Success => ToastKind::Success,
                NoteKind::Error => ToastKind::Error,
            };
            let action = action.map(|action| {
                let text = match action {
                    NoteAction::Undo => "Undo",
                    NoteAction::Reveal(_) => "Show file",
                    NoteAction::DiscardChanges(..) => "Discard them",
                    NoteAction::Rescale(_, Unit::Inch) => "Use inches",
                    NoteAction::Rescale(_, Unit::Meter) => "Use metres",
                    NoteAction::Rescale(..) => "Use millimetres",
                    NoteAction::Explain(_) => "Show which",
                    NoteAction::UsePrinter(_) => "Use its presets",
                    NoteAction::Printers => "Show the printer",
                    NoteAction::TakeOver(_) => "Take them over",
                };
                (text.to_owned(), (moment, action))
            });
            self.toasts.push(Toast { kind, text, action });
        }
        // Above the move scrubber, where toasts would hide it.
        let lift = if self.workspace.show_toolpaths { 74.0 } else { 16.0 };
        let workspace = &self.workspace;
        self.toasts.drop_actions(|(moment, action)| !workspace.applies(*moment, action));
        if let Some((moment, action)) = self.toasts.show(&ctx, viewport.center_bottom() - vec2(0.0, lift)) {
            self.workspace.act(moment, action);
        }
        if let Some(index) = self.palette.show(&ctx, &self.palette_items.items) {
            let target = self.palette_items.targets[index].clone();
            self.go_to(target);
        }
        self.dialogs(ui);
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let c = colors(ui);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
            let plate = viewport.shrink(12.0);
            painter.rect(
                plate,
                8.0,
                c.accent.gamma_multiply(0.12),
                Stroke::new(2.0, c.accent),
                egui::StrokeKind::Inside,
            );
            painter.text(
                plate.center(),
                egui::Align2::CENTER_CENTER,
                "Drop to open",
                Type::Title.font(),
                c.ink,
            );
        }
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if !dropped.is_empty() {
            let at = ctx.input(|i| i.pointer.latest_pos()).and_then(|p| self.viewport.plate_point(p));
            dropped.iter().for_each(|path| self.workspace.open(path, at));
        }
    }

    fn keyboard(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        if self.is_asking() || self.palette.is_open() || self.sheets.is_recording() {
            return;
        }
        let typing = ctx.text_edit_focused();
        for keys in keys::pressed(ctx, typing) {
            if let Some(command) = self.workspace.shortcuts.command(&keys) {
                self.workspace.run(command);
            }
        }
        if !typing && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.escape();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6)) {
            self.next_region(ui);
        }
    }

    /// Closes or cancels the most local thing.
    fn escape(&mut self) {
        use crate::state::workspace::Tool;
        let closed =
            self.close_sheet() || self.settings.close_editor() || self.workspace.matching.take().is_some();
        if closed {
        } else if self.workspace.tool != Tool::Select {
            self.workspace.tool = Tool::Select;
        } else {
            self.workspace.run(Command::Deselect);
        }
    }

    /// F6 moves the focus to the first control of the next region.
    fn next_region(&mut self, ui: &Ui) {
        let regions = [left::region_id(), viewport::region_id(), right::region_id(), bottom::region_id()];
        for _ in 0..regions.len() {
            self.region = (self.region + 1) % regions.len();
            if ui.ctx().read_response(regions[self.region]).is_some() {
                ui.memory_mut(|m| m.request_focus(regions[self.region]));
                return;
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
                Request::PickDrawing => self.system.push(SystemRequest::Drawing),
                Request::Letter => {
                    let sight = self.sight();
                    self.workspace.begin_text(sight);
                }
                Request::Draw(path) => self.draw(&path),
                Request::Explain(details) => self.explaining = Some(details),
                Request::Ask(pending) => self.ask(pending),
                Request::Palette => self.open_palette(""),
                Request::FindSetting => {
                    self.open_sheet(None);
                    self.settings.focus_search = true;
                }
                Request::ShowSetting(id) => {
                    self.open_sheet(None);
                    self.workspace.prefs.right_open = true;
                    self.settings.reveal(&self.workspace, id);
                }
                Request::Sheet(sheet) => {
                    let sheet = Some(sheet).filter(|s| self.sheet != Some(*s));
                    self.open_sheet(sheet);
                }
                Request::CloseSheet => self.open_sheet(None),
                Request::Frame(bounds) => self.viewport.frame(&bounds),
                Request::View(view) => self.viewport.look(view),
                Request::ToggleOrthographic => {
                    self.workspace.prefs.orthographic = !self.workspace.prefs.orthographic;
                }
                Request::ToggleSection => self.viewport.toggle_section(),
                Request::ToggleOverhangs => self.viewport.overhangs = !self.viewport.overhangs,
                Request::ToggleGcode => self.viewport.gcode = !self.viewport.gcode,
                Request::ToggleLeftPanel => {
                    let show = !self.left_visible();
                    self.workspace.prefs.left_open = show;
                    if show && self.narrow {
                        self.workspace.prefs.right_open = false;
                    }
                }
            }
        }
    }
}

/// A plate floating over the viewport. Pointer input on it does not reach what is behind.
fn floating<R>(ui: &mut Ui, id: Id, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let c = colors(ui);
    ui.interact(rect, id, egui::Sense::click_and_drag() - egui::Sense::FOCUSABLE);
    ui.painter().rect(rect, 6.0, c.raised, Stroke::new(1.0, c.line), egui::StrokeKind::Inside);
    let builder = egui::UiBuilder::new().id_salt(id).max_rect(rect.shrink(4.0));
    ui.scope_builder(builder, add).inner
}

/// A floating plate that is as high as what is in it, and scrolls where there is not enough room. Knows its height from the
/// frame before.
fn fitted<R>(ui: &mut Ui, id: Id, at: egui::Pos2, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    const MARGIN: f32 = 12.0;
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let room = (ui.clip_rect().bottom() - at.y - MARGIN).max(120.0);
    let rect = Rect::from_min_size(at, vec2(width, known.unwrap_or(10.0).min(room)));
    if known.is_none() {
        // Measure first, so that it never shows at the wrong size.
        ui.ctx().request_discard("measuring a floating panel");
    }
    floating(ui, id, rect, |ui| {
        let inner = Rect::from_min_size(at, vec2(width, room)).shrink(MARGIN);
        // The bar goes in the margin.
        let mut outer = inner;
        outer.max.x += MARGIN - 2.0;
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(outer));
        let output =
            egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, true]).show(&mut ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                ui.set_width(inner.width());
                add(ui)
            });
        let result = output.inner;
        let height = (output.content_size.y + 2.0 * MARGIN).ceil();
        if known != Some(height) {
            ui.data_mut(|d| d.insert_temp(id, height));
            ui.ctx().request_repaint();
        }
        result
    })
}

/// Title of a panel region, with small buttons on the right.
fn region_title(ui: &mut Ui, title: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        label_color(ui, title, Type::Strong, colors(ui).ink_2);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            buttons(ui);
        });
    });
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
    let keys = keys_text(ui.ctx(), workspace.shortcuts.keys(command));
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
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            let width = ui.available_width().max(190.0);
            let mut button = Button::quiet(text).min_width(width).left();
            if let Some(icon) = icon {
                button = button.icon(icon);
            }
            let response = ui.add(button);
            if !keys.is_empty() {
                let text = keys_text(ui.ctx(), keys);
                let ink = if enabled { colors(ui).ink_3 } else { colors(ui).outline };
                let at = response.rect.right_center() - vec2(8.0, 0.0);
                ui.painter().text(at, egui::Align2::RIGHT_CENTER, text, Type::Small.font(), ink);
            }
            if response.clicked() {
                ui.close();
            }
            response.clicked()
        })
        .inner
    })
    .inner
}

/// Shortcut as the platform writes it: "⇧⌘S" on macOS, "Ctrl Shift S" elsewhere.
fn keys_text(ctx: &egui::Context, keys: &str) -> String {
    let mac = ctx.os().is_mac();
    if mac {
        let signs = [("alt", "⌥"), ("shift", "⇧"), ("cmd", "⌘")];
        let mut text: String = signs
            .iter()
            .filter(|(name, _)| keys.split('+').any(|k| k == *name))
            .map(|(_, sign)| *sign)
            .collect();
        if let Some(key) = keys.split('+').next_back() {
            text += &if key == "delete" { "⌫".to_owned() } else { key.to_uppercase() };
        }
        return text;
    }
    let parts = keys.split('+').map(|part| match part {
        "cmd" => "Ctrl".to_owned(),
        "alt" => "Alt".to_owned(),
        "shift" => "Shift".to_owned(),
        "delete" => "Del".to_owned(),
        part => part.to_uppercase(),
    });
    parts.collect::<Vec<_>>().join(" ")
}

fn rgb(color: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(color[0], color[1], color[2])
}

fn bytes(color: egui::Color32) -> [u8; 3] {
    [color.r(), color.g(), color.b()]
}

/// "1 h 24 min", "3 min", "45 s".
pub fn duration(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (days, hours, minutes) = (total / 86400, total / 3600 % 24, total / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{total} s"),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m:02} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

fn severity_look(
    c: &'static Colors,
    severity: crate::engine::Severity,
) -> (Icon, egui::Color32, egui::Color32) {
    use crate::engine::Severity;
    match severity {
        Severity::Note => (Icon::Info, c.ink_2, c.sunken),
        Severity::Warning => (Icon::TriangleAlert, c.changed, c.changed_soft),
        Severity::Error => (Icon::OctagonX, c.danger, c.danger_soft),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        for (seconds, text) in [
            (12.4, "12 s"),
            (200.0, "3 min"),
            (5400.0, "1 h 30 min"),
            (3660.0, "1 h 01 min"),
            (180_000.0, "2 d 2 h"),
        ] {
            assert_eq!(duration(seconds), text);
        }
    }
}
