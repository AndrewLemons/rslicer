//! Colors by lightness, chroma and hue, as the eye sees them. After Björn Ottosson's OKLab.

use egui::Color32;

use super::contrast;

/// Lightness 0 to 1, chroma 0 to about 0.37, hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

pub const fn lch(l: f32, c: f32, h: f32) -> Oklch {
    Oklch { l, c, h }
}

impl Oklch {
    pub fn of(color: Color32) -> Self {
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let [r, g, b] = [color.r(), color.g(), color.b()].map(linear);
        let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        let l = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        lch(l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
    }

    fn linear(self) -> [f32; 3] {
        let (sin, cos) = self.h.to_radians().sin_cos();
        let (a, b) = (self.c * cos, self.c * sin);
        let l = (self.l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (self.l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (self.l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    /// The nearest color that screens can show: as light and of the same hue, with less chroma where needed.
    pub fn color(self) -> Color32 {
        let fits = |c: f32| Self { c, ..self }.linear().iter().all(|v| (-0.0005..=1.0005).contains(v));
        let mut chroma = self.c;
        if !fits(chroma) {
            let (mut low, mut high) = (0.0, chroma);
            for _ in 0..12 {
                let middle = (low + high) / 2.0;
                *(if fits(middle) { &mut low } else { &mut high }) = middle;
            }
            chroma = low;
        }
        let [r, g, b] = Self { c: chroma, ..self }.linear().map(|v| {
            let v = v.clamp(0.0, 1.0);
            let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (v * 255.0).round() as u8
        });
        Color32::from_rgb(r, g, b)
    }

    /// This color, made darker or lighter until it reads on all of `grounds`.
    pub fn legible(mut self, grounds: &[Color32], ratio: f32, is_darker: bool) -> Color32 {
        loop {
            let color = self.color();
            let reads = grounds.iter().all(|ground| contrast(color, *ground) >= ratio);
            if reads || !(0.0..=1.0).contains(&self.l) {
                return color;
            }
            self.l += if is_darker { -0.005 } else { 0.005 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        for rgb in (0..0x1000000).step_by(0x7F3F1) {
            let color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
            let back = Oklch::of(color).color();
            let is_near = |a: u8, b: u8| a.abs_diff(b) <= 1;
            assert!(
                is_near(color.r(), back.r()) && is_near(color.g(), back.g()) && is_near(color.b(), back.b())
            );
        }
    }
}
