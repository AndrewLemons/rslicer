//! Design tokens: colour, type, spacing. Values and reasoning are in `docs/DESIGN.md`.

use std::sync::Arc;

use egui::style::{ScrollAnimation, ScrollStyle, Selection, WidgetVisuals, Widgets};
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Margin, Shadow,
    Stroke, Style, TextStyle, Theme, Ui, Visuals, vec2,
};

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Every colour the interface uses. Name them by role, never by hue.
#[derive(Debug)]
pub struct Colors {
    /// Background of the bars and side panels.
    pub panel: Color32,
    /// Fields, menus, sheets.
    pub raised: Color32,
    /// Wells: segmented tracks, code, list backgrounds.
    pub sunken: Color32,
    /// Hovered and pressed quiet controls.
    pub hover: Color32,
    pub press: Color32,
    /// Hairlines between regions. Decorative, so exempt from the 3:1 rule.
    pub line: Color32,
    /// Outlines that identify a control.
    pub outline: Color32,
    pub ink: Color32,
    pub ink_2: Color32,
    pub ink_3: Color32,
    /// The primary button.
    pub solid: Color32,
    pub solid_hover: Color32,
    pub on_solid: Color32,
    /// Marking blue: selection, focus, object overrides.
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    /// Ochre: differs from the preset, warnings.
    pub changed: Color32,
    pub changed_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub success: Color32,
    /// Viewport backdrop, top and bottom.
    pub scene: [Color32; 2],
    pub shadow: Color32,
}

pub static LIGHT: Colors = Colors {
    panel: hex(0xF5F6F5),
    raised: hex(0xFFFFFF),
    sunken: hex(0xE8EBEA),
    hover: hex(0xE6E9E8),
    press: hex(0xD9DEDC),
    line: hex(0xD6DAD8),
    outline: hex(0x818B87),
    ink: hex(0x161B19),
    ink_2: hex(0x434D49),
    ink_3: hex(0x5C6662),
    solid: hex(0x1D2422),
    solid_hover: hex(0x36403D),
    on_solid: hex(0xFFFFFF),
    accent: hex(0x2349C6),
    accent_soft: hex(0xDDE5FB),
    on_accent: hex(0xFFFFFF),
    changed: hex(0x8A5200),
    changed_soft: hex(0xF8EBD4),
    danger: hex(0xB3261E),
    danger_soft: hex(0xFBE6E3),
    success: hex(0x17693F),
    scene: [hex(0xEDF0EF), hex(0xD8DDDB)],
    shadow: Color32::from_rgba_premultiplied(8, 10, 9, 46),
};

pub static DARK: Colors = Colors {
    panel: hex(0x1F2322),
    raised: hex(0x2A2F2D),
    sunken: hex(0x171A19),
    hover: hex(0x2E3432),
    press: hex(0x3A413F),
    line: hex(0x353B39),
    outline: hex(0x7A8581),
    ink: hex(0xEDF0EF),
    ink_2: hex(0xBFC7C4),
    ink_3: hex(0x9FA9A5),
    solid: hex(0xE9EDEB),
    solid_hover: hex(0xFFFFFF),
    on_solid: hex(0x161B19),
    accent: hex(0x9DB2FF),
    accent_soft: hex(0x2C3763),
    on_accent: hex(0x0E1530),
    changed: hex(0xE9B15C),
    changed_soft: hex(0x40331E),
    danger: hex(0xFF9A8F),
    danger_soft: hex(0x4A2623),
    success: hex(0x7FD1A3),
    scene: [hex(0x2A2F2E), hex(0x171A19)],
    shadow: Color32::from_rgba_premultiplied(0, 0, 0, 120),
};

/// The colours of the active theme.
pub fn colors(ui: &Ui) -> &'static Colors {
    of(ui.visuals().dark_mode)
}

pub fn of(dark: bool) -> &'static Colors {
    if dark { &DARK } else { &LIGHT }
}

pub const CONTROL_HEIGHT: f32 = 28.0;
pub const COMPACT_HEIGHT: f32 = 24.0;
pub const RADIUS: u8 = 4;
pub const FLOATING_RADIUS: u8 = 8;

/// Text styles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    Small,
    Body,
    /// Body size, medium weight: labels of selected and important things.
    Strong,
    Heading,
    Title,
    /// Tabular figures for values.
    Value,
    ValueSmall,
}

impl Type {
    pub fn font(self) -> FontId {
        let named = |size, name: &str| FontId::new(size, FontFamily::Name(name.into()));
        match self {
            Type::Small => FontId::proportional(12.0),
            Type::Body => FontId::proportional(13.5),
            Type::Strong => named(13.5, "medium"),
            Type::Heading => named(15.0, "semibold"),
            Type::Title => named(20.0, "semibold"),
            Type::Value => FontId::monospace(13.0),
            Type::ValueSmall => FontId::monospace(11.5),
        }
    }
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut add = |family: FontFamily, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
        fonts.families.insert(family, vec![name.into(), "keys".into()]);
    };
    add(
        FontFamily::Proportional,
        "regular",
        include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Regular.ttf"),
    );
    add(
        FontFamily::Name("medium".into()),
        "medium",
        include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Medium.ttf"),
    );
    add(
        FontFamily::Name("semibold".into()),
        "semibold",
        include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-SemiBold.ttf"),
    );
    add(
        FontFamily::Monospace,
        "mono",
        include_bytes!("../assets/fonts/AtkinsonHyperlegibleMono-Regular.ttf"),
    );
    // The four signs of macOS shortcuts that Atkinson Hyperlegible lacks.
    let keys = FontData::from_static(include_bytes!("../assets/fonts/NotoSansSymbols2-Keys.ttf"));
    fonts.font_data.insert("keys".into(), Arc::new(keys));
    fonts
}

/// Installs fonts, both themes, and that text is handed over in time. Call once, before the first frame.
pub fn install(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.set_style_of(Theme::Light, style(&LIGHT, false));
    ctx.set_style_of(Theme::Dark, style(&DARK, true));
    ctx.add_plugin(crate::typing::FinishTyping::default());
}

/// Turns transitions off or on. Widgets read this through `Style::animation_time`.
pub fn set_reduced_motion(ctx: &Context, reduced: bool) {
    ctx.all_styles_mut(|style| {
        style.animation_time = if reduced { 0.0 } else { 0.12 };
        style.scroll_animation = if reduced { ScrollAnimation::none() } else { ScrollAnimation::default() };
    });
}

pub fn reduced_motion(ctx: &Context) -> bool {
    ctx.global_style().animation_time == 0.0
}

fn style(c: &'static Colors, dark: bool) -> Style {
    let text_styles = [
        (TextStyle::Small, Type::Small.font()),
        (TextStyle::Body, Type::Body.font()),
        (TextStyle::Button, Type::Body.font()),
        (TextStyle::Heading, Type::Heading.font()),
        (TextStyle::Monospace, Type::Value.font()),
    ]
    .into();
    let mut style = Style { text_styles, animation_time: 0.12, ..Style::default() };
    style.interaction.tooltip_delay = 0.45;
    style.interaction.selectable_labels = false;
    let s = &mut style.spacing;
    s.item_spacing = vec2(6.0, 6.0);
    s.button_padding = vec2(10.0, 5.0);
    s.interact_size = vec2(COMPACT_HEIGHT, COMPACT_HEIGHT);
    s.menu_margin = Margin::same(4);
    s.window_margin = Margin::same(16);
    s.tooltip_width = 300.0;
    // The handle stays faintly visible at rest: without it nothing says that a list goes on.
    s.scroll = ScrollStyle {
        bar_width: 8.0,
        floating_width: 4.0,
        dormant_handle_opacity: 0.45,
        ..ScrollStyle::floating()
    };

    let radius = CornerRadius::same(RADIUS);
    let widget = |bg: Color32, border: Color32, fg: Color32| WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    };
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.widgets = Widgets {
        noninteractive: widget(c.panel, c.line, c.ink),
        inactive: widget(c.raised, c.outline, c.ink),
        hovered: widget(c.hover, c.ink_3, c.ink),
        active: widget(c.press, c.ink_2, c.ink),
        open: widget(c.press, c.outline, c.ink),
    };
    v.selection = Selection { bg_fill: c.accent_soft, stroke: Stroke::new(1.0, c.accent) };
    v.hyperlink_color = c.accent;
    v.faint_bg_color = c.sunken;
    v.extreme_bg_color = c.raised;
    v.weak_text_color = Some(c.ink_3);
    v.warn_fg_color = c.changed;
    v.error_fg_color = c.danger;
    v.window_fill = c.raised;
    v.window_stroke = Stroke::new(1.0, c.line);
    v.panel_fill = c.panel;
    v.window_corner_radius = CornerRadius::same(FLOATING_RADIUS);
    v.menu_corner_radius = CornerRadius::same(FLOATING_RADIUS);
    v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: c.shadow };
    v.popup_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: c.shadow };
    v.text_cursor.stroke = Stroke::new(1.5, c.accent);
    v.disabled_alpha = 0.5;
    style.visuals = v;
    style
}

/// True when the last navigation came from the keyboard, so focus rings are wanted.
///
/// Call [`track_focus_source`] once per frame to keep it current.
pub fn focus_visible(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::unique("focus-visible")).unwrap_or(false))
}

pub fn track_focus_source(ctx: &Context) {
    use egui::Key;
    let (keyboard, pointer) = ctx.input(|i| {
        let keys = [Key::Tab, Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight, Key::F6];
        (keys.iter().any(|&k| i.key_pressed(k)), i.pointer.any_pressed())
    });
    if keyboard || pointer {
        ctx.data_mut(|d| d.insert_temp(Id::unique("focus-visible"), keyboard));
    }
}

/// Draws the focus ring around `rect` if `response` has keyboard focus.
pub fn focus_ring(ui: &Ui, response: &egui::Response, rect: egui::Rect) {
    if response.has_focus() && focus_visible(ui.ctx()) {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(RADIUS),
            Stroke::new(2.0, colors(ui).accent),
            egui::StrokeKind::Outside,
        );
    }
}

/// WCAG relative contrast between two opaque colours.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |c: Color32| {
        let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever reads better on `background`. For labels on filament colours.
pub fn readable_on(background: Color32) -> Color32 {
    let (dark, light) = (LIGHT.ink, Color32::WHITE);
    if contrast(dark, background) >= contrast(light, background) { dark } else { light }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_controls_meet_wcag_aa() {
        for (name, c) in [("light", &LIGHT), ("dark", &DARK)] {
            let surfaces =
                [("panel", c.panel), ("raised", c.raised), ("sunken", c.sunken), ("hover", c.hover)];
            for (surface, bg) in surfaces {
                for (text, fg) in [("ink", c.ink), ("ink_2", c.ink_2), ("ink_3", c.ink_3)] {
                    let ratio = contrast(fg, bg);
                    assert!(ratio >= 4.5, "{name}: {text} on {surface} is {ratio:.2}");
                }
            }
            for (surface, bg) in &surfaces[..2] {
                for (text, fg) in [
                    ("accent", c.accent),
                    ("changed", c.changed),
                    ("danger", c.danger),
                    ("success", c.success),
                ] {
                    let ratio = contrast(fg, *bg);
                    assert!(ratio >= 4.5, "{name}: {text} on {surface} is {ratio:.2}");
                }
                let ratio = contrast(c.outline, *bg);
                assert!(ratio >= 3.0, "{name}: outline on {surface} is {ratio:.2}");
            }
            for (label, fg, bg) in [
                ("solid", c.on_solid, c.solid),
                ("solid hover", c.on_solid, c.solid_hover),
                ("accent", c.on_accent, c.accent),
                ("ink on accent soft", c.ink, c.accent_soft),
                ("accent soft", c.accent, c.accent_soft),
                ("changed soft", c.changed, c.changed_soft),
                ("danger soft", c.danger, c.danger_soft),
                ("ink on scene top", c.ink_2, c.scene[0]),
                ("ink on scene bottom", c.ink_2, c.scene[1]),
            ] {
                let ratio = contrast(fg, bg);
                assert!(ratio >= 4.5, "{name}: {label} is {ratio:.2}");
            }
        }
    }

    #[test]
    fn readable_text_on_any_filament() {
        for rgb in (0..0x1000000).step_by(0x3F3F1) {
            let bg = hex(rgb);
            assert!(contrast(readable_on(bg), bg) >= 4.1, "{bg:?}");
        }
    }
}
