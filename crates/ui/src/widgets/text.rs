use std::borrow::Cow;

use egui::{
    Align2, Color32, FontSelection, Label, Margin, Response, RichText, Role, Sense, Stroke, TextEdit, Ui,
    WidgetInfo, vec2,
};

use crate::theme::{COMPACT_HEIGHT, CONTROL_HEIGHT, RADIUS, Type, colors, focus_visible};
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
    let c = colors(ui);
    let color = if matches!(style, Type::Small | Type::ValueSmall) { c.ink_3 } else { c.ink };
    label_color(ui, text, style, color)
}

pub fn label_color(ui: &mut Ui, text: &str, style: Type, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(cut(text, PASSAGE)).font(style.font()).color(color)))
}

/// One line that ends in an ellipsis when it does not fit; egui shows the full text on hover.
pub fn truncated(ui: &mut Ui, text: &str, style: Type, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(line(text)).font(style.font()).color(color)).truncate())
}

/// A keyboard shortcut drawn as key caps. `shortcut` uses `cmd+shift+S` notation.
pub fn keys(ui: &mut Ui, shortcut: &str) {
    let c = colors(ui);
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // `+` itself can be a key, so an empty part stands for it.
        for part in
            shortcut.split_inclusive('+').map(|p| if p.len() > 1 { p.trim_end_matches('+') } else { p })
        {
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
            let galley = ui.painter().layout_no_wrap(text.into(), Type::Small.font(), c.ink_2);
            let width = if icon.is_some() { 18.0 } else { (galley.size().x + 8.0).max(18.0) };
            let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
            ui.painter().rect_filled(rect, 3.0, c.sunken);
            match icon {
                Some(icon) => icon.paint(ui.painter(), rect.center(), 12.0, c.ink_2),
                None => {
                    ui.painter().galley(
                        Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size()).min,
                        galley,
                        c.ink_2,
                    );
                }
            }
        }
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
    field(ui, id, name, text, hint, width, CONTROL_HEIGHT, 8, false)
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
    let c = colors(ui);
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(
        TextEdit::multiline(text)
            .id(id)
            .hint_text(RichText::new(hint).color(c.ink_3))
            .font(FontSelection::from(Type::Body.font()))
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(8, 6)))
            .desired_width(width)
            .desired_rows(rows),
    );
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, hint)
    });
    outline(ui, &response, background);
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
        let button = CONTROL_HEIGHT + 4.0;
        let response = field(ui, id, name, text, hint, width - button, CONTROL_HEIGHT, 8, !is_shown);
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
    height: f32,
    left: i8,
    is_hidden: bool,
) -> Response {
    let c = colors(ui);
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(
        TextEdit::singleline(text)
            .id(id)
            .password(is_hidden)
            .hint_text(RichText::new(hint).color(c.ink_3))
            .font(FontSelection::from(Type::Body.font()))
            .frame(egui::Frame::new().inner_margin(Margin { left, right: 8, top: 0, bottom: 0 }))
            .align(Align2::LEFT_CENTER)
            .desired_width(width - left as f32 - 8.0)
            .min_size(vec2(width, height)),
    );
    response.widget_info(|| WidgetInfo {
        label: Some(name.into()),
        ..WidgetInfo::text_edit(true, "", &*text, hint)
    });
    outline(ui, &response, background);
    response
}

fn outline(ui: &Ui, response: &Response, background: egui::layers::ShapeIdx) {
    let c = colors(ui);
    let stroke = match (response.has_focus(), response.hovered()) {
        (true, _) => Stroke::new(if focus_visible(ui.ctx()) { 2.0 } else { 1.5 }, c.accent),
        (_, true) => Stroke::new(1.0, c.ink_3),
        _ => Stroke::new(1.0, c.outline),
    };
    let shape =
        egui::epaint::RectShape::new(response.rect, RADIUS, c.raised, stroke, egui::StrokeKind::Inside);
    ui.painter().set(background, shape);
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
    let mut response = field(ui, id, name, text, hint, width, CONTROL_HEIGHT, 28, false);
    let c = colors(ui);
    Icon::Search.paint(ui.painter(), response.rect.left_center() + vec2(15.0, 0.0), 15.0, c.ink_3);
    if !text.is_empty() {
        let center = response.rect.right_center() - vec2(COMPACT_HEIGHT / 2.0 + 2.0, 0.0);
        let rect = egui::Rect::from_center_size(center, vec2(COMPACT_HEIGHT, COMPACT_HEIGHT));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt((id, "clear")));
        if icon_button(&mut child, Icon::X, "Clear search").clicked() {
            text.clear();
            response.mark_changed();
        }
    }
    ui.ctx().accesskit_node_builder(id, |node| node.set_role(Role::SearchInput));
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
