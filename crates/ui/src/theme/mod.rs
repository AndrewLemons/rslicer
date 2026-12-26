//! Design tokens: color, type, measure and motion. Values and reasoning are in `docs/DESIGN.md`.

mod colors;
mod measure;
mod oklch;
mod text;

use std::sync::Mutex;

use egui::style::{ScrollAnimation, ScrollFadeStyle, ScrollStyle, Selection, WidgetVisuals, Widgets};
use egui::{Color32, Context, CornerRadius, Id, Margin, Stroke, Style, TextStyle, Ui, Visuals, vec2};

pub use colors::{Colors, mix};
pub use measure::{motion, radius, row_height, size, snapped, space};
pub use text::Type;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Mode {
    #[default]
    Light,
    Dark,
}

/// The one color of the chrome. It marks the selection, the focus, what is changed, and links.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Accent {
    #[default]
    Cobalt,
    Teal,
    Violet,
    Magenta,
    Orange,
    Green,
    Graphite,
    /// The accent of the operating system, made lighter or darker until it reads.
    System(Color32),
}

impl Accent {
    /// Those that the user can choose besides the system's, with their names.
    pub const NAMED: [(Accent, &'static str); 7] = [
        (Accent::Cobalt, "Cobalt"),
        (Accent::Teal, "Teal"),
        (Accent::Violet, "Violet"),
        (Accent::Magenta, "Magenta"),
        (Accent::Orange, "Orange"),
        (Accent::Green, "Green"),
        (Accent::Graphite, "Graphite"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Contrast {
    #[default]
    Standard,
    Increased,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

/// How the interface looks. Everything else follows from it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Theme {
    pub mode: Mode,
    pub accent: Accent,
    pub contrast: Contrast,
    pub density: Density,
    /// Panels let nothing of the scene through.
    pub reduce_transparency: bool,
}

/// A theme with its colors in both modes. There is one of each, kept for good: a handful in the life of the app.
struct Look {
    theme: Theme,
    light: Colors,
    dark: Colors,
}

fn look(theme: Theme) -> &'static Look {
    static LOOKS: Mutex<Vec<&'static Look>> = Mutex::new(Vec::new());
    let theme = Theme { mode: Mode::Light, ..theme };
    let mut looks = LOOKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(look) = looks.iter().find(|look| look.theme == theme) {
        return look;
    }
    let colors = |mode| Colors::new(mode, theme.accent, theme.contrast, theme.reduce_transparency);
    let look = Box::leak(Box::new(Look { theme, light: colors(Mode::Light), dark: colors(Mode::Dark) }));
    looks.push(look);
    look
}

impl Theme {
    pub fn colors(self) -> &'static Colors {
        let look = look(self);
        if self.mode == Mode::Dark { &look.dark } else { &look.light }
    }

    /// Makes this the look of everything from the next pass on. Does nothing if it is so already.
    ///
    /// Both modes are set up, so an app that follows the system can call `ctx.set_theme(ThemePreference::System)` after it.
    pub fn apply(self, ctx: &Context) {
        if ctx.data(|d| d.get_temp::<&'static Look>(key())).is_none_or(|old| !std::ptr::eq(old, look(self))) {
            self.set_up(ctx);
        }
        let mode = if self.mode == Mode::Dark { egui::Theme::Dark } else { egui::Theme::Light };
        ctx.set_theme(mode);
    }

    fn set_up(self, ctx: &Context) {
        let is_still = reduced_motion(ctx);
        let look = look(self);
        ctx.data_mut(|d| d.insert_temp(key(), look));
        ctx.set_style_of(egui::Theme::Light, style(&look.light, false, self.density));
        ctx.set_style_of(egui::Theme::Dark, style(&look.dark, true, self.density));
        set_reduced_motion(ctx, is_still);
    }
}

fn key() -> Id {
    Id::unique("rslicer-look")
}

fn installed(ctx: &Context) -> &'static Look {
    ctx.data(|d| d.get_temp(key())).unwrap_or_else(|| look(Theme::default()))
}

/// The theme in use, with the mode that is shown now.
pub fn current(ctx: &Context) -> Theme {
    let mode = if ctx.theme() == egui::Theme::Dark { Mode::Dark } else { Mode::Light };
    Theme { mode, ..installed(ctx).theme }
}

/// The colors of the active theme.
pub fn colors(ui: &Ui) -> &'static Colors {
    let look = installed(ui.ctx());
    if ui.visuals().dark_mode { &look.dark } else { &look.light }
}

/// Installs fonts, the default theme in both modes, that text is handed over in time, and the order of the Tab key. Call once, before the first
/// frame.
pub fn install(ctx: &Context) {
    ctx.set_fonts(text::fonts());
    Theme::default().set_up(ctx);
    ctx.add_plugin(crate::typing::FinishTyping::default());
    ctx.add_plugin(crate::tabbing::ReadingOrder);
    ctx.add_plugin(crate::shadow::SoftShadows);
}

/// Turns transitions off or on. Widgets read this through `Style::animation_time`.
pub fn set_reduced_motion(ctx: &Context, reduced: bool) {
    let time = if reduced { 0.0 } else { motion::QUICK };
    if ctx.global_style().animation_time == time {
        return;
    }
    ctx.all_styles_mut(|style| {
        style.animation_time = time;
        style.scroll_animation = if reduced { ScrollAnimation::none() } else { ScrollAnimation::default() };
    });
}

pub fn reduced_motion(ctx: &Context) -> bool {
    ctx.global_style().animation_time == 0.0
}

fn style(c: &Colors, dark: bool, density: Density) -> Style {
    let text_styles = [
        (TextStyle::Small, Type::Small.font()),
        (TextStyle::Body, Type::Body.font()),
        (TextStyle::Button, Type::Body.font()),
        (TextStyle::Heading, Type::Title.font()),
        (TextStyle::Monospace, Type::Code.font()),
    ]
    .into();
    let mut style = Style { text_styles, animation_time: motion::QUICK, ..Style::default() };
    style.interaction.tooltip_delay = 0.45;
    style.interaction.selectable_labels = false;
    let s = &mut style.spacing;
    s.item_spacing = vec2(space::S, if density == Density::Compact { space::XS } else { space::S });
    s.button_padding = vec2(10.0, 5.0);
    s.interact_size = vec2(size::TARGET, size::TARGET);
    // That of tooltips. Menus have one of their own, see `widgets::menu`.
    s.menu_margin = Margin::symmetric(10, 8);
    s.window_margin = Margin::same(16);
    s.tooltip_width = 280.0;
    // The handle stays faintly visible at rest: without it nothing says that a list goes on.
    s.scroll = ScrollStyle {
        bar_width: 8.0,
        floating_width: 4.0,
        dormant_handle_opacity: 0.45,
        bar_outer_margin: space::XS,
        // `ScrollArea` of the widgets fades, and knows the shape of what it lies on.
        fade: ScrollFadeStyle { strength: 0.0, size: 0.0 },
        ..ScrollStyle::floating()
    };

    let widget = |bg: Color32, border: Color32, fg: Color32| WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: CornerRadius::same(radius::CONTROL),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    };
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.widgets = Widgets {
        noninteractive: widget(c.panel, c.line, c.ink),
        inactive: widget(c.sunken, Color32::TRANSPARENT, c.ink),
        hovered: widget(c.sunken, c.outline, c.ink),
        active: widget(c.sunken, c.ink_3, c.ink),
        open: widget(c.sunken, c.outline, c.ink),
    };
    v.selection = Selection { bg_fill: c.accent_soft, stroke: Stroke::new(1.5, c.accent) };
    v.hyperlink_color = c.accent;
    v.faint_bg_color = c.sunken;
    v.extreme_bg_color = c.sunken;
    v.weak_text_color = Some(c.ink_3);
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.danger;
    v.window_fill = c.raised;
    v.window_stroke = Stroke::new(1.0, c.inner_line);
    v.panel_fill = c.panel;
    v.window_corner_radius = CornerRadius::same(radius::POPOVER);
    v.menu_corner_radius = CornerRadius::same(radius::POPOVER);
    v.window_shadow = c.floating;
    v.popup_shadow = c.floating;
    v.text_cursor.stroke = Stroke::new(1.5, c.accent);
    v.disabled_alpha = 0.45;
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

/// Draws the focus ring around `rect`, a control, if `response` has keyboard focus.
pub fn focus_ring(ui: &Ui, response: &egui::Response, rect: egui::Rect) {
    focus_ring_with(ui, response, rect, radius::CONTROL);
}

/// The same around something with corners of another `radius`.
pub fn focus_ring_with(ui: &Ui, response: &egui::Response, rect: egui::Rect, radius: u8) {
    if response.has_focus() && focus_visible(ui.ctx()) {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(radius),
            Stroke::new(2.0, colors(ui).accent),
            egui::StrokeKind::Outside,
        );
    }
}

/// WCAG relative contrast between two opaque colors.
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

/// Black or white, whichever reads better on `background`. For labels on filament colors.
pub fn readable_on(background: Color32) -> Color32 {
    let (dark, light) = (Color32::from_rgb(0x16, 0x18, 0x1B), Color32::WHITE);
    if contrast(dark, background) >= contrast(light, background) { dark } else { light }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_look() -> impl Iterator<Item = Theme> {
        let system = [0x007AFF, 0xFFD60A, 0x000000, 0xFFFFFF, 0x30D158, 0xFF0000].map(|rgb: u32| {
            Accent::System(Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
        });
        Accent::NAMED.into_iter().map(|(accent, _)| accent).chain(system).flat_map(|accent| {
            [Mode::Light, Mode::Dark].into_iter().flat_map(move |mode| {
                [Contrast::Standard, Contrast::Increased].into_iter().map(move |contrast| Theme {
                    mode,
                    accent,
                    contrast,
                    ..Theme::default()
                })
            })
        })
    }

    #[test]
    fn text_and_marks_are_legible_in_every_look() {
        for theme in every_look() {
            let c = theme.colors();
            let over = |fill: Color32, under: Color32| under.blend(fill);
            let check = |what: &str, fg: Color32, bg: Color32, least: f32| {
                let ratio = contrast(fg, bg);
                assert!(ratio >= least, "{theme:?}: {what} is {ratio:.2}");
            };
            let surfaces = [
                ("panel", c.panel),
                ("raised", c.raised),
                ("sunken", c.sunken),
                ("hover", over(c.hover, c.panel)),
                // The scene shines through a little. It is darkest and lightest where a black or white model is.
                ("panel on scene", over(c.panel_fill(), c.scene[0])),
                ("panel on scene", over(c.panel_fill(), c.scene[1])),
            ];
            for (surface, bg) in surfaces {
                for (text, fg) in [
                    ("ink", c.ink),
                    ("ink_2", c.ink_2),
                    ("ink_3", c.ink_3),
                    ("accent", c.accent),
                    ("warning", c.warning),
                    ("danger", c.danger),
                    ("success", c.success),
                ] {
                    check(&format!("{text} on {surface}"), fg, bg, 4.5);
                }
                check(&format!("outline on {surface}"), c.outline, bg, 3.0);
            }
            for model in [Color32::BLACK, Color32::WHITE] {
                let bg = over(c.panel_fill(), model);
                check("ink before a model", c.ink, bg, 4.5);
                check("ink_2 before a model", c.ink_2, bg, 4.5);
                check("words on a photo", c.on_veil, over(c.veil, model), 4.5);
            }
            for (axis, color) in ["X", "Y", "Z"].iter().zip(c.axes) {
                check(axis, color, c.scene[0], 3.0);
                check(axis, color, c.scene[1], 3.0);
            }
            if theme.contrast == Contrast::Increased {
                check("the edge of a button", c.edge, c.panel, 3.0);
            }
            for (what, fg, bg) in [
                ("solid", c.on_solid, c.solid),
                ("solid hover", c.on_solid, c.solid_hover),
                ("solid rest", c.on_solid, c.solid_rest),
                ("danger on solid", c.danger_on_solid, c.solid),
                ("out of use", c.ink_3, c.sunken),
                ("on accent", c.on_accent, c.accent),
                ("ink on accent soft", c.ink, c.accent_soft),
                ("ink_2 on accent soft", c.ink_2, c.accent_soft),
                ("accent soft", c.accent, c.accent_soft),
                ("warning soft", c.warning, c.warning_soft),
                ("danger soft", c.danger, c.danger_soft),
                ("success soft", c.success, c.success_soft),
                ("ink on warning soft", c.ink, c.warning_soft),
                ("ink_2 on warning soft", c.ink_2, c.warning_soft),
                ("ink on danger soft", c.ink, c.danger_soft),
                ("ink_2 on danger soft", c.ink_2, c.danger_soft),
                ("ink on success soft", c.ink, c.success_soft),
                ("ink_2 on success soft", c.ink_2, c.success_soft),
                ("ink on thumb", c.ink, c.thumb),
                ("ink_2 on thumb", c.ink_2, c.thumb),
                ("ink on button", c.ink, over(c.button_hover, c.raised)),
                ("ink_2 on scene top", c.ink_2, c.scene[0]),
                ("ink_2 on scene bottom", c.ink_2, c.scene[1]),
            ] {
                check(what, fg, bg, 4.5);
            }
        }
    }

    #[test]
    fn named_accents_keep_their_color() {
        // Those of the specification pass as they are, so nothing has to change them.
        let near = |a: Color32, b: u32| {
            let b = [(b >> 16) as u8, (b >> 8) as u8, b as u8];
            [a.r(), a.g(), a.b()].iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6)
        };
        let light = Theme::default().colors();
        let dark = Theme { mode: Mode::Dark, ..Theme::default() }.colors();
        assert!(near(light.accent, 0x2B59E8), "{:?}", light.accent);
        assert!(near(dark.accent, 0x8FA9FF), "{:?}", dark.accent);
        assert!(near(light.panel, 0xFBFBFC) && near(dark.panel, 0x1D1F23));
        assert!(
            near(light.ink_3, 0x676D77) && near(dark.ink_3, 0x9399A3),
            "{:?} {:?}",
            light.ink_3,
            dark.ink_3
        );
        assert!(near(light.warning, 0x8A5200) && near(dark.danger, 0xFF9A8F));
    }

    #[test]
    fn a_theme_is_the_look_of_its_context() {
        let ctx = Context::default();
        install(&ctx);
        let theme =
            Theme { mode: Mode::Dark, accent: Accent::Teal, density: Density::Compact, ..Theme::default() };
        set_reduced_motion(&ctx, true);
        theme.apply(&ctx);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(std::ptr::eq(colors(ui), theme.colors()));
            assert_eq!(current(ui.ctx()), theme);
            assert_eq!(row_height(ui), 24.0);
            assert!(reduced_motion(ui.ctx()));
        });
        output.drop_without_applying_deltas();
    }

    #[test]
    fn readable_text_on_any_filament() {
        for rgb in (0..0x1000000).step_by(0x3F3F1) {
            let bg = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
            assert!(contrast(readable_on(bg), bg) >= 4.1, "{bg:?}");
        }
    }
}
