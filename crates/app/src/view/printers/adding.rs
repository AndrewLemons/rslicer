//! Connecting a printer: finding it, the one secret it needs, and whether it is the right one.

use egui::{Align, Id, Layout as Flow, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use rslicer_device::discovery::Found;
use rslicer_device::{Device, HostKind, PrinterConfig, login};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, Section, Select, SelectItem, TreeRow, hairline, icon_button, label,
    label_color, secret_field, text_field, truncated,
};

use super::{remark, switch_row, tell};
use crate::printers::{AttemptState, open_page};
use crate::state::connecting::{CertificateQuestion, ConnectionForm};
use crate::state::printer;
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::Tone;
use crate::state::workspace::{FreePrinter, connection_kinds, is_known};
use crate::view::shell::{Layout, Slot};
use crate::view::{Region, Shell, fitted, tone_look};

const WIDTH: f32 = 480.0;
const FOUND: f32 = 56.0;

/// Below the top of the stage, where it stays while it grows.
fn slot(layout: &Layout) -> Slot {
    let stage = layout.stage;
    let down = (stage.height() * 0.08).floor();
    Slot {
        pivot: egui::Align2::CENTER_TOP,
        at: stage.center_top() + vec2(0.0, down),
        most: vec2(stage.width(), stage.height() - down),
        backdrop: layout.backdrop,
    }
}

fn field_id(name: &str) -> Id {
    Id::unique(("connection", name))
}

impl Shell {
    /// Puts a step in the middle of the stage, with its title and a way back. Returns whether that was taken.
    fn step(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        title: &str,
        add: impl FnOnce(&mut Self, &mut Ui),
    ) -> bool {
        let width = WIDTH.min(layout.stage.width());
        fitted(ui, Id::unique("connecting"), slot(layout), width, |ui| {
            ui.spacing_mut().item_spacing.y = space::M;
            let back = ui.horizontal(|ui| {
                let back = icon_button(ui, Icon::ArrowLeft, "Back");
                truncated(ui, title, Type::Title, colors(ui).ink);
                back
            });
            self.begins(Region::Stage, back.inner.id);
            add(self, ui);
            back.inner.clicked()
        })
    }

    // ---- Which one ----

    pub(super) fn find_printer(&mut self, ui: &mut Ui, layout: &Layout) {
        let goes_back = self.step(ui, layout, "Add a printer", |shell, ui| {
            let c = colors(ui);
            let (is_running, found) = (shell.printers.search.is_running, shell.printers.search.found.clone());
            if !found.is_empty() {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    for printer in &found {
                        shell.found(ui, printer);
                    }
                });
            }
            if is_running {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(size::ICON_SMALL).color(c.ink_3));
                    label_color(ui, "Looking for printers on your network", Type::Body, c.ink_2);
                });
            } else {
                if found.is_empty() {
                    let text = "It has to be switched on and on the same network as this computer.";
                    tell(ui, Tone::Plain, "No printer announced itself.", text, &[]);
                }
                if ui.add(Button::new("Search again").icon(Icon::RefreshCw)).clicked() {
                    shell.printers.start_search();
                }
            }
            hairline(ui);
            // The button comes first, so that the words get what it leaves.
            let line = vec2(ui.available_width(), size::PRIMARY);
            ui.allocate_ui_with_layout(line, Flow::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::L;
                if ui.add(Button::new("Enter an address").icon(Icon::Keyboard)).clicked() {
                    ui.memory_mut(|m| m.request_focus(field_id("Address")));
                    shell.workspace.connect_by_hand();
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    label(ui, "Not in the list?", Type::Strong);
                    let text = "OctoPrint, Klipper and others may need it.";
                    label_color(ui, text, Type::Small, c.ink_2);
                });
            });
        });
        if goes_back {
            self.workspace.leave_adding();
        }
    }

    /// A printer that announced itself.
    fn found(&mut self, ui: &mut Ui, printer: &Found) {
        let c = colors(ui);
        let is_mine = is_known(printer, &self.workspace.prefs.connections);
        let shelf = &self.workspace.shelf;
        let picture = shelf.models().find(&printer.model).map(|model| model.key.clone());
        let model = match self.workspace.model_name(&printer.model) {
            model if model.is_empty() => printer.kind.label().to_owned(),
            model => model,
        };
        let joins = self.workspace.printer_for(printer).filter(|_| !is_mine);
        let detail = match joins {
            _ if is_mine => format!("{model} · Added"),
            Some(FreePrinter { name: Some(name), .. }) => format!("{model} · Will be your “{name}”"),
            Some(_) => format!("{model} · Joins the one in your list"),
            None => model,
        };
        let id = Id::unique(("found", printer.kind, &printer.address));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), FOUND));
        let sense = if is_mine { Sense::hover() } else { Sense::click() };
        let response = ui.interact(rect, id, sense);
        response.widget_info(|| WidgetInfo {
            current_text_value: Some(detail.clone()),
            ..WidgetInfo::labeled(Role::Button, !is_mine, &printer.name)
        });
        let fill = if response.hovered() && !is_mine { c.hover } else { c.raised };
        ui.painter().rect(rect, radius::CARD, fill, Stroke::new(1.0, c.line), StrokeKind::Inside);
        focus_ring(ui, &response, rect);
        let side = FOUND - 2.0 * space::M;
        let place = Rect::from_min_size(rect.min + vec2(space::M, space::M), vec2(side, side));
        self.portrait(ui, picture.as_ref(), place);
        let lines =
            Rect::from_min_max(pos2(place.right() + space::L, rect.top() + 10.0), rect.max - vec2(36.0, 0.0));
        super::inside(ui, lines, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The row says it already.
            let ink = if is_mine { c.ink_2 } else { c.ink };
            painted(ui, &printer.name, Type::Strong, ink);
            painted(ui, &detail, Type::Small, c.ink_2);
        });
        let end = rect.right_center() - vec2(18.0, 0.0);
        let icon = if is_mine { Icon::Check } else { Icon::ChevronRight };
        icon.paint(ui.painter(), end, size::ICON, c.ink_3);
        if response.clicked() && !is_mine {
            if printer.kind == HostKind::BambuLan {
                ui.memory_mut(|m| m.request_focus(field_id("Access code")));
            }
            self.workspace.connect_found(printer);
        }
    }

    // ---- What it needs ----

    pub(super) fn connection_form(&mut self, ui: &mut Ui, layout: &Layout, mut form: Box<ConnectionForm>) {
        let question = match &self.printers.attempt.state {
            AttemptState::Refused(error) => {
                CertificateQuestion::of(error, &form.config).map(|question| (question, error.clone()))
            }
            _ => None,
        };
        if let Some((user, key)) = self.printers.attempt.login.take() {
            form.take_login(user, &key);
        }
        let title = if question.is_some() { "Check the printer" } else { form.title() }.to_owned();
        let mut connects = false;
        let goes_back = self.step(ui, layout, &title, |shell, ui| match &question {
            Some((question, error)) => {
                if ask_for_trust(ui, question) {
                    CertificateQuestion::agree(error, &mut form.config);
                    connects = true;
                }
            }
            None => connects = shell.form(ui, &mut form),
        });
        if goes_back {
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
        if connects {
            let (config, credentials) = form.filled_in();
            self.printers.attempt(config, credentials);
        }
        self.workspace.connecting = Some(form);
    }

    /// Returns whether to connect now.
    fn form(&mut self, ui: &mut Ui, form: &mut ConnectionForm) -> bool {
        let c = colors(ui);
        let mut connects = false;
        if form.is_shut() {
            let text = "Without it, rslicer can neither print nor control it. The steps below say where to switch it on.";
            tell(ui, Tone::Warning, "LAN Only Mode is off on this printer.", text, &[]);
        }
        match &self.printers.attempt.state {
            AttemptState::Refused(error) => {
                tell(ui, Tone::Danger, &printer::error_text(error), "", &[]);
            }
            AttemptState::Choose(devices) => {
                connects = choose_device(ui, devices, &mut form.config).is_some();
            }
            AttemptState::None | AttemptState::Trying => {}
        }
        let is_trying = matches!(self.printers.attempt.state, AttemptState::Trying);
        let is_elsewhere = self.workspace.is_elsewhere(&form.config);
        let mut is_entered = false;
        ui.add_enabled_ui(!is_trying, |ui| is_entered = fields(ui, form, is_elsewhere));
        let is_elsewhere = self.workspace.is_elsewhere(&form.config);
        ui.add_space(space::XS);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::M;
            if is_trying {
                ui.add(egui::Spinner::new().size(size::ICON_SMALL).color(c.ink_3));
                label_color(ui, "Connecting", Type::Body, c.ink_2);
                if ui.add(Button::new("Cancel").height(size::PRIMARY)).clicked() {
                    self.printers.stop_attempt();
                }
                return;
            }
            if form.needs_login() {
                let can = !form.config.address.trim().is_empty();
                let button = ui.add_enabled(can, Button::primary("Ask for access").height(size::PRIMARY));
                if button.on_disabled_hover_text("Enter the address first").clicked() {
                    self.printers.log_in(form.config.clone());
                }
                label_color(ui, "The printer then asks for a yes on its screen.", Type::Small, c.ink_2);
                return;
            }
            let text = if form.is_new { "Connect" } else { "Save" };
            let is_complete = form.is_complete(is_elsewhere);
            let button = ui.add_enabled(is_complete, Button::primary(text).height(size::PRIMARY));
            connects |= button.on_disabled_hover_text("Fill in the fields first").clicked();
            connects |= is_entered && is_complete;
        });
        let directions = form.directions();
        if !directions.is_empty() {
            directions_section(ui, form.is_new, &directions);
        }
        connects
    }
}

/// Text that the control around it speaks already.
fn painted(ui: &mut Ui, text: &str, style: Type, ink: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), style.line_height()), Sense::hover());
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), style.font(), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
}

fn caption(ui: &mut Ui, name: &str) {
    label_color(ui, name, Type::Small, colors(ui).ink_2);
}

/// Returns whether Enter was pressed in it.
fn is_entered(ui: &Ui, response: &egui::Response) -> bool {
    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn plain_field(ui: &mut Ui, name: &str, text: &mut String, hint: &str) -> bool {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        caption(ui, name);
        let response = text_field(ui, field_id(name), name, text, hint, ui.available_width());
        is_entered(ui, &response)
    })
    .inner
}

fn hidden_field(ui: &mut Ui, name: &str, text: &mut String, hint: &str) -> bool {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        caption(ui, name);
        let response = secret_field(ui, field_id(name), name, text, hint, ui.available_width());
        is_entered(ui, &response)
    })
    .inner
}

/// Which printer it is, and where.
fn place(ui: &mut Ui, form: &mut ConnectionForm) -> bool {
    let wanted = form.config.kind.fields();
    let mut is_entered = false;
    if form.is_new {
        let kinds: Vec<HostKind> = connection_kinds().collect();
        let items: Vec<_> = kinds.iter().map(|kind| SelectItem::new(kind.label())).collect();
        let at = kinds.iter().position(|kind| *kind == form.config.kind);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::HAIR;
            caption(ui, "Kind of printer");
            let select = Select::new("Kind of printer", Id::unique("connection-kind"));
            if let (_, Some(chosen)) = select.width(ui.available_width()).show(ui, &items, at) {
                form.config.kind = kinds[chosen];
            }
        });
    }
    if wanted.address {
        is_entered |= plain_field(ui, "Address", &mut form.config.address, "192.168.1.20");
    }
    if wanted.serial {
        is_entered |= plain_field(ui, "Serial number", &mut form.config.serial, "Found out if left empty");
    }
    is_entered
}

/// The fields that a kind of connection needs. Returns whether Enter was pressed in one of them.
fn fields(ui: &mut Ui, form: &mut ConnectionForm, is_elsewhere: bool) -> bool {
    let kept = form.kept(is_elsewhere);
    // What was found on the network needs no more than a secret.
    let is_found = form.is_new && form.is_found;
    let mut is_entered = false;
    if !is_found {
        is_entered |= place(ui, form);
    }
    if form.loses_secret(is_elsewhere) {
        let text = "The address is another one now. What is stored was meant for the printer at the old address, so it is \
                    not sent to the new one.";
        remark(ui, Tone::Warning, text);
    }
    let wanted = form.config.kind.fields();
    if wanted.access_code {
        let name = if form.config.kind == HostKind::Flashforge { "Check code" } else { "Access code" };
        let hint = if form.is_new { "8 characters" } else { kept };
        is_entered |= plain_field(ui, name, &mut form.access_code, hint);
    }
    if wanted.user_password {
        is_entered |= plain_field(ui, "User", &mut form.config.user, "");
    }
    if wanted.user_password || wanted.password {
        is_entered |= hidden_field(ui, "Password", &mut form.password, kept);
    }
    if wanted.api_key {
        let is_obico = form.config.kind == HostKind::Obico;
        let name = if is_obico { "Access token, or the address the login ends on" } else { "API key" };
        is_entered |= hidden_field(ui, name, &mut form.api_key, kept);
        if is_obico
            && let Ok(url) = login::obico_url(&form.config)
            && ui.add(Button::new("Open the login page").icon(Icon::ExternalLink)).clicked()
        {
            open_page(&url);
        }
    }
    is_entered |= plain_field(ui, "Name", &mut form.config.name, "As you like");
    if is_found {
        Section::new("Address", Id::unique("connection-place")).default_open(false).show(ui, |ui| {
            is_entered |= place(ui, form);
        });
    }
    if let Some(text) = form.readable_by_others() {
        remark(ui, Tone::Warning, text);
    }
    if form.chooses_files() {
        let about = "With pictures and settings. Without it, the printer gets plain G-code";
        switch_row(ui, &mut form.config.accepts_3mf, "Send .gcode.3mf files", about);
    }
    is_entered
}

/// Where to find the code, and what has to be switched on.
fn directions_section(ui: &mut Ui, is_open: bool, steps: &[&str]) {
    let c = colors(ui);
    let section = Section::new("Where do I find this?", Id::unique(("directions", is_open)));
    section.default_open(is_open).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = space::S;
        for (index, text) in steps.iter().enumerate() {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 10.0, c.press);
                let number = (index + 1).to_string();
                let galley = ui.painter().layout_no_wrap(number, Type::Small.font(), c.ink_2);
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, c.ink_2);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    label_color(ui, text, Type::Body, c.ink_2);
                });
            });
        }
    });
}

/// Asks whether it is the right printer. Returns whether the user agreed.
fn ask_for_trust(ui: &mut Ui, question: &CertificateQuestion) -> bool {
    let c = colors(ui);
    let (icon, ink, fill) = tone_look(c, question.tone);
    let icon = if question.tone == Tone::Danger { icon } else { Icon::Fingerprint };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::L;
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        ui.painter().rect_filled(rect, radius::CARD, fill);
        icon.paint(ui.painter(), rect.center(), 22.0, ink);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = space::S;
            label(ui, question.title, Type::Strong);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = space::HAIR;
                caption(ui, question.holder_label);
                label(ui, &question.holder, Type::ValueStrong).on_hover_text(&question.details);
            });
            label_color(ui, question.advice, Type::Body, c.ink_2);
            ui.add_space(space::XS);
            let Some(text) = question.accept else { return false };
            let kind = if question.is_change { ButtonKind::Danger } else { ButtonKind::Primary };
            ui.add(Button::new(text).kind(kind).height(size::PRIMARY)).clicked()
        })
        .inner
    })
    .inner
}

fn choose_device(ui: &mut Ui, devices: &[Device], config: &mut PrinterConfig) -> Option<()> {
    label(ui, "Which printer?", Type::Strong);
    for device in devices {
        let id = Id::unique(("device", &device.id));
        let row = TreeRow::new(id, &device.name).flat().icon(Icon::Printer, colors(ui).ink_2);
        if row.show(ui).row.clicked() {
            config.device.clone_from(&device.id);
            return Some(());
        }
    }
    None
}
