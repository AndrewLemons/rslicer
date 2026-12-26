//! Inter, and how large and heavy it is where.

use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, FontTweak};

use super::Colors;

/// Text styles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    /// 11: units, "was 15%", counts.
    Caption,
    /// 12: secondary rows, labels of tools, legends.
    Small,
    /// 13: everything.
    Body,
    /// 13, heavier: names, the chosen thing.
    Strong,
    /// 12, heavier, in the secondary ink: headers of sections.
    Heading,
    /// 15: titles of pages and sheets.
    Title,
    /// 26: the result.
    Display,
    /// Body with figures of equal width, and I, l and 1 apart.
    Value,
    /// The same as heavy as `Strong`.
    ValueStrong,
    /// The same as small as `Caption`.
    ValueSmall,
    /// G-code and expressions.
    Code,
}

impl Type {
    pub const ALL: [Type; 11] = [
        Type::Caption,
        Type::Small,
        Type::Body,
        Type::Strong,
        Type::Heading,
        Type::Title,
        Type::Display,
        Type::Value,
        Type::ValueStrong,
        Type::ValueSmall,
        Type::Code,
    ];

    pub fn font(self) -> FontId {
        let named = |size, name: &str| FontId::new(size, FontFamily::Name(name.into()));
        match self {
            Type::Caption => FontId::proportional(11.0),
            Type::Small => FontId::proportional(12.0),
            Type::Body => FontId::proportional(13.0),
            Type::Strong => named(13.0, "strong"),
            Type::Heading => named(12.0, "strong"),
            Type::Title => named(15.0, "strong"),
            Type::Display => named(26.0, "display"),
            Type::Value => named(13.0, "value"),
            Type::ValueStrong => named(13.0, "value-strong"),
            Type::ValueSmall => named(11.0, "value"),
            Type::Code => FontId::monospace(12.5),
        }
    }

    /// From one line to the next.
    pub const fn line_height(self) -> f32 {
        match self {
            Type::Caption | Type::ValueSmall => 14.0,
            Type::Small | Type::Heading => 16.0,
            Type::Body | Type::Strong | Type::Value | Type::ValueStrong | Type::Code => 18.0,
            Type::Title => 20.0,
            Type::Display => 30.0,
        }
    }

    /// The ink that this style has unless something else is said.
    pub fn ink(self, c: &Colors) -> Color32 {
        match self {
            Type::Caption | Type::Small | Type::ValueSmall => c.ink_3,
            Type::Heading => c.ink_2,
            _ => c.ink,
        }
    }
}

pub(super) fn fonts() -> FontDefinitions {
    static INTER: &[u8] = include_bytes!("../../assets/fonts/InterVariable.ttf");
    static VALUES: &[u8] = include_bytes!("../../assets/fonts/InterValues.ttf");
    static MONO: &[u8] = include_bytes!("../../assets/fonts/AtkinsonHyperlegibleMono-Regular.ttf");
    let mut fonts = FontDefinitions::empty();
    let mut add = |name: &str, bytes: &'static [u8], coords: VariationCoords| {
        let tweak = FontTweak { coords, ..FontTweak::default() };
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes).tweak(tweak)));
    };
    let weight = |weight: f32| VariationCoords::new([(b"wght", weight)]);
    add("text", INTER, weight(450.0));
    add("strong", INTER, weight(600.0));
    add("display", INTER, VariationCoords::new([(b"wght", 650.0), (b"opsz", 28.0)]));
    add("value", VALUES, weight(450.0));
    add("value-strong", VALUES, weight(600.0));
    add("mono", MONO, VariationCoords::default());

    let named = |name: &str| FontFamily::Name(name.into());
    // What a face lacks comes from the one with all signs, in the same weight.
    for (family, faces) in [
        (FontFamily::Proportional, vec!["text"]),
        (named("strong"), vec!["strong"]),
        (named("display"), vec!["display"]),
        (named("value"), vec!["value", "text"]),
        (named("value-strong"), vec!["value-strong", "strong"]),
        (FontFamily::Monospace, vec!["mono", "text"]),
    ] {
        fonts.families.insert(family, faces.into_iter().map(Into::into).collect());
    }
    fonts
}

#[cfg(test)]
mod tests {
    use egui::{Context, RawInput};

    use super::*;

    #[test]
    fn styles_differ_in_weight_and_figures_are_equally_wide() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let width = |text: &str, style: Type| {
            let mut width = 0.0;
            let output = ctx.run_ui(RawInput::default(), |ui| {
                width = ui.painter().layout_no_wrap(text.into(), style.font(), Color32::BLACK).size().x;
            });
            output.drop_without_applying_deltas();
            width
        };
        // Heavier letters are wider, which shows that the weights arrive.
        assert!(width("Infill density", Type::Strong) > width("Infill density", Type::Body) + 1.0);
        for style in [Type::Value, Type::ValueStrong, Type::ValueSmall] {
            assert!((width("1111", style) - width("0000", style)).abs() < 0.1, "{style:?}");
        }
        assert!((width("1111", Type::Body) - width("0000", Type::Body)).abs() > 1.0);
    }

    #[test]
    fn signs_of_the_interface_are_there() {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let output = ctx.run_ui(RawInput::default(), |ui| {
            for style in Type::ALL {
                let has = ui.ctx().fonts_mut(|f| f.has_glyphs(&style.font(), "⌘⌥⇧⌃⌫·…–×°µ²³≤≥→“”"));
                assert!(has, "{style:?}");
            }
        });
        output.drop_without_applying_deltas();
    }
}
