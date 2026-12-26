use crate::{Feature, Kind};

/// Colors for the *Feature* mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FeaturePalette {
    /// Hue pairs that stay apart under the common color deficiencies; related features share a hue and differ in lightness. None
    /// is so dark that it is lost on a dark ground.
    #[default]
    ColorBlindSafe,
    /// OrcaSlicer's colors.
    Classic,
}

impl FeaturePalette {
    pub fn color(self, feature: Feature) -> [u8; 3] {
        use Feature::*;
        let rgb: u32 = match self {
            Self::ColorBlindSafe => match feature {
                Unknown => 0x9AA3A0,
                OuterWall => 0xE08A1E,
                InnerWall => 0xF3CE62,
                OverhangWall => 0xCB2FB2,
                SparseInfill => 0xB2563C,
                SolidInfill => 0x7D72C6,
                TopSurface => 0x3374CE,
                BottomSurface => 0x7FB2E5,
                Ironing => 0xC9B8F0,
                Bridge => 0x1F7FA8,
                InternalBridge => 0x62B3C2,
                GapInfill => 0xF7F1D5,
                Skirt => 0x66736F,
                Brim => 0x86938E,
                Support => 0x3DBE95,
                SupportInterface => 0x168266,
                SupportTransition => 0x8AD9C0,
                PrimeTower => 0xB9C2BF,
                Custom => 0xE27BB1,
                Mixed => 0x808080,
            },
            Self::Classic => match feature {
                Unknown => 0xE6B3B3,
                InnerWall => 0xFFE64D,
                OuterWall => 0xFF7D38,
                OverhangWall => 0x1F1FFF,
                SparseInfill => 0xB03029,
                SolidInfill => 0x9654CC,
                TopSurface => 0xF04040,
                BottomSurface => 0x665CC7,
                Ironing => 0xFF8C69,
                Bridge => 0x4D80BA,
                InternalBridge => 0x4D80BA,
                GapInfill => 0xFFFFFF,
                Skirt => 0x00876E,
                Brim => 0x003B6E,
                Support => 0x00FF00,
                SupportInterface => 0x008000,
                SupportTransition => 0x004000,
                PrimeTower => 0xB3E3AB,
                Custom => 0x5ED194,
                Mixed => 0x808080,
            },
        };
        [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
    }
}

impl Kind {
    /// What a move is drawn in that is not colored by a mode. The same in every palette, and in legends.
    pub fn color(self) -> [u8; 3] {
        match self {
            Kind::Extrude => [0x80, 0x80, 0x80],
            Kind::Travel => [0x4A, 0x7F, 0xB5],
            Kind::Wipe => [0xC9, 0xB4, 0x58],
            Kind::Retract => [0xC2, 0x3B, 0x8E],
            Kind::Unretract => [0x3F, 0xA3, 0x7C],
            Kind::Seam => [0xF4, 0xF6, 0xF5],
            Kind::ToolChange => [0xD9, 0x8E, 0x32],
            Kind::ColorChange => [0xD6, 0x5A, 0x4A],
            Kind::Pause => [0xE0, 0xC2, 0x3C],
            Kind::CustomGcode => [0x8A, 0x6F, 0xC9],
        }
    }
}

/// Perceptually even color scales for numeric modes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ramp {
    #[default]
    Viridis,
    /// Tuned for color-blind readers.
    Cividis,
    /// Orca's blue to red scale.
    Classic,
}

impl Ramp {
    const STOPS: usize = 9;

    fn stops(self) -> [u32; Self::STOPS] {
        match self {
            Self::Viridis => {
                [0x440154, 0x472D7B, 0x3B528B, 0x2C728E, 0x21918C, 0x28AE80, 0x5EC962, 0xADDC30, 0xFDE725]
            }
            Self::Cividis => {
                [0x00224E, 0x123570, 0x3B496C, 0x575D6D, 0x707173, 0x8A8678, 0xA59C74, 0xC3B369, 0xFEE838]
            }
            Self::Classic => {
                [0x0B2C7A, 0x135985, 0x1C8891, 0x04D60F, 0xAAF200, 0xFCF903, 0xF5CE0A, 0xD16830, 0x942616]
            }
        }
    }

    /// The color at `t` in 0..=1.
    pub fn color(self, t: f32) -> [u8; 3] {
        let stops = self.stops();
        let at = t.clamp(0.0, 1.0) * (Self::STOPS - 1) as f32;
        let index = (at as usize).min(Self::STOPS - 2);
        let channel = |shift: u32| {
            let pick = |i: usize| (stops[i] >> shift & 0xFF) as f32;
            (pick(index) + (pick(index + 1) - pick(index)) * (at - index as f32)).round() as u8
        };
        [channel(16), channel(8), channel(0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lightness(rgb: [u8; 3]) -> f32 {
        0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32
    }

    #[test]
    fn safe_ramps_only_get_lighter() {
        for ramp in [Ramp::Viridis, Ramp::Cividis] {
            let values: Vec<f32> = (0..=32).map(|i| lightness(ramp.color(i as f32 / 32.0))).collect();
            assert!(values.is_sorted(), "{ramp:?}");
        }
    }

    #[test]
    fn every_feature_can_be_seen_on_a_dark_panel() {
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let luminance = |rgb: [u8; 3]| lightness(rgb.map(|v| (linear(v) * 255.0).round() as u8)) / 255.0;
        let ground = luminance([0x1E, 0x1F, 0x24]) + 0.05;
        for feature in Feature::ALL {
            let contrast = (luminance(FeaturePalette::default().color(feature)) + 0.05) / ground;
            assert!(contrast >= 3.0, "{feature:?}: {contrast:.1}");
        }
    }

    /// Simulates deuteranopia and protanopia (Viénot 1999, linear RGB) and checks that features that touch in a print stay apart.
    #[test]
    fn neighboring_features_survive_color_blindness() {
        use Feature::*;
        let linear = |v: u8| (v as f32 / 255.0).powf(2.2);
        let simulate = |rgb: [u8; 3], deutan: bool| {
            let [r, g, b] = rgb.map(linear);
            let (rg, bb) = if deutan {
                (0.29275 * r + 0.70725 * g, -0.02234 * r + 0.02234 * g + b)
            } else {
                (0.11238 * r + 0.88762 * g, 0.00401 * r - 0.00401 * g + b)
            };
            [rg, rg, bb].map(|v| v.max(0.0).powf(1.0 / 2.2) * 255.0)
        };
        let pairs = [
            (OuterWall, InnerWall),
            (InnerWall, SparseInfill),
            (InnerWall, SolidInfill),
            (SparseInfill, SolidInfill),
            (OuterWall, OverhangWall),
            (TopSurface, OuterWall),
            (TopSurface, BottomSurface),
            (Support, SupportInterface),
            (Support, OuterWall),
            (Support, SparseInfill),
            (Bridge, SparseInfill),
            (InnerWall, GapInfill),
        ];
        for (a, b) in pairs {
            for deutan in [false, true] {
                let color = |f| simulate(FeaturePalette::ColorBlindSafe.color(f), deutan);
                let (p, q) = (color(a), color(b));
                let distance = p.iter().zip(q).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt();
                assert!(distance > 45.0, "{a:?} and {b:?} are {distance:.0} apart (deutan: {deutan})");
            }
        }
    }
}
