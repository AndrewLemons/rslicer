//! Choosing a printer to have: its maker, its model, then what is in it. The first run is the same.

use egui::{
    Align, Id, Key, Layout, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use rslicer_ui::theme::{Type, colors, focus_ring_with, radius, row_height, size, space};
use rslicer_ui::{
    Button, Icon, ScrollArea, Segment, Segments, TreeRow, empty_state, icon_button, label_color,
    search_field, section_header, text_field, truncated,
};

use super::pages::import_menu;
use super::{BAR, above_footer, page_scroll, reaching_out, wish};
use crate::state::adding::{Maker, Step, makers};
use crate::state::models::Model;
use crate::state::nozzles::flow_label;
use crate::view::Shell;
use crate::view::inspector::nozzle_choice;

const GAP: f32 = space::M;
/// Of the tile of a maker.
const MAKER: egui::Vec2 = vec2(190.0, 72.0);
/// Of the card of a printer.
const CARD: egui::Vec2 = vec2(150.0, 128.0);
/// Of a name in the list of all makers.
const NAME: f32 = 190.0;
/// Of the way that needs no choice at all.
const EASY: f32 = 64.0;
/// Of the fields for what is in the printer.
const FIELDS: f32 = 320.0;

fn search_id() -> Id {
    Id::unique("printer-search")
}

/// The button that goes on with what is filled in.
fn done_id() -> Id {
    Id::unique("use-printer")
}

impl Shell {
    pub(super) fn adding_sheet(&mut self, ui: &mut Ui) {
        let step = self.workspace.adding.step();
        self.step_line(ui, step);
        ui.add_space(space::S);
        if step == Step::Details {
            return self.printer_details(ui);
        }
        if step == Step::Maker {
            self.easy_way(ui);
            ui.add_space(space::M);
        }
        self.printer_search(ui);
        ui.add_space(space::S);
        if step == Step::Maker && self.workspace.adding.query.trim().is_empty() {
            self.all_makers(ui);
        } else {
            self.model_cards(ui);
        }
    }

    /// The way back, how far it is, and the other ways to say which printer it is.
    fn step_line(&mut self, ui: &mut Ui, now: Step) {
        let line = vec2(ui.available_width(), row_height(ui));
        ui.allocate_ui_with_layout(line, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_height(line.y);
            ui.spacing_mut().item_spacing.x = space::S;
            let is_searching = !self.workspace.adding.query.trim().is_empty();
            if now != Step::Maker && icon_button(ui, Icon::ArrowLeft, "Back").clicked() {
                self.workspace.back_from_step();
                // After a search, the results come back with it.
                let next = if is_searching || self.workspace.adding.step() == Step::Maker {
                    search_id()
                } else {
                    Id::unique("first card")
                };
                ui.memory_mut(|m| m.request_focus(next));
            }
            step_names(ui, now);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let import = ui.add(Button::quiet("Import").trailing(Icon::ChevronDown));
                rslicer_ui::menu(&import).show(|ui| import_menu(ui, &mut self.system));
            });
        });
    }

    /// The printer itself knows its maker and its model. Nothing looks for it before somebody asks for that.
    fn easy_way(&mut self, ui: &mut Ui) {
        let c = colors(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), EASY), Sense::hover());
        ui.painter().rect_filled(rect, radius::CARD, c.sunken);
        let row = rect.shrink2(vec2(space::L, 0.0));
        let layout = Layout::right_to_left(Align::Center);
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
        ui.spacing_mut().item_spacing.x = space::L;
        let find = Button::primary("Find my printer on the network").icon(Icon::Wifi).height(size::PRIMARY);
        if ui.add(find).clicked() {
            self.workspace.find_on_network();
        }
        let words = ui.available_rect_before_wrap();
        let height = Type::Strong.line_height() + Type::Small.line_height();
        let words = Rect::from_center_size(words.center(), vec2(words.width(), height));
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(words).layout(Layout::top_down(Align::Min)));
        ui.spacing_mut().item_spacing.y = 0.0;
        truncated(ui, "Is it switched on?", Type::Strong, c.ink);
        truncated(ui, "Then it can say itself which one it is.", Type::Small, c.ink_2);
    }

    fn printer_search(&mut self, ui: &mut Ui) {
        let count = self.workspace.shelf.models().iter().count();
        let hint = format!("Search {count} printers");
        let width = ui.available_width();
        let query = &mut self.workspace.adding.query;
        let field = search_field(ui, search_id(), "Find a printer", query, &hint, width);
        // Asked for before the focus comes back.
        let is_entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        if is_entered && !self.workspace.adding.query.trim().is_empty() {
            let models = self.workspace.shelf.models().clone();
            let first = self.workspace.adding.listed(&models).first().map(|model| (*model).clone());
            if let Some(first) = first {
                self.choose_model(ui, &first);
            }
        }
    }

    fn choose_model(&mut self, ui: &Ui, model: &Model) {
        self.workspace.adding.choose(model);
        ui.memory_mut(|m| m.request_focus(done_id()));
    }

    fn all_makers(&mut self, ui: &mut Ui) {
        let models = self.workspace.shelf.models().clone();
        let (common, all) = makers(&models);
        let mut chosen = None;
        page_scroll(ui, "makers", |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            section_header(ui, "Most common", None, |_| {});
            for (rect, maker) in grid(ui, &common, MAKER) {
                if self.maker_tile(ui, maker, rect) {
                    chosen = Some(maker.name.clone());
                }
            }
            ui.add_space(space::M);
            ui.spacing_mut().item_spacing.y = 0.0;
            section_header(ui, "All makers", Some(&all.len().to_string()), |_| {});
            // Down, then to the right, as in a dictionary.
            let columns = columns(ui.available_width(), NAME);
            reaching_out(ui, |ui| {
                ui.columns(columns, |columns| {
                    let rows = all.len().div_ceil(columns.len());
                    for (ui, makers) in columns.iter_mut().zip(all.chunks(rows.max(1))) {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for maker in makers {
                            let count = maker.count.to_string();
                            let row = TreeRow::new(Id::unique(("maker", &maker.name)), maker.label()).flat();
                            if row.detail(&count).show(ui).row.clicked() {
                                chosen = Some(maker.name.clone());
                            }
                        }
                    }
                })
            });
        });
        if let Some(maker) = chosen {
            self.workspace.adding.maker = Some(maker);
            ui.memory_mut(|m| m.request_focus(Id::unique("first card")));
        }
    }

    /// Returns whether it was chosen.
    fn maker_tile(&mut self, ui: &mut Ui, maker: &Maker, rect: Rect) -> bool {
        let response = card(ui, Id::unique(("common maker", &maker.name)), rect, maker.label());
        let side = rect.height() - 2.0 * space::S;
        let place = Rect::from_min_size(rect.min + vec2(space::M, space::S), vec2(side, side));
        self.portrait(ui, maker.picture.as_ref(), place);
        let lines = Rect::from_min_max(
            pos2(place.right() + space::M, rect.center().y - 18.0),
            pos2(rect.right() - space::S, rect.center().y + 18.0),
        );
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(lines));
        ui.spacing_mut().item_spacing.y = 0.0;
        let c = colors(ui);
        truncated(ui, maker.label(), Type::Strong, c.ink);
        let printers = if maker.count == 1 { "printer" } else { "printers" };
        label_color(ui, &format!("{} {printers}", maker.count), Type::Small, c.ink_2);
        response.clicked()
    }

    /// The printers of the maker, or those that match what was typed.
    fn model_cards(&mut self, ui: &mut Ui) {
        let models = self.workspace.shelf.models().clone();
        let adding = &self.workspace.adding;
        let is_search = !adding.query.trim().is_empty();
        let listed = adding.listed(&models);
        let count = listed.len().to_string();
        let title = match (&adding.maker, is_search) {
            (Some(maker), false) if !maker.is_empty() => maker.clone(),
            (Some(_), false) => "Others".into(),
            _ => "Found".into(),
        };
        if listed.is_empty() {
            ui.add_space(space::XXXL);
            let text =
                "Try fewer letters, or only the maker. For a printer that is not here, look for “generic”.";
            empty_state(ui, Icon::Search, "No printer found", text, |ui| {
                if ui.add(Button::new("Clear search")).clicked() {
                    self.workspace.adding.query.clear();
                    ui.memory_mut(|m| m.request_focus(search_id()));
                }
            });
            return;
        }
        section_header(ui, &title, Some(&count), |_| {});
        let mut chosen = None;
        let salt = ("models", self.workspace.adding.query.clone(), title);
        let scroll = ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]);
        let per_row = columns(ui.available_width(), CARD.x);
        // The bar is in the margin.
        let place = ui.available_rect_before_wrap();
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(place.with_max_x(place.right() + BAR)));
        ui.spacing_mut().item_spacing.y = GAP;
        // While somebody types, the sheet stays as it is.
        if !is_search {
            let rows = listed.len().div_ceil(per_row) as f32;
            wish(ui, rows * (CARD.y + GAP) - GAP, place.height());
        }
        scroll.show_rows(ui, CARD.y, listed.len().div_ceil(per_row), |ui, rows| {
            ui.set_max_width(ui.available_width() - BAR);
            let first = rows.start * per_row;
            let shown = &listed[first..(rows.end * per_row).min(listed.len())];
            for (index, (rect, model)) in grid(ui, shown, CARD).into_iter().enumerate() {
                let id = match first + index {
                    // A step begins here.
                    0 => Id::unique("first card"),
                    _ => Id::unique(("model", &model.key)),
                };
                if self.model_card(ui, id, model, rect, is_search) {
                    chosen = Some((*model).clone());
                }
            }
        });
        if let Some(model) = chosen {
            self.choose_model(ui, &model);
        }
    }

    fn model_card(&mut self, ui: &mut Ui, id: Id, model: &Model, rect: Rect, has_maker: bool) -> bool {
        let c = colors(ui);
        let response = card(ui, id, rect, &model.full_name());
        let text = if has_maker { 40.0 } else { 26.0 };
        let picture = rect.shrink(space::M).with_max_y(rect.bottom() - text - space::XS);
        self.portrait(ui, Some(&model.key), picture);
        let lines = Rect::from_min_max(
            pos2(rect.left() + space::S, rect.bottom() - text),
            rect.max - vec2(space::S, space::XS),
        );
        let layout = Layout::top_down(Align::Center);
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(lines).layout(layout));
        ui.spacing_mut().item_spacing.y = 0.0;
        truncated(ui, &model.name, Type::Strong, c.ink);
        if has_maker {
            truncated(ui, &model.maker, Type::Small, c.ink_2);
        }
        response.clicked()
    }

    /// What is in the printer, and what the user calls it.
    fn printer_details(&mut self, ui: &mut Ui) {
        let models = self.workspace.shelf.models().clone();
        let Some(new) = &self.workspace.adding.new else { return };
        let Some(model) = models.get(&new.model) else {
            // Its library is gone.
            self.workspace.adding.new = None;
            return;
        };
        let is_taken = self.workspace.is_name_taken();
        let (mut page, mut foot) = above_footer(ui);
        let is_entered = page_scroll(&mut page, "printer details", |ui| {
            ui.add_space(space::L);
            let room = ui.available_rect_before_wrap();
            let side = (room.width() - FIELDS - space::XXXL).clamp(120.0, 260.0);
            let whole = side + space::XXXL + FIELDS;
            let left = room.left() + ((room.width() - whole) / 2.0).max(0.0);
            let picture = Rect::from_min_size(pos2(left, room.top()), vec2(side, side));
            ui.painter().rect_filled(picture, radius::SHEET, colors(ui).sunken);
            self.portrait(ui, Some(&model.key), picture.shrink(space::XL));
            ui.allocate_rect(picture, Sense::hover());
            let fields = Rect::from_min_max(pos2(picture.right() + space::XXXL, room.top()), room.max);
            let layout = Layout::top_down(Align::Min);
            let shown = ui.scope_builder(UiBuilder::new().max_rect(fields).layout(layout), |ui| {
                ui.set_max_width(FIELDS);
                ui.spacing_mut().item_spacing.y = space::S;
                self.printer_fields(ui, model, is_taken)
            });
            shown.inner
        });
        let button = Button::primary("Use this printer").height(size::PRIMARY);
        let done = foot.push_id(done_id(), |ui| ui.add_enabled(!is_taken, button)).inner;
        // Whoever asked for the focus did so before the button was there.
        if ui.memory(|m| m.has_focus(done_id()) || m.focused().is_none()) {
            done.request_focus();
        }
        if !is_taken && (done.clicked() || is_entered) {
            self.workspace.finish_adding();
        }
    }

    /// Returns whether Enter was pressed in the field for the name.
    fn printer_fields(&mut self, ui: &mut Ui, model: &Model, is_taken: bool) -> bool {
        let c = colors(ui);
        let Some(new) = &mut self.workspace.adding.new else { return false };
        wrapped(ui, &model.full_name(), Type::Title);
        ui.add_space(space::M);
        if !model.nozzles().is_empty() {
            let which = if model.tools() > 1 { "Installed nozzles" } else { "Installed nozzle" };
            label_color(ui, which, Type::Heading, c.ink_2);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                for nozzle in model.nozzles() {
                    if nozzle_choice(ui, *nozzle, *nozzle == new.nozzle).clicked() {
                        new.nozzle = *nozzle;
                    }
                }
            });
            label_color(ui, "The size is marked on its side.", Type::Small, c.ink_3);
            ui.add_space(space::M);
        }
        let flows = &model.section.nozzle_flows;
        if flows.len() > 1 {
            label_color(ui, "Nozzle flow", Type::Heading, c.ink_2);
            let names: Vec<_> = flows.iter().map(|flow| flow_label(flow)).collect();
            let items: Vec<_> = names.iter().map(|name| Segment::new(name)).collect();
            let now = flows.iter().position(|flow| new.flow.as_ref() == Some(flow));
            let segments = Segments::new(Id::unique("new-flow"), "Nozzle flow", &items);
            if let Some(flow) = segments.width(FIELDS).show(ui, now) {
                new.flow = Some(flows[flow].clone());
            }
            ui.add_space(space::M);
        }
        label_color(ui, "Name", Type::Heading, c.ink_2);
        let hint = &model.name;
        let field =
            text_field(ui, Id::unique("printer-name"), "Name of the printer", &mut new.name, hint, FIELDS);
        let is_entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if is_taken {
            label_color(ui, "You already have a printer with this name.", Type::Small, c.danger);
        }
        is_entered
    }
}

fn step_names(ui: &mut Ui, now: Step) {
    let c = colors(ui);
    for (index, step) in Step::ALL.into_iter().enumerate() {
        if index > 0 {
            let (rect, _) = ui.allocate_exact_size(vec2(size::ICON_SMALL, size::ICON_SMALL), Sense::hover());
            Icon::ChevronRight.paint(ui.painter(), rect.center(), 12.0, c.ink_3);
        }
        let (style, ink) = if step == now { (Type::Strong, c.ink) } else { (Type::Body, c.ink_3) };
        let shown = label_color(ui, step.label(), style, ink);
        if step == now {
            let text = format!("Step {} of {}: {}", index + 1, Step::ALL.len(), step.label());
            ui.ctx().accesskit_node_builder(shown.id, |node| node.set_label(text));
        }
    }
}

/// How many things of a width fit beside each other.
fn columns(room: f32, width: f32) -> usize {
    (((room + GAP) / (width + GAP)) as usize).max(1)
}

/// Places for things that are at least of a size, as wide as fills the rows.
fn grid<'a, T>(ui: &mut Ui, items: &'a [T], least: egui::Vec2) -> Vec<(Rect, &'a T)> {
    let room = ui.available_width();
    let columns = columns(room, least.x);
    let width = (room + GAP) / columns as f32 - GAP;
    let mut places = Vec::with_capacity(items.len());
    ui.spacing_mut().item_spacing.y = GAP;
    for row in items.chunks(columns) {
        let (line, _) = ui.allocate_exact_size(vec2(room, least.y), Sense::hover());
        for (index, item) in row.iter().enumerate() {
            let left = line.left() + index as f32 * (width + GAP);
            places.push((Rect::from_min_size(pos2(left, line.top()), vec2(width, least.y)), item));
        }
    }
    places
}

/// The ground of something to choose, which speaks for all that is drawn on it.
fn card(ui: &Ui, id: Id, rect: Rect, name: &str) -> Response {
    let c = colors(ui);
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let (fill, line) = if response.hovered() { (c.hover, c.outline) } else { (c.raised, c.line) };
    ui.painter().rect(rect, radius::CARD, fill, Stroke::new(1.0, line), StrokeKind::Inside);
    focus_ring_with(ui, &response, rect, radius::CARD);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

/// All of a text, on as many lines as it takes.
pub(super) fn wrapped(ui: &mut Ui, text: &str, style: Type) -> Response {
    let ink = style.ink(colors(ui));
    ui.add(egui::Label::new(RichText::new(text).font(style.font()).color(ink)).wrap())
}
