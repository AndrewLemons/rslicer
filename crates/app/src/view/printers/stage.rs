//! The middle of the window in Printers: what the camera sees and the print that is running.

use egui::{
    Align, CornerRadius, Id, Pos2, Rect, Role, Sense, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use rslicer_device::{Controls, Link, PrinterStatus};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, MenuItem, ScrollArea, Segment, Segments, Surface, empty_state, figures,
    icon_button, label, label_color, paint_dial, progress_bar, text_width, truncated,
};

use super::{inside, step_button};
use crate::printers::camera::Sight as Seen;
use crate::state::printer::{self, JobOnShow, Mood, SPEED_LEVELS, Speed, SpoolAction};
use crate::state::stage::{Place, PrinterPage};
use crate::state::steps::{Act, Step};
use crate::state::tone::Tone;
use crate::state::units::Clock;
use crate::state::watching::{OnStage, Sight, has_camera};
use crate::state::workspace::{Pending, PrinterEntry};
use crate::view::shell::{Slot, cover};
use crate::view::{Layout, Region, Shell, duration, tone_look};

/// How wide the card about the print is, where there is room.
const CARD: f32 = 760.0;
/// The part of the stage that it takes at most. What needs more scrolls.
const MOST_CARD: f32 = 0.6;
/// With this much room, the buttons stand beside the numbers and take that much of it.
const WIDE: f32 = 620.0;
const BUTTONS: f32 = 220.0;
/// How large the dial of a print without a picture is: a part of the stage, within limits.
const DIAL: (f32, std::ops::RangeInclusive<f32>) = (0.4, 132.0..=280.0);
/// Pictures of prints are not sharp when they are larger.
const PICTURE: Vec2 = vec2(480.0, 304.0);
/// The picture of what was printed last.
const LAST: Vec2 = vec2(72.0, 44.0);

/// What the stage shows of the printer on show, in this frame.
pub(super) struct Watched {
    id: String,
    shown: OnStage,
    /// Its camera could be shown as well.
    is_choice: bool,
}

impl Shell {
    pub(in crate::view) fn printers_stage(&mut self, ui: &mut Ui, layout: &Layout) {
        match self.workspace.stage().printer() {
            PrinterPage::Adding => return self.find_printer(ui, layout),
            PrinterPage::Connection => match self.workspace.connecting.take() {
                Some(form) => return self.connection_form(ui, layout, form),
                None => return self.add_connection(),
            },
            PrinterPage::Overview | PrinterPage::One(_) => {}
        }
        let entries = self.workspace.printer_entries(&self.printers);
        let shown = self.workspace.shown_printer();
        match entries.iter().find(|entry| Some(&entry.id) == shown.as_ref()) {
            Some(entry) => self.one_printer(ui, layout, entry),
            None if entries.is_empty() => self.no_printers(ui, layout),
            None => self.printer_grid(ui, layout, &entries),
        }
    }

    // ---- One printer ----

    /// Finds out what the stage shows of a printer, once for a frame: the layout depends on it.
    pub(in crate::view) fn follow_watched(&mut self) {
        let entry = (self.workspace.stage().place() == Place::Printers)
            .then(|| self.workspace.shown_printer())
            .flatten()
            .and_then(|id| self.workspace.printer_entry(&self.printers, &id));
        let sheet = &mut self.sheets.printers;
        let (wanted, is_off) = (sheet.sight, sheet.is_camera_off);
        sheet.watched = entry.map(|entry| {
            let (shown, is_choice) = self.workspace.on_stage(&self.printers, &entry, wanted, is_off);
            Watched { id: entry.id, shown, is_choice }
        });
    }

    /// The printer on show, with what the stage shows of it.
    pub(in crate::view) fn watched(&self) -> Option<(String, OnStage)> {
        let watched = self.sheets.printers.watched.as_ref()?;
        Some((watched.id.clone(), watched.shown.clone()))
    }

    pub(in crate::view) fn shows_print(&self) -> bool {
        matches!(&self.sheets.printers.watched, Some(watched) if matches!(watched.shown, OnStage::Print(_)))
    }

    /// What the print on show leaves for the scene above it: how high its card is.
    pub(in crate::view) fn watched_foot(&self) -> f32 {
        self.sheets.printers.foot
    }

    /// The picture is as large as the window allows, and the card about the print stands below it.
    fn one_printer(&mut self, ui: &mut Ui, layout: &Layout, entry: &PrinterEntry) {
        let Some((shown, is_choice)) = self
            .sheets
            .printers
            .watched
            .as_ref()
            .filter(|watched| watched.id == entry.id)
            .map(|watched| (watched.shown.clone(), watched.is_choice))
        else {
            return ui.ctx().request_repaint();
        };
        let status = entry.connection.as_ref().and_then(|id| self.printers.status(id));
        let mut stage = layout.stage;
        if let OnStage::Print(growing) = &shown {
            self.print_rule(ui, layout, growing);
            stage.max.x = layout.layer_rule.left() - space::GAP;
        }
        if !shown.is_scene() {
            cover(ui, Id::unique("printers"), stage);
        }
        let width = CARD.min(stage.width());
        let foot = self.sheets.printers.foot;
        let above = stage.with_max_y(stage.bottom() - foot - space::GAP);
        let mut bottom = stage.bottom();
        match &shown {
            OnStage::Camera => self.camera(ui, layout, entry, above, !is_choice),
            OnStage::Nothing => {
                // Both together in the middle.
                let picture =
                    if self.has_print_picture(entry) { PICTURE.min(above.size()) } else { Vec2::ZERO };
                let all = picture.y + foot + if picture.y > 0.0 { space::GAP } else { 0.0 };
                let top = (stage.center().y - all / 2.0).max(stage.top());
                bottom = top + all;
                if picture.y > 0.0 {
                    let center = pos2(stage.center().x, top + picture.y / 2.0);
                    let place = Rect::from_center_size(center, vec2(width, picture.y));
                    Surface::panel().backdrop(layout.backdrop).paint(ui, place);
                    self.what_it_makes(ui, entry, place.shrink(space::INSET));
                }
            }
            OnStage::Print(_) | OnStage::Plate(_) => {}
        }

        // Nothing to look at: how far it is, is the picture.
        let dial = (matches!(shown, OnStage::Nothing) && !self.has_print_picture(entry))
            .then(|| (stage.height() * DIAL.0).clamp(*DIAL.1.start(), *DIAL.1.end()));
        // A button or two need no card from side to side.
        let is_brief = matches!(shown, OnStage::Plate(_) | OnStage::Nothing)
            && entry.mood == Mood::Ready
            && entry.connection.as_ref().is_none_or(|id| self.printers.last_print(id).is_none());
        let slot = Slot {
            pivot: egui::Align2::CENTER_BOTTOM,
            at: pos2(stage.center().x, bottom),
            most: vec2(width, stage.height()),
            within: stage.x_range(),
            backdrop: layout.backdrop,
        };
        let surface = Surface::panel().named("Print and controls").margin(0);
        let card = slot.show(ui, Id::unique(("print card", &entry.id)), surface, |ui| {
            if !is_brief {
                ui.set_width(width);
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let share = if dial.is_some() { 1.0 } else { MOST_CARD };
            let most = (stage.height() * share).max(160.0);
            ScrollArea::vertical().max_height(most).auto_shrink([is_brief, true]).show(ui, |ui| {
                self.alerts(ui, entry, status.as_deref());
                egui::Frame::new().inner_margin(space::XL).show(ui, |ui| {
                    if !is_brief {
                        ui.set_width(ui.available_width());
                    }
                    ui.spacing_mut().item_spacing.y = space::M;
                    if is_brief && !shown.is_scene() {
                        ui.set_width(CARD / 2.0);
                        let text = "It is not known which model this is, so its plate is not shown.";
                        empty_state(ui, Icon::Printer, "Nothing is printing", text, |_| {});
                        ui.add_space(space::S);
                    }
                    self.job(ui, entry, status.as_deref(), is_choice, dial);
                });
            });
        });
        let card = card.response.rect;
        self.sheets.printers.foot = card.height();
        // Messages go above it, not over it.
        if card.bottom() > stage.bottom() - 2.0 * size::CAPSULE {
            self.strip = Some(card);
        }
        self.skipping_dialog(ui);
        if let Some(id) = &entry.connection {
            self.spool_dialog(ui, id);
        }
    }

    /// What the user should know before anything else, across the top of the card.
    fn alerts(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: Option<&PrinterStatus>) {
        let Some(id) = &entry.connection else { return };
        let unusable = self.printers.unusable(id).cloned();
        let blocked = unusable.or_else(|| match &status?.link {
            Link::Blocked(error) => Some(error.clone()),
            Link::Offline(error) if !error.is_transient() => Some(error.clone()),
            _ => None,
        });
        let mut corner = radius::PANEL;
        if let Some(error) = &blocked {
            let text = printer::error_text(error);
            let actions = [("Change the connection", None), TRY_AGAIN];
            let chosen = strip(ui, &mut corner, Tone::Danger, &text, "", &actions, |_| {});
            match chosen {
                Some(0) => self.workspace.edit_connection(id),
                Some(_) => self.workspace.take_step(&mut self.printers, Act::TryNow(id.clone())),
                None => {}
            }
        }
        let there = status.filter(|status| status.link == Link::Online);
        if there.is_some_and(|status| status.commands_locked) {
            let text = "To let rslicer print and control it, switch on LAN Only Mode and then Developer Mode in the \
                        network settings on the printer’s screen.";
            strip(ui, &mut corner, Tone::Warning, printer::LOCKED, text, &[], |_| {});
        }
        let load = self.workspace.load_step(&self.printers, id);
        for (index, complaint) in there.map(printer::complaints).unwrap_or_default().iter().enumerate() {
            let is_waiting = entry.mood == Mood::Paused;
            let load = load.as_ref().filter(|_| index == 0);
            let (title, about) = complaint.told(is_waiting, load.map(|(place, _)| place.as_str()));
            let tone = if is_waiting { Tone::Warning } else { complaint.tone };
            let about = format!("{about} Code {}", complaint.code);
            let actions: Vec<_> = load.iter().map(|(_, step)| (step.label.as_str(), step.obstacle)).collect();
            if strip(ui, &mut corner, tone, &title, about.trim(), &actions, |_| {}).is_some()
                && let Some((_, step)) = load
            {
                self.workspace.take_step(&mut self.printers, step.act.clone());
            }
        }
        self.transfers(ui, id, Some(&mut corner));
    }

    // ---- The picture ----

    /// What the camera sees.
    fn camera(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        entry: &PrinterEntry,
        area: Rect,
        can_switch_off: bool,
    ) {
        let Some(id) = entry.connection.as_deref() else { return };
        let sight = self.printers.camera(id);
        self.take_picture(ui, id, &sight);
        let text = printer::camera_text(&sight);
        let texture = self.sheets.printers.camera.as_ref();
        let texture = texture.filter(|(of, ..)| of == id && sight.picture.is_some());
        let rect = match texture {
            Some((.., texture)) => {
                let from = texture.resolution_vec2();
                let scale = (area.width() / from.x).min(area.height() / from.y);
                Rect::from_center_size(area.center(), from * scale)
            }
            None => area,
        };
        if let Some((.., texture)) = texture {
            let response = ui.interact(rect, Id::unique("camera"), Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Picture of the camera"));
            let corner = CornerRadius::same(radius::PANEL);
            egui::Image::new((texture.id(), rect.size())).corner_radius(corner).paint_at(ui, rect);
            if let Some(text) = &text {
                caption(ui, rect, text);
            }
            // The age goes on even if nothing new arrives.
            if let Some(picture) = &sight.picture {
                ui.ctx().request_repaint_after(printer::camera_wait(picture));
            }
        } else {
            Surface::panel().backdrop(layout.backdrop).paint(ui, rect);
            let c = colors(ui);
            Icon::Video.paint(ui.painter(), rect.center() - vec2(0.0, size::CAPSULE), size::PRIMARY, c.ink_3);
            let below = rect.with_min_y(rect.center().y).shrink2(vec2(space::XXL, 0.0));
            inside(ui, below, |ui| {
                let text = text.unwrap_or_default();
                ui.vertical_centered(|ui| label_color(ui, &text, Type::Body, c.ink_2));
            });
        }
        if can_switch_off {
            let corner = Rect::from_min_size(
                rect.right_top() + vec2(-size::TARGET - space::M, space::M),
                vec2(size::TARGET, size::TARGET),
            );
            ui.painter().rect_filled(corner, radius::CONTROL, colors(ui).raised);
            if inside(ui, corner, |ui| icon_button(ui, Icon::VideoOff, "Turn camera off").clicked()) {
                self.sheets.printers.is_camera_off = true;
            }
        }
    }

    /// Between the print and the camera, or what brings the camera back.
    fn sights(&mut self, ui: &mut Ui, entry: &PrinterEntry, is_choice: bool) {
        let sheet = &mut self.sheets.printers;
        if is_choice {
            let items = Sight::ALL.map(|sight| Segment::new(sight.label()));
            let chosen = Sight::ALL.iter().position(|sight| *sight == sheet.sight);
            let segments = Segments::new(Id::unique("sight"), "What to look at", &items);
            if let Some(index) = segments.show(ui, chosen) {
                sheet.sight = Sight::ALL[index];
            }
        } else if sheet.is_camera_off
            && entry.connection.as_ref().is_some_and(|id| has_camera(&self.printers, id))
            && ui.add(Button::quiet("Turn camera on").icon(Icon::Video)).clicked()
        {
            sheet.is_camera_off = false;
        }
    }

    /// Puts a new picture on the graphics card.
    fn take_picture(&mut self, ui: &Ui, id: &str, sight: &Seen) {
        let Some(picture) = &sight.picture else { return };
        let known = &mut self.sheets.printers.camera;
        if known.as_ref().is_some_and(|(of, number, _)| of == id && *number == picture.number) {
            return;
        }
        let image = picture.image.clone();
        match known {
            Some((of, number, texture)) => {
                texture.set(image, TextureOptions::LINEAR);
                (*of, *number) = (id.into(), picture.number);
            }
            None => {
                let texture = ui.ctx().load_texture("camera", image, TextureOptions::LINEAR);
                *known = Some((id.into(), picture.number, texture));
            }
        }
    }

    // ---- The print ----

    /// The state is in the list at the left, and *Pause* at the top of the window.
    /// `dial` is how large it is, if there is nothing else to see of the print.
    fn job(
        &mut self,
        ui: &mut Ui,
        entry: &PrinterEntry,
        status: Option<&PrinterStatus>,
        is_choice: bool,
        dial: Option<f32>,
    ) {
        let c = colors(ui);
        let is_there =
            !matches!(entry.mood, Mood::NotConnected | Mood::Connecting | Mood::Blocked | Mood::Offline);
        let there = status.filter(|_| is_there);
        let Some((status, job)) = there.and_then(|status| Some((status, printer::job(status)?))) else {
            return self.at_rest(ui, entry, there);
        };
        let line = egui::Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), size::TARGET), line, |ui| {
            self.sights(ui, entry, is_choice);
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                truncated(ui, &job.name, Type::Title, c.ink).on_hover_text(&job.name);
            });
        });
        if job.is_over {
            if let Some(took) = job.elapsed {
                let text = format!("Took {}", duration(took.as_secs_f32()));
                label_color(ui, &text, Type::Body, c.ink_2);
            }
            return self.what_else(ui, entry, status, Some(&job.name));
        }
        let Some(id) = entry.connection.clone() else { return };
        let Some(able) = self.printers.printer(&id).map(|printer| printer.capabilities()) else { return };
        if let Some(across) = dial {
            paint_job(ui, &job, across);
        }
        let speed = printer::speed(&self.printers, &id, status, &able.controls);
        // Beside the numbers if there is room.
        let is_wide = ui.available_width() >= WIDE;
        let clock = self.workspace.clock;
        ui.horizontal(|ui| {
            let buttons = if is_wide { BUTTONS } else { 0.0 };
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width() - buttons);
                numbers(ui, &job, entry.mood == Mood::Paused, speed, clock, dial.is_some());
            });
            if is_wide {
                let line = egui::Layout::right_to_left(Align::Center);
                ui.with_layout(line, |ui| self.job_buttons(ui, &id, entry, status, &able.controls));
            }
        });
        if dial.is_none() {
            progress_bar(ui, job.done, ui.available_width(), &job.name);
        }
        if !is_wide {
            ui.horizontal(|ui| self.job_buttons(ui, &id, entry, status, &able.controls));
        }
    }

    fn job_buttons(
        &mut self,
        ui: &mut Ui,
        id: &str,
        entry: &PrinterEntry,
        status: &PrinterStatus,
        controls: &Controls,
    ) {
        let Some(job) = &status.job else { return };
        ui.spacing_mut().item_spacing.x = space::M;
        if let Some(button) = printer::stop(&self.printers, id, status, controls) {
            let look = Button::new(button.label).icon(Icon::X).height(size::PRIMARY);
            let response = ui.add_enabled(button.obstacle.is_none(), look.kind(ButtonKind::Danger));
            if response.on_disabled_hover_text(button.obstacle.unwrap_or_default()).clicked() {
                self.workspace.ask(Pending::StopPrint {
                    printer: id.into(),
                    name: entry.name.clone(),
                    job: job.name.clone(),
                    print: job.id.clone(),
                });
            }
        }
        // Most prints have nothing to skip, or nobody knows what.
        if controls.skip_objects && self.workspace.skip_obstacle(&self.printers, id).is_none() {
            let button = Button::new("Skip objects…").icon(Icon::Ban).height(size::PRIMARY);
            if ui.add(button).clicked() {
                self.workspace.begin_skipping(&self.printers, id);
            }
        }
    }

    /// Without a print: what helps, or what it was that was printed last.
    fn at_rest(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: Option<&PrinterStatus>) {
        let c = colors(ui);
        if let Some(status) = status {
            return self.what_else(ui, entry, status, None);
        }
        let config = entry.connection.as_ref().and_then(|id| self.workspace.connection(id)).cloned();
        let away = "It is switched off, or on another network.";
        let (title, about) = match (entry.mood, &config) {
            (_, None) => {
                ("Connect it to print from here and to watch it".into(), self.workspace.what_it_takes())
            }
            (Mood::Offline, Some(config)) => match &entry.seen {
                Some(seen) => (format!("Last seen {seen} at {}", config.address), away),
                None => (format!("No answer from {}", config.address), away),
            },
            (Mood::Blocked, _) => ("The connection needs a change before it works".into(), ""),
            _ => ("Waiting for its first answer".into(), ""),
        };
        let line = egui::Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), size::CAPSULE), line, |ui| {
            if let Some(config) = config.filter(|_| entry.mood == Mood::Offline)
                && ui.add(Button::new("Change the address…").height(size::PRIMARY)).clicked()
            {
                self.workspace.edit_connection(&config.id);
            }
            ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                truncated(ui, &title, Type::Strong, c.ink);
                if !about.is_empty() {
                    label_color(ui, about, Type::Small, c.ink_2);
                }
            });
        });
    }

    /// What there is to do with a printer that is free, beside the next step at the top of the window. `told` is the print
    /// that stands above already.
    fn what_else(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: &PrinterStatus, told: Option<&str>) {
        let Some(id) = entry.connection.as_deref() else { return };
        let Some(printer) = self.printers.printer(id) else { return };
        let again = self.workspace.again_step(&self.printers, id);
        let tiles = printer::spool_groups(status, &printer.capabilities().controls);
        let tiles: Vec<_> = tiles.into_iter().flat_map(|group| group.tiles).collect();
        let can = |is_it: fn(&SpoolAction) -> bool| {
            let of = move |tile: &printer::SpoolTile| {
                let action = tile.actions.iter().find(|(action, works)| *works && is_it(action))?;
                let order = action.0.order(tile.at)?;
                Some((format!("{} · {}", tile.name, tile.material), order))
            };
            tiles.iter().filter_map(of).collect::<Vec<_>>()
        };
        let load = can(|action| matches!(action, SpoolAction::Load { .. }));
        let unload = can(|action| matches!(action, SpoolAction::Unload)).into_iter().next();
        if again.is_none() && load.is_empty() && unload.is_none() {
            let text = "Print a file with the button at the top.";
            label_color(ui, text, Type::Body, colors(ui).ink_2);
            return;
        }
        let last = self.printers.last_print(id).map(|(name, _)| printer::print_name(name));
        let is_told = last.is_some() && last.as_deref() == told;
        if let (Some(step), Some(name), false) = (&again, &last, is_told) {
            self.last_print(ui, id, step, name);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::M, space::M);
            if let Some(step) = again.as_ref().filter(|_| is_told) {
                self.print_again(ui, step);
            }
            let mut chosen = None;
            if !load.is_empty() {
                let look = Button::new("Load filament").icon(Icon::ArrowDownToLine);
                let button = ui.add(look.trailing(Icon::ChevronDown).height(size::PRIMARY));
                self.begins(Region::Stage, button.id);
                rslicer_ui::menu(&button).show(|ui| {
                    for (text, order) in &load {
                        if MenuItem::new(text).icon(Icon::Spool).show(ui).clicked() {
                            chosen = Some(order.clone());
                            ui.close();
                        }
                    }
                });
            }
            if let Some((place, order)) = unload {
                let step = Step::new("Unload", Icon::ArrowUp, Act::Order(id.into(), None, order));
                let button = step_button(ui, &step, size::PRIMARY);
                if button.on_hover_text(place).clicked() {
                    self.workspace.take_step(&mut self.printers, step.act);
                }
            }
            if let Some(order) = chosen {
                self.printers.command(id, order);
            }
        });
    }

    fn print_again(&mut self, ui: &mut Ui, step: &Step) {
        let again = Button::new("Print again").icon(step.icon).height(size::PRIMARY);
        let button = ui.add_enabled(step.obstacle.is_none(), again);
        if button.on_disabled_hover_text(step.obstacle.unwrap_or_default()).clicked() {
            self.workspace.take_step(&mut self.printers, step.act.clone());
        }
    }

    /// What was printed last from here, to print it once more.
    fn last_print(&mut self, ui: &mut Ui, id: &str, step: &Step, name: &str) {
        let c = colors(ui);
        let line = egui::Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), LAST.y), line, |ui| {
            ui.spacing_mut().item_spacing.x = space::L;
            self.print_again(ui, step);
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::L;
                let (picture, _) = ui.allocate_exact_size(LAST, Sense::hover());
                self.last_picture(ui, id, picture);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space((LAST.y - Type::Strong.line_height() - Type::Small.line_height()) / 2.0);
                    truncated(ui, name, Type::Strong, c.ink);
                    label_color(ui, "Printed last from here", Type::Small, c.ink_2);
                });
            });
        });
    }
}

const TRY_AGAIN: (&str, Option<&str>) = ("Try again", None);

/// Something to know across the top of a card, with what can be done about it and why that cannot be done. `corner` is that
/// of the card, for the first of them only. `more` goes below. Returns what was chosen.
pub(super) fn strip(
    ui: &mut Ui,
    corner: &mut u8,
    tone: Tone,
    title: &str,
    about: &str,
    actions: &[(&str, Option<&str>)],
    more: impl FnOnce(&mut Ui),
) -> Option<usize> {
    let c = colors(ui);
    let (icon, ink, fill) = tone_look(c, tone);
    let top = std::mem::take(corner);
    let mut chosen = None;
    // The edge of the card stays visible around it.
    let frame = egui::Frame::new().fill(fill).outer_margin(egui::Margin {
        left: 1,
        right: 1,
        top: top.min(1) as i8,
        bottom: 0,
    });
    let frame = frame.corner_radius(CornerRadius { nw: top, ne: top, sw: 0, se: 0 });
    frame.inner_margin(egui::Margin::symmetric(space::XL as i8, space::L as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            let sign = vec2(size::ICON, Type::Strong.line_height());
            let (sign, _) = ui.allocate_exact_size(sign, Sense::hover());
            icon.paint(ui.painter(), sign.center(), size::ICON, ink);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = space::HAIR;
                label(ui, title, Type::Strong);
                if !about.is_empty() {
                    label_color(ui, about, Type::Small, c.ink_2);
                }
                if !actions.is_empty() {
                    ui.add_space(space::S);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.spacing_mut().item_spacing.x = space::M;
                    for (index, (name, obstacle)) in actions.iter().enumerate() {
                        let button = ui.add_enabled(obstacle.is_none(), Button::new(name).opaque());
                        if button.on_disabled_hover_text(obstacle.unwrap_or_default()).clicked() {
                            chosen = Some(index);
                        }
                    }
                });
                more(ui);
            });
        });
    });
    chosen
}

/// How far the print is and how long it takes from now on, as a dial.
fn paint_job(ui: &mut Ui, job: &JobOnShow, across: f32) {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), across), Sense::hover());
    response.widget_info(|| WidgetInfo {
        value: job.done.map(|done| f64::from((done * 100.0).round())),
        ..WidgetInfo::labeled(Role::ProgressIndicator, true, &job.name)
    });
    let center = rect.center();
    paint_dial(ui, center, across / 2.0 - space::XS, job.done.unwrap_or_default());
    let put = |text: String, style: Type, ink, y: f32| {
        ui.painter().text(center + vec2(0.0, y), egui::Align2::CENTER_CENTER, text, style.font(), ink);
    };
    match (job.done, job.left) {
        (Some(done), Some(left)) => {
            put(format!("{:.0}%", done * 100.0), Type::Display, c.ink, -space::M);
            put(format!("{} left", duration(left.as_secs_f32())), Type::Body, c.ink_2, space::XL);
        }
        (Some(done), None) => put(format!("{:.0}%", done * 100.0), Type::Display, c.ink, 0.0),
        (None, _) => put("Getting ready".into(), Type::Strong, c.ink, 0.0),
    }
}

/// How far the print is, large, and what goes with it. The dial has said the first two.
fn numbers(
    ui: &mut Ui,
    job: &JobOnShow,
    is_paused: bool,
    speed: Option<Speed>,
    clock: Clock,
    has_dial: bool,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XXL;
        match job.done {
            _ if has_dial => {}
            Some(done) => _ = figures(ui, &[(&format!("{:.0}", done * 100.0), "%")], Type::Display),
            None => _ = label(ui, "Getting ready", Type::Title),
        }
        let mut facts: Vec<(String, &str)> = Vec::new();
        if let Some(left) = job.left {
            if !has_dial {
                facts.push((duration(left.as_secs_f32()), "Left"));
            }
            let time = if is_paused { None } else { printer::done_at(clock, &chrono::Local::now(), left) };
            facts.extend(time.map(|time| (time, "Done at")));
        }
        facts.extend(job.layer.clone().map(|layer| (layer, "Layer")));
        facts.extend(speed.map(|speed| match speed {
            Speed::Percent(percent) => (format!("{percent}%"), "Speed"),
            Speed::Level(level) => {
                let name =
                    SPEED_LEVELS.iter().find(|(known, _)| *known == level).map_or("", |(_, name)| name);
                (name.to_owned(), "Speed")
            }
        }));
        for (value, caption) in facts {
            // The most important come first.
            if ui.available_width() > text_width(ui, &value, Type::ValueStrong) {
                fact(ui, caption, &value);
            }
        }
    });
}

/// What it is, and below that how much.
fn fact(ui: &mut Ui, caption: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        label_color(ui, caption, Type::Caption, colors(ui).ink_2);
        label(ui, value, Type::ValueStrong);
    });
}

/// Words over the picture of the camera, which can be of any color.
fn caption(ui: &Ui, rect: Rect, text: &str) {
    let c = colors(ui);
    let galley = ui.painter().layout(text.to_owned(), Type::Small.font(), c.on_veil, rect.width() - 64.0);
    let corner: Pos2 = rect.left_bottom() + vec2(space::L, -galley.size().y - space::L - space::M);
    let plate = Rect::from_min_size(corner, galley.size() + 2.0 * vec2(space::M, space::XS));
    ui.painter().rect_filled(plate, radius::CONTROL, c.veil);
    ui.painter().galley(plate.min + vec2(space::M, space::XS), galley, c.on_veil);
}
