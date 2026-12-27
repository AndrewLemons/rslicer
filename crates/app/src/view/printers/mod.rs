//! Printers: a place of its own to watch them, load them, look after them and connect new ones. Also sending to them.

mod adding;
mod grid;
mod inspector;
mod list;
mod send;
mod skipping;
mod spool_edit;
mod stage;

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Align, Color32, Id, Layout, Rect, Response, Sense, Ui, UiBuilder, vec2};
use rslicer_presets::{Offers, PresetKey};
use rslicer_ui::theme::{Type, colors, size, space};
use rslicer_ui::{Button, Card, Icon, Section, label, label_color, menu_divider, paint_status, switch};

use self::stage::strip;
use crate::state::command::Command;
use crate::state::printer::{Mood, Preheat};
use crate::state::stage::{Place, PrinterPage, Surface};
use crate::state::primary::Press;
use crate::state::steps::{Act, Step};
use crate::state::tone::{Notice, Tone};
use crate::state::watching::Sight;
use crate::state::workspace::{Again, Crowd, Pending, PrinterEntry, Transfer, TransferState, transfers};
use crate::view::images::{Images, fit};
use crate::view::top::status_of;
use crate::view::{Shell, menu_row, tone_look};

#[derive(Default)]
pub struct PrinterSheet {
    images: Images,
    /// The picture of the camera on the graphics card, and which one it is.
    camera: Option<(String, u64, egui::TextureHandle)>,
    is_camera_off: bool,
    /// Which of the two to show where there are both.
    sight: Sight,
    /// What the stage shows in this frame.
    watched: Option<stage::Watched>,
    /// How high the card about the print is.
    foot: f32,
    pub(super) spool: Option<spool_edit::SpoolEdit>,
    /// The printer that gets another name, and whether the field has yet to get the focus.
    renaming: Option<(String, String, bool)>,
    /// How far the buttons of *Move* go, in millimeters. `None` is the usual.
    step: Option<f32>,
    /// *All printers* shows only these.
    crowd: Option<Crowd>,
    /// And of them those that this finds.
    query: String,
    /// What to heat for the materials that are loaded, and for which materials and presets that was found.
    preheats: Option<(Arc<Offers>, Vec<String>, Vec<Preheat>)>,
    /// Pictures of what was printed last, by printer, with the name of the print.
    prints: HashMap<String, (String, egui::TextureHandle)>,
    /// The code was refused, and the field knows it.
    is_refused: bool,
}

impl PrinterSheet {
    pub fn close(&mut self) {
        let images = std::mem::take(&mut self.images);
        let (preheats, prints) = (self.preheats.take(), std::mem::take(&mut self.prints));
        let (is_camera_off, sight, foot) = (self.is_camera_off, self.sight, self.foot);
        *self =
            Self { images, is_camera_off, sight, foot, step: self.step, preheats, prints, ..Self::default() };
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
                if menu_row(ui, Some(Icon::Plug), "Change the connection…", "", true) {
                    self.workspace.edit_connection(id);
                }
                if menu_row(ui, Some(Icon::RefreshCw), "Connect again", "", true) {
                    self.printers.reconnect(&config);
                }
            }
            None => {
                if menu_row(ui, Some(Icon::Plug), "Connect", "", true) {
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
        rslicer_ui::context_menu(response).show(|ui| self.printer_menu(ui, entry));
    }

    /// Files on their way to a printer, and those that did not arrive. With the `corner` of a card they are across its top,
    /// see [`strip`].
    fn transfers(&mut self, ui: &mut Ui, printer: &str, mut corner: Option<&mut u8>) {
        // The page about the plate leaves to the button at the top what that says, and stops.
        let told = match self.workspace.primary(&mut self.printers).press {
            Press::Printer(Act::CancelSending(job)) if corner.is_none() => Some(job),
            _ => None,
        };
        for Transfer { job, name, state, .. } in transfers(&self.printers, Some(printer)) {
            match state {
                TransferState::Sending { .. } if told == Some(job) => {}
                TransferState::Failed { why, is_file_gone, raw, again } => {
                    let about = match again {
                        _ if is_file_gone => "",
                        Again::Possible => "",
                        Again::Waits => {
                            "It can be sent again once there is a connection, to see whether the spools are still the same."
                        }
                        Again::OtherSpools => {
                            "Other spools are in the printer now. Print the plate again to choose from them."
                        }
                    };
                    let can_slice = self.workspace.can(Command::Slice);
                    let actions: &[&str] = match again {
                        _ if is_file_gone => &["Slice again", "Dismiss"],
                        Again::Possible if !is_file_gone => &["Try again", "Dismiss"],
                        _ => &["Dismiss"],
                    };
                    let title = format!("{name} was not printed");
                    let about = format!("{why} {about}");
                    let about = about.trim_end();
                    let details = |ui: &mut Ui| {
                        let details = Section::new("Details", Id::unique(("why it failed", job)));
                        details.default_open(false).show(ui, |ui| {
                            label_color(ui, &raw, Type::Small, colors(ui).ink_2);
                        });
                    };
                    let chosen = if let Some(corner) = corner.as_deref_mut() {
                        let actions: Vec<_> = actions.iter().map(|action| (*action, None)).collect();
                        strip(ui, corner, Tone::Danger, &title, about, &actions, details)
                    } else {
                        let chosen = tell(ui, Tone::Danger, &title, about, actions);
                        details(ui);
                        chosen
                    };
                    match chosen.map(|index| actions[index]) {
                        Some("Try again") => self.printers.retry(job),
                        Some("Slice again") => {
                            self.printers.forget_job(job);
                            // What to slice is in the project; there it is sent again.
                            self.workspace.show(Surface::Place(Place::Preview));
                            if can_slice {
                                self.workspace.run(Command::Slice);
                            }
                        }
                        Some(_) => self.printers.forget_job(job),
                        None => {}
                    }
                }
                TransferState::Sending { percent, fraction } => {
                    let margin = if corner.is_some() { space::XL } else { 0.0 };
                    let frame = egui::Frame::new().inner_margin(egui::Margin::from(margin));
                    if frame.show(ui, |ui| sending(ui, &name, percent, fraction)).inner {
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

/// How a printer is doing: its sign and a line of words, in the ink of how bad it is.
fn state_words(ui: &mut Ui, entry: &PrinterEntry, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        ui.spacing_mut().item_spacing.x = space::XS;
        let (sign, _) =
            ui.allocate_exact_size(vec2(size::ICON_SMALL, Type::Small.line_height()), Sense::hover());
        paint_status(ui, sign.center(), status_of(entry));
        let ink = mood_ink(ui, entry.mood);
        rslicer_ui::truncated(ui, text, Type::Small, ink).on_hover_text(entry.whole_state());
    });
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

/// A step as a plain button. Returns whether it was taken.
fn step_button(ui: &mut Ui, step: &Step, height: f32) -> Response {
    let look = Button::new(&step.label).icon(step.icon).height(height);
    let response = ui.add_enabled(step.obstacle.is_none(), look);
    response.on_disabled_hover_text(step.obstacle.unwrap_or_default())
}

/// The first line of a notice is what it is about.
fn tell_notice(ui: &mut Ui, notice: &Notice, actions: &[&str]) -> Option<usize> {
    let (title, detail) = notice.text.split_once('\n').unwrap_or((&notice.text, ""));
    tell(ui, notice.tone, title, detail, actions)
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
