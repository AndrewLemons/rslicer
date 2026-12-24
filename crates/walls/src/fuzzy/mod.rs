//! Fuzzy skin: walls that wobble at random or in ripples.

mod directions;
mod noise;

use rslicer_config::RegionConfig;
use rslicer_config::enums::{FuzzySkin, FuzzySkinMode};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, MultiPolygon, Path, PathClipper, Point, UNITS_PER_MM, carry, split_line};

use noise::{Noise, Random};

/// What is done to a wall. Regions with equal effects are treated as one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Effect {
    /// `None` for ripples.
    noise: Option<Noise>,
    /// In units.
    thickness: f64,
    point_distance: f64,
    mode: FuzzySkinMode,
    ripples: i32,
    /// Phase of the ripples on this layer in radians.
    phase: f64,
}

#[derive(Debug)]
struct FuzzyRegion {
    kind: FuzzySkin,
    effect: Effect,
    /// `None` if there is only one region.
    area: Option<MultiPolygon>,
}

/// Which walls are treated alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Class {
    outer: bool,
    hole: bool,
    closed: bool,
}

/// The fuzzy skin of a layer.
#[derive(Default)]
pub struct Fuzzy {
    regions: Vec<FuzzyRegion>,
    /// Where lines have something to lie on. `None` if everywhere.
    supported: Option<MultiPolygon>,
    /// Outer wall width in units.
    outer_width: f64,
    layer: u32,
    slice_z: f64,
    /// The narrowest line in terms of [`rslicer_print::Flow::spacing`], in units.
    min_width: f64,
    cache: Vec<(Class, Vec<(Effect, Option<PathClipper>)>)>,
}

/// What fuzzy skin needs to know about the layer.
pub struct Place<'a> {
    /// Counted from the bed.
    pub layer: u32,
    /// In mm.
    pub slice_z: f64,
    pub height: f64,
    /// In units.
    pub outer_width: f64,
    pub below: Option<&'a MultiPolygon>,
}

impl Fuzzy {
    /// `regions` are all that share walls, with their areas.
    // Orca: Feature/FuzzySkin/FuzzySkin.cpp::group_region_by_fuzzify
    pub fn new<'a>(
        regions: impl ExactSizeIterator<Item = (&'a RegionConfig, MultiPolygon)>,
        place: &Place<'_>,
    ) -> Self {
        let alone = regions.len() == 1;
        let regions: Vec<_> = regions
            .filter(|(config, _)| {
                let off = matches!(config.fuzzy.fuzzy_skin, FuzzySkin::PaintedOnly | FuzzySkin::Disabled);
                !off && (place.layer > 0 || config.fuzzy.fuzzy_skin_first_layer)
            })
            .map(|(config, area)| FuzzyRegion {
                kind: config.fuzzy.fuzzy_skin,
                effect: Effect::new(config, place.layer),
                area: (!alone).then(|| area.snug()),
            })
            .collect();
        if regions.is_empty() {
            return Self::default();
        }
        let thickness = regions.iter().map(|r| r.effect.thickness).fold(0.0, f64::max);
        Self {
            regions,
            supported: place.below.map(|below| below.offset(place.outer_width + thickness)),
            outer_width: place.outer_width,
            layer: place.layer,
            slice_z: place.slice_z,
            min_width: place.height * (1.0 - std::f64::consts::FRAC_PI_4) * 1.05 * UNITS_PER_MM,
            cache: Vec::new(),
        }
    }

    /// Whether outer walls around the outside, or around holes, can be fuzzy.
    pub fn affects(&self, hole: bool) -> bool {
        self.regions.iter().any(|r| r.kind.includes(true, hole))
    }

    // Orca: Feature/FuzzySkin/FuzzySkin.cpp::collect_merged_fuzzy_regions and restrict_to_supported
    fn effects(&self, class: Class) -> Vec<(Effect, Option<PathClipper>)> {
        let mut merged: Vec<(Effect, Option<MultiPolygon>)> = Vec::new();
        for region in self.regions.iter().filter(|r| r.kind.includes(class.outer, class.hole)) {
            // Lines in the middle of thin parts may run along the border.
            let margin = if class.closed { 0.0 } else { self.outer_width / 10.0 };
            let area = region.area.as_ref().map(|area| area.offset(margin));
            match merged.iter_mut().find(|(effect, _)| *effect == region.effect) {
                Some((_, known)) => {
                    *known = known.take().zip(area).map(|(a, b)| a.union(&b));
                }
                None => merged.push((region.effect, area)),
            }
        }
        // Where regions overlap, the last one counts.
        for i in 0..merged.len() {
            let (first, rest) = merged.split_at_mut(i + 1);
            if let Some(area) = &mut first[i].1 {
                for (_, other) in rest {
                    if let Some(other) = other {
                        *area = area.difference(other);
                    }
                }
            }
        }
        let clip = |(effect, area): (Effect, Option<MultiPolygon>)| {
            let area = match (area, &self.supported) {
                (Some(area), Some(supported)) => Some(area.intersection(supported)),
                (None, supported) => supported.clone(),
                (area, None) => area,
            };
            (effect, area.map(|area| area.path_clipper()))
        };
        merged.into_iter().map(clip).collect()
    }

    /// Changes a wall. A closed one repeats its first point at the end. Without widths only its course is changed.
    // Orca: Feature/FuzzySkin/FuzzySkin.cpp::apply_fuzzy_skin
    pub fn apply(
        &mut self,
        points: &mut Vec<Point>,
        mut widths: Option<&mut Vec<f32>>,
        inset: u32,
        hole: bool,
    ) {
        if self.regions.is_empty() || points.len() < 2 {
            return;
        }
        let closed = points[0] == points[points.len() - 1];
        let class = Class { outer: inset == 0, hole, closed };
        if !self.cache.iter().any(|(c, _)| *c == class) {
            self.cache.push((class, self.effects(class)));
        }
        let Some((_, effects)) = self.cache.iter_mut().find(|(c, _)| *c == class) else { return };
        let at = |v: i32| u64::from(v.cast_unsigned());
        let mut random =
            Random::new([u64::from(self.layer), at(points[0].x), at(points[0].y), points.len() as u64]);
        let pen = Pen { slice_z: self.slice_z, min_width: self.min_width };
        for (effect, clipper) in effects {
            let Some(clipper) = clipper else {
                pen.wobble(points, widths.as_deref_mut(), effect, &mut random);
                continue;
            };
            let n = if closed { points.len() - 1 } else { points.len() };
            let parts = split_line(clipper, &points[..n], closed);
            if parts.iter().all(|(.., inside)| !inside) {
                continue;
            }
            if parts.iter().all(|(.., inside)| *inside) {
                pen.wobble(points, widths.as_deref_mut(), effect, &mut random);
                continue;
            }
            let mut new_points = Vec::with_capacity(points.len());
            let mut new_widths = Vec::new();
            for (piece, mut part, inside) in parts {
                let mut part_widths = widths.as_ref().map(|widths| {
                    let wide: Vec<f64> = widths[..n].iter().map(|&w| f64::from(w)).collect();
                    carry(&piece, &part, &points[..n], &wide).into_iter().map(|w| w as f32).collect()
                });
                if inside {
                    pen.wobble(&mut part, part_widths.as_mut(), effect, &mut random);
                }
                let shared = usize::from(new_points.last() == part.first());
                new_points.extend_from_slice(&part[shared..]);
                if let Some(part_widths) = part_widths {
                    new_widths.extend_from_slice(&part_widths[shared..]);
                }
            }
            if closed && new_points.first() != new_points.last() {
                new_points.push(new_points[0]);
                new_widths.extend(new_widths.first().copied());
            }
            *points = new_points;
            if let Some(widths) = &mut widths {
                **widths = new_widths;
            }
        }
    }
}

trait Includes {
    fn includes(self, outer: bool, hole: bool) -> bool;
}

impl Includes for FuzzySkin {
    // Orca: Feature/FuzzySkin/FuzzySkin.cpp::should_fuzzify
    fn includes(self, outer: bool, hole: bool) -> bool {
        match self {
            Self::PaintedOnly | Self::Disabled => false,
            Self::External => outer && !hole,
            Self::Hole => outer && hole,
            Self::All => outer,
            Self::AllWalls => true,
        }
    }
}

impl Effect {
    fn new(config: &RegionConfig, layer: u32) -> Self {
        let fuzzy = &config.fuzzy;
        // Groups of layers have the same phase.
        let group = u32::try_from(fuzzy.fuzzy_skin_layers_between_ripple_offset).unwrap_or(0);
        let shift = f64::from(layer.checked_div(group).unwrap_or(0)) * fuzzy.fuzzy_skin_ripple_offset.0;
        Self {
            noise: Noise::new(config),
            thickness: fuzzy.fuzzy_skin_thickness * UNITS_PER_MM,
            point_distance: (fuzzy.fuzzy_skin_point_distance * UNITS_PER_MM).max(100.0),
            mode: fuzzy.fuzzy_skin_mode,
            ripples: fuzzy.fuzzy_skin_ripples_per_layer,
            phase: (shift / 100.0).rem_euclid(1.0) * std::f64::consts::TAU,
        }
    }
}

struct Pen {
    slice_z: f64,
    min_width: f64,
}

impl Pen {
    /// Replaces the points of a line by others that are off it. The ends of an open line stay.
    // Orca: Feature/FuzzySkin/FuzzySkin.cpp::fuzzy_polyline and fuzzy_extrusion_line, and their versions for ripples
    fn wobble(
        &self,
        points: &mut Vec<Point>,
        widths: Option<&mut Vec<f32>>,
        effect: &Effect,
        random: &mut Random,
    ) {
        let closed = points[0] == points[points.len() - 1];
        let length = Path::new(points).length();
        if length < 1.0 || (effect.noise.is_none() && effect.ripples <= 0) {
            return;
        }
        let anchor = if effect.noise.is_none() { ripple_anchor(points) } else { 0.0 };
        let mut new_points = Vec::with_capacity((length / effect.point_distance) as usize + 2);
        let mut new_widths = Vec::new();
        if !closed {
            new_points.push(points[0]);
            new_widths.extend(widths.as_ref().map(|w| w[0]));
        }
        let mut next = match effect.noise {
            Some(_) => random.next() * effect.point_distance * 0.375,
            None => 0.0,
        };
        let mut start = 0.0;
        for i in 1..points.len() {
            let (a, b) = (points[i - 1].as_f64(), points[i].as_f64());
            let segment = a.distance(b);
            let along = (b - a) / segment.max(1e-9);
            let width = widths.as_ref().map(|w| f64::from(w[i]));
            while next < start + segment {
                let p = a + along * (next - start);
                let push = match effect.noise {
                    Some(noise) => {
                        let mm = p / UNITS_PER_MM;
                        effect.thickness * noise.at([mm.x, mm.y, self.slice_z], random)
                    }
                    None => {
                        let turns = f64::from(effect.ripples) * (next - anchor) / length;
                        effect.thickness * (turns * std::f64::consts::TAU + effect.phase).sin()
                    }
                };
                // Ripples and lines of constant width only move.
                let mode = if effect.noise.is_none() { FuzzySkinMode::Displacement } else { effect.mode };
                let (push, width) = match (width, mode) {
                    (None, _) => (push, None),
                    (Some(width), FuzzySkinMode::Displacement) => (push, Some(width)),
                    (Some(width), mode) => {
                        let new = (width + push + self.min_width).max(self.min_width);
                        let push = if mode == FuzzySkinMode::Combined { (new - width) / 2.0 } else { 0.0 };
                        (push, Some(new))
                    }
                };
                new_points.push(Point::from_f64(p + along.perp() * push));
                new_widths.extend(width.map(|w| w as f32));
                next += match effect.noise {
                    Some(_) => effect.point_distance * (0.75 + 0.5 * random.next()),
                    None => effect.point_distance,
                };
            }
            start += segment;
        }
        if closed {
            if new_points.len() < 3 {
                return;
            }
            new_points.push(new_points[0]);
            new_widths.extend(new_widths.first().copied());
        } else {
            new_points.push(points[points.len() - 1]);
            new_widths.extend(widths.as_ref().map(|w| w[points.len() - 1]));
        }
        *points = new_points;
        if let Some(widths) = widths {
            *widths = new_widths;
        }
    }
}

/// How far along the line the ripples begin, so that those of all layers line up: where it crosses the X axis furthest to
/// the left.
// Orca: Feature/FuzzySkin/FuzzySkin.cpp::ripple_anchor_arc_mm
fn ripple_anchor(points: &[Point]) -> f64 {
    let mut leftmost: Option<(f64, f64)> = None;
    let mut nearest = (f64::INFINITY, 0.0);
    let mut start = 0.0;
    for pair in points.windows(2) {
        let [a, b]: [DVec2; 2] = [pair[0].as_f64(), pair[1].as_f64()];
        let length = a.distance(b);
        if a.y.min(b.y) <= 0.0 && a.y.max(b.y) >= 0.0 {
            let t = if a.y == b.y { 0.0 } else { a.y / (a.y - b.y) };
            let x = a.x + t * (b.x - a.x);
            if leftmost.is_none_or(|(known, _)| x < known) {
                leftmost = Some((x, start + t * length));
            }
        }
        if a.y.abs() < nearest.0 {
            nearest = (a.y.abs(), start);
        }
        start += length;
    }
    leftmost.unwrap_or(nearest).1
}

#[cfg(test)]
mod tests {
    use rslicer_config::enums::FuzzyNoise;
    use rslicer_geometry::{Polygon, Rect, Ring, units_to_mm};

    use super::*;

    fn config(noise: FuzzyNoise) -> RegionConfig {
        let mut config = RegionConfig::default();
        config.fuzzy.fuzzy_skin = FuzzySkin::External;
        config.fuzzy.fuzzy_skin_noise_type = noise;
        config.fuzzy.fuzzy_skin_thickness = 0.3;
        config.fuzzy.fuzzy_skin_point_distance = 0.8;
        config
    }

    const PLACE: Place<'_> =
        Place { layer: 5, slice_z: 1.1, height: 0.2, outer_width: 45_000.0, below: None };

    fn square() -> Vec<Point> {
        let square: Polygon =
            Rect::new(Point::new(-1_000_000, -1_000_000), Point::new(1_000_000, 1_000_000)).into();
        square.iter().chain(square.first()).copied().collect()
    }

    fn fuzz(config: &RegionConfig, place: &Place<'_>, hole: bool) -> Vec<Point> {
        let mut points = square();
        Fuzzy::new([(config, MultiPolygon::default())].into_iter(), place).apply(&mut points, None, 0, hole);
        points
    }

    #[test]
    fn walls_stay_within_the_thickness() {
        for noise in [FuzzyNoise::Classic, FuzzyNoise::Perlin, FuzzyNoise::Ripple] {
            let points = fuzz(&config(noise), &PLACE, false);
            assert_eq!(points[0], points[points.len() - 1]);
            assert!((90..=115).contains(&points.len()), "{}", points.len());
            let outline = square();
            let outline = Ring::new(&outline[..4]);
            let distance = |p: &Point| outline.closest_point(*p).unwrap().1.distance(*p);
            let furthest = points.iter().map(distance).fold(0.0, f64::max);
            assert!((5_000.0..=30_001.0).contains(&furthest), "{noise:?} {furthest}");
            assert_eq!(points, fuzz(&config(noise), &PLACE, false), "the same every time");
        }
    }

    #[test]
    fn only_chosen_walls_are_fuzzy() {
        assert_eq!(fuzz(&config(FuzzyNoise::Classic), &PLACE, true), square());
        assert_eq!(fuzz(&config(FuzzyNoise::Classic), &Place { layer: 0, ..PLACE }, false), square());
    }

    #[test]
    fn unsupported_parts_stay_smooth() {
        let below = MultiPolygon::from_iter([rslicer_geometry::ExPolygon::from(Polygon::from(Rect::new(
            Point::new(-1_000_000, -1_000_000),
            Point::new(0, 1_000_000),
        )))
        .as_ref()]);
        let points = fuzz(&config(FuzzyNoise::Classic), &Place { below: Some(&below), ..PLACE }, false);
        assert!(points.contains(&Point::new(1_000_000, 1_000_000)));
        assert!(!points.contains(&Point::new(-1_000_000, -1_000_000)));
        assert!(points.len() > 40 && points[0] == points[points.len() - 1]);
    }

    #[test]
    fn width_varies_with_the_mode() {
        let mut config = config(FuzzyNoise::Classic);
        config.fuzzy.fuzzy_skin_mode = FuzzySkinMode::Extrusion;
        let mut points = square();
        let mut widths = vec![40_000.0; 5];
        let mut fuzzy = Fuzzy::new([(&config, MultiPolygon::default())].into_iter(), &PLACE);
        fuzzy.apply(&mut points, Some(&mut widths), 0, false);
        assert_eq!(points.len(), widths.len());
        assert!(widths.iter().any(|w| *w > 50_000.0) && widths.iter().any(|w| *w < 30_000.0));
        assert!(points.iter().all(|p| p.x.abs().max(p.y.abs()) >= 999_999));
        assert!(units_to_mm(points[0].x).abs() <= 10.0);
    }

    // Orca: test_arachne_walls.cpp, "Fuzzy skin extrusion width is floored at the minimum the flow accepts"
    #[test]
    fn widths_stay_printable() {
        let noises = [
            FuzzyNoise::Classic,
            FuzzyNoise::Perlin,
            FuzzyNoise::Billow,
            FuzzyNoise::RidgedMulti,
            FuzzyNoise::Voronoi,
        ];
        for noise in noises {
            for mode in [FuzzySkinMode::Displacement, FuzzySkinMode::Extrusion, FuzzySkinMode::Combined] {
                let mut config = config(noise);
                config.fuzzy.fuzzy_skin_mode = mode;
                config.fuzzy.fuzzy_skin_thickness = 1.26;
                config.fuzzy.fuzzy_skin_point_distance = 0.3;
                let (mut points, mut widths) = (square(), vec![42_000.0; 5]);
                let mut fuzzy = Fuzzy::new([(&config, MultiPolygon::default())].into_iter(), &PLACE);
                fuzzy.apply(&mut points, Some(&mut widths), 0, false);
                assert!(points.len() > 100);
                let narrowest = widths.iter().copied().fold(f32::MAX, f32::min);
                if mode == FuzzySkinMode::Displacement {
                    assert_eq!(narrowest, 42_000.0);
                } else {
                    assert!(narrowest > 0.0 && narrowest < 42_000.0, "{noise:?} {mode:?}: {narrowest}");
                }
            }
        }
    }
}
