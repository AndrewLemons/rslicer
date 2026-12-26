//! The colors of the interface, derived from mode, accent and contrast.

use egui::{Color32, Shadow};

use super::oklch::{Oklch, lch};
use super::{Accent, Contrast, Mode, readable_on};

/// Every color the interface uses. Name them by role, never by hue.
#[derive(Debug, Clone, PartialEq)]
pub struct Colors {
    /// Panels and capsules. For a whole surface see [`crate::Surface`], which makes it translucent.
    pub panel: Color32,
    /// Popovers and fields with focus.
    pub raised: Color32,
    /// Wells: segmented tracks, search fields, code.
    pub sunken: Color32,
    /// The segment that is chosen, on top of `sunken`.
    pub thumb: Color32,
    /// Hovered and pressed rows and quiet controls. Translucent.
    pub hover: Color32,
    pub press: Color32,
    /// Buttons that are neither primary nor quiet. Translucent.
    pub button: Color32,
    pub button_hover: Color32,
    /// Around buttons, fields and segments at rest. Invisible unless the contrast is increased.
    pub edge: Color32,
    /// Hairlines between regions. Decorative, so exempt from the 3:1 rule.
    pub line: Color32,
    /// The edge that panels have on any scene.
    pub inner_line: Color32,
    /// Outlines that identify a control.
    pub outline: Color32,
    pub ink: Color32,
    pub ink_2: Color32,
    pub ink_3: Color32,
    /// The primary button, and nothing else.
    pub solid: Color32,
    pub solid_hover: Color32,
    /// The part of the primary button that its progress has not reached.
    pub solid_rest: Color32,
    pub on_solid: Color32,
    /// The sign on the primary button for something that is in the way.
    pub danger_on_solid: Color32,
    /// Selection, focus, *changed*, links.
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub warning: Color32,
    pub warning_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub success: Color32,
    pub success_soft: Color32,
    /// Behind the plate, top and bottom.
    pub scene: [Color32; 2],
    /// X, Y and Z, for handles and the axes.
    pub axes: [Color32; 3],
    /// Over the scene while a sheet is open.
    pub scrim: Color32,
    /// Under words on a photo, which can be of any color, and those words. The same in both themes.
    pub veil: Color32,
    pub on_veil: Color32,
    /// Under panels that rest on the scene.
    pub resting: Shadow,
    /// Under popovers and sheets.
    pub floating: Shadow,
    /// How much of `panel` covers the scene behind it.
    pub panel_opacity: f32,
}

/// The trace of blue in all neutrals.
const HUE: f32 = 262.0;

fn gray(l: f32, c: f32) -> Color32 {
    lch(l, c, HUE).color()
}

/// `share` of `over` on `under`, both opaque.
pub fn mix(under: Color32, over: Color32, share: f32) -> Color32 {
    under.lerp_to_gamma(over, share)
}

struct Shades {
    light: Oklch,
    dark: Oklch,
}

impl Accent {
    fn shades(self) -> Shades {
        let (light, dark) = match self {
            Accent::Cobalt => (lch(0.527, 0.222, 265.0), lch(0.75, 0.128, 270.0)),
            Accent::Teal => (lch(0.50, 0.095, 200.0), lch(0.79, 0.105, 195.0)),
            Accent::Violet => (lch(0.53, 0.215, 292.0), lch(0.75, 0.135, 295.0)),
            Accent::Magenta => (lch(0.54, 0.21, 352.0), lch(0.76, 0.145, 350.0)),
            Accent::Orange => (lch(0.56, 0.155, 45.0), lch(0.79, 0.135, 58.0)),
            Accent::Green => (lch(0.51, 0.135, 147.0), lch(0.80, 0.14, 150.0)),
            Accent::Graphite => (lch(0.43, 0.018, HUE), lch(0.82, 0.014, HUE)),
            Accent::System(color) => {
                let own = Oklch::of(color);
                (Oklch { l: own.l.min(0.56), ..own }, Oklch { l: own.l.max(0.75), c: own.c * 0.7, ..own })
            }
        };
        Shades { light, dark }
    }

    /// How the accent looks, for a list to choose from.
    pub fn sample(self, mode: Mode) -> Color32 {
        Colors::new(mode, self, Contrast::Standard, false).accent
    }
}

impl Colors {
    pub(super) fn new(mode: Mode, accent: Accent, contrast: Contrast, is_opaque: bool) -> Self {
        let is_light = mode == Mode::Light;
        let is_strong = contrast == Contrast::Increased;
        // What text and marks have to reach. Increased contrast aims at AAA.
        let (text, marks) = if is_strong { (7.0, 4.5) } else { (4.5, 3.0) };
        let pick = |light: Color32, dark: Color32| if is_light { light } else { dark };

        let panel = pick(gray(0.988, 0.0015), gray(0.239, 0.008));
        let raised = pick(Color32::WHITE, gray(0.296, 0.010));
        let sunken = pick(gray(0.954, 0.0035), gray(0.204, 0.0065));
        let thumb = pick(Color32::WHITE, gray(0.40, 0.012));
        let ink = pick(gray(0.208, 0.007), gray(0.961, 0.003));
        let hover = mix(panel, ink, if is_light { 0.06 } else { 0.08 });
        let scene =
            [pick(gray(0.967, 0.003), gray(0.264, 0.010)), pick(gray(0.906, 0.0075), gray(0.191, 0.0065))];
        let panel_opacity = match (is_opaque || is_strong, is_light) {
            (true, _) => 1.0,
            (_, true) => 0.92,
            (_, false) => 0.88,
        };
        let [top, bottom] = scene.map(|scene| mix(scene, panel, panel_opacity));
        let grounds = [panel, raised, sunken, hover, top, bottom];
        let legible = |light: Oklch, dark: Oklch, ratio: f32, on: &[Color32]| {
            if is_light { light.legible(on, ratio, true) } else { dark.legible(on, ratio, false) }
        };
        let ink_2 = legible(lch(0.415, 0.015, HUE), lch(0.803, 0.0125, HUE), text, &grounds);
        let ink_3 = legible(lch(0.533, 0.017, HUE), lch(0.681, 0.016, HUE), text, &grounds);
        let ink_2 = if is_strong { mix(ink_2, ink, 0.5) } else { ink_2 };
        let outline = legible(lch(0.641, 0.015, HUE), lch(0.604, 0.017, HUE), marks, &grounds);

        // A tint, and the ink that reads on it and on every ground.
        let toned = |light: Oklch, dark: Oklch, tint: [Oklch; 2]| {
            let [light_soft, dark_soft] = tint;
            let soft = if is_light { light_soft } else { dark_soft }.color();
            (legible(light, dark, text, &[panel, raised, sunken, hover, top, bottom, soft]), soft)
        };
        let shades = accent.shades();
        let (accent, accent_soft) = {
            let Shades { light, dark } = shades;
            let soft = [lch(0.94, light.c.min(0.027), light.h), lch(0.33, dark.c.min(0.078), dark.h)];
            toned(light, dark, soft)
        };
        let (warning, warning_soft) = {
            // The tints are yellower than the inks: at the hue of the inks they look like skin.
            let soft = [lch(0.958, 0.029, 82.6), lch(0.312, 0.035, 80.6)];
            toned(lch(0.492, 0.11, 66.0), lch(0.817, 0.124, 77.0), soft)
        };
        let (danger, danger_soft) = {
            let soft = [lch(0.941, 0.0235, 27.3), lch(0.316, 0.055, 25.7)];
            toned(lch(0.501, 0.178, 29.0), lch(0.788, 0.123, 27.0), soft)
        };
        let (success, success_soft) = {
            let soft = [lch(0.95, 0.03, 156.0), lch(0.32, 0.04, 158.0)];
            toned(lch(0.462, 0.103, 156.0), lch(0.795, 0.105, 158.0), soft)
        };

        let black = |share: f32| Color32::from_black_alpha((share * 255.0).round() as u8);
        let line = match (is_light, is_strong) {
            (true, false) => gray(0.918, 0.006),
            (false, false) => gray(0.327, 0.0115),
            (true, true) => gray(0.70, 0.01),
            (false, true) => gray(0.55, 0.012),
        };
        let solid = ink;
        Self {
            panel,
            raised,
            sunken,
            thumb,
            hover: ink.gamma_multiply(if is_light { 0.06 } else { 0.08 }),
            press: ink.gamma_multiply(if is_light { 0.10 } else { 0.14 }),
            button: ink.gamma_multiply(if is_light { 0.07 } else { 0.12 }),
            button_hover: ink.gamma_multiply(if is_light { 0.11 } else { 0.18 }),
            edge: if is_strong { outline } else { Color32::TRANSPARENT },
            line,
            inner_line: if is_light || is_strong { line } else { Color32::from_white_alpha(15) },
            outline,
            ink,
            ink_2,
            ink_3,
            solid,
            solid_hover: pick(gray(0.32, 0.01), Color32::WHITE),
            solid_rest: pick(gray(0.42, 0.012), gray(0.76, 0.01)),
            on_solid: panel,
            danger_on_solid: pick(lch(0.788, 0.123, 27.0).color(), lch(0.501, 0.178, 29.0).color()),
            accent,
            accent_soft,
            on_accent: readable_on(accent),
            warning,
            warning_soft,
            danger,
            danger_soft,
            success,
            success_soft,
            scene,
            axes: [
                (lch(0.53, 0.19, 27.0), lch(0.72, 0.17, 25.0)),
                (lch(0.54, 0.15, 148.0), lch(0.78, 0.16, 150.0)),
                (lch(0.52, 0.19, 262.0), lch(0.71, 0.14, 262.0)),
            ]
            .map(|(light, dark)| legible(light, dark, marks, &grounds)),
            scrim: if is_light { gray(0.35, 0.02).gamma_multiply(0.36) } else { black(0.45) },
            veil: black(0.75),
            on_veil: gray(0.955, 0.0),
            resting: Shadow {
                offset: [0, 2],
                blur: 12,
                spread: 0,
                color: black(if is_light { 0.10 } else { 0.40 }),
            },
            floating: Shadow {
                offset: [0, 8],
                blur: 32,
                spread: 0,
                color: black(if is_light { 0.18 } else { 0.55 }),
            },
            panel_opacity,
        }
    }

    /// The fill of a panel over a blurred copy of the scene.
    pub fn panel_fill(&self) -> Color32 {
        self.panel.gamma_multiply(self.panel_opacity)
    }
}
