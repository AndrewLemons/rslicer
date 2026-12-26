//! The user's printers: all at a glance, one in detail, and setting up a connection.

mod send;
mod skipping;
mod spool_edit;

use std::time::Duration;

use egui::{
    Align, Color32, CornerRadius, Id, Layout, Popup, Rect, ScrollArea, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, WidgetInfo, vec2,
};
use rslicer_device::{
    Activity, Command as Order, Device, Error, HostKind, Link, PrinterConfig, PrinterStatus, login,
};
use rslicer_ui::theme::{COMPACT_HEIGHT, RADIUS, Type, colors, focus_ring, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, Section, Select, SelectItem, TreeRow, badge, empty_state,
    hairline, icon_button, label, label_color, notice, progress_bar, secret_field, section_header, segmented,
    switch, text_field, truncated,
};

use crate::printers::{AttemptState, open_page, spools};
use crate::state::connecting::{CertificateQuestion, ConnectionForm};
use crate::state::printer::{
    self, AXES, Complaint, Heater, Mood, SPEED_LEVELS, Speed, SpoolAction, SpoolTile,
};
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::Tone;
use crate::state::workspace::{
    Again, Pending, Transfer, TransferState, connection_kinds, is_known, transfers,
};
use crate::view::images::Images;
use crate::view::sheets::presets::fit;
use crate::view::shell::{self, cover};
use crate::view::{Region, Shell, menu_row, tone_look};

#[derive(Default)]
pub struct PrinterSheet {
    images: Images,
    /// The picture of the camera on the graphics card, and which one it is.
    camera: Option<(String, u64, TextureHandle)>,
    is_camera_off: bool,
    pub(super) spool: Option<spool_edit::SpoolEdit>,
}

impl PrinterSheet {
    pub fn close(&mut self) {
        *self = Self { is_camera_off: self.is_camera_off, ..Self::default() };
    }
}

fn rgba([r, g, b, a]: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a.max(60))
}

impl Shell {
    /// Starts with adding a printer.
    pub fn add_connection(&mut self) {
        self.workspace.show(Surface::Printer(PrinterPage::Adding));
        self.follow_stage();
    }

    // ---- The place ----

    /// Everything about the printers, in one column over the stage.
    pub(super) fn printers_stage(&mut self, ui: &mut Ui, layout: &shell::Layout) {
        const WIDTH: f32 = 600.0;
        let stage = layout.stage;
        let size = vec2(WIDTH.min(stage.width()), stage.height());
        let rect = Rect::from_center_size(stage.center(), size);
        cover(ui, Id::unique("printers"), rect);
        rslicer_ui::Surface::panel().backdrop(layout.backdrop).show_in(ui, rect, |ui| {
            let page = format!("{:?}", self.workspace.stage().printer());
            ScrollArea::vertical().id_salt(page).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(space::XL).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::M;
                    self.printers_sheet(ui);
                });
            });
        });
    }

    /// The printers of the user, for the left panel.
    pub(super) fn printer_list(&mut self, ui: &mut Ui) {
        let entries = self.workspace.printer_entries(&self.printers);
        let on_show = self.workspace.stage().printer().clone();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| {
            let count = entries.len().to_string();
            section_header(ui, "Printers", Some(&count), |ui| {
                if icon_button(ui, Icon::Plus, "New printer").clicked() {
                    self.add_connection();
                }
            });
        });
        let mut chosen = None;
        ScrollArea::vertical().id_salt("printer list").show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 0)).show(ui, |ui| {
                for entry in entries {
                    let id = Id::unique(("printer", &entry.id));
                    let is_here =
                        matches!(&on_show, PrinterPage::One(one) if Some(one) == entry.connection.as_ref());
                    let (icon, ink, _) = tone_look(colors(ui), entry.mood.tone());
                    let icon = if entry.mood.tone() == Tone::Plain { Icon::Printer } else { icon };
                    let row = TreeRow::new(id, &entry.name).flat().selected(is_here).icon(icon, ink);
                    let row = row.detail(entry.mood.label()).show(ui).row;
                    if self.regions[Region::Left as usize].is_none() {
                        self.begins(Region::Left, id);
                    }
                    if row.on_hover_text(&entry.text).clicked() {
                        chosen = Some(entry.connection);
                    }
                }
            });
        });
        if let Some(connection) = chosen {
            self.show_printer(connection);
        }
    }

    // ---- Pages ----

    fn printers_sheet(&mut self, ui: &mut Ui) {
        match self.workspace.stage().printer().clone() {
            PrinterPage::Overview => match self.workspace.prefs.connections.as_slice() {
                [] => self.no_printers(ui),
                [only] => {
                    let id = only.id.clone();
                    self.one_printer(ui, &id);
                    ui.add_space(12.0);
                    if ui.add(Button::quiet("Add another printer").icon(Icon::Plus)).clicked() {
                        self.add_connection();
                    }
                }
                _ => self.all_printers(ui),
            },
            PrinterPage::One(id) if self.workspace.connection(&id).is_some() => {
                let has_more = self.workspace.prefs.connections.len() > 1;
                if !has_more || back(ui, "All printers") {
                    // The overview of a single printer shows all of it, with the way to add another one.
                    self.workspace.show(Surface::Printer(PrinterPage::Overview));
                    return self.printers_sheet(ui);
                }
                self.one_printer(ui, &id);
            }
            PrinterPage::One(_) => {
                self.workspace.show(Surface::Printer(PrinterPage::Overview));
                self.printers_sheet(ui);
            }
            PrinterPage::Adding => self.find_printer(ui),
            PrinterPage::Connection => match self.workspace.connecting.take() {
                Some(form) => self.connection_form(ui, form),
                None => self.add_connection(),
            },
        }
    }

    fn no_printers(&mut self, ui: &mut Ui) {
        ui.add_space(24.0);
        let text = "Connect a printer to send prints to it, watch them, and see which filaments are loaded.";
        let add = empty_state(ui, Icon::Printer, "No printers yet", text, |ui| {
            ui.add(Button::primary("Add a printer").icon(Icon::Plus)).clicked()
        });
        if add {
            self.add_connection();
        }
    }

    fn all_printers(&mut self, ui: &mut Ui) {
        self.transfers(ui, None);
        for config in self.workspace.prefs.connections.clone() {
            if self.printer_card(ui, &config) {
                self.workspace.show(Surface::Printer(PrinterPage::One(config.id.clone())));
            }
        }
        ui.add_space(4.0);
        if ui.add(Button::new("Add a printer").icon(Icon::Plus)).clicked() {
            self.add_connection();
        }
    }

    /// A printer among others. Returns whether it was clicked.
    fn printer_card(&mut self, ui: &mut Ui, config: &PrinterConfig) -> bool {
        const PICTURE: f32 = 52.0;
        let c = colors(ui);
        let status = self.printers.status(&config.id);
        let mood = Mood::of(status.as_deref(), self.printers.unusable(&config.id).is_some());
        let (_, ink, fill_badge) = tone_look(c, mood.tone());
        let progress = status.as_deref().and_then(printer::progress_text);
        let height = PICTURE + 20.0 + if progress.is_some() { 14.0 } else { 0.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let spoken = format!("{}, {}", config.name, progress.as_deref().unwrap_or(mood.label()));
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &spoken));
        let fill = if response.hovered() { c.hover } else { c.raised };
        ui.painter().rect(rect, RADIUS, fill, Stroke::new(1.0, c.line), StrokeKind::Inside);
        focus_ring(ui, &response, rect);
        let picture = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(PICTURE, PICTURE));
        let shelf = &self.workspace.shelf;
        let model = shelf.models().find(&config.model);
        let images = &mut self.sheets.printers.images;
        match model.and_then(|model| images.of(ui.ctx(), &shelf.libraries, model)) {
            Some(cover) => fit(ui, cover, picture),
            None => Icon::Printer.paint(ui.painter(), picture.center(), 26.0, c.ink_3),
        }
        let text = Rect::from_min_max(picture.right_top() + vec2(12.0, 0.0), rect.max - vec2(12.0, 8.0));
        inside(ui, text, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    badge(ui, mood.label(), ink, fill_badge);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        truncated(ui, &config.name, Type::Strong, c.ink);
                    });
                });
            });
            match (&progress, status.as_ref().and_then(|s| Some((s, s.job.as_ref()?)))) {
                (Some(progress), Some((status, job))) => {
                    truncated(ui, &job.name, Type::Small, c.ink_2);
                    let width = ui.available_width();
                    progress_bar(ui, printer::progress(status), width, &job.name);
                    label_color(ui, progress, Type::Small, c.ink_2);
                }
                _ => {
                    let model = match config.model.as_str() {
                        "" => config.kind.label().to_owned(),
                        model => self.workspace.model_name(model),
                    };
                    truncated(ui, &model, Type::Small, c.ink_3);
                }
            }
        });
        response.clicked()
    }

    /// Files on their way to printers, or to one of them.
    fn transfers(&mut self, ui: &mut Ui, only: Option<&str>) {
        let c = colors(ui);
        for Transfer { job, name, state, .. } in transfers(&self.printers, only) {
            match state {
                TransferState::Failed { why, again } => {
                    notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &why, |ui| {
                        if again == Again::OtherSpools {
                            let text = "Other spools are in the printer now. Print the plate again to choose from them.";
                            label_color(ui, text, Type::Small, c.ink_2);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if again != Again::OtherSpools {
                                let button = Button::new("Try again").compact();
                                let button = ui.add_enabled(again == Again::Possible, button);
                                let why =
                                    "Waits for the connection, to see whether the spools are still the same.";
                                if button.on_disabled_hover_text(why).clicked() {
                                    self.printers.retry(job);
                                }
                            }
                            if ui.add(Button::quiet("Dismiss").compact()).clicked() {
                                self.printers.forget_job(job);
                            }
                        });
                    });
                }
                TransferState::Sending { percent, fraction } => {
                    let text = format!("Sending {name}");
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, "Stop sending").clicked() {
                                self.printers.cancel(job);
                            }
                            label_color(ui, &format!("{percent}%"), Type::ValueSmall, c.ink_2);
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                truncated(ui, &text, Type::Body, c.ink);
                            });
                        });
                    });
                    let width = ui.available_width();
                    progress_bar(ui, fraction, width, &text);
                }
            }
            ui.add_space(4.0);
        }
    }

    // ---- One printer ----

    fn one_printer(&mut self, ui: &mut Ui, id: &str) {
        let Some(config) = self.workspace.connection(id).cloned() else { return };
        let c = colors(ui);
        let status = self.printers.status(id);
        let unusable = self.printers.unusable(id).cloned();
        let mood = Mood::of(status.as_deref(), unusable.is_some());
        let look = tone_look(c, mood.tone());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = icon_button(ui, Icon::Ellipsis, "Change or remove this printer");
                Popup::menu(&more).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if menu_row(ui, Some(Icon::Pencil), "Change the connection…", "", true) {
                        self.workspace.edit_connection(id);
                    }
                    if menu_row(ui, Some(Icon::RefreshCw), "Connect again", "", true) {
                        self.printers.reconnect(&config);
                    }
                    if menu_row(ui, Some(Icon::Trash2), "Remove…", "", true) {
                        self.workspace
                            .ask(Pending::RemovePrinter { id: id.into(), name: config.name.clone() });
                    }
                });
                ui.add_space(4.0);
                badge(ui, mood.label(), look.1, look.2);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    truncated(ui, &config.name, Type::Heading, c.ink);
                });
            });
        });
        let error = unusable.or_else(|| match &status.as_ref()?.link {
            Link::Offline(error) | Link::Blocked(error) => Some(error.clone()),
            _ => None,
        });
        if let Some(error) = error {
            self.link_problem(ui, &config, &error);
        }
        self.transfers(ui, Some(id));
        let Some(status) = status.filter(|s| !matches!(s.link, Link::Connecting | Link::Blocked(_))) else {
            return;
        };
        let Some(able) = self.printers.printer(id).map(|printer| printer.capabilities()) else { return };
        let is_online = status.link == Link::Online;

        if status.commands_locked {
            locked(ui);
        }
        faults(ui, &printer::complaints(&status));
        if able.camera && is_online {
            self.camera(ui, id);
        }
        ui.add_enabled_ui(is_online, |ui| {
            self.job(ui, id, &config.name, &status, &able.controls);
            self.climate(ui, id, &status, &able.controls);
            self.filaments(ui, id, &status, &able.controls);
            if able.controls.jog {
                self.movement(ui, id, &status);
            }
        });
        self.skipping_dialog(ui);
        self.spool_dialog(ui, id);
        ui.add_space(6.0);
        hairline(ui);
        ui.add_space(4.0);
        let mut facts = vec![config.address.clone()];
        facts.extend(status.firmware.as_ref().map(|version| format!("firmware {version}")));
        facts.extend(status.wifi_dbm.map(|dbm| format!("Wi-Fi {dbm} dBm")));
        facts.retain(|fact| !fact.is_empty());
        label_color(ui, &facts.join(" · "), Type::Small, c.ink_3);
    }

    /// Why there is no connection, and what helps.
    fn link_problem(&mut self, ui: &mut Ui, config: &PrinterConfig, error: &Error) {
        let c = colors(ui);
        if error.is_transient() {
            let text = format!("{} rslicer keeps trying.", printer::error_text(error));
            notice(ui, Icon::WifiOff, c.ink_2, c.sunken, &text, |_| {});
            return;
        }
        let text = printer::error_text(error);
        notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new("Change the connection").compact()).clicked() {
                    self.workspace.edit_connection(&config.id);
                }
                if ui.add(Button::quiet("Try again").compact()).clicked() {
                    self.printers.reconnect(config);
                }
            });
        });
    }

    fn camera(&mut self, ui: &mut Ui, id: &str) {
        let c = colors(ui);
        if self.sheets.printers.is_camera_off {
            if ui.add(Button::quiet("Show the camera").icon(Icon::Camera).compact()).clicked() {
                self.sheets.printers.is_camera_off = false;
            }
            return;
        }
        let sight = self.printers.camera(id);
        let sheet = &mut self.sheets.printers;
        if let Some(picture) = &sight.picture {
            let is_new =
                sheet.camera.as_ref().is_none_or(|(of, number, _)| of != id || *number != picture.number);
            if is_new {
                let image = picture.image.clone();
                match &mut sheet.camera {
                    Some((of, number, texture)) => {
                        texture.set(image, TextureOptions::LINEAR);
                        (*of, *number) = (id.into(), picture.number);
                    }
                    None => {
                        let texture = ui.ctx().load_texture("camera", image, TextureOptions::LINEAR);
                        sheet.camera = Some((id.into(), picture.number, texture));
                    }
                }
            }
        }
        let texture = sheet.camera.as_ref().filter(|(of, ..)| of == id && sight.picture.is_some());
        let shape =
            texture.map_or(9.0 / 16.0, |(.., t)| t.resolution()[1] as f32 / t.resolution()[0].max(1) as f32);
        let width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, (width * shape).min(340.0)), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, "Picture of the camera"));
        let backdrop = Color32::from_gray(24);
        ui.painter().rect_filled(rect, RADIUS, backdrop);
        if let Some((.., texture)) = texture {
            fit(ui, texture, rect);
        }
        let say = |text: &str| {
            let galley = ui.painter().layout(
                text.to_owned(),
                Type::Small.font(),
                Color32::from_gray(235),
                rect.width() - 48.0,
            );
            let plate = Rect::from_min_size(
                rect.left_bottom() + vec2(8.0, -galley.size().y - 16.0),
                galley.size() + vec2(16.0, 8.0),
            );
            ui.painter().rect_filled(plate, CornerRadius::same(4), Color32::from_black_alpha(190));
            ui.painter().galley(plate.min + vec2(8.0, 4.0), galley, Color32::WHITE);
        };
        if let Some(text) = printer::camera_text(&sight) {
            say(&text);
        }
        if sight.picture.is_some() {
            // The age goes on even if nothing new arrives.
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let corner = Rect::from_min_size(
            rect.right_top() + vec2(-COMPACT_HEIGHT - 8.0, 8.0),
            vec2(COMPACT_HEIGHT, COMPACT_HEIGHT),
        );
        ui.painter().rect_filled(corner, RADIUS, c.raised);
        sheet.is_camera_off =
            inside(ui, corner, |ui| icon_button(ui, Icon::EyeOff, "Hide the camera").clicked());
    }

    fn job(
        &mut self,
        ui: &mut Ui,
        id: &str,
        name: &str,
        status: &PrinterStatus,
        controls: &rslicer_device::Controls,
    ) {
        let c = colors(ui);
        let Some(job) = &status.job else { return };
        if !status.activity.is_busy() {
            if status.activity == Activity::Finished && !job.name.is_empty() {
                let text = format!("Finished {}", job.name);
                notice(ui, Icon::CircleCheck, c.success, c.sunken, &text, |_| {});
            }
            return;
        }
        ui.add_space(4.0);
        truncated(ui, &job.name, Type::Strong, c.ink);
        let width = ui.available_width();
        progress_bar(ui, printer::progress(status), width, &job.name);
        label_color(ui, &printer::progress_facts(status).unwrap_or_default(), Type::Small, c.ink_2);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(button) = printer::pause(&self.printers, id, status, controls) {
                let icon = if button.order == Order::Resume { Icon::Play } else { Icon::Pause };
                if ui.add_enabled(button.is_enabled, Button::new(button.label).icon(icon)).clicked() {
                    self.printers.command(id, button.order);
                }
            }
            if controls.skip_objects && self.workspace.skippable(id, status).is_some() {
                let button = Button::new("Skip objects…").icon(Icon::SquareDashed);
                if ui.add_enabled(self.workspace.can_skip(&self.printers, id), button).clicked() {
                    self.workspace.begin_skipping(&self.printers, id);
                }
            }
            if let Some(button) = printer::stop(&self.printers, id, status, controls) {
                let look = Button::new(button.label).icon(Icon::X).kind(ButtonKind::Danger);
                if ui.add_enabled(button.is_enabled, look).clicked() {
                    self.workspace.ask(Pending::StopPrint {
                        printer: id.into(),
                        name: name.into(),
                        job: job.name.clone(),
                        print: job.id.clone(),
                    });
                }
            }
        });
        ui.add_space(4.0);
    }

    /// Temperatures, fans, speed and light.
    fn climate(
        &mut self,
        ui: &mut Ui,
        id: &str,
        status: &PrinterStatus,
        controls: &rslicer_device::Controls,
    ) {
        for heat in printer::temperatures(&self.printers, id, status, controls) {
            let icon = match heat.heater {
                Heater::Nozzle(_) => Icon::Nozzle,
                Heater::Plate => Icon::Plate,
                Heater::Chamber => Icon::Thermometer,
            };
            row(ui, icon, &heat.name, |ui| {
                if let Some(most) = heat.most {
                    let mut goal = f64::from(heat.goal);
                    let title = format!("{} temperature", heat.name);
                    let field = NumberField::new(&title, &mut goal).unit("°C").range(0.0, most.into());
                    let field = field.step(5.0).decimals(0).width(76.0);
                    let response = field.show(ui, Id::unique((id, &heat.name)));
                    if response.changed() && !response.dragged() || response.drag_stopped() {
                        self.printers.command(id, heat.heater.order(goal as u16));
                    }
                    label_color(ui, "to", Type::Small, colors(ui).ink_3);
                }
                label(ui, &format!("{:.0} °C", heat.now), Type::Value);
            });
        }
        if let Some(mut on) = printer::light(&self.printers, id, status) {
            row(ui, Icon::Sun, "Light", |ui| {
                ui.add_enabled_ui(controls.light, |ui| {
                    if switch(ui, &mut on, "Light").clicked() {
                        self.printers.command(id, Order::ChamberLight(on));
                    }
                });
            });
        }
        match printer::speed(&self.printers, id, status, controls) {
            Some(Speed::Percent(now)) => row(ui, Icon::Gauge, "Speed", |ui| {
                let mut percent = f64::from(now);
                let field = NumberField::new("Speed", &mut percent).unit("%").range(10.0, 300.0).step(10.0);
                let response = field.decimals(0).width(76.0).show(ui, Id::unique((id, "speed")));
                if response.changed() && !response.dragged() || response.drag_stopped() {
                    self.printers.command(id, Order::SpeedPercent(percent as u16));
                }
            }),
            Some(Speed::Level(now)) => {
                let mut level = now;
                label_color(ui, "Speed", Type::Small, colors(ui).ink_2);
                if segmented(ui, &mut level, &SPEED_LEVELS, true) && level != now {
                    self.printers.command(id, Order::SpeedLevel(level));
                }
            }
            None => {}
        }
        let fans = printer::fans(&self.printers, id, status, controls);
        if fans.is_empty() {
            return;
        }
        Section::new("Fans", Id::unique((id, "fans"))).default_open(false).show(ui, |ui| {
            for line in fans {
                row(ui, Icon::Fan, line.name, |ui| {
                    let mut percent = f64::from(line.percent);
                    ui.add_enabled_ui(line.is_adjustable, |ui| {
                        let title = format!("{} fan", line.name);
                        let field = NumberField::new(&title, &mut percent).unit("%").range(0.0, 100.0);
                        let field = field.step(10.0).decimals(0).width(76.0);
                        let response = field.show(ui, Id::unique((id, "fan", line.name)));
                        if response.changed() && !response.dragged() || response.drag_stopped() {
                            let order = Order::Fan { fan: line.fan, percent: percent as u8 };
                            self.printers.command(id, order);
                        }
                    });
                });
            }
        });
    }

    // ---- Filaments ----

    fn filaments(
        &mut self,
        ui: &mut Ui,
        id: &str,
        status: &PrinterStatus,
        controls: &rslicer_device::Controls,
    ) {
        let groups = printer::spool_groups(status, controls);
        if groups.is_empty() {
            return;
        }
        let c = colors(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            label(ui, "Filaments", Type::Heading);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let about = "Replaces the filaments of the project by what is loaded, with the colors";
                let button = ui.add(Button::quiet("Use in the project").compact());
                if button.on_hover_text(about).clicked() {
                    self.workspace.adopt_spools(&spools::spools(status));
                }
            });
        });
        if status.is_changing_filament {
            label_color(ui, "The printer is changing the filament.", Type::Small, c.ink_2);
        }
        for group in groups {
            if let Some(title) = &group.title {
                label_color(ui, title, Type::Small, c.ink_2);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for tile in &group.tiles {
                    let response = spool(ui, tile, group.tiles.len());
                    Popup::menu(&response).show(|ui| {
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
                    });
                }
            });
            ui.add_space(4.0);
        }
    }

    // ---- Moving ----

    fn movement(&mut self, ui: &mut Ui, id: &str, status: &PrinterStatus) {
        let movement = printer::movement(status);
        let can = movement.obstacle.is_none();
        let why = movement.obstacle.unwrap_or_default();
        Section::new("Move", Id::unique((id, "move"))).default_open(false).show(ui, |ui| {
            if !can {
                label_color(ui, why, Type::Small, colors(ui).ink_3);
            }
            ui.add_enabled_ui(can, |ui| {
                for (axis, name, minus, plus) in AXES {
                    ui.horizontal(|ui| {
                        ui.set_min_height(32.0);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add_sized(vec2(24.0, 20.0), egui::Label::new(name));
                        for mm in [-10.0, -1.0, 1.0, 10.0_f32] {
                            let about = if mm < 0.0 { minus } else { plus };
                            let text = format!("{mm:+}");
                            let button = ui.add(Button::new(&text).compact().min_width(48.0));
                            let button = button.on_hover_text(format!("{} mm {about}", mm.abs()));
                            if button.clicked() {
                                self.printers.command(id, printer::jog(axis, mm));
                            }
                        }
                    });
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let home = Button::new("Home").icon(Icon::House).compact();
                if ui.add_enabled(can, home).on_disabled_hover_text(why).clicked() {
                    if movement.has_print {
                        self.workspace.ask(Pending::Home { printer: id.into() });
                    } else {
                        self.printers.command(id, Order::Home);
                    }
                }
                let why = movement.filament_obstacle;
                for (text, mm) in [("Push filament", 10.0), ("Pull filament", -10.0)] {
                    let button = ui.add_enabled(why.is_none(), Button::new(text).compact());
                    if button.on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                        self.printers.command(id, printer::push(mm));
                    }
                }
            });
        });
    }

    // ---- Setting up ----

    fn find_printer(&mut self, ui: &mut Ui) {
        if !self.workspace.prefs.connections.is_empty() && back(ui, "Back") {
            return self.workspace.show(Surface::Printer(PrinterPage::Overview));
        }
        let c = colors(ui);
        label(ui, "Add a printer", Type::Heading);
        let search = &self.printers.search;
        let (is_running, found) = (search.is_running, search.found.clone());
        for printer in &found {
            let is_mine = is_known(printer, &self.workspace.prefs.connections);
            let model = self.workspace.model_name(&printer.model);
            let detail = if is_mine {
                "Added".to_owned()
            } else if model.is_empty() {
                printer.kind.label().to_owned()
            } else {
                model
            };
            let id = Id::unique(("found", printer.kind, &printer.address));
            let row = rslicer_ui::TreeRow::new(id, &printer.name).flat().icon(Icon::Printer, c.ink_2);
            if row.detail(&detail).muted(is_mine).show(ui).row.clicked() && !is_mine {
                if printer.kind == HostKind::BambuLan {
                    ui.memory_mut(|m| m.request_focus(Id::unique(("connection", "Access code"))));
                }
                self.workspace.connect_found(printer);
            }
        }
        if is_running {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(c.ink_3));
                label_color(ui, "Looking for printers on your network", Type::Body, c.ink_2);
            });
        } else {
            if found.is_empty() {
                let text = "No printer announced itself. It has to be switched on and on the same network as this computer.";
                label_color(ui, text, Type::Body, c.ink_2);
            }
            if ui.add(Button::new("Search again").icon(Icon::RefreshCw).compact()).clicked() {
                self.printers.start_search();
            }
        }
        ui.add_space(12.0);
        hairline(ui);
        ui.add_space(8.0);
        label(ui, "Not in the list?", Type::Strong);
        label_color(ui, "Enter its address yourself.", Type::Small, c.ink_2);
        if ui.add(Button::new("Enter an address").icon(Icon::Keyboard)).clicked() {
            self.workspace.connect_by_hand();
        }
    }

    fn connection_form(&mut self, ui: &mut Ui, mut form: Box<ConnectionForm>) {
        let question = match &self.printers.attempt.state {
            AttemptState::Refused(error) => {
                CertificateQuestion::of(error, &form.config).map(|question| (question, error.clone()))
            }
            _ => None,
        };
        if back(ui, "Back") {
            self.printers.stop_attempt();
            if question.is_some() {
                self.workspace.connecting = Some(form);
            } else if form.is_new {
                self.add_connection();
            } else {
                self.workspace.show(Surface::Printer(PrinterPage::One(form.config.id)));
            }
            return;
        }
        if let Some((user, key)) = self.printers.attempt.login.take() {
            form.take_login(user, &key);
        }
        let c = colors(ui);
        let kind = form.config.kind;
        label(ui, form.title(), Type::Heading);
        let is_trying = matches!(self.printers.attempt.state, AttemptState::Trying);
        if form.is_shut() {
            let text =
                "LAN Only Mode is off on this printer. Without it, rslicer can neither print nor control it.";
            notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, text, |_| {});
        }
        let mut connects = false;
        match (&question, &self.printers.attempt.state) {
            (Some((question, error)), _) => {
                if ask_for_trust(ui, question) {
                    CertificateQuestion::agree(error, &mut form.config);
                    connects = true;
                }
            }
            (_, AttemptState::Refused(error)) => {
                let text = printer::error_text(error);
                notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |_| {});
            }
            (_, AttemptState::Choose(devices)) => {
                connects = choose_device(ui, devices, &mut form.config).is_some()
            }
            _ => {}
        }
        if question.is_none() {
            let is_elsewhere = !form.is_new && self.workspace.is_elsewhere(&form.config);
            ui.add_enabled_ui(!is_trying, |ui| fields(ui, &mut form, is_elsewhere));
        }
        let is_elsewhere = self.workspace.is_elsewhere(&form.config);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if question.is_some() {
                return;
            }
            if is_trying {
                ui.add(egui::Spinner::new().size(14.0).color(c.ink_3));
                label_color(ui, "Connecting", Type::Body, c.ink_2);
                if ui.add(Button::new("Cancel")).clicked() {
                    self.printers.stop_attempt();
                }
                return;
            }
            if form.needs_login() {
                let can = !form.config.address.trim().is_empty();
                if ui.add_enabled(can, Button::primary("Ask for access")).clicked() {
                    self.printers.log_in(form.config.clone());
                }
                return;
            }
            let text = if form.is_new { "Connect" } else { "Save" };
            let button = ui.add_enabled(form.is_complete(is_elsewhere), Button::primary(text).height(34.0));
            connects |= button.on_disabled_hover_text("Fill in the fields first").clicked();
        });
        if kind == HostKind::BambuLan && question.is_none() {
            ui.add_space(4.0);
            bambu_help(ui);
        }
        if connects {
            let (config, credentials) = form.filled_in();
            self.printers.attempt(config, credentials);
        }
        self.workspace.connecting = Some(form);
    }
}

/// Puts something on top of what is there already, without moving on.
fn inside<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect)))
}

fn back(ui: &mut Ui, text: &str) -> bool {
    ui.add(Button::quiet(text).icon(Icon::ChevronLeft).compact()).clicked()
}

/// A line with an icon and a name; the control is laid out from the right.
fn row(ui: &mut Ui, icon: Icon, name: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        icon.paint(ui.painter(), rect.center(), 16.0, colors(ui).ink_3);
        label(ui, name, Type::Body);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            control(ui);
        });
    });
}

fn locked(ui: &mut Ui) {
    let c = colors(ui);
    let text = "This printer shows what it does, but takes no orders. To let rslicer print and control it, switch on \
                LAN Only Mode and then Developer Mode in the network settings on the printer's screen.";
    notice(ui, Icon::Lock, c.changed, c.changed_soft, text, |_| {});
}

/// A spool as a tile: color, place and material.
fn spool(ui: &mut Ui, tile: &SpoolTile, count: usize) -> egui::Response {
    let c = colors(ui);
    let columns = count.clamp(2, 4) as f32;
    let width = ((ui.available_rect_before_wrap().width().min(ui.max_rect().width())
        - 6.0 * (columns - 1.0))
        / columns)
        .floor();
    // All tiles are as wide as if they shared the full line, whatever is left of it.
    let width = width.max((ui.max_rect().width() - 6.0 * (columns - 1.0)) / columns - 0.5).floor();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &tile.about));
    let border = if tile.is_in_use {
        Stroke::new(2.0, c.accent)
    } else if response.hovered() {
        Stroke::new(1.0, c.ink_3)
    } else {
        Stroke::new(1.0, c.line)
    };
    ui.painter().rect(rect, RADIUS, c.raised, border, StrokeKind::Inside);
    let band = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(rect.width() - 8.0, 18.0));
    if tile.colors.is_empty() {
        ui.painter().rect(band, 3.0, c.sunken, Stroke::new(1.0, c.line), StrokeKind::Inside);
    } else {
        let share = band.width() / tile.colors.len() as f32;
        for (i, color) in tile.colors.iter().enumerate() {
            let part =
                Rect::from_min_size(band.min + vec2(share * i as f32, 0.0), vec2(share, band.height()));
            ui.painter().rect_filled(part, 3.0, rgba(*color));
        }
        // How much is left, as far as the printer knows: the used part is paler.
        if let Some(left) = tile.percent_left {
            let mut used = band;
            used.min.x += band.width() * f32::from(left.min(100)) / 100.0;
            ui.painter().rect_filled(used, 3.0, c.raised.gamma_multiply(0.65));
        }
        ui.painter().rect_stroke(band, 3.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
    }
    let painter = ui.painter().with_clip_rect(rect.shrink(4.0));
    let at = band.left_bottom() + vec2(3.0, 4.0);
    painter.text(at, egui::Align2::LEFT_TOP, &tile.name, Type::Small.font(), c.ink_3);
    let ink = if tile.is_known { c.ink } else { c.ink_3 };
    painter.text(at + vec2(0.0, 15.0), egui::Align2::LEFT_TOP, &tile.material, Type::Strong.font(), ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(&tile.about)
}

fn plain_field(ui: &mut Ui, name: &str, text: &mut String, hint: &str) {
    let width = ui.available_width();
    label_color(ui, name, Type::Small, colors(ui).ink_2);
    text_field(ui, Id::unique(("connection", name)), name, text, hint, width);
    ui.add_space(2.0);
}

/// Which printer it is, and where.
fn place(ui: &mut Ui, form: &mut ConnectionForm) {
    let wanted = form.config.kind.fields();
    let width = ui.available_width();
    if form.is_new {
        let kinds: Vec<HostKind> = connection_kinds().collect();
        let items: Vec<_> = kinds.iter().map(|kind| SelectItem::new(kind.label())).collect();
        let at = kinds.iter().position(|kind| *kind == form.config.kind);
        label_color(ui, "Kind of printer", Type::Small, colors(ui).ink_2);
        let select = Select::new("Kind of printer", Id::unique("connection-kind")).width(width);
        if let (_, Some(chosen)) = select.show(ui, &items, at) {
            form.config.kind = kinds[chosen];
        }
        ui.add_space(2.0);
    }
    plain_field(ui, "Name", &mut form.config.name, "As you like");
    if wanted.address {
        plain_field(ui, "Address", &mut form.config.address, "192.168.1.20");
    }
    if wanted.serial {
        plain_field(ui, "Serial number", &mut form.config.serial, "Found out if left empty");
    }
}

/// The fields that a kind of connection needs.
fn fields(ui: &mut Ui, form: &mut ConnectionForm, is_elsewhere: bool) {
    let wanted = form.config.kind.fields();
    let width = ui.available_width();
    let secret = |ui: &mut Ui, name: &str, text: &mut String, hint: &str| {
        label_color(ui, name, Type::Small, colors(ui).ink_2);
        secret_field(ui, Id::unique(("connection", name)), name, text, hint, width);
        ui.add_space(2.0);
    };
    let kept = form.kept(is_elsewhere);
    // What was found on the network needs no more than a code.
    let is_found = form.is_new && form.is_found;
    if !is_found {
        place(ui, form);
    }
    if form.loses_secret(is_elsewhere) {
        let text = "The address is another one now. What is stored was meant for the printer at the old address, so it is \
                    not sent to the new one.";
        label_color(ui, text, Type::Small, colors(ui).changed);
        ui.add_space(2.0);
    }
    if wanted.access_code {
        let name = if form.config.kind == HostKind::Flashforge { "Check code" } else { "Access code" };
        let hint = if form.is_new { "8 characters" } else { kept };
        plain_field(ui, name, &mut form.access_code, hint);
    }
    if wanted.user_password {
        plain_field(ui, "User", &mut form.config.user, "");
        secret(ui, "Password", &mut form.password, kept);
    }
    if wanted.password {
        secret(ui, "Password", &mut form.password, kept);
    }
    if wanted.api_key {
        let is_obico = form.config.kind == HostKind::Obico;
        let name = if is_obico { "Access token, or the address the login ends on" } else { "API key" };
        secret(ui, name, &mut form.api_key, kept);
        if is_obico
            && let Ok(url) = login::obico_url(&form.config)
            && ui.add(Button::new("Open the login page").icon(Icon::ExternalLink).compact()).clicked()
        {
            open_page(&url);
        }
    }
    if is_found {
        Section::new("Name and address", Id::unique("connection-place")).default_open(false).show(ui, |ui| {
            place(ui, form);
        });
    }
    if let Some(text) = form.readable_by_others() {
        label_color(ui, text, Type::Small, colors(ui).changed);
    }
    if form.chooses_files() {
        ui.horizontal(|ui| {
            label(ui, "Send .gcode.3mf files", Type::Body);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch(ui, &mut form.config.accepts_3mf, "Send .gcode.3mf files");
            });
        });
    }
}

/// Where to find things on a Bambu Lab printer, and what has to be switched on.
fn bambu_help(ui: &mut Ui) {
    let c = colors(ui);
    Section::new("Where do I find this?", Id::unique("bambu-help")).default_open(true).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (number, text) in [
            "On the printer's screen, open the settings and then WLAN, Network or LAN Only Mode, depending on the model.",
            "Switch on LAN Only Mode, then Developer Mode. Only then the printer takes orders from rslicer. Bambu Handy and the cloud do not work in this mode.",
            "Switch on LAN Live View to see the camera.",
            "The access code and the address are on the same screen. The code can change when you switch the mode.",
        ]
        .into_iter()
        .enumerate()
        {
            ui.horizontal_top(|ui| {
                label_color(ui, &format!("{}.", number + 1), Type::Small, c.ink_3);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    label_color(ui, text, Type::Small, c.ink_2);
                });
            });
        }
    });
}

/// Asks whether it is the right printer. Returns whether the user agreed.
fn ask_for_trust(ui: &mut Ui, question: &CertificateQuestion) -> bool {
    let c = colors(ui);
    let mut agreed = false;
    let (_, ink, fill) = tone_look(c, question.tone);
    notice(ui, Icon::Fingerprint, ink, fill, question.title, |ui| {
        ui.add_space(4.0);
        label_color(ui, question.holder_label, Type::Small, c.ink_2);
        label(ui, &question.holder, Type::Value).on_hover_text(&question.details);
        ui.add_space(2.0);
        label_color(ui, question.advice, Type::Small, c.ink_2);
        ui.add_space(6.0);
        if let Some(text) = question.accept {
            let kind = if question.is_change { ButtonKind::Danger } else { ButtonKind::Primary };
            agreed = ui.add(Button::new(text).kind(kind)).clicked();
        }
    });
    agreed
}

fn choose_device(ui: &mut Ui, devices: &[Device], config: &mut PrinterConfig) -> Option<()> {
    label(ui, "Which printer?", Type::Strong);
    for device in devices {
        let id = Id::unique(("device", &device.id));
        let row = rslicer_ui::TreeRow::new(id, &device.name).flat().icon(Icon::Printer, colors(ui).ink_2);
        if row.show(ui).row.clicked() {
            config.device.clone_from(&device.id);
            return Some(());
        }
    }
    None
}

/// What the printer complains about.
pub(in crate::view) fn faults(ui: &mut Ui, complaints: &[Complaint]) {
    let c = colors(ui);
    for complaint in complaints {
        let (icon, ink, fill) = tone_look(c, complaint.tone);
        notice(ui, icon, ink, fill, &complaint.text, |ui| {
            if complaint.is_past {
                label_color(ui, "The print goes on, so this may be settled already.", Type::Small, c.ink_2);
            }
            label_color(ui, &format!("Code {}", complaint.code), Type::Small, c.ink_2);
        });
    }
}
