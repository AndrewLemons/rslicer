//! Printers: a place of its own to watch them, load them, look after them and connect new ones. Also sending to them.

mod adding;
mod grid;
mod inspector;
mod list;
mod send;
mod skipping;
mod spool_edit;
mod stage;

use egui::{Align, Color32, Id, Layout, Popup, Rect, Response, Sense, Ui, UiBuilder, vec2};
use rslicer_presets::PresetKey;
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Card, Icon, label, label_color, menu_divider, switch};

use crate::state::printer::{Complaint, Mood};
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::{Notice, Tone};
use crate::state::workspace::{Again, Pending, PrinterEntry, Transfer, TransferState, transfers};
use crate::view::images::{Images, fit};
use crate::view::{Shell, menu_row, tone_look};

#[derive(Default)]
pub struct PrinterSheet {
    images: Images,
    /// The picture of the camera on the graphics card, and which one it is.
    camera: Option<(String, u64, egui::TextureHandle)>,
    is_camera_off: bool,
    pub(super) spool: Option<spool_edit::SpoolEdit>,
    /// The printer that gets another name, and whether the field has yet to get the focus.
    renaming: Option<(String, String, bool)>,
    /// How far the buttons of *Move* go, as an index.
    step: usize,
}

impl PrinterSheet {
    pub fn close(&mut self) {
        let images = std::mem::take(&mut self.images);
        *self = Self { images, is_camera_off: self.is_camera_off, step: self.step, ..Self::default() };
    }
}

impl Shell {
    /// Starts with adding a printer.
    pub fn add_connection(&mut self) {
        self.workspace.show(Surface::Printer(PrinterPage::Adding));
        self.follow_stage();
    }

    /// The picture of a model, or a sign where there is none.
    pub(in crate::view) fn portrait(&mut self, ui: &Ui, picture: Option<&PresetKey>, rect: Rect) {
        let shelf = &self.workspace.shelf;
        let model = picture.and_then(|key| shelf.models().get(key));
        let images = &mut self.sheets.printers.images;
        match model.and_then(|model| images.of(ui.ctx(), &shelf.libraries, model)) {
            Some(texture) => fit(ui, texture, rect),
            None => {
                let side = (rect.height() * 0.5).clamp(size::ICON, size::TALL_ROW);
                Icon::Printer.paint(ui.painter(), rect.center(), side, colors(ui).ink_3);
            }
        }
    }

    /// Everything that can be done with a printer as a whole.
    fn printer_menu(&mut self, ui: &mut Ui, entry: &PrinterEntry) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let id = &entry.id;
        if (entry.is_own || entry.connection.is_some())
            && menu_row(ui, Some(Icon::Pencil), "Rename…", "", true)
        {
            self.sheets.printers.renaming = Some((id.clone(), entry.name.clone(), true));
        }
        match entry.connection.as_ref().and_then(|id| self.workspace.connection(id)).cloned() {
            Some(config) => {
                if menu_row(ui, Some(Icon::Link), "Change the connection…", "", true) {
                    self.workspace.edit_connection(id);
                }
                if menu_row(ui, Some(Icon::RefreshCw), "Connect again", "", true) {
                    self.printers.reconnect(&config);
                }
            }
            None => {
                if menu_row(ui, Some(Icon::Link), "Connect…", "", true) {
                    self.add_connection();
                }
            }
        }
        let is_kept = entry.connection.is_some() && entry.preset.is_some();
        if entry.connection.is_some() || entry.is_own {
            menu_divider(ui);
            let text = if is_kept { "Disconnect…" } else { "Remove…" };
            if rslicer_ui::MenuItem::new(text).icon(Icon::Trash2).danger().show(ui).clicked() {
                self.workspace.ask(Pending::RemovePrinter { id: id.clone(), name: entry.name.clone() });
                ui.close();
            }
        }
    }

    fn printer_context_menu(&mut self, response: &Response, entry: &PrinterEntry) {
        Popup::context_menu(response).show(|ui| self.printer_menu(ui, entry));
    }

    /// Files on their way to printers, or to one of them, and those that did not arrive.
    fn transfers(&mut self, ui: &mut Ui, only: Option<&str>) {
        for Transfer { job, name, state, .. } in transfers(&self.printers, only) {
            match state {
                TransferState::Failed { why, again } => {
                    let about = match again {
                        Again::Possible => "",
                        Again::Waits => {
                            "It can be sent again once there is a connection, to see whether the spools are still the same."
                        }
                        Again::OtherSpools => {
                            "Other spools are in the printer now. Print the plate again to choose from them."
                        }
                    };
                    let actions: &[&str] =
                        if again == Again::Possible { &["Try again", "Dismiss"] } else { &["Dismiss"] };
                    match tell(ui, Tone::Danger, &why, about, actions).map(|index| actions[index]) {
                        Some("Try again") => self.printers.retry(job),
                        Some(_) => self.printers.forget_job(job),
                        None => {}
                    }
                }
                TransferState::Sending { percent, fraction } => {
                    if sending(ui, &name, percent, fraction) {
                        self.printers.cancel(job);
                    }
                }
            }
        }
    }
}

/// A file on its way. Returns whether it is to stop.
fn sending(ui: &mut Ui, name: &str, percent: u8, fraction: Option<f32>) -> bool {
    let c = colors(ui);
    let text = format!("Sending {name}");
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        let row = Layout::right_to_left(Align::Center);
        let stops = ui
            .allocate_ui_with_layout(vec2(ui.available_width(), size::TARGET), row, |ui| {
                let stops = rslicer_ui::icon_button(ui, Icon::X, "Stop sending").clicked();
                label_color(ui, &format!("{percent}%"), Type::Value, c.ink_2);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    rslicer_ui::truncated(ui, &text, Type::Body, c.ink);
                });
                stops
            })
            .inner;
        rslicer_ui::progress_bar(ui, fraction, ui.available_width(), &text);
        stops
    })
    .inner
}

/// How bad a mood is, as the ink of its words. Plain states are quiet.
fn mood_ink(ui: &Ui, mood: Mood) -> Color32 {
    let c = colors(ui);
    match mood.tone() {
        Tone::Warning => c.warning,
        Tone::Danger => c.danger,
        _ => c.ink_2,
    }
}

/// The sign of a mood: filled if the printer is there and well.
fn mood_dot(ui: &Ui, at: egui::Pos2, mood: Mood) {
    let c = colors(ui);
    let radius = size::DOT / 2.0 + 0.5;
    let ink = match mood.tone() {
        Tone::Plain => {
            ui.painter().circle_stroke(at, radius - 0.5, egui::Stroke::new(1.5, c.outline));
            return;
        }
        Tone::Good => c.success,
        Tone::Active => c.ink,
        Tone::Warning => c.warning,
        Tone::Danger => c.danger,
    };
    ui.painter().circle_filled(at, radius, ink);
}

/// Something to know, with what can be done about it.
fn tell(ui: &mut Ui, tone: Tone, title: &str, detail: &str, actions: &[&str]) -> Option<usize> {
    let card = |tone| Card::new(tone, title).detail(detail).actions(actions);
    match tone {
        Tone::Plain | Tone::Active => card(rslicer_ui::Tone::Suggestion).icon(Icon::Info),
        Tone::Good => card(rslicer_ui::Tone::Success),
        Tone::Warning => card(rslicer_ui::Tone::Warning),
        Tone::Danger => card(rslicer_ui::Tone::Danger),
    }
    .show(ui)
}

/// The first line of a notice is what it is about.
fn tell_notice(ui: &mut Ui, notice: &Notice, actions: &[&str]) -> Option<usize> {
    let (title, detail) = notice.text.split_once('\n').unwrap_or((&notice.text, ""));
    tell(ui, notice.tone, title, detail, actions)
}

/// What the printer complains about.
fn faults(ui: &mut Ui, complaints: &[Complaint]) {
    for complaint in complaints {
        let mut about = format!("Code {}", complaint.code);
        if complaint.is_past {
            about = format!("The print goes on, so this may be settled already. {about}");
        }
        tell(ui, complaint.tone, &complaint.text, &about, &[]);
    }
}

/// A name at the left and its value or control at the right end.
fn row<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let height = rslicer_ui::theme::row_height(ui);
    let line = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), height), line, |ui| {
        ui.set_min_height(height);
        label(ui, name, Type::Body);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            add(ui)
        })
        .inner
    })
    .inner
}

/// Something that is on or off, with a line about it.
fn switch_row(ui: &mut Ui, on: &mut bool, name: &str, about: &str) {
    const SWITCH: f32 = 34.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::M, 0.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - SWITCH - space::M);
            label(ui, name, Type::Body);
            if !about.is_empty() {
                label_color(ui, about, Type::Small, colors(ui).ink_2);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| switch(ui, on, name));
    });
}

/// A sign with a remark that may take several lines.
fn remark(ui: &mut Ui, tone: Tone, text: &str) {
    let (icon, ink, _) = tone_look(colors(ui), tone);
    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let (rect, _) = ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON), Sense::hover());
        icon.paint(ui.painter(), rect.center(), size::ICON_SMALL, ink);
        ui.vertical(|ui| label_color(ui, text, Type::Small, ink));
    });
}

/// Puts something on top of what is there already, without moving on.
fn inside<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child =
        ui.new_child(UiBuilder::new().id_salt(Id::unique(("inside", ui.scope_id()))).max_rect(rect));
    add(&mut child)
}
