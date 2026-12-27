//! Connecting a printer: finding it, the one secret it needs, and whether it is the right one.

use egui::{
    Align, Id, Layout as Flow, Margin, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use rslicer_device::discovery::Found;
use rslicer_device::{Device, Error, HostKind, PrinterConfig, login};
use rslicer_ui::theme::{Type, colors, focus_ring, radius, row_height, size, space};
use rslicer_ui::{
    Button, ButtonKind, Icon, ScrollArea, Section, Select, SelectItem, TreeRow, hairline, icon_button, label,
    label_color, secret_field, text_field, truncated, wrong_field,
};

use super::{remark, switch_row, tell};
use crate::printers::{AttemptState, open_page};
use crate::state::connecting::{CertificateQuestion, ConnectionForm};
use crate::state::printer;
use crate::state::stage::{PrinterPage, Surface};
use crate::state::tone::Tone;
use crate::state::workspace::{FreePrinter, connection_kinds, is_known};
use crate::view::shell::{Layout, Slot};
use crate::view::{Region, Shell, tone_look};

/// In the fields for secrets that not every server has.
const WHERE_ASKED: &str = "Only if your server asks for one";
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
        within: stage.x_range(),
        backdrop: layout.backdrop,
    }
}

fn field_id(name: &str) -> Id {
    Id::unique(("connection", name))
}

impl Shell {
    /// Puts a step in the middle of the stage, with its title, a way back and its number of three. What does not fit scrolls
    /// between the title and the buttons, which `foot` adds from right to left. Both work on `it`. Returns whether the way
    /// back was taken.
    fn step<T>(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        (title, number): (&str, Option<usize>),
        it: &mut T,
        page: impl FnOnce(&mut Self, &mut Ui, &mut T),
        foot: impl FnOnce(&mut Self, &mut Ui, &mut T),
    ) -> bool {
        const FOOT: f32 = 1.0 + space::M + size::PRIMARY;
        let slot = slot(layout);
        let width = WIDTH.min(layout.stage.width());
        let inner = width - 2.0 * space::INSET;
        let most = slot.most.y - 2.0 * space::INSET;
        // The bar goes in the margin.
        let margin = Margin { right: space::HAIR as i8, ..Margin::same(space::INSET as i8) };
        let surface = rslicer_ui::Surface::panel().margin(margin);
        let shown = slot.show(ui, Id::unique("connecting"), surface, |ui| {
            ui.set_width(width - margin.sum().x);
            ui.spacing_mut().item_spacing = vec2(space::S, space::M);
            let line = vec2(inner, row_height(ui));
            let back = ui.allocate_ui_with_layout(line, Flow::left_to_right(Align::Center), |ui| {
                let back = icon_button(ui, Icon::ArrowLeft, "Back");
                ui.with_layout(Flow::right_to_left(Align::Center), |ui| {
                    if let Some(number) = number {
                        label_color(ui, &format!("Step {number} of 3"), Type::Caption, colors(ui).ink_2);
                    }
                    ui.with_layout(Flow::left_to_right(Align::Center), |ui| {
                        truncated(ui, title, Type::Title, colors(ui).ink);
                    });
                });
                back
            });
            self.begins(Region::Stage, back.inner.id);
            let room = most - ui.min_rect().height() - 2.0 * space::M - FOOT;
            let scroll = ScrollArea::vertical().id_salt(title).auto_shrink([false, true]);
            scroll.max_height(room).min_scrolled_height(room).show(ui, |ui| {
                ui.set_width(inner);
                ui.spacing_mut().item_spacing = vec2(space::S, space::M);
                page(self, ui, it);
            });
            ui.scope(|ui| {
                ui.set_width(inner);
                hairline(ui);
                let line = vec2(inner, size::PRIMARY);
                ui.allocate_ui_with_layout(line, Flow::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::M;
                    foot(self, ui, it);
                });
            });
            back.inner.clicked()
        });
        shown.inner
    }

    // ---- Which one ----

    pub(super) fn find_printer(&mut self, ui: &mut Ui, layout: &Layout) {
        let page = |shell: &mut Self, ui: &mut Ui, (): &mut ()| {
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
        };
        let foot = |shell: &mut Self, ui: &mut Ui, (): &mut ()| {
            // The button comes first, so that the words get what it leaves.
            ui.spacing_mut().item_spacing.x = space::L;
            if ui.add(Button::new("Enter an address").icon(Icon::Keyboard).height(size::PRIMARY)).clicked() {
                ui.memory_mut(|m| m.request_focus(field_id("Address")));
                shell.workspace.connect_by_hand();
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                label(ui, "Not in the list?", Type::Strong);
                let text = "OctoPrint and Klipper often need an address.";
                label_color(ui, text, Type::Small, colors(ui).ink_2);
            });
        };
        let goes_back = self.step(ui, layout, ("Add a printer", Some(1)), &mut (), page, foot);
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
        let title = if question.is_some() { "Is this your printer?" } else { form.title() }.to_owned();
        let number = form.is_new.then_some(if question.is_some() { 3 } else { 2 });
        // The form, what was chosen, and whether Enter was pressed in one of its fields.
        let mut it = (form, None, false);
        let page = |shell: &mut Self, ui: &mut Ui, (form, chosen, is_entered): &mut Filled| match &question {
            Some((question, _)) => show_holder(ui, question),
            None => *is_entered = shell.form(ui, form, chosen),
        };
        let foot = |shell: &mut Self, ui: &mut Ui, (form, chosen, is_entered): &mut Filled| match &question {
            Some((question, error)) => {
                *chosen = ask_for_trust(ui, question);
                if *chosen == Some(true) {
                    CertificateQuestion::agree(error, &mut form.config);
                }
            }
            None => shell.form_foot(ui, form, chosen, *is_entered),
        };
        let goes_back = self.step(ui, layout, (&title, number), &mut it, page, foot);
        let (form, chosen, _) = it;
        if goes_back || chosen == Some(false) {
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
        if chosen == Some(true) {
            let (config, credentials) = form.filled_in();
            self.printers.attempt(config, credentials);
        }
        self.workspace.connecting = Some(form);
    }

    /// Returns whether Enter was pressed in one of the fields.
    fn form(&mut self, ui: &mut Ui, form: &mut ConnectionForm, chosen: &mut Option<bool>) -> bool {
        if form.is_shut() {
            let text = "Without it, rslicer can neither print nor control it. The steps below say where to switch it on.";
            tell(ui, Tone::Warning, "LAN Only Mode is off on this printer.", text, &[]);
        }
        let has_code = form.config.kind.fields().access_code;
        let mut is_wrong = false;
        match &self.printers.attempt.state {
            // Said at the field.
            AttemptState::Refused(error) if has_code && matches!(**error, Error::Unauthorized(_)) => {
                is_wrong = true;
            }
            AttemptState::Refused(error) => {
                tell(ui, Tone::Danger, &printer::error_text(error), "", &[]);
            }
            AttemptState::Choose(devices) => {
                *chosen = choose_device(ui, devices, &mut form.config).map(|()| true);
            }
            AttemptState::None | AttemptState::Trying => {}
        }
        let is_news = is_wrong && !std::mem::replace(&mut self.sheets.printers.is_refused, is_wrong);
        if is_news {
            select_all(ui, field_id(code_name(form)), form.access_code.chars().count());
        }
        let is_trying = matches!(self.printers.attempt.state, AttemptState::Trying);
        let is_elsewhere = self.workspace.is_elsewhere(&form.config);
        ui.add_enabled_ui(!is_trying, |ui| fields(ui, form, is_elsewhere, is_wrong)).inner
    }

    /// Whether to connect now, or to go back.
    fn form_foot(&mut self, ui: &mut Ui, form: &ConnectionForm, chosen: &mut Option<bool>, is_entered: bool) {
        let c = colors(ui);
        let is_trying = matches!(self.printers.attempt.state, AttemptState::Trying);
        let is_elsewhere = self.workspace.is_elsewhere(&form.config);
        let leave = |ui: &mut Ui, name: &str| ui.add(Button::new(name).height(size::PRIMARY)).clicked();
        if is_trying {
            if leave(ui, "Cancel") {
                self.printers.stop_attempt();
            }
            label_color(ui, "Connecting", Type::Body, c.ink_2);
            ui.add(egui::Spinner::new().size(size::ICON_SMALL).color(c.ink_3));
            return;
        }
        if form.needs_login() {
            let can = !form.config.address.trim().is_empty();
            let button = ui.add_enabled(can, Button::raised("Ask for access").height(size::PRIMARY));
            if button.on_disabled_hover_text("Enter the address first").clicked() {
                self.printers.log_in(form.config.clone());
            }
            label_color(ui, "The printer then asks for a yes on its screen.", Type::Small, c.ink_2);
            return;
        }
        let (text, other) = if form.is_new { ("Connect", "Go back") } else { ("Save", "Cancel") };
        let obstacle = if !form.is_complete(is_elsewhere) {
            Some("Fill in the fields first")
        } else {
            (!form.is_changed()).then_some("Nothing is changed")
        };
        let button = Button::raised(text).height(size::PRIMARY);
        let button = ui.add_enabled(obstacle.is_none(), button);
        let is_pressed = button.on_disabled_hover_text(obstacle.unwrap_or_default()).clicked();
        if is_pressed || is_entered && obstacle.is_none() {
            *chosen = Some(true);
        }
        if leave(ui, other) {
            *chosen = Some(false);
        }
    }
}

/// See [`Shell::connection_form`].
type Filled = (Box<ConnectionForm>, Option<bool>, bool);

/// What the code is called on the printer.
fn code_name(form: &ConnectionForm) -> &'static str {
    if form.config.kind == HostKind::Flashforge { "Check code" } else { "Access code" }
}

/// Puts the cursor in a field, so that what is typed next takes the place of what is there.
fn select_all(ui: &Ui, id: Id, count: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(count))));
    state.store(ui.ctx(), id);
    ui.memory_mut(|m| m.request_focus(id));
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

/// The code from the screen of the printer. If it was refused, that is said right here.
fn code_field(ui: &mut Ui, name: &str, text: &mut String, hint: &str, is_wrong: bool) -> bool {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        caption(ui, name);
        let field = if is_wrong { wrong_field } else { text_field };
        let response = field(ui, field_id(name), name, text, hint, ui.available_width());
        if is_wrong {
            ui.add_space(space::HAIR);
            let text = "That code is not right. It changes when LAN mode is switched.";
            label_color(ui, text, Type::Small, colors(ui).danger);
        }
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
        is_entered |= plain_field(ui, "Serial number", &mut form.config.serial, "Detected automatically");
    }
    is_entered
}

/// The fields that a kind of connection needs. Returns whether Enter was pressed in one of them.
fn fields(ui: &mut Ui, form: &mut ConnectionForm, is_elsewhere: bool, is_wrong: bool) -> bool {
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
        let hint = if form.is_new { "8 characters" } else { kept };
        is_entered |= code_field(ui, code_name(form), &mut form.access_code, hint, is_wrong);
        let directions = form.directions();
        if !directions.is_empty() {
            // Who enters an address by hand knows where to look.
            directions_section(ui, form.is_new && (form.is_found || form.is_shut()), &directions);
        }
    }
    if wanted.user_password {
        is_entered |= plain_field(ui, "User", &mut form.config.user, "");
    }
    if wanted.user_password || wanted.password {
        let hint = if form.is_new { WHERE_ASKED } else { kept };
        is_entered |= hidden_field(ui, "Password", &mut form.password, hint);
    }
    if wanted.api_key {
        let is_obico = form.config.kind == HostKind::Obico;
        let name = if is_obico { "Access token, or the address the login ends on" } else { "API key" };
        let hint = if form.is_new && !is_obico { WHERE_ASKED } else { kept };
        is_entered |= hidden_field(ui, name, &mut form.api_key, hint);
        if is_obico
            && let Ok(url) = login::obico_url(&form.config)
            && ui.add(Button::new("Open the login page").icon(Icon::ExternalLink)).clicked()
        {
            open_page(&url);
        }
    }
    is_entered |= plain_field(ui, "Name", &mut form.config.name, "Optional");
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
        screen(ui);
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

/// The screen of the printer as far as it matters: the switch for the mode, and the code below it.
fn screen(ui: &mut Ui) {
    const SCREEN: egui::Vec2 = vec2(232.0, 84.0);
    let c = colors(ui);
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), SCREEN.y), Sense::hover());
    response.widget_info(|| {
        WidgetInfo::labeled(
            Role::Image,
            true,
            "On the screen, the access code is below the switch for LAN Only Mode",
        )
    });
    let screen = Rect::from_center_size(area.center(), SCREEN);
    ui.painter().rect(screen, radius::CARD, c.sunken, Stroke::new(1.0, c.line), StrokeKind::Inside);
    let row = |top: f32| {
        Rect::from_min_size(screen.min + vec2(space::M, top), vec2(SCREEN.x - 2.0 * space::M, 30.0))
    };
    let (mode, code) = (row(8.0), row(44.0));
    ui.painter().rect_filled(mode, radius::CONTROL, c.raised);
    ui.painter().rect(code, radius::CONTROL, c.accent_soft, Stroke::new(1.5, c.accent), StrokeKind::Inside);
    let write = |at: egui::Pos2, align, text: &str, style: Type| {
        ui.painter().text(at, align, text, style.font(), c.ink);
    };
    let (left, right) = (egui::Align2::LEFT_CENTER, egui::Align2::RIGHT_CENTER);
    let inset = vec2(space::M, 0.0);
    write(mode.left_center() + inset, left, "LAN Only Mode", Type::Small);
    write(code.left_center() + inset, left, "Access Code", Type::Small);
    write(code.right_center() - inset, right, "1234abcd", Type::ValueStrong);
    let knob = Rect::from_min_size(mode.right_center() - vec2(space::M + 26.0, 7.0), vec2(26.0, 14.0));
    ui.painter().rect_filled(knob, 7.0, c.success);
    ui.painter().circle_filled(knob.right_center() - vec2(7.0, 0.0), 5.0, c.raised);
}

/// Whose certificate it is.
fn show_holder(ui: &mut Ui, question: &CertificateQuestion) {
    let c = colors(ui);
    if question.is_risky() {
        let (icon, ink, _) = tone_look(c, question.tone);
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(size::ICON, 20.0), Sense::hover());
            icon.paint(ui.painter(), rect.center(), size::ICON, ink);
            ui.vertical(|ui| label(ui, question.title, Type::Strong));
        });
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = space::HAIR;
        caption(ui, question.holder_label);
        label(ui, &question.holder, Type::Title).on_hover_text(&question.details);
    });
    label_color(ui, question.advice, Type::Body, c.ink_2);
}

/// Asks whether it is the right printer. Returns the answer.
fn ask_for_trust(ui: &mut Ui, question: &CertificateQuestion) -> Option<bool> {
    let mut answer = None;
    if let Some(text) = question.accept {
        let kind = if question.is_change { ButtonKind::Danger } else { ButtonKind::Raised };
        if ui.add(Button::new(text).kind(kind).height(size::PRIMARY)).clicked() {
            answer = Some(true);
        }
    }
    if ui.add(Button::new("No, go back").height(size::PRIMARY)).clicked() {
        answer = Some(false);
    }
    answer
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
