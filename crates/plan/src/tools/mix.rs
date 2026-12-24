//! Real filaments in place of mixed ones.
//!
//! A mixed filament is a slot of the project that no nozzle has. Its colour comes from printing its components on top of
//! each other: either whole layers in turn, or every layer split in height. Lower numbers print first within a split
//! layer, whatever the objects, so that filaments never have to come back on the same layer.

use rslicer_config::mixed::{Gradient, MixedFilaments};
use rslicer_print::FilamentId;

use super::layers::Draft;
use super::{Mix, Sublayer};

/// Orca: ToolOrdering.cpp::ToolOrdering::resolve_mixed_filaments
pub(super) fn resolve(drafts: &mut [Draft], mixed: &MixedFilaments, splits_layers: bool) {
    let mut slots: Vec<u16> = drafts.iter().flat_map(|d| d.mixed.iter().map(|m| m.1)).collect();
    slots.sort_unstable();
    slots.dedup();
    for slot in slots {
        resolve_slot(drafts, slot, mixed, splits_layers);
    }
    for draft in drafts {
        draft.slots.sort_unstable();
        draft.slots.dedup();
        draft.before.sort_unstable();
        draft.before.dedup();
        draft.layer.mixes.sort_by_key(|m| (m.object, m.slot));
    }
}

fn resolve_slot(drafts: &mut [Draft], slot: u16, mixed: &MixedFilaments, splits_layers: bool) {
    let index = usize::from(slot);
    let components: Vec<u16> = mixed.components(index).iter().map(|c| *c as u16).collect();
    let mut shares = mixed.shares(index);
    shares.resize(components.len(), 0.0);
    if !splits_layers {
        // Whole layers show simple ratios as a regular pattern.
        shares.iter_mut().for_each(|share| *share = simple_fraction(*share));
        let sum: f64 = shares.iter().sum();
        shares.iter_mut().filter(|_| sum > 0.0).for_each(|share| *share /= sum);
    }
    let gradient = mixed.gradient(index);
    // By object: the runs of layers over which a gradient goes from one end to the other.
    let mut runs: Vec<(u32, Runs)> = Vec::new();
    if gradient.is_some() && splits_layers {
        let mut objects: Vec<u32> =
            drafts.iter().flat_map(|d| d.mixed.iter().filter(|m| m.1 == slot).map(|m| m.0)).collect();
        objects.sort_unstable();
        objects.dedup();
        runs = objects.into_iter().map(|o| (o, Runs::find(drafts, o, slot))).collect();
    }

    // How much each component lags behind its share, in mm.
    let mut debt = vec![0.0; components.len()];
    for (i, draft) in drafts.iter_mut().enumerate() {
        let objects: Vec<u32> = draft.mixed.iter().filter(|m| m.1 == slot).map(|m| m.0).collect();
        if objects.is_empty() {
            continue;
        }
        draft.slots.retain(|s| *s != slot);
        // The first layer stays whole to hold on to the bed.
        if splits_layers && i > 0 {
            for object in objects {
                let run = runs.iter_mut().find(|r| r.0 == object).map(|r| &mut r.1);
                let step = run.and_then(Runs::next);
                let parts = match (&gradient, step) {
                    (Some(gradient), Some(step)) => blend(gradient, &components, step),
                    _ => split(&components, &shares),
                };
                draft.slots.extend(parts.iter().map(|p| p.filament.0));
                draft.before.extend(parts.windows(2).map(|p| (p[0].filament.0, p[1].filament.0)));
                draft.layer.mixes.push(Mix { object, slot: FilamentId(slot), parts });
            }
            continue;
        }
        // The component that lags behind the most gets the layer.
        let height = draft.layer.height;
        let start = gradient.as_ref().filter(|_| i == 0).map(|g| match g {
            Gradient::Linear { from, .. } => *from,
            Gradient::Curve(_) => g.at(0.0),
        });
        for (k, debt) in debt.iter_mut().enumerate() {
            let share = start.map_or(shares[k], |s| if k == 0 { s } else { 1.0 - s });
            *debt += share * height;
        }
        // Rounded, so that equal debts are equal and the first component wins.
        let rounded = |k: usize| (debt[k] * 1e6).round() as i64;
        let Some(chosen) = (0..debt.len()).rev().max_by_key(|k| rounded(*k)) else { continue };
        debt[chosen] -= height;
        let filament = components[chosen];
        draft.slots.push(filament);
        let parts = vec![Sublayer { filament: FilamentId(filament), share: 1.0 }];
        let mixes =
            objects.into_iter().map(|object| Mix { object, slot: FilamentId(slot), parts: parts.clone() });
        draft.layer.mixes.extend(mixes);
    }
}

fn split(components: &[u16], shares: &[f64]) -> Vec<Sublayer> {
    let parts = components.iter().zip(shares);
    let mut parts: Vec<_> =
        parts.map(|(f, share)| Sublayer { filament: FilamentId(*f), share: *share as f32 }).collect();
    parts.sort_by_key(|p| p.filament);
    parts
}

/// A position in a gradient: the layer and the number of layers.
type Step = (u32, u32);

fn blend(gradient: &Gradient, components: &[u16], (index, count): Step) -> Vec<Sublayer> {
    let first = gradient.at((2.0 * f64::from(index) + 1.0) / (2.0 * f64::from(count)));
    let parts = split(components, &[first, 1.0 - first]);
    // The upper part of the last layer shows. If that is not the one that the gradient ends with, the layer is all of
    // the other.
    let dominant = components[usize::from(first < 0.5)];
    if index + 1 == count && parts.first().is_some_and(|p| p.filament.0 == dominant) {
        return vec![Sublayer { filament: FilamentId(dominant), share: 1.0 }];
    }
    parts
}

/// The lengths of runs of an object's layers with a slot, without the first layer of the print. A run ends where the
/// object has a layer without the slot.
struct Runs {
    lengths: Vec<u32>,
    run: usize,
    index: u32,
}

impl Runs {
    fn find(drafts: &[Draft], object: u32, slot: u16) -> Self {
        let mut lengths = Vec::new();
        let mut is_running = false;
        for draft in drafts.iter().skip(1) {
            if draft.mixed.contains(&(object, slot)) {
                if !is_running {
                    lengths.push(0);
                }
                *lengths.last_mut().expect("just pushed") += 1;
                is_running = true;
            } else if draft.layer.parts.iter().any(|p| p.object == object && p.layer.is_some()) {
                is_running = false;
            }
        }
        Self { lengths, run: 0, index: 0 }
    }

    fn next(&mut self) -> Option<Step> {
        let length = *self.lengths.get(self.run)?;
        let step = (self.index, length);
        self.index += 1;
        if self.index == length {
            (self.run, self.index) = (self.run + 1, 0);
        }
        Some(step)
    }
}

/// The fraction with a denominator of up to ten that is closest.
fn simple_fraction(value: f64) -> f64 {
    let fractions = (1..=10).map(|d| {
        let d = f64::from(d);
        (value * d).round().clamp(0.0, d) / d
    });
    fractions.min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs())).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions() {
        assert_eq!(simple_fraction(0.333), 1.0 / 3.0);
        assert_eq!(simple_fraction(0.5), 0.5);
        assert_eq!(simple_fraction(0.01), 0.0);
    }

    #[test]
    fn the_last_layer_of_a_gradient_shows_its_end() {
        let gradient = Gradient::Linear { from: 0.1, to: 0.9 };
        let filaments = |components: &[u16], step| {
            blend(&gradient, components, step).iter().map(|p| (p.filament.0, p.share)).collect::<Vec<_>>()
        };
        assert_eq!(filaments(&[0, 1], (0, 2)), [(0, 0.3), (1, 0.7)]);
        assert_eq!(filaments(&[0, 1], (1, 2)), [(0, 1.0)]);
        assert_eq!(filaments(&[1, 0], (1, 2)), [(0, 0.3), (1, 0.7)]);
    }
}
