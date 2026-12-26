//! The middle of the window in Printers: what the camera sees and the print that is running.

use egui::{
    Align, CornerRadius, Id, Pos2, Rect, Role, ScrollArea, Sense, TextureOptions, Ui, UiBuilder, WidgetInfo,
    pos2, vec2,
};
use rslicer_device::{Controls, Link, PrinterStatus};
use rslicer_ui::theme::{Type, colors, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, MenuItem, Surface, figures, icon_button, label, label_color, progress_bar,
    state_line, text_width, truncated,
};

use super::{inside, step_button};
use crate::printers::camera::Sight;
use crate::state::printer::{self, JobOnShow, Mood, SPEED_LEVELS, Speed, SpoolAction};
use crate::state::stage::PrinterPage;
use crate::state::steps::{Act, Step};
use crate::state::tone::Tone;
use crate::state::workspace::{Pending, PrinterEntry};
use crate::view::shell::cover;
use crate::view::{Layout, Region, Shell, duration, tone_look};

/// The camera is as wide as the window allows, up to this.
const WIDEST: f32 = 1040.0;
/// What is left below the camera. What needs more scrolls.
const JOB: f32 = 252.0;
const SHAPE: f32 = 9.0 / 16.0;
/// Pictures of printers are not sharp when they are larger.
const PORTRAIT: f32 = 220.0;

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

    fn one_printer(&mut self, ui: &mut Ui, layout: &Layout, entry: &PrinterEntry) {
        let stage = layout.stage;
        cover(ui, Id::unique("printers"), stage);
        let status = entry.connection.as_ref().and_then(|id| self.printers.status(id));
        let printer = entry.connection.as_ref().and_then(|id| self.printers.printer(id));
        // It follows from the window and the printer alone, so that nothing jumps when there is more or less to say.
        let width = ((stage.height() - JOB - space::GAP) / SHAPE).clamp(440.0, WIDEST).min(stage.width());
        let most = (stage.height() - JOB - space::GAP).max(180.0);
        let has_camera = printer.is_some_and(|printer| printer.capabilities().camera);
        let height = if has_camera { width * SHAPE } else { PORTRAIT + 3.0 * space::XXL }.min(most);
        let column = Rect::from_center_size(stage.center(), vec2(width, stage.height()));
        let mut child = ui.new_child(UiBuilder::new().id_salt(("printer", &entry.id)).max_rect(column));
        let area = ScrollArea::vertical().auto_shrink([false, false]);
        let area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        area.show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            self.camera_or_portrait(ui, layout, entry, status.as_deref(), rect);
            ui.add_space(space::GAP);
            let surface = Surface::panel().named("Print and controls").backdrop(layout.backdrop).margin(0);
            surface.show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.alerts(ui, entry, status.as_deref());
                egui::Frame::new().inner_margin(space::XL).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = space::M;
                    self.job(ui, entry, status.as_deref());
                });
            });
        });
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
            let about = match load {
                _ if complaint.is_past => "The print goes on, so this may be settled already.",
                Some(_) => "Put in a new spool, load it, and resume the print.",
                None if is_waiting => "Settle it at the printer, then resume the print.",
                None => "",
            };
            let tone = if is_waiting { Tone::Warning } else { complaint.tone };
            let about = format!("{about} Code {}", complaint.code);
            let actions: Vec<_> = load.iter().map(|step| (step.label.as_str(), step.obstacle)).collect();
            if strip(ui, &mut corner, tone, &complaint.text, about.trim(), &actions, |_| {}).is_some()
                && let Some(step) = load
            {
                self.workspace.take_step(&mut self.printers, step.act.clone());
            }
        }
        self.transfers(ui, id, Some(&mut corner));
    }

    // ---- The picture ----

    /// What the camera sees, or the printer's picture.
    fn camera_or_portrait(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        entry: &PrinterEntry,
        status: Option<&PrinterStatus>,
        rect: Rect,
    ) {
        let is_online = status.is_some_and(|status| status.link == Link::Online);
        let camera = entry.connection.as_ref().filter(|id| {
            is_online && self.printers.printer(id).is_some_and(|printer| printer.capabilities().camera)
        });
        let is_off = self.sheets.printers.is_camera_off;
        let sight = camera.filter(|_| !is_off).map(|id| self.printers.camera(id));
        if let Some((id, sight)) = camera.zip(sight.as_ref()) {
            self.take_picture(ui, id, sight);
        }
        let texture = self.sheets.printers.camera.as_ref();
        let texture = texture
            .filter(|(of, ..)| Some(of) == camera && sight.as_ref().is_some_and(|s| s.picture.is_some()));
        let text = sight.as_ref().and_then(printer::camera_text);
        if let Some((.., texture)) = texture {
            let response = ui.interact(rect, Id::unique("camera"), Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Picture of the camera"));
            picture(ui, texture, rect);
            if let Some(text) = &text {
                caption(ui, rect, text);
            }
            // The age goes on even if nothing new arrives.
            if let Some(picture) = sight.as_ref().and_then(|sight| sight.picture.as_ref()) {
                ui.ctx().request_repaint_after(printer::camera_wait(picture));
            }
        } else {
            Surface::panel().backdrop(layout.backdrop).paint(ui, rect);
            let side = PORTRAIT.min(rect.height() - 72.0).max(64.0);
            let center = rect.center() - vec2(0.0, space::L);
            self.portrait(ui, entry.picture.as_ref(), Rect::from_center_size(center, vec2(side, side)));
            let below = Rect::from_min_max(pos2(rect.left(), center.y + side / 2.0 + space::M), rect.max);
            let text = match text {
                Some(text) => text,
                None if is_off && camera.is_some() => "The camera is off".into(),
                None => entry.model.clone(),
            };
            inside(ui, below.shrink2(vec2(space::XXL, 0.0)), |ui| {
                ui.vertical_centered(|ui| label_color(ui, &text, Type::Body, colors(ui).ink_2));
            });
        }
        if camera.is_some() {
            let corner = Rect::from_min_size(
                rect.right_top() + vec2(-size::TARGET - space::M, space::M),
                vec2(size::TARGET, size::TARGET),
            );
            ui.painter().rect_filled(corner, radius::CONTROL, colors(ui).raised);
            let (icon, name) =
                if is_off { (Icon::Video, "Turn camera on") } else { (Icon::VideoOff, "Turn camera off") };
            if inside(ui, corner, |ui| icon_button(ui, icon, name).clicked()) {
                self.sheets.printers.is_camera_off = !is_off;
            }
        }
    }

    /// Puts a new picture on the graphics card.
    fn take_picture(&mut self, ui: &Ui, id: &str, sight: &Sight) {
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

    fn job(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: Option<&PrinterStatus>) {
        let c = colors(ui);
        let is_there =
            !matches!(entry.mood, Mood::NotConnected | Mood::Connecting | Mood::Blocked | Mood::Offline);
        let there = status.filter(|_| is_there);
        let Some((status, job)) = there.and_then(|status| Some((status, printer::job(status)?))) else {
            return self.at_rest(ui, entry, there);
        };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let (icon, ink, _) = tone_look(c, job.tone);
                let is_plain = matches!(job.tone, Tone::Active | Tone::Plain);
                let icon = if is_plain { Icon::Printer } else { icon };
                state_line(ui, icon, if is_plain { c.ink_2 } else { ink }, job.state);
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    truncated(ui, &job.name, Type::Strong, c.ink).on_hover_text(&job.name);
                });
            });
        });
        if job.is_over {
            if let Some(took) = job.elapsed {
                let text = format!("Took {}", duration(took.as_secs_f32()));
                label_color(ui, &text, Type::Body, c.ink_2);
            }
            return self.what_else(ui, entry, status);
        }
        let Some(id) = entry.connection.clone() else { return };
        let Some(able) = self.printers.printer(&id).map(|printer| printer.capabilities()) else { return };
        let speed = printer::speed(&self.printers, &id, status, &able.controls);
        numbers(ui, &job, entry.mood == Mood::Paused, speed);
        progress_bar(ui, job.done, ui.available_width(), &job.name);
        self.job_buttons(ui, &id, entry, status, &able.controls);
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
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            if let Some(step) = self.workspace.pause_step(&self.printers, id) {
                let response = step_button(ui, &step, size::PRIMARY);
                self.begins(Region::Stage, response.id);
                if response.clicked() {
                    self.workspace.take_step(&mut self.printers, step.act);
                }
            }
            if controls.skip_objects {
                let button = Button::new("Skip objects…").icon(Icon::SquareDashed).height(size::PRIMARY);
                let obstacle = self.workspace.skip_obstacle(&self.printers, id);
                let button = ui.add_enabled(obstacle.is_none(), button);
                if button.on_disabled_hover_text(obstacle.unwrap_or_default()).clicked() {
                    self.workspace.begin_skipping(&self.printers, id);
                }
            }
            let Some(button) = printer::stop(&self.printers, id, status, controls) else { return };
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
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
            });
        });
    }

    /// Without a print: how the printer is, and what helps.
    fn at_rest(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: Option<&PrinterStatus>) {
        let c = colors(ui);
        let about = match entry.mood {
            _ if entry.connection.is_none() => self.workspace.what_it_takes().into(),
            Mood::NotConnected | Mood::Connecting => "Waiting for its first answer.".into(),
            Mood::Offline => match &entry.seen {
                Some(seen) => format!("Last seen {seen}. It is switched off, or on another network."),
                None => "It is switched off, or on another network.".into(),
            },
            Mood::Blocked => "The connection needs a change before it works.".into(),
            Mood::Online => "It does not say what it is doing.".into(),
            _ => "Nothing is printing.".into(),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            label(ui, entry.mood.label(), Type::Title);
            label_color(ui, &about, Type::Body, c.ink_2);
        });
        if let Some(status) = status {
            self.what_else(ui, entry, status);
        }
    }

    /// What there is to do with a printer that is free, beside the next step at the top of the window.
    fn what_else(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: &PrinterStatus) {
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
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::M, space::M);
            if let Some(step) = again
                && step_button(ui, &step, size::PRIMARY).clicked()
            {
                self.workspace.take_step(&mut self.printers, step.act);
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

/// How far the print is, large, and what goes with it.
fn numbers(ui: &mut Ui, job: &JobOnShow, is_paused: bool, speed: Option<Speed>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XXL;
        match job.done {
            Some(done) => _ = figures(ui, &[(&format!("{:.0}", done * 100.0), "%")], Type::Display),
            None => _ = label(ui, "Getting ready", Type::Title),
        }
        let mut facts: Vec<(String, &str)> = Vec::new();
        if let Some(left) = job.left {
            facts.push((duration(left.as_secs_f32()), "Left"));
            let time = if is_paused { None } else { printer::done_at(&chrono::Local::now(), left) };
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

/// Fills `rect` with the picture as far as its shape allows, with round corners.
fn picture(ui: &Ui, texture: &egui::TextureHandle, rect: Rect) {
    let corner = CornerRadius::same(radius::PANEL);
    let from = texture.resolution_vec2();
    let scale = (rect.width() / from.x).min(rect.height() / from.y);
    let shown = Rect::from_center_size(rect.center(), from * scale);
    if (shown.size() - rect.size()).abs().max_elem() > 1.0 {
        ui.painter().rect_filled(rect, corner, colors(ui).sunken);
    }
    egui::Image::new((texture.id(), shown.size())).corner_radius(corner).paint_at(ui, shown);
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
