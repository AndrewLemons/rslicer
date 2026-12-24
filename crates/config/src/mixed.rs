//! Mixed filaments: slots that no nozzle carries, printed by alternating thin sublayers of real filaments.
//!
//! Orca: FilamentMixer.cpp

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use rslicer_compat::{fixed, parse_f64_prefix, parse_i64_prefix};

use crate::dynamic::{DynamicConfig, Lookup};
use crate::keys;
use crate::print::Mixing;
use crate::validate::{Invalid, Reason};
use crate::value::List;

/// The share of a component stays within these limits, so that no nozzle runs dry.
pub const SHARE_LIMITS: (f64, f64) = (0.1, 0.9);

/// The filament slots of a project, as far as mixing goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixedFilaments {
    is_mixed: List<bool>,
    components: List<Arc<str>>,
    shares: List<Arc<str>>,
    is_gradient: List<bool>,
    ranges: List<Arc<str>>,
    curves: List<Arc<str>>,
}

impl From<&Mixing> for MixedFilaments {
    fn from(config: &Mixing) -> Self {
        Self {
            is_mixed: config.filament_is_mixed.clone(),
            components: config.filament_mixed_components.clone(),
            shares: config.filament_mixed_sublayer_ratios.clone(),
            is_gradient: config.filament_mixed_gradient.clone(),
            ranges: config.filament_mixed_gradient_range.clone(),
            curves: config.filament_mixed_gradient_curve.clone(),
        }
    }
}

impl MixedFilaments {
    pub fn of(config: &impl Lookup) -> Self {
        Self {
            is_mixed: config.get(keys::FILAMENT_IS_MIXED).unwrap_or_default(),
            components: config.get(keys::FILAMENT_MIXED_COMPONENTS).unwrap_or_default(),
            shares: config.get(keys::FILAMENT_MIXED_SUBLAYER_RATIOS).unwrap_or_default(),
            is_gradient: config.get(keys::FILAMENT_MIXED_GRADIENT).unwrap_or_default(),
            ranges: config.get(keys::FILAMENT_MIXED_GRADIENT_RANGE).unwrap_or_default(),
            curves: config.get(keys::FILAMENT_MIXED_GRADIENT_CURVE).unwrap_or_default(),
        }
    }

    pub fn any(&self) -> bool {
        self.is_mixed.contains(&true)
    }

    /// Whether the filament with this index is mixed.
    pub fn is_mixed(&self, filament: usize) -> bool {
        self.is_mixed.get(filament) == Some(&true)
    }

    fn mixed(&self) -> impl Iterator<Item = usize> {
        (0..self.is_mixed.len()).filter(|i| self.is_mixed[*i])
    }

    /// The numbers, counted from one, of a slot's components. Zero is a component that was deleted.
    fn component_numbers(&self, filament: usize) -> Vec<u32> {
        parse_components(self.components.get(filament).map_or("", |s| s))
    }

    /// The indices of the filaments that a mixed one consists of.
    pub fn components(&self, filament: usize) -> Vec<usize> {
        self.component_numbers(filament).iter().filter(|c| **c > 0).map(|c| *c as usize - 1).collect()
    }

    /// The shares of the components; they add up to one.
    pub fn shares(&self, filament: usize) -> Vec<f64> {
        parse_shares(self.shares.get(filament).map_or("", |s| s), self.component_numbers(filament).len())
    }

    /// The filaments that nozzles have to carry to print `filaments`, sorted.
    ///
    /// Orca: FilamentMixer.cpp::expand_mixed_filaments
    pub fn expand(&self, filaments: impl IntoIterator<Item = usize>) -> Vec<usize> {
        let mut out = BTreeSet::new();
        for filament in filaments {
            if self.is_mixed(filament) && filament < self.components.len() {
                out.extend(self.components(filament));
            } else {
                out.insert(filament);
            }
        }
        out.into_iter().collect()
    }

    /// The mixed slots that refer to filaments the project does not have.
    ///
    /// Orca: FilamentMixer.cpp::check_mixed_filament_integrity
    pub fn broken(&self, real_filaments: usize) -> Vec<usize> {
        let is_broken = |slot: &usize| {
            let components = self.component_numbers(*slot);
            components.len() < 2 || components.iter().any(|c| *c < 1 || *c as usize > real_filaments)
        };
        self.mixed().filter(is_broken).collect()
    }

    /// The mixed slots whose components are of different types, as named by
    /// [`filament_type`](crate::queries::filament_type).
    ///
    /// Orca: FilamentMixer.cpp::check_mixed_filament_type_consistency
    pub fn with_different_types(&self, types: &[impl AsRef<str>]) -> Vec<usize> {
        let differs = |slot: &usize| {
            let components = self.components(*slot);
            let mut types = components.iter().filter_map(|c| types.get(*c)).map(AsRef::as_ref);
            types.next().is_some_and(|first| types.any(|t| t != first))
        };
        self.mixed().filter(differs).collect()
    }

    /// The slot that blends `components`, counted from one, in the ratio of `weights` at all heights.
    ///
    /// Orca: FilamentMixer.cpp::find_fixed_mixed_filament
    pub fn find(&self, components: &[u32], weights: &[u32]) -> Option<usize> {
        let (components, shares) = (format_components(components), format_shares(weights));
        self.mixed().find(|i| {
            self.is_gradient.get(*i) != Some(&true)
                && self.components.get(*i).is_some_and(|c| **c == *components)
                && self.shares.get(*i).is_some_and(|s| **s == *shares)
        })
    }

    /// How a gradient slot shifts its shares over the height; `None` for a fixed ratio.
    ///
    /// Orca: ToolOrdering.cpp::resolve_mixed_filaments
    pub fn gradient(&self, filament: usize) -> Option<Gradient> {
        let is_gradient = self.is_mixed(filament) && self.is_gradient.get(filament) == Some(&true);
        if !is_gradient || self.component_numbers(filament).len() != 2 {
            return None;
        }
        let curve = self.curves.get(filament).and_then(|c| GradientCurve::parse(c));
        let range = self.ranges.get(filament).and_then(|r| parse_range(r));
        Some(match (curve, range) {
            (Some(curve), _) => Gradient::Curve(curve),
            (None, range) => {
                let (from, to) = range.unwrap_or(SHARE_LIMITS);
                Gradient::Linear { from, to }
            }
        })
    }

    /// Orca: FilamentMixer.cpp::validate_mixed_filament_params
    pub fn validate(&self) -> Vec<Invalid> {
        let mut errors = Vec::new();
        let is_set = |list: &[Arc<str>]| list.iter().any(|s| !s.is_empty());
        let any_gradient = self.is_gradient.contains(&true);
        if !self.any() {
            if is_set(&self.components) || is_set(&self.shares) || any_gradient {
                errors.push(Invalid::new(keys::FILAMENT_IS_MIXED, Reason::NoMixedFilament));
            }
            return errors;
        }

        let slots = self.is_mixed.len();
        let any_curve = is_set(&self.curves);
        for (id, len, used) in [
            (keys::FILAMENT_MIXED_COMPONENTS.id, self.components.len(), true),
            (keys::FILAMENT_MIXED_SUBLAYER_RATIOS.id, self.shares.len(), true),
            (keys::FILAMENT_MIXED_GRADIENT.id, self.is_gradient.len(), any_gradient),
            (keys::FILAMENT_MIXED_GRADIENT_RANGE.id, self.ranges.len(), any_gradient),
            (keys::FILAMENT_MIXED_GRADIENT_CURVE.id, self.curves.len(), any_curve),
        ] {
            if used && len != slots {
                errors.push(Invalid::new(id, Reason::SlotCount { found: len, expected: slots }));
            }
        }

        let real = self.is_mixed.iter().filter(|m| !**m).count();
        for slot in self.mixed() {
            let mut fail = |id, problem| {
                errors.push(Invalid::new(id, Reason::MixedSlot { slot: slot + 1, problem }));
            };
            let text = |list: &List<Arc<str>>| list.get(slot).cloned().unwrap_or_default();
            let components = match strict_components(&text(&self.components)) {
                Ok(components) => components,
                Err(problem) => {
                    fail(keys::FILAMENT_MIXED_COMPONENTS.id, problem);
                    continue;
                }
            };
            let problem = components.iter().find_map(|c| match *c as usize {
                c if c > real => Some(MixProblem::ComponentOutOfRange { component: c, max: real }),
                c if c == slot + 1 => Some(MixProblem::RefersToItself),
                c if self.is_mixed(c - 1) => Some(MixProblem::ComponentIsMixed(c)),
                _ => None,
            });
            if let Some(problem) = problem {
                fail(keys::FILAMENT_MIXED_COMPONENTS.id, problem);
            }
            if let Err(problem) = strict_shares(&text(&self.shares), components.len()) {
                fail(keys::FILAMENT_MIXED_SUBLAYER_RATIOS.id, problem);
            }
            if self.is_gradient.get(slot) != Some(&true) {
                continue;
            }
            if components.len() != 2 {
                fail(keys::FILAMENT_MIXED_GRADIENT.id, MixProblem::GradientNeedsTwo);
            }
            let range = text(&self.ranges);
            if !range.is_empty() && parse_range(&range).is_none() {
                fail(keys::FILAMENT_MIXED_GRADIENT_RANGE.id, MixProblem::BadRange);
            }
            let curve = text(&self.curves);
            if !curve.is_empty() && GradientCurve::parse(&curve).is_none() {
                fail(keys::FILAMENT_MIXED_GRADIENT_CURVE.id, MixProblem::BadCurve);
            }
        }
        errors
    }
}

/// What is wrong with a mixed slot.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MixProblem {
    #[error("empty component list")]
    NoComponents,
    #[error("invalid component index \"{0}\"")]
    BadComponent(String),
    #[error("at least 2 components required (got {0})")]
    TooFewComponents(usize),
    #[error("duplicate component index {0}")]
    DuplicateComponent(u32),
    #[error("component {component} out of range (max physical filament index is {max})")]
    ComponentOutOfRange { component: usize, max: usize },
    #[error("cannot reference itself as a component")]
    RefersToItself,
    #[error("component {0} references a mixed filament slot")]
    ComponentIsMixed(usize),
    #[error("ratio must be a positive number (got \"{0}\")")]
    BadShare(String),
    #[error("the ratio count must match the component count: expected {expected}, got {found}")]
    ShareCount { expected: usize, found: usize },
    #[error("gradient requires exactly 2 components")]
    GradientNeedsTwo,
    #[error("expected start and end ratios between 0 and 1, e.g. \"0.10,0.90\"")]
    BadRange,
    #[error("invalid curve (need at least 2 valid control points)")]
    BadCurve,
}

/// Reads component numbers, skipping what is not one.
fn parse_components(text: &str) -> Vec<u32> {
    text.split(',').filter_map(|t| parse_i64_prefix(t)?.0.try_into().ok()).collect()
}

/// The text form of component numbers, counted from one.
pub fn format_components(components: &[u32]) -> String {
    components.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

/// Reads shares and scales them to a sum of one. Equal shares if they do not fit the number of components.
fn parse_shares(text: &str, components: usize) -> Vec<f64> {
    let shares: Vec<f64> =
        text.split(',').filter_map(|t| Some(parse_f64_prefix(t)?.0)).filter(|v| *v > 0.0).collect();
    if shares.len() != components {
        return vec![1.0 / components as f64; components];
    }
    let sum: f64 = shares.iter().sum();
    shares.iter().map(|v| v / sum).collect()
}

/// The text form of the shares given by `weights`.
pub fn format_shares(weights: &[u32]) -> String {
    let sum: u32 = weights.iter().sum();
    let sum = if sum == 0 { 100 } else { sum };
    weights.iter().map(|w| fixed(*w as f64 / sum as f64, 4).to_string()).collect::<Vec<_>>().join(",")
}

fn strict_components(text: &str) -> Result<Vec<u32>, MixProblem> {
    if text.is_empty() {
        return Err(MixProblem::NoComponents);
    }
    let mut out = Vec::new();
    for item in text.split(',') {
        let number = parse_i64_prefix(item).and_then(|(v, _)| u32::try_from(v).ok()).filter(|v| *v >= 1);
        let number = number.ok_or_else(|| MixProblem::BadComponent(item.to_owned()))?;
        if out.contains(&number) {
            return Err(MixProblem::DuplicateComponent(number));
        }
        out.push(number);
    }
    if out.len() < 2 { Err(MixProblem::TooFewComponents(out.len())) } else { Ok(out) }
}

fn strict_shares(text: &str, components: usize) -> Result<(), MixProblem> {
    if text.is_empty() {
        return Ok(());
    }
    if let Some(bad) = text.split(',').find(|t| parse_f64_prefix(t).is_none_or(|(v, _)| v <= 0.0)) {
        return Err(MixProblem::BadShare(bad.to_owned()));
    }
    let found = text.split(',').count();
    if found != components { Err(MixProblem::ShareCount { expected: components, found }) } else { Ok(()) }
}

fn parse_range(text: &str) -> Option<(f64, f64)> {
    let (from, to) = text.split_once(',')?;
    let read = |t| parse_f64_prefix(t).map(|(v, _)| v).filter(|v| *v > 0.0 && *v < 1.0);
    Some((read(from)?, read(to)?))
}

/// Updates the mixed slots after the filament with index `deleted` is gone. Slots that used it are left with a hole,
/// see [`MixedFilaments::broken`].
///
/// Orca: FilamentMixer.cpp::remap_mixed_components_on_delete
pub fn forget_filament(config: &mut DynamicConfig, deleted: usize) {
    let mixed = MixedFilaments::of(config);
    let deleted = deleted as u32 + 1;
    let renumbered = mixed.components.iter().enumerate().map(|(slot, text)| {
        if !mixed.is_mixed(slot) || text.is_empty() {
            return text.clone();
        }
        let renumber = |c: u32| match c {
            c if c == deleted => 0,
            c if c > deleted => c - 1,
            c => c,
        };
        let components: Vec<_> = mixed.component_numbers(slot).into_iter().map(renumber).collect();
        format_components(&components).into()
    });
    if mixed.any() {
        config.set(keys::FILAMENT_MIXED_COMPONENTS, renumbered.collect());
    }
}

/// Clears curves that make no sense. Old versions cut curves apart when they saved the last used settings.
///
/// Orca: FilamentMixer.cpp::sanitize_mixed_gradient_curve_array
pub fn clear_broken_curves(config: &mut DynamicConfig) {
    let Some(curves) = config.get(keys::FILAMENT_MIXED_GRADIENT_CURVE) else { return };
    let is_broken = |c: &Arc<str>| !c.is_empty() && GradientCurve::parse(c).is_none();
    if curves.iter().any(is_broken) {
        let healed = curves.iter().map(|c| if is_broken(c) { "".into() } else { c.clone() });
        config.set(keys::FILAMENT_MIXED_GRADIENT_CURVE, healed.collect());
    }
}

/// The share of the first of two components over the height of an object.
#[derive(Clone, Debug, PartialEq)]
pub enum Gradient {
    Linear { from: f64, to: f64 },
    Curve(GradientCurve),
}

impl Gradient {
    /// The share at `t`, which goes from zero at the bottom to one at the top.
    pub fn at(&self, t: f64) -> f64 {
        match self {
            Self::Linear { from, to } => from + (to - from) * t.clamp(0.0, 1.0),
            Self::Curve(curve) => curve.at(t),
        }
    }
}

/// A point of a [`GradientCurve`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    /// Relative height, from 0 to 1.
    pub x: f64,
    /// Share of the first component, within [`SHARE_LIMITS`].
    pub y: f64,
    /// Slopes of the curve before and after the anchor, if not chosen automatically.
    pub slope_in: Option<f64>,
    pub slope_out: Option<f64>,
}

/// A smooth curve through at least two anchors.
#[derive(Clone, Debug, PartialEq)]
pub struct GradientCurve {
    anchors: Vec<Anchor>,
}

impl GradientCurve {
    /// `None` with fewer than two anchors.
    pub fn new(mut anchors: Vec<Anchor>) -> Option<Self> {
        for a in &mut anchors {
            a.x = a.x.clamp(0.0, 1.0);
            a.y = a.y.clamp(SHARE_LIMITS.0, SHARE_LIMITS.1);
        }
        anchors.sort_by(|a, b| a.x.total_cmp(&b.x));
        (anchors.len() >= 2).then_some(Self { anchors })
    }

    pub fn anchors(&self) -> &[Anchor] {
        &self.anchors
    }

    /// Reads `x,y|x,y|...`, where each anchor can have two slopes after `x,y`, possibly empty or `nan`. Malformed
    /// anchors are skipped.
    ///
    /// Orca: FilamentMixer.cpp::parse_gradient_curve
    pub fn parse(text: &str) -> Option<Self> {
        let number = |t: &str| parse_f64_prefix(t).map(|(v, _)| v);
        let anchor = |part: &str| {
            let fields: Vec<_> = part.split(',').collect();
            let (slope_in, slope_out) = match fields.len() {
                2 => (None, None),
                4 => (number(fields[2]), number(fields[3])),
                _ => return None,
            };
            Some(Anchor { x: number(fields[0])?, y: number(fields[1])?, slope_in, slope_out })
        };
        Self::new(text.split('|').filter_map(anchor).collect())
    }

    /// The slope at each anchor that keeps the curve from overshooting (Fritsch–Carlson).
    ///
    /// Orca: FilamentMixer.cpp::compute_pchip_default_tangents
    pub fn automatic_slopes(&self) -> Vec<f64> {
        let secants: Vec<f64> =
            self.anchors.windows(2).map(|w| (w[1].y - w[0].y) / (w[1].x - w[0].x).max(1e-12)).collect();
        let last = secants.len();
        let mut slopes: Vec<f64> = (0..=last)
            .map(|i| match i {
                0 => secants[0],
                i if i == last => secants[last - 1],
                i => 0.5 * (secants[i - 1] + secants[i]),
            })
            .collect();
        for (i, d) in secants.iter().enumerate() {
            if *d == 0.0 {
                slopes[i] = 0.0;
                slopes[i + 1] = 0.0;
                continue;
            }
            let (a, b) = (slopes[i] / d, slopes[i + 1] / d);
            let steepness = a * a + b * b;
            if steepness > 9.0 {
                let scale = 3.0 / steepness.sqrt();
                slopes[i] = scale * a * d;
                slopes[i + 1] = scale * b * d;
            }
        }
        slopes
    }

    /// Orca: FilamentMixer.cpp::sample_gradient_curve
    pub fn at(&self, t: f64) -> f64 {
        let Some(i) = self.anchors.iter().position(|a| t <= a.x) else {
            return self.anchors[self.anchors.len() - 1].y;
        };
        if i == 0 {
            return self.anchors[0].y;
        }
        let slopes = self.automatic_slopes();
        let (a, b) = (self.anchors[i - 1], self.anchors[i]);
        let width = (b.x - a.x).max(1e-12);
        let (slope_a, slope_b) = (a.slope_out.unwrap_or(slopes[i - 1]), b.slope_in.unwrap_or(slopes[i]));
        // Cubic Hermite interpolation.
        let u = (t - a.x) / width;
        let (u2, u3) = (u * u, u * u * u);
        let y = (2.0 * u3 - 3.0 * u2 + 1.0) * a.y
            + (u3 - 2.0 * u2 + u) * width * slope_a
            + (3.0 * u2 - 2.0 * u3) * b.y
            + (u3 - u2) * width * slope_b;
        y.clamp(SHARE_LIMITS.0, SHARE_LIMITS.1)
    }
}

/// The text form that [`GradientCurve::parse`] reads.
impl fmt::Display for GradientCurve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, a) in self.anchors.iter().enumerate() {
            write!(f, "{}{},{}", if i > 0 { "|" } else { "" }, fixed(a.x, 4), fixed(a.y, 4))?;
            if a.slope_in.is_some() || a.slope_out.is_some() {
                for slope in [a.slope_in, a.slope_out] {
                    f.write_str(",")?;
                    if let Some(slope) = slope {
                        write!(f, "{}", fixed(slope, 4))?;
                    }
                }
            }
        }
        Ok(())
    }
}
