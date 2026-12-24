//! Colours of filaments and how different they look.

/// Red, green and blue in sRGB.
pub type Rgb = [u8; 3];

/// Reads `#RRGGBB` or `#RRGGBBAA`. Clear filament counts as white, and nonsense as black.
pub fn parse_color(text: &str) -> Rgb {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 || d.len() == 8);
    let Some(value) = digits.and_then(|d| u32::from_str_radix(d, 16).ok()) else { return [0; 3] };
    match digits.map(str::len) {
        Some(8) if value & 0xff == 0 => [255; 3],
        Some(8) => [(value >> 24) as u8, (value >> 16) as u8, (value >> 8) as u8],
        _ => [(value >> 16) as u8, (value >> 8) as u8, value as u8],
    }
}

/// A colour in the CIELAB space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

impl Lab {
    /// Orca: FlushVolPredictor.cpp::RGB2LAB
    pub fn new(color: Rgb) -> Self {
        let [r, g, b] = color.map(|v| {
            let v = f64::from(v) / 255.0;
            100.0 * if v > 0.04045 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
        });
        let x = 0.412453 * r + 0.357580 * g + 0.180423 * b;
        let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
        let z = 0.019334 * r + 0.119193 * g + 0.950227 * b;
        let f = |t: f64| if t > 0.008856 { t.powf(1.0 / 3.0) } else { 7.787 * t + 0.137931 };
        let (x, y, z) = (f(x / 95.0489), f(y / 100.0), f(z / 108.8840));
        Self { l: 116.0 * y - 16.0, a: 500.0 * (x - y), b: 200.0 * (y - z) }
    }

    /// How different the colours look by CIEDE2000. Up to about 2 they are hard to tell apart.
    pub fn distance(&self, other: &Self) -> f32 {
        use std::f64::consts::{PI, TAU};
        let pow_25_to_7 = 25f64.powi(7);
        let chroma = |c: &Self| c.a.hypot(c.b);
        let mean = ((chroma(self) + chroma(other)) / 2.0).powi(7);
        let g = 1.0 + 0.5 * (1.0 - (mean / (mean + pow_25_to_7)).sqrt());
        let (a1, a2) = (g * self.a, g * other.a);
        let (c1, c2) = (a1.hypot(self.b), a2.hypot(other.b));
        let hue = |a: f64, b: f64| if a == 0.0 && b == 0.0 { 0.0 } else { b.atan2(a).rem_euclid(TAU) };
        let (h1, h2) = (hue(a1, self.b), hue(a2, other.b));

        let is_gray = c1 * c2 == 0.0;
        let turn = match h2 - h1 {
            _ if is_gray => 0.0,
            d if d < -PI => d + TAU,
            d if d > PI => d - TAU,
            d => d,
        };
        let delta_h = 2.0 * (c1 * c2).sqrt() * (turn / 2.0).sin();
        let mean_h = match h1 + h2 {
            sum if is_gray => sum,
            sum if (h1 - h2).abs() <= PI => sum / 2.0,
            sum if sum < TAU => (sum + TAU) / 2.0,
            sum => (sum - TAU) / 2.0,
        };
        let mean_l = (self.l + other.l) / 2.0;
        let mean_c = (c1 + c2) / 2.0;

        let degrees = f64::to_radians;
        let t = 1.0 - 0.17 * (mean_h - degrees(30.0)).cos()
            + 0.24 * (2.0 * mean_h).cos()
            + 0.32 * (3.0 * mean_h + degrees(6.0)).cos()
            - 0.2 * (4.0 * mean_h - degrees(63.0)).cos();
        let theta = degrees(30.0) * (-((mean_h - degrees(275.0)) / degrees(25.0)).powi(2)).exp();
        let c7 = mean_c.powi(7);
        let rotation = -(2.0 * theta).sin() * 2.0 * (c7 / (c7 + pow_25_to_7)).sqrt();
        let l50 = (mean_l - 50.0).powi(2);
        let dl = (other.l - self.l) / (1.0 + 0.015 * l50 / (20.0 + l50).sqrt());
        let dc = (c2 - c1) / (1.0 + 0.045 * mean_c);
        let dh = delta_h / (1.0 + 0.015 * mean_c * t);
        (dl * dl + dc * dc + dh * dh + rotation * dc * dh).sqrt() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_color_distances() {
        // From the test data of the paper on CIEDE2000.
        let lab = |l, a, b| Lab { l, a, b };
        let near = |a: Lab, b: Lab, expected: f32| assert!((a.distance(&b) - expected).abs() < 1e-3);
        near(lab(50.0, 2.6772, -79.7751), lab(50.0, 0.0, -82.7485), 2.0425);
        near(lab(50.0, 2.5, 0.0), lab(73.0, 25.0, -18.0), 27.1492);
        near(lab(22.7233, 20.0904, -46.694), lab(23.0331, 14.973, -42.5619), 2.0373);
    }

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("#FF8000"), [255, 128, 0]);
        assert_eq!(parse_color("#FF800080"), [255, 128, 0]);
        assert_eq!(parse_color("#FF800000"), [255; 3]);
        assert_eq!(parse_color("red"), [0; 3]);
        assert_eq!(parse_color("#é8000"), [0; 3]);
    }
}
