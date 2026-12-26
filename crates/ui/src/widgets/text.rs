use std::borrow::Cow;

use egui::{
    Align2, Color32, FontSelection, Label, Margin, Response, RichText, Role, Sense, TextEdit, Ui, WidgetInfo,
    vec2,
};

use super::paint::{self, Look};
use crate::theme::{Type, colors, radius, row_height, size, space};
use crate::{Icon, icon_button};

/// More than fits in any line. Laying out a text takes some hundred times the memory of the text.
const LINE: usize = 400;
/// More than anyone reads in a label.
const PASSAGE: usize = 10_000;

/// The beginning of a text, if it is too long to be laid out.
fn cut(text: &str, most: usize) -> Cow<'_, str> {
    match text.char_indices().nth(most) {
        // Most are short, which is known without counting.
        Some((end, _)) if text.len() > most => Cow::Owned(format!("{}…", &text[..end])),
        _ => Cow::Borrowed(text),
    }
}

/// As much of a text as can matter for one line. For everything that is drawn without the widgets here.
pub fn line(text: &str) -> Cow<'_, str> {
    cut(text, LINE)
}

pub fn label(ui: &mut Ui, text: &str, style: Type) -> Response {
    label_color(ui, text, style, style.ink(colors(ui)))
}

fn rich(text: impl Into<String>, style: Type, color: Color32) -> RichText {
    RichText::new(text).font(style.font()).line_height(Some(style.line_height())).color(color)
}

pub fn label_color(ui: &mut Ui, text: &str, style: Type, color: Color32) -> Response {
    ui.add(Label::new(rich(cut(text, PASSAGE), style, color)))
}

/// One line that ends in an ellipsis when it does not fit; egui shows the full text on hover.
pub fn truncated(ui: &mut Ui, text: &str, style: Type, color: Color32) -> Response {
    ui.add(Label::new(rich(line(text), style, color)).truncate())
}

/// How wide a line is where nothing is left out.
pub fn text_width(ui: &Ui, text: &str, style: Type) -> f32 {
    paint::text(ui, text, style).size().x
}

/// Paints a name in the height of `rect` from its left on, without its middle where that does not fit. Returns where it ends.
pub fn paint_name(ui: &Ui, rect: egui::Rect, name: &str, style: Type, ink: Color32) -> f32 {
    let name = paint::elided_middle(ui, name, style, rect.width());
    paint::put(ui.painter(), name, rect.left_center(), ink)
}

/// The parts of a shortcut in `cmd+shift+S` notation. `+` itself can be a key, so an empty part stands for it.
fn key_parts(shortcut: &str) -> impl Iterator<Item = &str> {
    shortcut.split_inclusive('+').map(|p| if p.len() > 1 { p.trim_end_matches('+') } else { p })
}

/// Apple writes ⌃⌥⇧⌘, and then the key.
fn apple_order(part: &str) -> usize {
    ["ctrl", "alt", "shift", "cmd"].iter().position(|key| part.eq_ignore_ascii_case(key)).unwrap_or(4)
}

/// A shortcut as plain text, the way menus write it: `⇧⌘S`, or `Ctrl+Shift+S` elsewhere than on a Mac.
pub fn shortcut_text(ctx: &egui::Context, shortcut: &str) -> String {
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    let mut parts: Vec<&str> = key_parts(shortcut).collect();
    if mac {
        parts.sort_by_key(|part| apple_order(part));
    }
    let names = parts.into_iter().map(|part| match (part.to_ascii_lowercase().as_str(), mac) {
        ("cmd", true) => "⌘".into(),
        ("alt", true) => "⌥".into(),
        ("shift", true) => "⇧".into(),
        ("delete", true) => "⌫".into(),
        ("cmd", false) => "Ctrl".into(),
        ("alt", false) => "Alt".into(),
        ("shift", false) => "Shift".into(),
        ("delete", false) => "Del".into(),
        ("up", _) => "↑".into(),
        ("down", _) => "↓".into(),
        ("left", _) => "←".into(),
        ("right", _) => "→".into(),
        ("enter", _) => "↵".into(),
        _ => part.to_uppercase(),
    });
    let names: Vec<String> = names.collect();
    names.join(if mac { "" } else { "+" })
}

/// A keyboard shortcut drawn as key caps. `shortcut` uses `cmd+shift+S` notation.
pub fn keys(ui: &mut Ui, shortcut: &str) {
    const CAP: f32 = 18.0;
    let c = colors(ui);
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let mut parts: Vec<&str> = key_parts(shortcut).collect();
    if mac {
        parts.sort_by_key(|part| apple_order(part));
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::HAIR;
        // At the right end of a row the caps are laid out from the last one back, but still read forward.
        let is_backward = ui.layout().prefer_right_to_left();
        for index in 0..parts.len() {
            let part = parts[if is_backward { parts.len() - 1 - index } else { index }];
            let icon = match part.to_ascii_lowercase().as_str() {
                "cmd" if mac => Some(Icon::Command),
                "alt" if mac => Some(Icon::Option),
                "shift" => Some(Icon::ArrowBigUp),
                "up" => Some(Icon::ArrowUp),
                "down" => Some(Icon::ArrowDown),
                "left" => Some(Icon::ArrowLeft),
                "right" => Some(Icon::ArrowRight),
                "enter" => Some(Icon::CornerDownLeft),
                "delete" => Some(Icon::Delete),
                _ => None,
            };
            let text = match part {
                "cmd" => "Ctrl",
                "alt" => "Alt",
                other => other,
            };
            let galley = paint::text(ui, text, Type::Caption);
            let width = if icon.is_some() { CAP } else { (galley.size().x + 10.0).max(CAP) };
            let (rect, _) = ui.allocate_exact_size(vec2(width, CAP), Sense::hover());
            ui.painter().rect_filled(rect, radius::MARK, c.press);
            match icon {
                Some(icon) => icon.paint(ui.painter(), rect.center(), 12.0, c.ink_2),
                None => paint::put_center(ui.painter(), galley, rect.center(), c.ink_2),
            }
        }
    });
}

/// Keys and what they do now, such as "Esc Cancel".
pub fn key_hint(ui: &mut Ui, shortcut: &str, meaning: &str) {
    let c = colors(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        keys(ui, shortcut);
        label_color(ui, meaning, Type::Small, c.ink_2);
    });
}

/// A single-line text field in the house style. `name` is its accessible name.
pub fn text_field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    field(ui, id, name, text, hint, width, 8, false, false)
}

/// The same around a value that was refused, which only its edge says: the cursor shows where the focus is.
pub fn wrong_field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    field(ui, id, name, text, hint, width, 8, false, true)
}

/// A single-line text field for rows of settings: no well at rest, and the text ends where other values do.
pub fn value_field(ui: &mut Ui, id: egui::Id, name: &str, text: &mut String, width: f32) -> Response {
    let c = colors(ui);
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(
        TextEdit::singleline(text)
            .id(id)
            .hint_text(RichText::new("Empty").color(c.ink_3))
            .font(FontSelection::from(Type::Strong.font()))
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(8, 0)))
            .align(Align2::RIGHT_CENTER)
            .desired_width(width - 16.0)
            .min_size(vec2(width, size::TARGET)),
    );
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, "")
    });
    ui.painter().set(background, paint::field(ui, response.rect, Look::Quiet, &response, false));
    response
}

/// A text field for several lines, `rows` high at first.
pub fn text_area(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    rows: usize,
) -> Response {
    lines(ui, id, name, text, hint, width, rows, Type::Body)
}

/// The same for G-code, in the mono face.
pub fn code_area(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    width: f32,
    rows: usize,
) -> Response {
    lines(ui, id, name, text, "", width, rows, Type::Code)
}

fn lines(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    rows: usize,
    style: Type,
) -> Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(
        TextEdit::multiline(text)
            .id(id)
            .hint_text(paint::hint(ui, id, hint, style))
            .font(FontSelection::from(style.font()))
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(8, 6)))
            .desired_width(width)
            .desired_rows(rows),
    );
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, hint)
    });
    outline(ui, &response, background, false);
    response
}

/// A field for a password or key, with a button to see what was typed.
pub fn secret_field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let mut is_shown = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let button = size::TARGET + 4.0;
        let response = field(ui, id, name, text, hint, width - button, 8, !is_shown, false);
        let (icon, about) = if is_shown { (Icon::EyeOff, "Hide") } else { (Icon::Eye, "Show") };
        if icon_button(ui, icon, &format!("{about} {}", name.to_lowercase())).clicked() {
            is_shown = !is_shown;
            ui.data_mut(|d| d.insert_temp(id, is_shown));
        }
        response
    })
    .inner
}

fn field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    left: i8,
    is_hidden: bool,
    is_wrong: bool,
) -> Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(
        TextEdit::singleline(text)
            .id(id)
            .password(is_hidden)
            .hint_text(paint::hint(ui, id, hint, Type::Body))
            .font(FontSelection::from(Type::Body.font()))
            .frame(egui::Frame::new().inner_margin(Margin { left, right: 8, top: 0, bottom: 0 }))
            .align(Align2::LEFT_CENTER)
            .desired_width(width - left as f32 - 8.0)
            .min_size(vec2(width, row_height(ui))),
    );
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, hint)
    });
    if is_wrong {
        ui.ctx().accesskit_node_builder(id, |node| node.set_invalid(egui::accesskit::Invalid::True));
    }
    outline(ui, &response, background, is_wrong);
    response
}

/// A field in place of a name that is being changed: the text stands [`NAME_INSET`] points from the
/// left edge of `rect`, where the name stood.
pub fn name_field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    rect: egui::Rect,
    style: Type,
) -> Response {
    // Beside its place, which is what the name takes, it may cover what is around it.
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.set_clip_rect(ui.clip_rect().expand(NAME_INSET));
    let ui = &mut ui;
    let c = colors(ui);
    ui.painter().rect_filled(rect, radius::CONTROL, c.raised);
    let edit = TextEdit::singleline(text)
        .id(id)
        .font(FontSelection::from(style.font()))
        .frame(egui::Frame::new().inner_margin(Margin::symmetric(NAME_INSET as i8, 0)))
        .align(Align2::LEFT_CENTER)
        .desired_width(rect.width() - 2.0 * NAME_INSET)
        .min_size(rect.size());
    let response = ui.put(rect, edit);
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, "")
    });
    ui.painter().rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(2.0, c.accent),
        egui::StrokeKind::Inside,
    );
    response
}

/// How far the text of a [`name_field`] is from its edges.
pub const NAME_INSET: f32 = space::S;

fn outline(ui: &Ui, response: &Response, background: egui::layers::ShapeIdx, is_wrong: bool) {
    ui.painter().set(background, paint::field(ui, response.rect, Look::Well, response, is_wrong));
}

/// A text field with a magnifier and a clear button.
pub fn search_field(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let mut response = field(ui, id, name, text, hint, width, 30, false, false);
    let c = colors(ui);
    Icon::Search.paint(
        ui.painter(),
        response.rect.left_center() + vec2(16.0, 0.0),
        size::ICON_SMALL,
        c.ink_2,
    );
    if !text.is_empty() {
        let center = response.rect.right_center() - vec2(size::TARGET / 2.0 + 2.0, 0.0);
        let rect = egui::Rect::from_center_size(center, vec2(size::TARGET, size::TARGET));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt((id, "clear")));
        if icon_button(&mut child, Icon::X, "Clear search").clicked() {
            text.clear();
            response.mark_changed();
        }
    }
    ui.ctx().accesskit_node_builder(id, |node| node.set_role(Role::SearchInput));
    response
}

/// Looks like a search field and opens the search that `shortcut` opens too, which has the real one.
pub fn search_button(ui: &mut Ui, id: egui::Id, text: &str, shortcut: &str, width: f32) -> Response {
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(width, row_height(ui)));
    let response = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let fill = paint::fill(ui, &response, c.sunken, c.press, c.press);
    ui.painter().rect(rect, radius::CONTROL, fill, egui::Stroke::new(1.0, c.edge), egui::StrokeKind::Inside);
    Icon::Search.paint(ui.painter(), rect.left_center() + vec2(16.0, 0.0), size::ICON_SMALL, c.ink_2);
    let keys = paint::text(ui, &shortcut_text(ui.ctx(), shortcut), Type::Small);
    let end = paint::put_right(ui.painter(), keys, rect.right_center() - vec2(10.0, 0.0), c.ink_3);
    let text = paint::elided(ui, text, Type::Body, c.ink_2, end - rect.left() - 38.0);
    paint::put(ui.painter(), text, rect.left_center() + vec2(30.0, 0.0), c.ink_2);
    crate::theme::focus_ring(ui, &response, rect);
    response
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Context, RawInput};

    use super::*;
    use crate::{Button, TreeRow, theme};

    #[test]
    fn long_texts_are_cut_before_they_are_laid_out() {
        let name = "ä".repeat(1_000_000);
        let ctx = Context::default();
        theme::install(&ctx);
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            label(ui, &name, Type::Body);
            truncated(ui, &name, Type::Body, Color32::RED);
            ui.add(Button::new(&name));
            TreeRow::new(egui::Id::unique("row"), &name).detail(&name).show(ui);
            crate::badge(ui, &name, Color32::RED, Color32::BLACK);
        });
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.chars().count()),
            _ => None,
        });
        let longest = texts.max().unwrap();
        assert!((LINE..=PASSAGE + 1).contains(&longest), "{longest}");
        assert_eq!(line("short"), "short");
        assert_eq!(line(&"a".repeat(LINE)).len(), LINE);
        assert_eq!(line(&"a".repeat(LINE + 1)).chars().count(), LINE + 1);
    }
}
