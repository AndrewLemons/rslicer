//! How much filament to purge when the nozzle changes colour.

use std::sync::OnceLock;

use rslicer_config::enums::{ExtruderType, NozzleVolumeType};
use rslicer_config::variants::{Columns, Table, variant_name};
use rslicer_config::{List, Lookup, keys};

/// Supports must not take on the colour, or weaken, what they were printed after.
const TO_SUPPORT: i32 = 230;
const FROM_SUPPORT: i32 = 700;
const MAX: i32 = 20_000;

/// The purge volumes in mm³ for each nozzle, from each filament, to each filament of a full config, as in
/// `flush_volumes_matrix`.
///
/// Orca: OrcaSlicer.cpp::CLI::run, Plater.cpp::Sidebar::auto_calc_flushing_volumes_internal
pub fn flush_matrix(config: &impl Lookup) -> List<f64> {
    let colors = Colors::new(config);
    let nozzles = config.get(keys::NOZZLE_DIAMETER).map_or(1, |list| list.len().max(1));
    let is_support = config.get(keys::FILAMENT_IS_SUPPORT).unwrap_or_default();
    let is_support = |filament: usize| is_support.get(filament).copied().unwrap_or(false);
    let is_mixed = config.get(keys::FILAMENT_IS_MIXED).unwrap_or_default();
    let is_mixed = |filament: usize| is_mixed.get(filament).copied().unwrap_or(false);
    let datasets = config.get_or_default(keys::NOZZLE_FLUSH_DATASET);

    let mut matrix = Vec::with_capacity(nozzles * colors.0.len() * colors.0.len());
    for nozzle in 0..nozzles {
        let slot = printer_slot(config, nozzle);
        let data = Dataset::of(datasets.get(slot).copied().unwrap_or(0));
        for from in 0..colors.0.len() {
            let residue = residue(config, slot, from);
            for to in 0..colors.0.len() {
                // Mixed filaments are printed as their components, and never flushed themselves.
                let volume = if from == to || is_mixed(from) || is_mixed(to) {
                    0
                } else if is_support(to) {
                    TO_SUPPORT
                } else {
                    let pairs = colors.0[from].iter().flat_map(|a| colors.0[to].iter().map(move |b| (a, b)));
                    let volume = pairs.map(|(a, b)| data.volume(*a, *b, residue)).max().unwrap_or(0);
                    if is_support(from) { volume.max(FROM_SUPPORT) } else { volume }
                };
                matrix.push(f64::from(volume));
            }
        }
    }
    matrix.into()
}

/// Where the settings of the printer for the variant of a mounted nozzle are.
fn printer_slot(config: &impl Lookup, nozzle: usize) -> usize {
    let types = config.get_or_default(keys::EXTRUDER_TYPE);
    let volumes = config.get_or_default(keys::NOZZLE_VOLUME_TYPE);
    let kind = types.get(nozzle).or(types.first()).copied().unwrap_or(ExtruderType::DirectDrive);
    let volume = volumes.get(nozzle).or(volumes.first()).copied().unwrap_or(NozzleVolumeType::Standard);
    let name = variant_name(kind, volume).unwrap_or_default();
    Columns::of(config, Table::Printer).find(Some(nozzle as i32 + 1), &name).unwrap_or(0)
}

/// The filament that stays in the nozzle when it is cut.
///
/// Orca: Plater.cpp::get_min_flush_volumes
fn residue(config: &impl Lookup, slot: usize, filament: usize) -> i32 {
    /// `enable_long_retraction_when_cut`: filaments decide.
    const FILAMENT_DECIDES: i32 = 2;
    fn at<T: Copy>(list: &[Option<T>], index: usize) -> Option<T> {
        list.get(index).or(list.first()).copied().flatten()
    }
    let first = |filament: usize| {
        let owners = config.get(keys::FILAMENT_SELF_INDEX).unwrap_or_default();
        owners.iter().position(|owner| *owner == filament as i32 + 1).unwrap_or(filament)
    };
    let level = config.get_or_default(keys::ENABLE_LONG_RETRACTION_WHEN_CUT);
    let printer_retracts = {
        let list = config.get_or_default(keys::LONG_RETRACTIONS_WHEN_CUT);
        level != 0 && list.get(slot).or(list.first()).copied().unwrap_or(false)
    };
    let printer_length = {
        let list = config.get_or_default(keys::RETRACTION_DISTANCES_WHEN_CUT);
        list.get(slot).or(list.first()).copied().unwrap_or(18.0)
    };
    let retracts = match config.value(keys::FILAMENT_LONG_RETRACTIONS_WHEN_CUT.id) {
        Some(rslicer_config::Value::Bools(list)) => at(list, first(filament)),
        _ => Some(false),
    };
    let length = match config.value(keys::FILAMENT_RETRACTION_DISTANCES_WHEN_CUT.id) {
        Some(rslicer_config::Value::Floats(list)) => at(list, first(filament)),
        _ => None,
    };
    let retraction = match retracts {
        Some(false) => 0.0,
        Some(true) if level == FILAMENT_DECIDES => length.unwrap_or(printer_length),
        _ if printer_retracts => printer_length,
        _ => 0.0,
    };
    let volumes = config.get_or_default(keys::NOZZLE_VOLUME);
    let nozzle = volumes.get(slot).or(volumes.first()).copied().unwrap_or(0.0).trunc();
    (nozzle - std::f64::consts::PI * 1.75 * 1.75 / 4.0 * retraction.trunc()) as i32
}

type Rgb = [u8; 3];

/// The colours of each filament, of which some have several.
struct Colors(Vec<Vec<Rgb>>);

impl Colors {
    fn new(config: &impl Lookup) -> Self {
        let single = config.get(keys::FILAMENT_COLOUR).unwrap_or_default();
        let multi = config.get(keys::FILAMENT_MULTI_COLOUR).unwrap_or_default();
        let colors = single.iter().enumerate().map(|(i, color)| {
            let many = multi.get(i).map(|list| list.split_ascii_whitespace()).into_iter().flatten();
            let many: Vec<_> = many.map(parse_color).collect();
            if many.len() > 1 { many } else { vec![parse_color(color)] }
        });
        Self(colors.collect())
    }
}

/// Reads `#RRGGBB` or `#RRGGBBAA`. Clear filament counts as white, and nonsense as black.
fn parse_color(text: &str) -> Rgb {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 || d.len() == 8);
    let Some(value) = digits.and_then(|d| u32::from_str_radix(d, 16).ok()) else { return [0; 3] };
    match digits.map(str::len) {
        Some(8) if value & 0xff == 0 => [255; 3],
        Some(8) => [(value >> 24) as u8, (value >> 16) as u8, (value >> 8) as u8],
        _ => [(value >> 16) as u8, (value >> 8) as u8, value as u8],
    }
}

/// Measured volumes for one type of nozzle.
#[derive(Debug)]
struct Dataset {
    id: i32,
    colors: Vec<(Rgb, Lab)>,
    volumes: Vec<(Rgb, Rgb, f32)>,
}

impl Dataset {
    fn of(id: i32) -> &'static Self {
        static SETS: OnceLock<[Dataset; 4]> = OnceLock::new();
        let sets = SETS.get_or_init(|| {
            [
                Dataset::parse(0, include_str!("../data/flush/flush_data_standard.txt")),
                Dataset::parse(1, include_str!("../data/flush/flush_data_dual_standard.txt")),
                Dataset::parse(2, include_str!("../data/flush/flush_data_dual_highflow.txt")),
                // Without measurements the formula decides.
                Dataset { id: 3, colors: Vec::new(), volumes: Vec::new() },
            ]
        });
        &sets[usize::try_from(id).map_or(3, |id| id.min(3))]
    }

    /// Two headings, each followed by its data: the colours, and triples of from, to and volume.
    fn parse(id: i32, text: &str) -> Self {
        let mut lines = text.lines().skip(1);
        let colors = lines.next().unwrap_or_default().split_ascii_whitespace().map(parse_color);
        let colors = colors.map(|color| (color, Lab::new(color))).collect();
        let volumes = lines.skip(1).filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let (from, to) = (fields.next()?, fields.next()?);
            Some((parse_color(from), parse_color(to), fields.next()?.parse().ok()?))
        });
        Self { id, colors, volumes: volumes.collect() }
    }

    fn measured(&self, from: Rgb, to: Rgb) -> Option<f32> {
        /// Colours closer than this look the same.
        const TOLERANCE: f32 = 5.0;
        let similar = |color: Rgb| {
            let lab = Lab::new(color);
            self.colors.iter().find(|(_, known)| known.distance(&lab) <= TOLERANCE).map(|(known, _)| *known)
        };
        let (from, to) = (similar(from)?, similar(to)?);
        self.volumes.iter().find(|(a, b, _)| *a == from && *b == to).map(|(.., volume)| *volume)
    }

    /// Orca: FlushVolCalc.cpp::FlushVolCalculator::calc_flush_vol
    fn volume(&self, from: Rgb, to: Rgb, residue: i32) -> i32 {
        let volume = match self.measured(from, to) {
            Some(volume) if self.id != 0 => return (volume as i32).min(MAX),
            Some(volume) => volume.trunc(),
            None => estimate(from, to).trunc(),
        };
        // The reference means to compare brightness, but mixes up the ranges 0..1 and 0..255. It comes down to this.
        let to_black =
            luminance(from.map(f32::from)) > 180.0 / 255.0 && luminance(to.map(f32::from)) < 75.0 / 255.0;
        let volume = if self.id != 0 && to_black { (f64::from(volume) * 1.3) as f32 } else { volume };
        ((volume + residue as f32) as i32).min(MAX)
    }
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    (f64::from(r) * 0.3 + f64::from(g) * 0.59 + f64::from(b) * 0.11) as f32
}

/// The volume for colours without measurements.
///
/// Orca: FlushVolCalc.cpp::FlushVolCalculator::calc_flush_vol_rgb
fn estimate(from: Rgb, to: Rgb) -> f32 {
    let radians = |degrees: f32| (f64::from(degrees / 180.0) * std::f64::consts::PI) as f32;
    let (from, to) = (from.map(|v| f32::from(v) / 255.0), to.map(|v| f32::from(v) / 255.0));
    let [from_hue, from_saturation, from_value] = hsv(from);
    let [to_hue, to_saturation, to_value] = hsv(to);
    let vector = |hue: f32, length: f32| (radians(hue).cos() * length, radians(hue).sin() * length);
    let (ax, ay) = vector(from_hue, from_saturation * from_value);
    let (bx, by) = vector(to_hue, to_saturation * to_value);
    let mut distance = ((ax - bx) * (ax - bx) + (ay - by) * (ay - by)).sqrt().min(1.2);

    // A trace of dark filament shows in a bright one, but not the other way round.
    let (from_luminance, to_luminance) = (luminance(from), luminance(to));
    let brightness = if to_luminance >= from_luminance {
        (to_luminance - from_luminance).powf(0.7) * 560.0
    } else {
        let value = (0.67 * f64::from(to_value) + 0.33 * f64::from(from_value)) as f32;
        distance = distance.min(value);
        (from_luminance - to_luminance) * 80.0
    };
    let hue = 230.0 * distance;
    let sum = hue * hue + brightness * brightness - 2.0 * hue * brightness * radians(120.0).cos();
    sum.sqrt().max(60.0)
}

/// Orca: ColorSpaceConvert.cpp::RGB2HSV
fn hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let hue = if delta < 0.001 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    [hue, if max < 0.001 { 0.0 } else { delta / max }, max]
}

#[derive(Clone, Copy, Debug)]
struct Lab {
    l: f64,
    a: f64,
    b: f64,
}

impl Lab {
    /// Orca: FlushVolPredictor.cpp::RGB2LAB
    fn new(color: Rgb) -> Self {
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

    /// CIEDE2000.
    fn distance(&self, other: &Self) -> f32 {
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
    use rslicer_config::DynamicConfig;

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

    #[test]
    fn supports_and_mixed_filaments_are_special() {
        let mut config = DynamicConfig::new();
        let colors = ["#000000", "#FFFFFF", "#C12E1F", "#FFFFFF"];
        config.set(keys::FILAMENT_COLOUR, colors.into_iter().map(Into::into).collect());
        config.set(keys::FILAMENT_IS_SUPPORT, [false, true, false, false].into());
        config.set(keys::FILAMENT_IS_MIXED, [false, false, false, true].into());
        config.set(keys::NOZZLE_VOLUME, [107.0].into());
        let matrix = flush_matrix(&config);
        let at = |from: usize, to: usize| matrix[from * 4 + to];
        assert_eq!(at(0, 0), 0.0);
        assert_eq!(at(0, 1), 230.0);
        assert_eq!(at(1, 0), 700.0);
        assert_eq!(at(0, 3), 0.0);
        // Measured, plus what is left in the nozzle.
        assert_eq!(at(2, 0), 26.0 + 107.0);
    }
}
