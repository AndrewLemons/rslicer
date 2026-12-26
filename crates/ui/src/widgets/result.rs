//! What came out: figures, shares, and what would make it better.

use egui::text::LayoutJob;
use egui::{Color32, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::Button;
use super::paint::{self, elided};
use super::structure::{disclosure, right_strip};
use crate::Icon;
use crate::theme::{Type, colors, focus_ring, radius, row_height, size, space};

/// Numbers with their units, as one text: `[("2", "h"), ("14", "min")]`. Results use [`Type::Display`].
pub fn figures(ui: &mut Ui, parts: &[(&str, &str)], style: Type) -> Response {
    let c = colors(ui);
    let small = if style == Type::Display { Type::Body } else { Type::Caption };
    let line = |text: &str, style| (paint::text(ui, text, style), style);
    let runs: Vec<_> =
        parts.iter().flat_map(|(number, name)| [line(number, style), line(name, small)]).collect();
    // Units stand close to their number, and numbers apart from what comes before.
    let gap = |index: usize| if index % 2 == 1 { 3.0 } else { space::S };
    let width: f32 =
        runs.iter().enumerate().map(|(i, (run, _))| run.size().x + if i == 0 { 0.0 } else { gap(i) }).sum();
    let (rect, response) = ui.allocate_exact_size(vec2(width, style.line_height()), Sense::hover());
    let spoken: Vec<String> = parts.iter().map(|(number, name)| format!("{number} {name}")).collect();
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, spoken.join(" ").trim()));
    let mut x = rect.left();
    for (index, (run, own)) in runs.into_iter().enumerate() {
        let at = pos2(x + if index == 0 { 0.0 } else { gap(index) }, rect.center().y);
        let ink = if index % 2 == 0 { c.ink } else { c.ink_2 };
        x = paint::put(ui.painter(), run, at + vec2(0.0, paint::base_shift(style, own)), ink);
    }
    response
}

/// A result of second rank: a value over a line that explains it, right-aligned.
pub fn stat(ui: &mut Ui, value: &str, caption: &str) -> Response {
    let c = colors(ui);
    let value_line = paint::text(ui, value, Type::ValueStrong);
    let caption_line = paint::text(ui, caption, Type::Caption);
    let width = value_line.size().x.max(caption_line.size().x);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{value} {caption}")));
    paint::put_right(ui.painter(), value_line, pos2(rect.right(), rect.top() + 9.0), c.ink);
    paint::put_right(ui.painter(), caption_line, pos2(rect.right(), rect.bottom() - 7.0), c.ink_2);
    response
}

/// A part of a [`stacked_bar`].
#[derive(Clone, Copy)]
pub struct Share<'a> {
    pub color: Color32,
    pub amount: f32,
    pub name: &'a str,
}

/// One bar that shows how a whole is divided. What each part is, is said on hover and by the rows below.
pub fn stacked_bar(ui: &mut Ui, id: Id, name: &str, shares: &[Share]) {
    const HEIGHT: f32 = 10.0;
    const GAP: f32 = 2.0;
    let c = colors(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), HEIGHT));
    let response = ui.interact(rect, id, Sense::hover());
    let total: f32 = shares.iter().map(|share| share.amount.max(0.0)).sum();
    if total <= 0.0 {
        ui.painter().rect_filled(rect, radius::MARK, c.press);
        return;
    }
    let percent = |amount: f32| format!("{:.0}%", amount / total * 100.0);
    response.widget_info(|| {
        let parts: Vec<_> = shares.iter().map(|s| format!("{} {}", s.name, percent(s.amount))).collect();
        WidgetInfo::labeled(Role::Image, true, format!("{name}: {}", parts.join(", ")))
    });
    let mut left = rect.left();
    let last = shares.iter().rposition(|share| share.amount > 0.0);
    for (index, share) in shares.iter().enumerate().filter(|(_, share)| share.amount > 0.0) {
        let right = left + rect.width() * share.amount / total;
        let gap = if Some(index) == last { 0.0 } else { GAP };
        // Parts too small to see still leave a trace.
        let part = Rect::from_x_y_ranges(left..=(right - gap).max(left + 1.0), rect.y_range());
        let (first, last) = (left == rect.left(), Some(index) == last);
        let corner = egui::CornerRadius {
            nw: if first { 3 } else { 1 },
            sw: if first { 3 } else { 1 },
            ne: if last { 3 } else { 1 },
            se: if last { 3 } else { 1 },
        };
        ui.painter().rect_filled(part, corner, share.color);
        let part = ui.interact(part.expand2(vec2(0.0, 4.0)), id.with(index), Sense::hover());
        part.on_hover_text(format!("{} · {}", share.name, percent(share.amount)));
        left = right;
    }
}

/// What is at the left of a [`LegendRow`].
#[derive(Clone, Copy)]
enum LegendMark {
    Color(Color32),
    /// Its color says something else at the moment.
    Colorless,
    Branch(bool),
}

/// A row of a legend: color, name, time and share, with a thin bar for the share below. A click hides or shows what it
/// stands for.
#[must_use]
pub struct LegendRow<'a> {
    id: Id,
    mark: LegendMark,
    name: &'a str,
    time: &'a str,
    share: &'a str,
    bar: f32,
    is_hidden: bool,
    is_plain: bool,
}

impl<'a> LegendRow<'a> {
    fn marked(id: Id, mark: LegendMark, name: &'a str) -> Self {
        Self { id, mark, name, time: "", share: "", bar: 0.0, is_hidden: false, is_plain: false }
    }

    /// `None` while colors tell something else apart.
    pub fn new(id: Id, color: Option<Color32>, name: &'a str) -> Self {
        Self::marked(id, color.map_or(LegendMark::Colorless, LegendMark::Color), name)
    }

    /// For time in which there is nothing to see. It cannot be clicked.
    pub fn plain(id: Id, color: Color32, name: &'a str) -> Self {
        Self { is_plain: true, ..Self::marked(id, LegendMark::Color(color), name) }
    }

    /// Stands for more rows, which a click unfolds.
    pub fn branch(id: Id, name: &'a str, is_open: bool) -> Self {
        Self::marked(id, LegendMark::Branch(is_open), name)
    }

    pub fn time(mut self, time: &'a str) -> Self {
        self.time = time;
        self
    }

    /// As text, such as "14%".
    pub fn share(mut self, share: &'a str) -> Self {
        self.share = share;
        self
    }

    /// The same as a bar, from 0 to 1.
    pub fn bar(mut self, share: f32) -> Self {
        self.bar = share;
        self
    }

    pub fn hidden(mut self, hidden: bool) -> Self {
        self.is_hidden = hidden;
        self
    }

    /// Where the names of rows begin, from the left edge.
    pub const NAMES: f32 = space::S + size::ICON_SMALL + space::S;

    pub fn show(self, ui: &mut Ui) -> Response {
        const BAR: f32 = 2.0;
        let c = colors(ui);
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height(ui) - 4.0));
        let sense = if self.is_plain { Sense::hover() } else { Sense::click() };
        let response = ui.interact(rect, self.id, sense);
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.mark {
            _ if self.is_plain => WidgetInfo::labeled(Role::Label, enabled, self.name),
            LegendMark::Branch(_) => WidgetInfo::labeled(Role::Button, enabled, self.name),
            _ => WidgetInfo::selected(Role::CheckBox, enabled, !self.is_hidden, self.name),
        });
        let told = [self.time, self.share].join(" ");
        ui.ctx().accesskit_node_builder(self.id, |node| {
            node.set_description(told.trim());
            if let LegendMark::Branch(is_open) = self.mark {
                node.set_expanded(is_open);
            }
        });
        let fill = if self.is_plain {
            Color32::TRANSPARENT
        } else {
            paint::fill(ui, &response, Color32::TRANSPARENT, c.hover, c.press)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius::CONTROL, fill);
        let left = rect.left() + Self::NAMES;
        let right = rect.right() - space::S;
        // The bar takes its room from below the text.
        let y = rect.center().y - if self.bar > 0.0 { BAR } else { 0.0 };
        let mark = pos2(rect.left() + space::S + size::ICON_SMALL / 2.0, y);
        let color = match self.mark {
            LegendMark::Color(color) => color,
            _ => c.ink_3,
        };
        let is_seen = !self.is_plain && response.hovered();
        match self.mark {
            LegendMark::Branch(is_open) => disclosure(ui, self.id, mark.x, y, is_open),
            _ if self.is_hidden => Icon::EyeOff.paint(painter, mark, size::ICON_SMALL, c.ink_3),
            LegendMark::Color(_) if !is_seen => {
                let mark = Rect::from_center_size(mark, vec2(10.0, 10.0));
                painter.rect(mark, 3, color, Stroke::new(1.0, c.edge), StrokeKind::Inside);
            }
            _ => Icon::Eye.paint(painter, mark, size::ICON_SMALL, c.ink_2),
        }
        let ink = if self.is_hidden { c.ink_3 } else { c.ink };
        let quiet = if self.is_hidden { c.ink_3 } else { c.ink_2 };
        let share = paint::text(ui, self.share, Type::Value);
        let column = if self.share.is_empty() { 0.0 } else { SHARE.max(share.size().x + space::M) };
        paint::put_right(painter, share, pos2(right, y), quiet);
        let time = paint::text(ui, self.time, Type::Value);
        let end = paint::put_right(painter, time, pos2(right - column, y), ink) - space::M;
        let name = elided(ui, self.name, Type::Body, ink, end - left);
        paint::put(painter, name, pos2(left, y), ink);
        if self.bar > 0.0 {
            let width = ((right - left) * self.bar.min(1.0)).max(BAR);
            let bar = Rect::from_min_size(pos2(left, rect.bottom() - BAR), vec2(width, BAR));
            let color = if self.is_hidden { color.gamma_multiply(0.45) } else { color };
            painter.rect_filled(bar, 1, color);
        }
        focus_ring(ui, &response, rect.shrink(1.0));
        response
    }
}

/// The least width of the column of shares.
const SHARE: f32 = 40.0;

/// A bar of the colors that stand for values, with marks below it: how far along, from 0 to 1, and what is there. `spoken`
/// says it to those who do not see it.
pub fn color_scale(
    ui: &mut Ui,
    name: &str,
    spoken: &str,
    color: impl Fn(f32) -> Color32,
    ticks: &[(f32, String)],
) -> Response {
    const BAR: f32 = 10.0;
    const STEPS: u32 = 32;
    let c = colors(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), BAR + space::S + 14.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, name));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(spoken));
    let bar = rect.with_max_y(rect.top() + BAR);
    let mut mesh = egui::Mesh::default();
    for step in 0..=STEPS {
        let at = step as f32 / STEPS as f32;
        let x = bar.left() + bar.width() * at;
        mesh.colored_vertex(pos2(x, bar.top()), color(at));
        mesh.colored_vertex(pos2(x, bar.bottom()), color(at));
        if step > 0 {
            let next = 2 * step;
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next - 1, next + 1, next);
        }
    }
    let painter = ui.painter();
    painter.add(mesh);
    painter.rect_stroke(bar, 0, Stroke::new(1.0, c.edge), StrokeKind::Inside);
    let y = rect.bottom() - 7.0;
    let texts: Vec<_> = ticks.iter().map(|(_, text)| paint::text(ui, text, Type::ValueSmall)).collect();
    // The ends stand inside the bar, and what would touch them or each other is left out.
    let place = |at: f32, width: f32| {
        (bar.left() + bar.width() * at - width / 2.0).clamp(rect.left(), rect.right() - width)
    };
    let last = ticks.len().saturating_sub(1);
    let end = ticks.last().map_or(rect.right(), |(at, _)| place(*at, texts[last].size().x));
    let mut free = rect.left();
    for (index, ((at, _), text)) in ticks.iter().zip(texts).enumerate() {
        let (left, width) = (place(*at, text.size().x), text.size().x);
        let is_end = index == 0 || index == last;
        if !is_end && (left < free || left + width + space::M > end) {
            continue;
        }
        if !is_end {
            let x = bar.left() + bar.width() * at;
            painter.vline(x, bar.bottom()..=bar.bottom() + 3.0, Stroke::new(1.0, c.ink_3));
        }
        free = paint::put(painter, text, pos2(left, y), c.ink_2) + space::M;
    }
    response
}

/// How serious a [`Card`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// An idea, not a problem.
    Suggestion,
    Warning,
    Danger,
    Success,
}

/// One thing to know, in two lines, with what can be done about it.
#[must_use]
pub struct Card<'a> {
    tone: Tone,
    icon: Option<Icon>,
    title: &'a str,
    detail: &'a str,
    actions: &'a [&'a str],
    is_below: bool,
}

impl<'a> Card<'a> {
    pub fn new(tone: Tone, title: &'a str) -> Self {
        Self { tone, icon: None, title, detail: "", actions: &[], is_below: false }
    }

    /// Instead of the sign of the tone, for what is neither an idea nor a problem.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    /// One stands beside the text, two or more below it.
    pub fn actions(mut self, actions: &'a [&'a str]) -> Self {
        self.actions = actions;
        self
    }

    /// For cards that stand among others with several actions: also a single one stands below the text.
    pub fn actions_below(mut self) -> Self {
        self.is_below = true;
        self
    }

    /// Returns the action that was chosen.
    pub fn show(self, ui: &mut Ui) -> Option<usize> {
        const LEAD: f32 = 34.0;
        let c = colors(ui);
        let (fill, icon, ink) = match self.tone {
            Tone::Suggestion => (c.sunken, Icon::Lightbulb, c.ink_2),
            Tone::Warning => (c.warning_soft, Icon::TriangleAlert, c.warning),
            Tone::Danger => (c.danger_soft, Icon::OctagonX, c.danger),
            Tone::Success => (c.success_soft, Icon::CircleCheck, c.success),
        };
        let icon = self.icon.unwrap_or(icon);
        let width = ui.available_width();
        let width_of = |text: &str| paint::text(ui, text, Type::Body).size().x + 20.0;
        let beside = match self.actions {
            [action] if !self.is_below => width_of(action) + space::M,
            _ => 0.0,
        };
        let room = width - LEAD - beside - 10.0;
        let title_style = if self.tone == Tone::Suggestion { Type::Body } else { Type::Strong };
        let wrapped = |text: &str, style: Type, ink| {
            let mut job = LayoutJob::simple(text.into(), style.font(), ink, room);
            job.sections.iter_mut().for_each(|part| part.format.line_height = Some(style.line_height()));
            ui.painter().layout_job(job)
        };
        let title = wrapped(self.title, title_style, c.ink);
        let detail = (!self.detail.is_empty()).then(|| wrapped(self.detail, Type::Small, c.ink_2));
        let text = title.size().y + detail.as_ref().map_or(0.0, |detail| detail.size().y + 1.0);
        let is_below = self.actions.len() > 1 || self.is_below && !self.actions.is_empty();
        let below = if is_below { size::TARGET + space::M } else { 0.0 };
        let height = (text + below + 18.0).max(44.0);
        let (rect, group) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let spoken = format!("{} {}", self.title, self.detail);
        ui.ctx().accesskit_node_builder(group.id, |node| {
            node.set_role(Role::Group);
            node.set_label(spoken.trim());
        });
        ui.painter().rect_filled(rect, radius::CARD, fill);
        let text_top = rect.top() + (height - text - below) / 2.0;
        icon.paint(ui.painter(), pos2(rect.left() + 18.0, text_top + 9.0), size::ICON, ink);
        let at = pos2(rect.left() + LEAD, text_top);
        let next = at + vec2(0.0, title.size().y + 1.0);
        ui.painter().galley(at, title, c.ink);
        if let Some(detail) = detail {
            ui.painter().galley(next, detail, c.ink_2);
        }
        let is_tinted = self.tone != Tone::Suggestion;
        let button = |action| if is_tinted { Button::new(action).opaque() } else { Button::new(action) };
        let mut chosen = None;
        if let ([action], false) = (self.actions, is_below) {
            let place = rect.with_max_x(rect.right() - 10.0).with_min_x(rect.right() - beside - 10.0);
            let clicked = right_strip(ui, place, |ui| ui.add(button(action)).clicked());
            chosen = clicked.then_some(0);
        } else if below > 0.0 {
            let place = Rect::from_min_size(
                pos2(at.x, text_top + text + space::M),
                vec2(rect.right() - 10.0 - at.x, size::TARGET),
            );
            let row = egui::Layout::left_to_right(egui::Align::Center);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(row));
            for (index, action) in self.actions.iter().enumerate() {
                if child.add(button(action).compact()).clicked() {
                    chosen = Some(index);
                }
            }
        }
        chosen
    }
}

/// A sign and a word about the state of things, such as a check mark and "Up to date".
pub fn state_line(ui: &mut Ui, icon: Icon, ink: Color32, text: &str) -> Response {
    const LEAD: f32 = size::ICON_SMALL + 5.0;
    let galley = paint::text(ui, text, Type::Small);
    let wanted = vec2(LEAD + galley.size().x, 16.0);
    let (rect, response) = ui.allocate_exact_size(wanted, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    icon.paint(ui.painter(), rect.left_center() + vec2(7.0, 0.0), size::ICON_SMALL, ink);
    paint::put(ui.painter(), galley, rect.left_center() + vec2(LEAD, 0.0), colors(ui).ink_2);
    response
}
