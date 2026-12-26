//! The inspector in Printers: what there is to see, set and do about the printer on show.

use std::fmt::Write;

use egui::{Align, Color32, Id, Layout, Rect, Response, Role, ScrollArea, Sense, Stroke, StrokeKind};
use egui::{Ui, WidgetInfo, pos2, vec2};
use rslicer_device::{Axis, Command as Order, Controls, Link, PrinterStatus};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, Section, Segment, Segments, hairline, icon_button, label,
    label_color, paint_swatch, switch, truncated,
};

use super::{mood_dot, mood_ink, remark, row};
use crate::printers::spools;
use crate::state::connecting::readable_by_others;
use crate::state::printer::{self, AXES, Asks, SPEED_LEVELS, Section as Part, Speed, SpoolAction, SpoolTile};
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::Tone;
use crate::state::workspace::{Pending, PrinterEntry};
use crate::view::{Region, Shell, menu_row};

/// How far a button of *Move* goes, in millimeters.
const STEPS: [(&str, f32); 3] = [("0.1", 0.1), ("1", 1.0), ("10", 10.0)];
const PAD: f32 = 40.0;
const FIELD: f32 = 76.0;

/// What a part is about: the printer, by its id, and what it said last.
struct Subject<'a> {
    id: &'a str,
    status: &'a PrinterStatus,
    can: &'a Controls,
}

impl Shell {
    pub(in crate::view) fn printer_inspector(&mut self, ui: &mut Ui) {
        let id = self.workspace.shown_printer();
        let entries = self.workspace.printer_entries(&self.printers);
        let Some(entry) = entries.iter().find(|entry| Some(&entry.id) == id.as_ref()) else { return };
        self.printer_header(ui, entry, entries.len() > 1);
        hairline(ui);
        let parts = self.workspace.printer_sections(&self.printers, entry);
        let status = entry.connection.as_ref().and_then(|id| self.printers.status(id));
        let printer = entry.connection.as_ref().and_then(|id| self.printers.printer(id));
        let can = printer.map(|printer| printer.capabilities().controls).unwrap_or_default();
        let is_online = status.as_ref().is_some_and(|status| status.link == Link::Online);
        // Pausing and stopping stay possible: they are worth a try.
        let is_locked = status.as_ref().is_some_and(|status| status.commands_locked);
        ScrollArea::vertical().id_salt(("printer parts", &entry.id)).auto_shrink([false, false]).show(
            ui,
            |ui| {
                for (index, part) in parts.iter().enumerate() {
                    if index > 0 {
                        hairline(ui);
                    }
                    let is_open = match part {
                        Part::Temperatures | Part::Spools | Part::FansAndSpeed => true,
                        Part::Connection | Part::Profile => entry.connection.is_none(),
                        Part::Move | Part::Maintenance => false,
                    };
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
                        let section = Section::new(part.label(), Id::unique((&entry.id, part)));
                        section.default_open(is_open).show(ui, |ui| {
                            let margin = egui::Margin { left: 10, right: 6, top: 2, bottom: 8 };
                            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = space::XS;
                                let obeys = is_online && (!is_locked || *part == Part::Spools);
                                let subject = status.as_deref().map(|status| Subject {
                                    id: &entry.id,
                                    status,
                                    can: &can,
                                });
                                match (part, subject) {
                                    (Part::Connection, _) => {
                                        self.connection_facts(ui, entry, status.as_deref())
                                    }
                                    (Part::Profile, _) => self.profile(ui, entry),
                                    (_, Some(subject)) => {
                                        ui.add_enabled_ui(obeys, |ui| match part {
                                            Part::Temperatures => self.temperatures(ui, &subject),
                                            Part::Spools => self.spools(ui, &subject),
                                            Part::Move => self.movement(ui, &subject),
                                            Part::FansAndSpeed => self.fans_and_speed(ui, &subject),
                                            Part::Maintenance => self.maintenance(ui, &subject, &entry.name),
                                            Part::Connection | Part::Profile => {}
                                        });
                                    }
                                    (_, None) => {}
                                }
                            });
                        });
                    });
                }
            },
        );
    }

    /// Its name, how it is doing, and what can be done with it as a whole.
    fn printer_header(&mut self, ui: &mut Ui, entry: &PrinterEntry, has_others: bool) {
        let c = colors(ui);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let more = icon_button(ui, Icon::Ellipsis, "Change or remove this printer");
                self.begins(Region::Inspector, more.id);
                rslicer_ui::menu(&more).show(|ui| self.printer_menu(ui, entry));
                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    if has_others && icon_button(ui, Icon::ArrowLeft, "All printers").clicked() {
                        self.workspace.show(Surface::Printer(PrinterPage::Overview));
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = space::HAIR;
                        truncated(ui, &entry.name, Type::Title, c.ink).on_hover_text(&entry.model);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::S;
                            let (dot, _) = ui.allocate_exact_size(
                                vec2(size::DOT + space::HAIR, Type::Small.line_height()),
                                Sense::hover(),
                            );
                            mood_dot(ui, dot.center(), entry.mood);
                            let ink = mood_ink(ui, entry.mood);
                            truncated(ui, &entry.text, Type::Small, ink).on_hover_text(&entry.text);
                        });
                    });
                });
            });
        });
    }

    // ---- Heat ----

    fn temperatures(&mut self, ui: &mut Ui, of: &Subject) {
        let c = colors(ui);
        let heats = printer::temperatures(&self.printers, of.id, of.status, of.can);
        for heat in &heats {
            row(ui, &heat.name, |ui| {
                if let Some(most) = heat.most {
                    let mut goal = f64::from(heat.goal);
                    let title = format!("{} temperature", heat.name);
                    let field = NumberField::new(&title, &mut goal).unit("°C").range(0.0, most.into());
                    let field = field.step(5.0).decimals(0).width(FIELD);
                    if is_set(&field.show(ui, Id::unique((of.id, &heat.name)))) {
                        self.printers.command(of.id, heat.heater.order(goal as u16));
                    }
                    let (arrow, _) =
                        ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON_SMALL), Sense::hover());
                    Icon::ArrowRight.paint(ui.painter(), arrow.center(), size::ICON_SMALL, c.ink_3);
                }
                label(ui, &format!("{:.0} °C", heat.now), Type::Value);
            });
        }
        let goals = printer::nozzle_goals(of.status, of.can);
        let cooling = printer::cooling(&heats, of.status);
        if goals.is_empty() && cooling.is_empty() {
            return;
        }
        ui.add_space(space::XS);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::XS, space::XS);
            for (material, celsius) in goals {
                let order = Order::Nozzle { extruder: 0, celsius };
                let can = order.check(of.status.activity).is_ok();
                let button = ui.add_enabled(can, Button::new(&format!("{material} {celsius} °C")));
                let about = format!("Heats the nozzle for the {material} that is loaded");
                if button.on_hover_text(about).clicked() {
                    self.printers.command(of.id, order);
                }
            }
            if !cooling.is_empty() && ui.add(Button::new("Cool down").icon(Icon::Power)).clicked() {
                for order in cooling {
                    self.printers.command(of.id, order);
                }
            }
        });
    }

    fn fans_and_speed(&mut self, ui: &mut Ui, of: &Subject) {
        match printer::speed(&self.printers, of.id, of.status, of.can) {
            Some(Speed::Percent(now)) => row(ui, "Speed", |ui| {
                let mut percent = f64::from(now);
                let field = NumberField::new("Speed", &mut percent).unit("%").range(10.0, 300.0).step(10.0);
                if is_set(&field.decimals(0).width(FIELD).show(ui, Id::unique((of.id, "speed")))) {
                    self.printers.command(of.id, Order::SpeedPercent(percent as u16));
                }
            }),
            Some(Speed::Level(now)) => {
                let items = SPEED_LEVELS.map(|(_, name)| Segment::new(name));
                let chosen = SPEED_LEVELS.iter().position(|(level, _)| *level == now);
                let segments = Segments::new(Id::unique((of.id, "speed")), "Speed", &items);
                if let Some(index) = segments.width(ui.available_width()).show(ui, chosen) {
                    self.printers.command(of.id, Order::SpeedLevel(SPEED_LEVELS[index].0));
                }
            }
            None => {}
        }
        for line in printer::fans(&self.printers, of.id, of.status, of.can) {
            row(ui, line.name, |ui| {
                if !line.is_adjustable {
                    label(ui, &format!("{} %", line.percent), Type::Value);
                    return;
                }
                let mut percent = f64::from(line.percent);
                let title = format!("{} fan", line.name);
                let field = NumberField::new(&title, &mut percent).unit("%").range(0.0, 100.0);
                let field = field.step(10.0).decimals(0).width(FIELD);
                if is_set(&field.show(ui, Id::unique((of.id, "fan", line.name)))) {
                    let order = Order::Fan { fan: line.fan, percent: percent as u8 };
                    self.printers.command(of.id, order);
                }
            });
        }
        if let Some(mut on) = printer::light(&self.printers, of.id, of.status) {
            row(ui, "Light", |ui| {
                ui.add_enabled_ui(of.can.light, |ui| {
                    if switch(ui, &mut on, "Light").clicked() {
                        self.printers.command(of.id, Order::ChamberLight(on));
                    }
                });
            });
        }
    }

    // ---- Spools ----

    fn spools(&mut self, ui: &mut Ui, of: &Subject) {
        let c = colors(ui);
        if of.status.is_changing_filament {
            remark(ui, Tone::Plain, "The printer is changing the filament.");
        }
        for group in printer::spool_groups(of.status, of.can) {
            if let Some(title) = &group.title {
                label_color(ui, title, Type::Small, c.ink_2);
            }
            let columns = group.tiles.len().clamp(2, 4) as f32;
            let width = ((ui.available_width() - (columns - 1.0) * space::S) / columns).floor();
            for tiles in group.tiles.chunks(columns as usize) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S;
                    for tile in tiles {
                        let response = spool(ui, tile, width);
                        rslicer_ui::menu(&response).show(|ui| self.spool_menu(ui, of.id, tile));
                    }
                });
            }
            ui.add_space(space::XS);
        }
        let about = "Replaces the filaments of the project by what is loaded, with the colors";
        if ui.add(Button::new("Use in the project").icon(Icon::Palette)).on_hover_text(about).clicked() {
            self.workspace.adopt_spools(&spools::spools(of.status));
        }
    }

    fn spool_menu(&mut self, ui: &mut Ui, id: &str, tile: &SpoolTile) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (action, works) in &tile.actions {
            let icon = match action {
                SpoolAction::Load { .. } => Icon::ArrowDownToLine,
                SpoolAction::Unload => Icon::ArrowUp,
                SpoolAction::Describe => Icon::Pencil,
                SpoolAction::ReadTag => Icon::ScanLine,
            };
            if menu_row(ui, Some(icon), action.label(), "", *works) {
                match action.order(tile.at) {
                    Some(order) => self.printers.command(id, order),
                    None => self.edit_spool(id, tile.at, tile.name.clone(), &tile.slot),
                }
            }
        }
    }

    // ---- Moving ----

    fn movement(&mut self, ui: &mut Ui, of: &Subject) {
        let movement = printer::movement(of.status);
        let why = movement.obstacle;
        if let Some(why) = why {
            label_color(ui, why, Type::Small, colors(ui).ink_2);
        }
        let mut order = None;
        ui.add_enabled_ui(why.is_none(), |ui| {
            row(ui, "Step", |ui| {
                let items = STEPS.map(|(text, _)| Segment::new(text).detail("mm"));
                let segments = Segments::new(Id::unique("jog step"), "Step", &items);
                if let Some(step) = segments.width(200.0).show(ui, Some(self.sheets.printers.step)) {
                    self.sheets.printers.step = step;
                }
            });
            ui.add_space(space::XS);
            let mm = STEPS[self.sheets.printers.step.min(STEPS.len() - 1)].1;
            order = pad(ui, mm);
        });
        match order {
            Some(Order::Home) if movement.has_print => {
                self.workspace.ask(Pending::ClearPlate { printer: of.id.into(), order: Order::Home });
            }
            Some(order) => self.printers.command(of.id, order),
            None => {}
        }
        ui.add_space(space::S);
        let why = movement.filament_obstacle;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            for (text, icon, mm) in
                [("Push filament", Icon::ArrowDownToLine, 10.0), ("Pull filament", Icon::ArrowUp, -10.0)]
            {
                let button = ui.add_enabled(why.is_none(), Button::new(text).icon(icon));
                let button = button.on_hover_text(format!("{} mm", f32::abs(mm)));
                if button.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                    self.printers.command(of.id, printer::push(mm));
                }
            }
        });
    }

    // ---- Maintenance ----

    fn maintenance(&mut self, ui: &mut Ui, of: &Subject, name: &str) {
        let c = colors(ui);
        ui.spacing_mut().item_spacing.y = space::HAIR;
        for upkeep in printer::upkeep(of.status, of.can) {
            let kind = if upkeep.asks == Asks::IsMeant { ButtonKind::Danger } else { ButtonKind::Secondary };
            let button = Button::new(upkeep.label).kind(kind).min_width(ui.available_width());
            let button = ui.add_enabled(upkeep.obstacle.is_none(), button);
            if button.on_disabled_hover_text(upkeep.obstacle.unwrap_or_default()).clicked() {
                let (id, order) = (of.id.to_owned(), upkeep.order.clone());
                match upkeep.asks {
                    Asks::Nothing => self.printers.command(&id, order),
                    Asks::IsPlateClear => self.workspace.ask(Pending::ClearPlate { printer: id, order }),
                    Asks::IsMeant => {
                        self.workspace.ask(Pending::EmergencyStop { printer: id, name: name.into() });
                    }
                }
            }
            label_color(ui, upkeep.obstacle.unwrap_or(upkeep.about), Type::Small, c.ink_2);
            ui.add_space(space::S);
        }
    }

    // ---- What it is ----

    fn connection_facts(&mut self, ui: &mut Ui, entry: &PrinterEntry, status: Option<&PrinterStatus>) {
        let c = colors(ui);
        let config = entry.connection.as_ref().and_then(|id| self.workspace.connection(id)).cloned();
        let Some(config) = config else {
            let text = "Nothing connects to it yet. It takes a click and a code.";
            label_color(ui, text, Type::Body, c.ink_2);
            if ui.add(Button::new("Find it on the network…").icon(Icon::Wifi)).clicked() {
                self.add_connection();
            }
            return;
        };
        let wanted = config.kind.fields();
        let mut facts = vec![("Kind", config.kind.label().to_owned()), ("Address", config.address.clone())];
        facts.push(("Serial number", config.serial.clone()));
        facts.extend(status.and_then(|s| s.firmware.clone()).map(|version| ("Firmware", version)));
        facts.extend(status.and_then(|s| s.wifi_dbm).map(|dbm| ("Wi-Fi", format!("{dbm} dBm"))));
        let has_secret =
            wanted.access_code || wanted.password || wanted.user_password || wanted.api_key || wanted.login;
        if has_secret {
            facts.push(("Secrets", "In the system's keychain".into()));
        }
        for (name, value) in facts.iter().filter(|(_, value)| !value.is_empty()) {
            row(ui, name, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    truncated(ui, value, Type::Value, c.ink_2).on_hover_text(value);
                });
            });
        }
        if let [pin, ..] = config.trust.pins.as_slice() {
            let whole = pin.to_string();
            let mut short: String = whole.chars().take(11).collect();
            _ = write!(short, "…{}", whole.get(whole.len().saturating_sub(5)..).unwrap_or_default());
            row(ui, "Certificate", |ui| {
                let text = format!("The only one that is accepted. SHA-256\n{whole}");
                label_color(ui, &short, Type::Value, c.ink_2).on_hover_text(text);
            });
        }
        if let Some(text) = readable_by_others(&config) {
            remark(ui, Tone::Warning, text);
        }
        ui.add_space(space::XS);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            if ui.add(Button::new("Change…").icon(Icon::Pencil)).clicked() {
                self.workspace.edit_connection(&config.id);
            }
            if ui.add(Button::quiet("Connect again").icon(Icon::RefreshCw)).clicked() {
                self.printers.reconnect(&config);
            }
        });
    }

    fn profile(&mut self, ui: &mut Ui, entry: &PrinterEntry) {
        let Some(preset) = &entry.preset else { return };
        let ink = colors(ui).ink_2;
        if entry.is_in_use {
            label_color(ui, "The project on the plate is for this printer.", Type::Body, ink);
            if ui.add(Button::new("Open its settings").icon(Icon::SlidersHorizontal)).clicked() {
                self.workspace.show_printer_settings();
            }
        } else {
            label_color(ui, "The project on the plate is for another printer.", Type::Body, ink);
            if ui.add(Button::new("Use this one for the project").icon(Icon::Check)).clicked() {
                self.workspace.choose_printer(preset);
            }
        }
    }
}

/// Whether a value was settled, and not only passed on the way to another one.
fn is_set(response: &Response) -> bool {
    response.changed() && !response.dragged() || response.drag_stopped()
}

/// The buttons that move the axes: a cross as seen from above, and the height beside it.
fn pad(ui: &mut Ui, mm: f32) -> Option<Order> {
    let gap = space::XS;
    let c = colors(ui);
    let size = vec2(5.0 * PAD + 3.0 * gap, 3.0 * PAD + 2.0 * gap);
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    let left = all.center().x - size.x / 2.0;
    let place = |column: f32, row: f32| {
        let min = pos2(left + column * (PAD + gap), all.top() + row * (PAD + gap));
        Rect::from_min_size(min, vec2(PAD, PAD))
    };
    let mut chosen = None;
    let mut add = |ui: &mut Ui, rect: Rect, icon: Icon, name: &str, order: Order| {
        if pad_button(ui, rect, icon, name).clicked() {
            chosen = Some(order);
        }
    };
    let [x, y, z] = AXES;
    let far = |about: &str| format!("Move {mm} mm {about}");
    add(ui, place(1.0, 0.0), Icon::ArrowUp, &far(y.3), printer::jog(Axis::Y, mm));
    add(ui, place(0.0, 1.0), Icon::ArrowLeft, &far(x.2), printer::jog(Axis::X, -mm));
    add(ui, place(1.0, 1.0), Icon::House, "Home", Order::Home);
    add(ui, place(2.0, 1.0), Icon::ArrowRight, &far(x.3), printer::jog(Axis::X, mm));
    add(ui, place(1.0, 2.0), Icon::ArrowDown, &far(y.2), printer::jog(Axis::Y, -mm));
    // Which way is up depends on what moves in this printer, so the signs count for the distance to the nozzle.
    let column = 4.0;
    add(ui, place(column, 0.0), Icon::Plus, &far(z.3), printer::jog(Axis::Z, mm));
    add(ui, place(column, 2.0), Icon::Minus, &far(z.2), printer::jog(Axis::Z, -mm));
    let middle = place(column, 1.0);
    let text = |at, text: &str, style: Type, ink| {
        ui.painter().text(at, egui::Align2::CENTER_CENTER, text, style.font(), ink);
    };
    text(middle.center() - vec2(0.0, 7.0), "Z", Type::Strong, c.ink);
    text(middle.center() + vec2(0.0, 8.0), "Distance", Type::Caption, c.ink_2);
    chosen
}

fn pad_button(ui: &mut Ui, rect: Rect, icon: Icon, name: &str) -> Response {
    let c = colors(ui);
    let response = ui.interact(rect, Id::unique(("pad", icon)), Sense::click());
    let is_enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, is_enabled, name));
    let fill = if response.hovered() && is_enabled { c.button_hover } else { c.button };
    ui.painter().rect(rect, radius::CONTROL, fill, Stroke::new(1.0, c.edge), StrokeKind::Inside);
    icon.paint(ui.painter(), rect.center(), size::ICON_DOCK, c.ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(name)
}

/// A spool: its color with how much is left, its place and its material.
fn spool(ui: &mut Ui, tile: &SpoolTile, width: f32) -> Response {
    let c = colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 72.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &tile.about));
    let fill = if response.hovered() { c.button_hover } else { c.raised };
    let edge = if tile.is_in_use { Stroke::new(1.5, c.ink) } else { Stroke::new(1.0, c.line) };
    ui.painter().rect(rect, radius::CARD, fill, edge, StrokeKind::Inside);
    let band = Rect::from_min_size(rect.min + vec2(5.0, 5.0), vec2(rect.width() - 10.0, size::TARGET));
    if tile.colors.is_empty() {
        ui.painter().rect(band, radius::MARK, c.sunken, Stroke::new(1.0, c.line), StrokeKind::Inside);
    }
    let share = band.width() / tile.colors.len().max(1) as f32;
    for (index, [r, g, b, a]) in tile.colors.iter().enumerate() {
        let left = band.left() + share * index as f32;
        let part = Rect::from_min_size(pos2(left, band.top()), vec2(share, band.height()));
        // See-through filament has to be seen all the same.
        paint_swatch(ui, part, Color32::from_rgba_unmultiplied(*r, *g, *b, (*a).max(60)), "");
    }
    let words = Rect::from_min_max(pos2(band.left() + 2.0, band.bottom() + 4.0), rect.max - vec2(6.0, 2.0));
    let ink = if tile.is_known { c.ink } else { c.ink_2 };
    let line = |ui: &Ui, text: String, style: Type, ink, y: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, style.font(), ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(words.width());
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(pos2(words.left(), y), galley, ink);
    };
    let mut place = tile.name.clone();
    if let Some(left) = tile.percent_left {
        _ = write!(place, " · {left}%");
    }
    line(ui, tile.material.clone(), Type::Strong, ink, words.top());
    line(ui, place, Type::Caption, c.ink_2, words.top() + Type::Strong.line_height());
    focus_ring(ui, &response, rect);
    response.on_hover_text(&tile.about)
}
