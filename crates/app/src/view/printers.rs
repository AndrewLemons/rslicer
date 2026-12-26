//! The user's printers: all at a glance, one in detail, and setting up a connection.

use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align, Color32, CornerRadius, Id, Layout, Popup, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, WidgetInfo, vec2,
};
use rslicer_device::{
    Activity, Axis, Command as Order, Credentials, Device, Error, Fan, FilamentUnit, HostKind, JobState,
    Link, PrinterConfig, PrinterStatus, Secret, Severity, SlotId, SpeedControl, SpeedLevel, UnitKind, login,
};
use rslicer_ui::theme::{COMPACT_HEIGHT, Colors, RADIUS, Type, colors, focus_ring};
use rslicer_ui::{
    Button, ButtonKind, Icon, NumberField, Section, Select, SelectItem, badge, empty_state, hairline,
    icon_button, label, label_color, notice, progress_bar, secret_field, segmented, switch, text_field,
    truncated,
};

use super::images::Images;
use super::presets::fit;
use super::{Shell, duration, menu_row};
use crate::printers::{AttemptState, Chosen, Event, is_same_printer, open_page, spools};
use crate::state::models::BAMBU;
use crate::state::workspace::{NoteAction, NoteKind, Pending, Sheet, is_known, sentence};

/// Pictures older than this get their age written on them. Some printers send less than one a second.
const FRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct PrinterSheet {
    page: Page,
    images: Images,
    /// The picture of the camera on the graphics card, and which one it is.
    camera: Option<(String, u64, TextureHandle)>,
    is_camera_off: bool,
    /// A printer is being added in order to print on it.
    pub(super) is_for_print: bool,
    pub(super) skipping: Option<super::skipping::Skipping>,
    pub(super) spool: Option<super::spool_edit::SpoolEdit>,
}

#[derive(Default)]
enum Page {
    /// All printers, or the only one.
    #[default]
    Start,
    One(String),
    Search,
    Form(Box<Form>),
}

/// A connection that is being set up or changed.
struct Form {
    config: PrinterConfig,
    api_key: String,
    password: String,
    access_code: String,
    is_new: bool,
    lan_only: Option<bool>,
    /// It announced itself, so all but its secret is known.
    is_found: bool,
}

impl Form {
    fn new(config: PrinterConfig, is_new: bool) -> Self {
        let [api_key, password, access_code] = [const { String::new() }; 3];
        Self { config, api_key, password, access_code, is_new, lan_only: None, is_found: false }
    }

    fn credentials(&self) -> Credentials {
        let trimmed = |text: &str| Secret::new(text.trim());
        let api_key = match self.config.kind {
            // What the user copies is the address the login ends on.
            HostKind::Obico => login::obico_token(self.api_key.trim()),
            _ => None,
        };
        Credentials {
            api_key: api_key.unwrap_or_else(|| trimmed(&self.api_key)),
            password: Secret::new(&*self.password),
            access_code: trimmed(&self.access_code),
        }
    }
}

impl PrinterSheet {
    pub fn close(&mut self) {
        *self = Self { is_camera_off: self.is_camera_off, ..Self::default() };
    }

    pub fn show(&mut self, id: &str) {
        self.page = Page::One(id.into());
    }
}

/// How a printer is doing, in a word.
pub(super) fn state(
    c: &'static Colors,
    status: Option<&PrinterStatus>,
    is_unusable: bool,
) -> (&'static str, Color32, Color32) {
    let Some(status) = status.filter(|_| !is_unusable) else {
        return if is_unusable {
            ("Cannot connect", c.danger, c.danger_soft)
        } else {
            ("Connecting", c.ink_2, c.sunken)
        };
    };
    match (&status.link, status.activity) {
        (Link::Connecting, _) => ("Connecting", c.ink_2, c.sunken),
        (Link::Offline(_), _) => ("Offline", c.ink_2, c.sunken),
        (Link::Blocked(_), _) => ("Cannot connect", c.danger, c.danger_soft),
        (Link::Online, Activity::Unknown) => ("Online", c.ink_2, c.sunken),
        (Link::Online, Activity::Idle) => ("Ready", c.success, c.sunken),
        (Link::Online, Activity::Finished) => ("Finished", c.success, c.sunken),
        (Link::Online, _) if gets_ready(status) => (GETTING_READY, c.accent, c.accent_soft),
        (Link::Online, Activity::Printing | Activity::Preparing) => ("Printing", c.accent, c.accent_soft),
        (Link::Online, Activity::Paused) => ("Paused", c.changed, c.changed_soft),
        (Link::Online, Activity::Failed) => ("Stopped", c.changed, c.changed_soft),
    }
}

const GETTING_READY: &str = "Getting ready";

/// Whether a print was started that has not put down anything yet. Printers say that they are printing while they heat up,
/// flush and level, which takes minutes.
fn gets_ready(status: &PrinterStatus) -> bool {
    match (status.activity, &status.job) {
        (Activity::Preparing, _) => true,
        (Activity::Printing, Some(job)) => match job.layer {
            Some(layer) => layer == 0 && job.percent < 1.0,
            None => job.percent <= 0.0,
        },
        _ => false,
    }
}

/// How much of the print is done, from 0 to 1. `None` while the printer gets ready.
fn progress_of(status: &PrinterStatus) -> Option<f32> {
    let job = status.job.as_ref().filter(|_| !gets_ready(status))?;
    Some(job.percent / 100.0)
}

/// "43%, 1 h 05 min left".
pub(super) fn progress_text(status: &PrinterStatus) -> Option<String> {
    let job = status.job.as_ref().filter(|_| status.activity.is_busy())?;
    if status.activity == Activity::Preparing {
        // Everything else is still about the print before this one.
        return Some(GETTING_READY.into());
    }
    let done = progress_of(status).map(|done| format!("{:.0}%", done * 100.0));
    let mut text = done.unwrap_or_else(|| GETTING_READY.into());
    if let Some(left) = job.remaining.filter(|left| !left.is_zero()) {
        text += &format!(", {} left", duration(left.as_secs_f32()));
    }
    Some(text)
}

fn rgba([r, g, b, a]: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a.max(60))
}

impl Shell {
    pub(super) fn connection(&self, id: &str) -> Option<&PrinterConfig> {
        self.workspace.prefs.connections.iter().find(|config| config.id == id)
    }

    /// Whether a connection was changed so much that the stored key must not go there.
    fn is_elsewhere(&self, config: &PrinterConfig) -> bool {
        self.connection(&config.id).is_some_and(|known| !is_same_printer(known, config))
    }

    fn connection_name(&self, id: &str) -> String {
        self.connection(id).map(|config| config.name.clone()).unwrap_or_default()
    }

    /// Starts with adding a printer.
    pub fn add_connection(&mut self) {
        self.sheets.printers.page = Page::Search;
        self.printers.start_search();
    }

    // ---- What happened ----

    pub(super) fn printer_event(&mut self, event: Event) {
        match event {
            Event::Connected(mut config, info) => {
                if config.serial.is_empty() {
                    config.serial = info.serial;
                }
                if config.model.is_empty() {
                    config.model = info.model;
                }
                if config.name.trim().is_empty() {
                    let names = [info.name, config.model.clone(), config.address.clone()];
                    config.name = names.into_iter().find(|name| !name.is_empty()).unwrap_or_default();
                }
                self.printers.adopt(&config);
                let connections = &mut self.workspace.prefs.connections;
                let is_new = !connections.iter().any(|known| known.id == config.id);
                self.sheets.printers.show(&config.id);
                if is_new {
                    self.workspace.note(NoteKind::Success, format!("Connected to {}", config.name), None);
                    self.workspace.suggest_presets(&config);
                    self.workspace.prefs.connections.push(*config);
                } else if let Some(known) = connections.iter_mut().find(|known| known.id == config.id) {
                    *known = *config;
                }
                if std::mem::take(&mut self.sheets.printers.is_for_print)
                    && self.sheet == Some(Sheet::Printers)
                {
                    self.open_sheet(Some(Sheet::Print));
                }
            }
            Event::LoginMoved(config) => {
                let connections = &mut self.workspace.prefs.connections;
                if let Some(known) = connections.iter_mut().find(|known| known.id == config.id) {
                    (known.address, known.user) = (config.address, config.user);
                }
            }
            Event::NotKept(error) => {
                let text = format!("You will be asked for the access code again next time: {error}");
                self.workspace.note(NoteKind::Info, text, None);
            }
            Event::Refused(id, error) => {
                self.workspace.fail(format!("{}: {error}", self.connection_name(&id)));
            }
            Event::Began(id, sent) => _ = self.workspace.prefs.sent.insert(id, sent),
            Event::Rests(id) => _ = self.workspace.prefs.sent.remove(&id),
            Event::Uploaded(job) => {
                let printer = self.connection_name(&job.printer);
                let look = Some(NoteAction::Printers);
                match &job.state {
                    JobState::Done(done) => {
                        let text = match (&done.message, done.started) {
                            (Some(message), _) => format!("{printer}: {message}"),
                            (None, true) => format!("{printer} starts printing {}", job.name),
                            (None, false) => format!("Sent {} to {printer}", job.name),
                        };
                        self.workspace.note(NoteKind::Success, text, look);
                        if let Some(url) = &done.open_url {
                            open_page(url);
                        }
                    }
                    JobState::Failed(error) => {
                        let text = match &**error {
                            Error::NotStarted(reason) => {
                                format!("{} is on {printer}, but the print did not start: {reason}", job.name)
                            }
                            error => format!("{} was not sent to {printer}: {error}", job.name),
                        };
                        self.workspace.note(NoteKind::Error, text, look);
                    }
                    _ => {}
                }
            }
        }
    }

    // ---- Pages ----

    pub(super) fn printers_sheet(&mut self, ui: &mut Ui) {
        match std::mem::take(&mut self.sheets.printers.page) {
            Page::Start => match self.workspace.prefs.connections.as_slice() {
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
            Page::One(id) if self.connection(&id).is_some() => {
                let has_more = self.workspace.prefs.connections.len() > 1;
                if has_more && back(ui, "All printers") {
                    return;
                }
                if !has_more {
                    // The start shows it, with the way to add another one.
                    return self.printers_sheet(ui);
                }
                self.sheets.printers.page = Page::One(id.clone());
                self.one_printer(ui, &id);
            }
            Page::One(_) => {}
            Page::Search => self.find_printer(ui),
            Page::Form(form) => self.connection_form(ui, form),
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
                self.sheets.printers.show(&config.id);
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
        let state = state(c, status.as_deref(), self.printers.unusable(&config.id).is_some());
        let progress = status.as_deref().and_then(progress_text);
        let height = PICTURE + 20.0 + if progress.is_some() { 14.0 } else { 0.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let spoken = format!("{}, {}", config.name, progress.as_deref().unwrap_or(state.0));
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
                    badge(ui, state.0, state.1, state.2);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        truncated(ui, &config.name, Type::Strong, c.ink);
                    });
                });
            });
            match (&progress, status.as_ref().and_then(|s| Some((s, s.job.as_ref()?)))) {
                (Some(progress), Some((status, job))) => {
                    truncated(ui, &job.name, Type::Small, c.ink_2);
                    let width = ui.available_width();
                    progress_bar(ui, progress_of(status), width, &job.name);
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
        let jobs = self.printers.jobs();
        let shown = |job: &&rslicer_device::QueuedJob| {
            only.is_none_or(|id| job.printer == id)
                && !matches!(job.state, JobState::Done(_) | JobState::Cancelled)
        };
        let mut dismissed = None;
        for job in jobs.iter().filter(shown) {
            match &job.state {
                JobState::Failed(error) => {
                    let text = format!("{}: {error}", job.name);
                    let chosen = self.printers.spools_for(job);
                    notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &sentence(text), |ui| {
                        if chosen == Chosen::Other {
                            let text = "Other spools are in the printer now. Print the plate again to choose from them.";
                            label_color(ui, text, Type::Small, c.ink_2);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if chosen != Chosen::Other {
                                let again = Button::new("Try again").compact();
                                let again = ui.add_enabled(chosen == Chosen::Same, again);
                                let why =
                                    "Waits for the connection, to see whether the spools are still the same.";
                                if again.on_disabled_hover_text(why).clicked() {
                                    self.printers.retry(job.id);
                                }
                            }
                            if ui.add(Button::quiet("Dismiss").compact()).clicked() {
                                dismissed = Some(job.id);
                            }
                        });
                    });
                }
                _ => {
                    let percent = job.progress.percent();
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, "Stop sending").clicked() {
                                self.printers.cancel(job.id);
                            }
                            label_color(ui, &format!("{percent}%"), Type::ValueSmall, c.ink_2);
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                truncated(ui, &format!("Sending {}", job.name), Type::Body, c.ink);
                            });
                        });
                    });
                    let fraction = matches!(job.state, JobState::Sending).then(|| f32::from(percent) / 100.0);
                    let width = ui.available_width();
                    progress_bar(ui, fraction, width, &format!("Sending {}", job.name));
                }
            }
            ui.add_space(4.0);
        }
        if let Some(job) = dismissed {
            self.printers.forget_job(job);
        }
    }

    // ---- One printer ----

    fn one_printer(&mut self, ui: &mut Ui, id: &str) {
        let Some(config) = self.connection(id).cloned() else { return };
        let c = colors(ui);
        let status = self.printers.status(id);
        let unusable = self.printers.unusable(id).cloned();
        let look = state(c, status.as_deref(), unusable.is_some());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = icon_button(ui, Icon::Ellipsis, "Change or remove this printer");
                Popup::menu(&more).show(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if menu_row(ui, Some(Icon::Pencil), "Change the connection…", "", true) {
                        self.edit_connection(&config);
                    }
                    if menu_row(ui, Some(Icon::RefreshCw), "Connect again", "", true) {
                        self.printers.reconnect(&config);
                    }
                    if menu_row(ui, Some(Icon::Trash2), "Remove…", "", true) {
                        self.ask(Pending::RemovePrinter { id: id.into(), name: config.name.clone() });
                    }
                });
                ui.add_space(4.0);
                badge(ui, look.0, look.1, look.2);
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
        faults(ui, &status);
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
        self.skipping_dialog(ui, id, &status);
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
            let text = format!("{} rslicer keeps trying.", full_stop(&sentence(error.to_string())));
            notice(ui, Icon::WifiOff, c.ink_2, c.sunken, &text, |_| {});
            return;
        }
        let text = full_stop(&sentence(error.to_string()));
        notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(Button::new("Change the connection").compact()).clicked() {
                    self.edit_connection(config);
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
        let age = sight.picture.as_ref().map(|picture| picture.taken.elapsed());
        if sight.is_video {
            say("This camera sends video in a format that rslicer cannot show yet.");
        } else if let Some(problem) = &sight.problem {
            let old = age.map(|age| format!("Picture from {} ago. ", duration(age.as_secs_f32())));
            say(&format!("{}{}", old.unwrap_or_default(), sentence(problem.to_string())));
        } else if let Some(age) = age.filter(|age| *age > FRESH) {
            say(&format!("Picture from {} ago", duration(age.as_secs_f32())));
        } else if age.is_none() {
            say("Waiting for the camera");
        }
        if age.is_some() {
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
        progress_bar(ui, progress_of(status), width, &job.name);
        let mut facts = Vec::from_iter(progress_text(status));
        if !gets_ready(status)
            && let (Some(layer), Some(layers)) = (job.layer, job.layers.filter(|n| *n > 0))
        {
            facts.push(format!("layer {layer} of {layers}"));
        }
        label_color(ui, &facts.join(" · "), Type::Small, c.ink_2);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let is_paused = status.activity == Activity::Paused;
            if controls.pause {
                let (icon, text, wait, order) = if is_paused {
                    (Icon::Play, "Resume", "Resuming", Order::Resume)
                } else {
                    (Icon::Pause, "Pause", "Pausing", Order::Pause)
                };
                let waits = self.printers.wished(id, |wish| (*wish == order).then_some(())).is_some();
                let can = !waits && status.activity != Activity::Preparing;
                let text = if waits { wait } else { text };
                if ui.add_enabled(can, Button::new(text).icon(icon)).clicked() {
                    self.printers.command(id, order);
                }
            }
            if controls.skip_objects && self.skippable(id, status).is_some() {
                let waits = |wish: &Order| matches!(wish, Order::SkipObjects(_)).then_some(());
                let waits = self.printers.wished(id, waits).is_some();
                let button = Button::new("Skip objects…").icon(Icon::SquareDashed);
                if ui.add_enabled(!waits, button).clicked() {
                    self.sheets.printers.skipping = Some(super::skipping::Skipping::new(id, job.id.clone()));
                }
            }
            if controls.stop {
                let waits = self.printers.wished(id, |wish| (*wish == Order::Stop).then_some(())).is_some();
                let button = Button::new(if waits { "Stopping" } else { "Stop…" }).icon(Icon::X);
                if ui.add_enabled(!waits, button.kind(ButtonKind::Danger)).clicked() {
                    self.ask(Pending::StopPrint {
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
        let heat = |ui: &mut Ui, printers: &mut crate::printers::Printers, heater: Heater| {
            let Heater { icon, name, now, target, max, order, wished } = heater;
            row(ui, icon, name, |ui| {
                if max > 0.0 {
                    let mut goal = printers.wished(id, wished).map_or(f64::from(target), f64::from);
                    let title = format!("{name} temperature");
                    let field = NumberField::new(&title, &mut goal).unit("°C").range(0.0, max).step(5.0);
                    let response = field.decimals(0).width(76.0).show(ui, Id::unique((id, name)));
                    if response.changed() && !response.dragged() || response.drag_stopped() {
                        printers.command(id, order(goal as u16));
                    }
                    label_color(ui, "to", Type::Small, colors(ui).ink_3);
                }
                label(ui, &format!("{now:.0} °C"), Type::Value);
            });
        };
        let count = status.nozzles.len();
        for (index, nozzle) in status.nozzles.iter().enumerate() {
            let extruder = index as u8;
            let name = match (count, index) {
                (1, _) => "Nozzle".to_owned(),
                // Bambu Lab counts from the right.
                (2, 0) => "Right nozzle".into(),
                (2, 1) => "Left nozzle".into(),
                _ => format!("Nozzle {}", index + 1),
            };
            heat(
                ui,
                &mut self.printers,
                Heater {
                    icon: Icon::Nozzle,
                    name: &name,
                    now: nozzle.current,
                    target: nozzle.target,
                    max: if controls.nozzle { 350.0 } else { 0.0 },
                    order: &|celsius| Order::Nozzle { extruder, celsius },
                    wished: &|wish| match wish {
                        Order::Nozzle { extruder: of, celsius } if *of == extruder => Some(*celsius),
                        _ => None,
                    },
                },
            );
        }
        if let Some(bed) = status.bed {
            heat(
                ui,
                &mut self.printers,
                Heater {
                    icon: Icon::Plate,
                    name: "Plate",
                    now: bed.current,
                    target: bed.target,
                    max: if controls.bed { 120.0 } else { 0.0 },
                    order: &|celsius| Order::Bed { celsius },
                    wished: &|wish| match wish {
                        Order::Bed { celsius } => Some(*celsius),
                        _ => None,
                    },
                },
            );
        }
        if let Some(chamber) = status.chamber {
            heat(
                ui,
                &mut self.printers,
                Heater {
                    icon: Icon::Thermometer,
                    name: "Chamber",
                    now: chamber.current,
                    target: chamber.target,
                    max: if controls.chamber { 65.0 } else { 0.0 },
                    order: &|celsius| Order::Chamber { celsius },
                    wished: &|wish| match wish {
                        Order::Chamber { celsius } => Some(*celsius),
                        _ => None,
                    },
                },
            );
        }
        if let Some(reported) = status.chamber_light {
            row(ui, Icon::Sun, "Light", |ui| {
                let wished = |wish: &Order| match wish {
                    Order::ChamberLight(on) => Some(*on),
                    _ => None,
                };
                let mut on = self.printers.wished(id, wished).unwrap_or(reported);
                ui.add_enabled_ui(controls.light, |ui| {
                    if switch(ui, &mut on, "Light").clicked() {
                        self.printers.command(id, Order::ChamberLight(on));
                    }
                });
            });
        }
        let has_fans = !status.fans.is_empty();
        let has_speed = controls.speed != SpeedControl::None && status.activity.is_busy();
        if has_speed {
            self.speed(ui, id, status, controls.speed);
        }
        if has_fans {
            Section::new("Fans", Id::unique((id, "fans"))).default_open(false).show(ui, |ui| {
                for speed in &status.fans {
                    let name = match speed.fan {
                        Fan::Part => "Part cooling",
                        Fan::Auxiliary => "Auxiliary",
                        Fan::Chamber => "Chamber",
                    };
                    row(ui, Icon::Fan, name, |ui| {
                        let wished = |wish: &Order| match wish {
                            Order::Fan { fan, percent } if *fan == speed.fan => Some(*percent),
                            _ => None,
                        };
                        let mut percent =
                            f64::from(self.printers.wished(id, wished).unwrap_or(speed.percent));
                        ui.add_enabled_ui(controls.fans.contains(&speed.fan), |ui| {
                            let title = format!("{name} fan");
                            let field = NumberField::new(&title, &mut percent).unit("%").range(0.0, 100.0);
                            let field = field.step(10.0).decimals(0).width(76.0);
                            let response = field.show(ui, Id::unique((id, "fan", name)));
                            if response.changed() && !response.dragged() || response.drag_stopped() {
                                let order = Order::Fan { fan: speed.fan, percent: percent as u8 };
                                self.printers.command(id, order);
                            }
                        });
                    });
                }
            });
        }
    }

    fn speed(&mut self, ui: &mut Ui, id: &str, status: &PrinterStatus, control: SpeedControl) {
        let reported = status.speed_percent.unwrap_or(100);
        if control == SpeedControl::Percent {
            row(ui, Icon::Gauge, "Speed", |ui| {
                let wished = |wish: &Order| match wish {
                    Order::SpeedPercent(percent) => Some(*percent),
                    _ => None,
                };
                let mut percent = f64::from(self.printers.wished(id, wished).unwrap_or(reported));
                let field = NumberField::new("Speed", &mut percent).unit("%").range(10.0, 300.0).step(10.0);
                let response = field.decimals(0).width(76.0).show(ui, Id::unique((id, "speed")));
                if response.changed() && !response.dragged() || response.drag_stopped() {
                    self.printers.command(id, Order::SpeedPercent(percent as u16));
                }
            });
            return;
        }
        let levels = [
            (SpeedLevel::Silent, "Silent"),
            (SpeedLevel::Standard, "Standard"),
            (SpeedLevel::Sport, "Sport"),
            (SpeedLevel::Ludicrous, "Ludicrous"),
        ];
        let wished = |wish: &Order| match wish {
            Order::SpeedLevel(level) => Some(*level),
            _ => None,
        };
        // Bambu Lab's levels print at 50, 100, 124 and 166 percent.
        let current = self.printers.wished(id, wished).unwrap_or(match reported {
            ..=75 => SpeedLevel::Silent,
            76..=112 => SpeedLevel::Standard,
            113..=145 => SpeedLevel::Sport,
            _ => SpeedLevel::Ludicrous,
        });
        let mut level = current;
        label_color(ui, "Speed", Type::Small, colors(ui).ink_2);
        if segmented(ui, &mut level, &levels, true) && level != current {
            self.printers.command(id, Order::SpeedLevel(level));
        }
    }

    // ---- Filaments ----

    fn filaments(
        &mut self,
        ui: &mut Ui,
        id: &str,
        status: &PrinterStatus,
        controls: &rslicer_device::Controls,
    ) {
        let units: Vec<&FilamentUnit> =
            status.filaments.iter().filter(|unit| !unit.slots.is_empty()).collect();
        if units.is_empty() {
            return;
        }
        let c = colors(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            label(ui, "Filaments", Type::Heading);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let about = "Replaces the filaments of the project by what is loaded, with the colours";
                let button = ui.add(Button::quiet("Use in the project").compact());
                if button.on_hover_text(about).clicked() {
                    self.workspace.adopt_spools(&spools::spools(status));
                }
            });
        });
        if status.is_changing_filament {
            label_color(ui, "The printer is changing the filament.", Type::Small, c.ink_2);
        }
        for unit in units {
            let mut facts = vec![spools::unit_name(unit)];
            // Printers that do not measure it say nothing, which is not the same as 0%.
            facts.extend(unit.humidity_percent.map(|humidity| format!("humidity {humidity}%")));
            facts.extend(unit.celsius.map(|celsius| format!("{celsius:.0} °C")));
            facts.extend(unit.drying_left.map(|left| format!("drying for {}", duration(left.as_secs_f32()))));
            // A holder is a unit of its own with one place, which says it all.
            if unit.kind != UnitKind::ExternalSpool {
                label_color(ui, &facts.join(" · "), Type::Small, c.ink_2);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for slot in &unit.slots {
                    let at = SlotId { unit: unit.id, slot: slot.index };
                    let is_active = spools::slot_in_use(status) == Some(at);
                    let name = spools::spool_name(unit, slot);
                    let response = spool(ui, slot, &name, is_active, at.is_external(), unit.slots.len());
                    Popup::menu(&response).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let allows =
                            |order: &Order| controls.change_filament && order.check(status.activity).is_ok();
                        // Also in a pause, to change filament in the middle of a print.
                        let can = allows(&Order::UnloadFilament);
                        let is_loaded = slot.loaded || at.is_external();
                        let celsius = slot.nozzle_range.map_or(220, |(low, high)| (low + high) / 2);
                        let load = can && is_loaded && !is_active;
                        // After a failed change nobody knows for sure what has to come out.
                        let may_be_in = is_active || status.active_slot == Some(at);
                        if menu_row(ui, Some(Icon::ArrowDownToLine), "Load into the nozzle", "", load) {
                            self.printers.command(id, Order::LoadFilament { slot: at, celsius });
                        }
                        if menu_row(ui, Some(Icon::ArrowUp), "Unload", "", can && may_be_in) {
                            self.printers.command(id, Order::UnloadFilament);
                        }
                        if controls.edit_slots {
                            if menu_row(
                                ui,
                                Some(Icon::Pencil),
                                "Say what it is…",
                                "",
                                !status.commands_locked,
                            ) {
                                self.edit_spool(id, at, name.clone(), slot);
                            }
                            if matches!(
                                unit.kind,
                                UnitKind::Ams | UnitKind::AmsLite | UnitKind::Ams2Pro | UnitKind::AmsHt
                            ) && menu_row(
                                ui,
                                Some(Icon::ScanLine),
                                "Read the tag again",
                                "",
                                allows(&Order::ReadSlot(at)) && slot.loaded,
                            ) {
                                self.printers.command(id, Order::ReadSlot(at));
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
        let can = Order::Home.check(status.activity).is_ok();
        let push = |mm| Order::Extrude { extruder: 0, mm, mm_per_min: 300 };
        let can_push = push(1.0).check(status.activity).is_ok();
        Section::new("Move", Id::unique((id, "move"))).default_open(false).show(ui, |ui| {
            let why = match status.activity {
                Activity::Paused => "The nozzle stays where it is, because the print is on the bed.",
                Activity::Unknown => "The printer does not say what it is doing.",
                _ => "Not while it is printing.",
            };
            if !can {
                label_color(ui, why, Type::Small, colors(ui).ink_3);
            }
            ui.add_enabled_ui(can, |ui| {
                for (axis, name, minus, plus, speed) in [
                    (Axis::X, "X", "left", "right", 3000),
                    (Axis::Y, "Y", "to the front", "to the back", 3000),
                    (Axis::Z, "Z", "closer to the nozzle", "away from the nozzle", 900),
                ] {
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
                                self.printers.command(id, Order::Jog { axis, mm, mm_per_min: speed });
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
                    if matches!(status.activity, Activity::Finished | Activity::Failed) {
                        self.ask(Pending::Home { printer: id.into() });
                    } else {
                        self.printers.command(id, Order::Home);
                    }
                }
                let is_hot = status.nozzles.first().is_some_and(|nozzle| nozzle.current >= 170.0);
                let why = if can_push { "Heat the nozzle to at least 170 °C first" } else { why };
                for (text, mm) in [("Push filament", 10.0), ("Pull filament", -10.0)] {
                    let button = ui.add_enabled(is_hot && can_push, Button::new(text).compact());
                    if button.on_disabled_hover_text(why).clicked() {
                        self.printers.command(id, push(mm));
                    }
                }
            });
        });
    }

    // ---- Setting up ----

    fn edit_connection(&mut self, config: &PrinterConfig) {
        self.printers.stop_attempt();
        self.sheets.printers.page = Page::Form(Box::new(Form::new(config.clone(), false)));
    }

    fn find_printer(&mut self, ui: &mut Ui) {
        if !self.workspace.prefs.connections.is_empty() && back(ui, "Back") {
            return self.printers.stop_search();
        }
        let c = colors(ui);
        label(ui, "Add a printer", Type::Heading);
        let search = &self.printers.search;
        let (is_running, found) = (search.is_running, search.found.clone());
        let mut chosen = None;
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
                let mut form = Form::new(printer.to_config(), true);
                (form.lan_only, form.is_found) = (printer.lan_only, true);
                if form.config.kind == HostKind::BambuLan {
                    ui.memory_mut(|m| m.request_focus(Id::unique(("connection", "Access code"))));
                }
                chosen = Some(form);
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
            let model = self.workspace.printer_section();
            let is_bambu = model.is_none_or(|model| model.maker.as_deref() == Some(BAMBU));
            let kind = if is_bambu { HostKind::BambuLan } else { HostKind::Moonraker };
            chosen = Some(Form::new(PrinterConfig { kind, ..PrinterConfig::default() }, true));
        }
        self.sheets.printers.page = match chosen {
            Some(form) => {
                self.printers.stop_search();
                self.printers.stop_attempt();
                Page::Form(Box::new(form))
            }
            None => Page::Search,
        };
    }

    fn connection_form(&mut self, ui: &mut Ui, mut form: Box<Form>) {
        // The question about the certificate stands alone: it must not be overlooked or answered in passing.
        let is_question = matches!(&self.printers.attempt.state, AttemptState::Refused(error)
            if matches!(**error, Error::UntrustedCertificate(_) | Error::CertificateChanged(_)));
        if back(ui, "Back") {
            self.printers.stop_attempt();
            if is_question {
                self.sheets.printers.page = Page::Form(form);
            } else if form.is_new {
                self.add_connection();
            }
            return;
        }
        if let Some((user, key)) = self.printers.attempt.login.take() {
            form.config.user = user;
            match form.config.kind {
                HostKind::UltiMaker => form.password = key.expose().to_owned(),
                _ => form.api_key = key.expose().to_owned(),
            }
        }
        let c = colors(ui);
        let kind = form.config.kind;
        let title = match (form.is_new, form.config.name.as_str()) {
            (true, "") => "Connect a printer",
            (_, name) => name,
        };
        label(ui, title, Type::Heading);
        let is_trying = matches!(self.printers.attempt.state, AttemptState::Trying);
        if kind == HostKind::BambuLan && form.lan_only == Some(false) {
            let text =
                "LAN Only Mode is off on this printer. Without it, rslicer can neither print nor control it.";
            notice(ui, Icon::TriangleAlert, c.changed, c.changed_soft, text, |_| {});
        }
        let mut connects = None;
        match &self.printers.attempt.state {
            AttemptState::None | AttemptState::Trying => {}
            AttemptState::Refused(error) => connects = refusal(ui, error, &mut form.config),
            AttemptState::Choose(devices) => connects = choose_device(ui, devices, &mut form.config),
        }
        if !is_question {
            let is_elsewhere = !form.is_new && self.is_elsewhere(&form.config);
            ui.add_enabled_ui(!is_trying, |ui| fields(ui, &mut form, is_elsewhere));
        }
        let wanted = kind.fields();
        let keeps_secret = !form.is_new && !self.is_elsewhere(&form.config);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if is_question {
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
            if wanted.login && form.is_new && form.api_key.is_empty() && form.password.is_empty() {
                let can = !form.config.address.trim().is_empty();
                if ui.add_enabled(can, Button::primary("Ask for access")).clicked() {
                    self.printers.log_in(form.config.clone());
                }
                return;
            }
            let is_complete = (!wanted.address || !form.config.address.trim().is_empty())
                && (!wanted.access_code || keeps_secret || !form.access_code.trim().is_empty());
            let text = if form.is_new { "Connect" } else { "Save" };
            let button = ui.add_enabled(is_complete, Button::primary(text).height(34.0));
            if button.on_disabled_hover_text("Fill in the fields first").clicked() {
                connects = Some(());
            }
        });
        if kind == HostKind::BambuLan && !is_question {
            ui.add_space(4.0);
            bambu_help(ui);
        }
        if connects.is_some() {
            let mut config = form.config.clone();
            config.address = config.address.trim().into();
            config.serial = config.serial.trim().to_uppercase();
            self.printers.attempt(config, form.credentials());
        }
        // Unless something above has already gone elsewhere.
        if matches!(self.sheets.printers.page, Page::Start) {
            self.sheets.printers.page = Page::Form(form);
        }
    }
}

/// A heater and what can be done about it.
struct Heater<'a> {
    icon: Icon,
    name: &'a str,
    now: f32,
    target: f32,
    /// The highest target, 0 if it cannot be set.
    max: f64,
    order: &'a dyn Fn(u16) -> Order,
    wished: &'a dyn Fn(&Order) -> Option<u16>,
}

/// Puts something on top of what is there already, without moving on.
fn inside<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect)))
}

fn back(ui: &mut Ui, text: &str) -> bool {
    ui.add(Button::quiet(text).icon(Icon::ChevronLeft).compact()).clicked()
}

fn full_stop(text: &str) -> String {
    if text.ends_with(['.', '!', '?']) { text.to_owned() } else { format!("{text}.") }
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

/// A spool as a tile: colour, place and material.
fn spool(
    ui: &mut Ui,
    slot: &rslicer_device::FilamentSlot,
    name: &str,
    is_active: bool,
    is_holder: bool,
    count: usize,
) -> egui::Response {
    let c = colors(ui);
    let columns = count.clamp(2, 4) as f32;
    let width = ((ui.available_rect_before_wrap().width().min(ui.max_rect().width())
        - 6.0 * (columns - 1.0))
        / columns)
        .floor();
    // All tiles are as wide as if they shared the full line, whatever is left of it.
    let width = width.max((ui.max_rect().width() - 6.0 * (columns - 1.0)) / columns - 0.5).floor();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
    let is_known = !slot.material.is_empty();
    let material = match (slot.loaded || is_holder, is_known) {
        (_, true) => slot.material.as_str(),
        (true, false) => "Unknown",
        (false, false) => "Empty",
    };
    let mut about = format!("{name}: {material}");
    if !slot.brand.is_empty() {
        about += &format!(", {}", slot.brand);
    }
    if let Some(left) = slot.remaining_percent {
        about += &format!(", {left}% left");
    }
    if is_active {
        about += ", in the nozzle";
    }
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &about));
    let border = if is_active {
        Stroke::new(2.0, c.accent)
    } else if response.hovered() {
        Stroke::new(1.0, c.ink_3)
    } else {
        Stroke::new(1.0, c.line)
    };
    ui.painter().rect(rect, RADIUS, c.raised, border, StrokeKind::Inside);
    let band = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(rect.width() - 8.0, 18.0));
    if slot.colors.is_empty() || !slot.loaded && !is_known {
        ui.painter().rect(band, 3.0, c.sunken, Stroke::new(1.0, c.line), StrokeKind::Inside);
    } else {
        let share = band.width() / slot.colors.len() as f32;
        for (i, color) in slot.colors.iter().enumerate() {
            let part =
                Rect::from_min_size(band.min + vec2(share * i as f32, 0.0), vec2(share, band.height()));
            ui.painter().rect_filled(part, 3.0, rgba(*color));
        }
        // How much is left, as far as the printer knows: the used part is paler.
        if let Some(left) = slot.remaining_percent {
            let mut used = band;
            used.min.x += band.width() * f32::from(left.min(100)) / 100.0;
            ui.painter().rect_filled(used, 3.0, c.raised.gamma_multiply(0.65));
        }
        ui.painter().rect_stroke(band, 3.0, Stroke::new(1.0, c.outline), StrokeKind::Inside);
    }
    let painter = ui.painter().with_clip_rect(rect.shrink(4.0));
    let at = band.left_bottom() + vec2(3.0, 4.0);
    painter.text(at, egui::Align2::LEFT_TOP, name, Type::Small.font(), c.ink_3);
    let ink = if is_known { c.ink } else { c.ink_3 };
    painter.text(at + vec2(0.0, 15.0), egui::Align2::LEFT_TOP, material, Type::Strong.font(), ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(about)
}

fn plain_field(ui: &mut Ui, name: &str, text: &mut String, hint: &str) {
    let width = ui.available_width();
    label_color(ui, name, Type::Small, colors(ui).ink_2);
    text_field(ui, Id::unique(("connection", name)), name, text, hint, width);
    ui.add_space(2.0);
}

/// Which printer it is, and where.
fn place(ui: &mut Ui, form: &mut Form) {
    let wanted = form.config.kind.fields();
    let width = ui.available_width();
    if form.is_new {
        let kinds: Vec<HostKind> =
            HostKind::ALL.into_iter().filter(|kind| *kind != HostKind::Simulated).collect();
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
fn fields(ui: &mut Ui, form: &mut Form, is_elsewhere: bool) {
    let wanted = form.config.kind.fields();
    let width = ui.available_width();
    let secret = |ui: &mut Ui, name: &str, text: &mut String, hint: &str| {
        label_color(ui, name, Type::Small, colors(ui).ink_2);
        secret_field(ui, Id::unique(("connection", name)), name, text, hint, width);
        ui.add_space(2.0);
    };
    let kept = match (form.is_new, is_elsewhere) {
        (true, _) => "",
        (_, true) => "Enter it again",
        _ => "Unchanged",
    };
    // What was found on the network needs no more than a code.
    let is_found = form.is_new && form.is_found;
    if !is_found {
        place(ui, form);
    }
    if is_elsewhere && (wanted.access_code || wanted.user_password || wanted.password || wanted.api_key) {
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
    if let Some(text) = readable_by_others(&form.config) {
        label_color(ui, text, Type::Small, colors(ui).changed);
    }
    let accepts_both = !matches!(form.config.kind, HostKind::BambuLan) && !wanted.login;
    if accepts_both && !form.is_new {
        ui.horizontal(|ui| {
            label(ui, "Send .gcode.3mf files", Type::Body);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch(ui, &mut form.config.accepts_3mf, "Send .gcode.3mf files");
            });
        });
    }
}

/// Warns about printers that get their key or password without encryption.
fn readable_by_others(config: &PrinterConfig) -> Option<&'static str> {
    let wanted = config.kind.fields();
    let some = |is_wanted: bool| Secret::new(if is_wanted { "any" } else { "" });
    let credentials = Credentials {
        api_key: some(wanted.api_key),
        password: some(wanted.password || wanted.user_password),
        access_code: some(wanted.access_code),
    };
    config.sends_credentials_in_clear(&credentials).then_some(match config.kind {
        HostKind::Flashforge => "The check code is sent unencrypted: others in your network could read it.",
        _ => "Unless the address begins with https://, keys and passwords are sent unencrypted: others in your network could read them.",
    })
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

/// Explains why a connection did not work. Returns whether to try again with what the user agreed to.
fn refusal(ui: &mut Ui, error: &Error, config: &mut PrinterConfig) -> Option<()> {
    let c = colors(ui);
    let (certificate, is_change) = match error {
        Error::UntrustedCertificate(certificate) => (certificate, false),
        Error::CertificateChanged(certificate) => (certificate, true),
        error => {
            let text = full_stop(&sentence(error.to_string()));
            notice(ui, Icon::TriangleAlert, c.danger, c.danger_soft, &text, |_| {});
            return None;
        }
    };
    // Bambu Lab's certificates are made out to the serial number.
    let holder = certificate.subject.split(',').find_map(|part| part.trim().strip_prefix("CN="));
    let holder = holder.unwrap_or(&certificate.subject).trim().to_owned();
    let is_bambu = config.kind == HostKind::BambuLan;
    let serial = config.serial.trim();
    let matches = is_bambu && !serial.is_empty() && serial.eq_ignore_ascii_case(&holder);
    let differs = is_bambu && !serial.is_empty() && !matches;
    let mut agreed = None;
    let (ink, fill) =
        if is_change || differs { (c.danger, c.danger_soft) } else { (c.accent, c.accent_soft) };
    let title = match (is_change, differs) {
        (_, true) => "This is another printer than the one you entered.",
        (true, _) => {
            "The printer identifies itself differently than before. That is normal after a repair or a reset. Otherwise \
             someone could be intercepting the connection."
        }
        _ => "Is this your printer?",
    };
    notice(ui, Icon::Fingerprint, ink, fill, title, |ui| {
        ui.add_space(4.0);
        label_color(
            ui,
            if is_bambu { "Its certificate is for the serial number" } else { "Its certificate is for" },
            Type::Small,
            c.ink_2,
        );
        label(ui, &holder, Type::Value).on_hover_text(format!(
            "Valid from {} to {}\nSHA-256 {}",
            certificate.not_before, certificate.not_after, certificate.fingerprint
        ));
        let advice = match (matches, is_bambu) {
            (true, _) if !differs => "It is the number that the printer announced or that you entered.",
            (_, true) => {
                "Compare it with the serial number on the printer's screen or label. Your access code is only sent after \
                 you agree."
            }
            _ => "Go on only if you are on your own network. Your password is only sent after you agree.",
        };
        ui.add_space(2.0);
        label_color(ui, advice, Type::Small, c.ink_2);
        ui.add_space(6.0);
        if !differs {
            let text = if is_change { "Trust the new certificate" } else { "Yes, connect" };
            let button =
                Button::new(text).kind(if is_change { ButtonKind::Danger } else { ButtonKind::Primary });
            if ui.add(button).clicked() {
                config.trust.pins = vec![certificate.fingerprint];
                agreed = Some(());
            }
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

pub(super) fn error_text(error: &Arc<Error>) -> String {
    full_stop(&sentence(error.to_string()))
}

/// What the printer complains about.
pub(super) fn faults(ui: &mut Ui, status: &PrinterStatus) {
    let c = colors(ui);
    // Whatever stops a print pauses it. After "Retry" at the printer the old report stays for a while.
    let goes_on = status.activity == Activity::Printing;
    for fault in status.faults.iter().filter(|fault| fault.severity != Severity::Info) {
        let (icon, ink, fill) = match fault.severity {
            _ if goes_on => (Icon::Info, c.ink_2, c.sunken),
            Severity::Info | Severity::Warning => (Icon::TriangleAlert, c.changed, c.changed_soft),
            Severity::Serious | Severity::Fatal => (Icon::OctagonX, c.danger, c.danger_soft),
        };
        let text = fault.message.as_deref().unwrap_or("The printer reports a problem.");
        notice(ui, icon, ink, fill, text, |ui| {
            if goes_on {
                label_color(ui, "The print goes on, so this may be settled already.", Type::Small, c.ink_2);
            }
            label_color(ui, &format!("Code {}", fault.code), Type::Small, c.ink_2);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_says_who_sends_keys_unencrypted() {
        let warning = |kind, address: &str| {
            readable_by_others(&PrinterConfig { kind, address: address.into(), ..PrinterConfig::default() })
        };
        assert!(warning(HostKind::OctoPrint, "printer.invalid").is_some());
        assert!(warning(HostKind::OctoPrint, "https://printer.invalid").is_none());
        assert!(warning(HostKind::Flashforge, "printer.invalid").is_some());
        assert!(warning(HostKind::BambuLan, "printer.invalid").is_none(), "always encrypted");
    }

    #[test]
    fn progress_is_that_of_this_print() {
        let of = |activity, percent, layer| PrinterStatus {
            link: Link::Online,
            activity,
            job: Some(rslicer_device::Job {
                percent,
                layer: Some(layer),
                layers: Some(51),
                remaining: Some(std::time::Duration::from_secs(1200)),
                ..Default::default()
            }),
            ..PrinterStatus::default()
        };
        // What a P1S says after the start: the numbers of its last print, then zeros while it heats and levels.
        let status = of(Activity::Preparing, 100.0, 51);
        assert_eq!((progress_text(&status).as_deref(), progress_of(&status)), (Some("Getting ready"), None));
        let status = of(Activity::Printing, 0.0, 0);
        assert_eq!(progress_text(&status).as_deref(), Some("Getting ready, 20 min left"));
        let status = of(Activity::Printing, 0.0, 1);
        assert_eq!(
            (progress_text(&status).as_deref(), progress_of(&status)),
            (Some("0%, 20 min left"), Some(0.0))
        );
    }
}
