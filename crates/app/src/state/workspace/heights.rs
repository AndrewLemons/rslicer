//! Layer heights that change along an object: a curve to draw, and ranges with settings of their own.

use std::hash::{DefaultHasher, Hash, Hasher};

use rslicer_config::Lookup;
use rslicer_model::{HeightRange, Knot, Shared};
use rslicer_print::{
    FacetSlopes, HeightEdit, HeightProfile, HeightRange as Band, LayerPlan, PlanOptions, SlicingParams,
    Smoothing,
};

use super::*;
use crate::engine::layering;

/// Ranges are at least this high, in mm.
pub const LEAST: f64 = 0.4;

/// The layer heights of the object that is being worked on.
pub struct Ladder {
    pub object: ObjectId,
    /// The copy that shows the object.
    pub copy: InstanceId,
    pub params: SlicingParams,
    pub profile: HeightProfile,
    pub layers: usize,
    ranges: Vec<Band>,
    transform: DAffine3,
    facets: Option<FacetSlopes>,
    key: u64,
}

impl Ladder {
    pub fn top(&self) -> f64 {
        self.params.object_height
    }

    /// The thinnest and the thickest layer.
    pub fn extremes(&self) -> [f64; 2] {
        let heights = self.profile.knots().iter().map(|knot| knot.height);
        heights.fold([f64::INFINITY, 0.0], |[low, high], h| [low.min(h), high.max(h)])
    }

    /// "100 layers, 0.12 to 0.28 mm".
    pub fn summary(&self) -> String {
        let [low, high] = self.extremes();
        let layers = counted(self.layers, "layer");
        if high - low < 0.005 {
            format!("{layers}, {high:.2} mm each")
        } else {
            format!("{layers}, {low:.2} to {high:.2} mm")
        }
    }

    fn count(&mut self) {
        let plan = LayerPlan::new(&self.params, &self.profile, PlanOptions::default());
        self.layers = plan.map_or(0, |plan| plan.len());
    }
}

/// What a stroke along the curve does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pull {
    /// Towards this layer height.
    To(f64),
    Smooth,
    /// Back to the normal height, by at most this much.
    Back(f64),
}

impl Workspace {
    /// Everything but the curve itself that decides about the layers.
    fn ladder_key(&self, object: &Object, copy: &Instance) -> u64 {
        let mut hash = DefaultHasher::new();
        self.config().version().hash(&mut hash);
        (object.id, copy.id).hash(&mut hash);
        copy.transform.to_cols_array().map(f64::to_bits).hash(&mut hash);
        for part in &object.parts {
            (part.mesh.version(), part.id).hash(&mut hash);
            part.transform.to_cols_array().map(f64::to_bits).hash(&mut hash);
        }
        format!("{:?}{:?}", object.settings, object.height_ranges).hash(&mut hash);
        hash.finish()
    }

    pub(super) fn sync_ladder(&mut self) {
        if self.tool != Tool::Layers {
            self.ladder = None;
            return;
        }
        let document = self.document().clone();
        let Some((object, copy)) = self.selected().next().and_then(|id| document.instance(id)) else {
            self.ladder = None;
            return;
        };
        let key = self.ladder_key(object, copy);
        if self.ladder.as_ref().is_none_or(|ladder| ladder.key != key) {
            let Some(plate) = copy.plate else { return self.ladder = None };
            let made = layering(&self.job(plate), copy.id);
            self.ladder = made.map(|(params, transform, ranges)| Ladder {
                object: object.id,
                copy: copy.id,
                profile: HeightProfile::from_ranges(&params, &ranges),
                params,
                layers: 0,
                ranges,
                transform,
                facets: None,
                key,
            });
        }
        if let Some(ladder) = &mut self.ladder {
            let knots = object.layer_heights.iter().map(|k| rslicer_print::Knot { z: k.z, height: k.height });
            let profile = HeightProfile::from_knots(knots.collect(), &ladder.params);
            let profile =
                profile.unwrap_or_else(|| HeightProfile::from_ranges(&ladder.params, &ladder.ranges));
            if ladder.layers == 0 || ladder.profile != profile {
                ladder.profile = profile;
                ladder.count();
            }
        }
    }

    /// Whether the object has a curve of its own.
    pub fn has_curve(&self) -> bool {
        let object = self.ladder.as_ref().and_then(|ladder| self.document().object(ladder.object));
        object.is_some_and(|object| !object.layer_heights.is_empty())
    }

    fn set_curve(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut Ladder)) {
        let Some(mut ladder) = self.ladder.take() else { return };
        change(&mut ladder);
        ladder.count();
        let knots: Vec<Knot> =
            ladder.profile.knots().iter().map(|k| Knot { z: k.z, height: k.height }).collect();
        let object = ladder.object;
        self.ladder = Some(ladder);
        self.edit(label, tag, |document| {
            if let Some(object) = document.object_mut(object) {
                object.layer_heights = Shared::new(knots);
            }
        });
    }

    /// One moment of a stroke at a height, over a band this wide.
    pub fn pull_curve(&mut self, z: f64, pull: Pull, band: f64, tag: u64) {
        let Some(ladder) = &self.ladder else { return };
        let mut profile = ladder.profile.clone();
        let now = profile.height_at(z);
        let (edit, by) = match pull {
            Pull::To(height) if height > now => (HeightEdit::Increase, height - now),
            Pull::To(height) => (HeightEdit::Decrease, now - height),
            // The reference smooths nothing where the height is normal; how much does not matter to it.
            Pull::Smooth => (HeightEdit::Smooth, 1.0),
            Pull::Back(by) => (HeightEdit::Reduce, by),
        };
        if profile.edit(&ladder.params, &ladder.ranges, edit, z, by, band) {
            self.set_curve("Change layer heights", Some(tag), |ladder| ladder.profile = profile);
        }
    }

    /// Thin layers where the surface is shallow. `speed` goes from 0, the finest, to 1.
    pub fn adapt_curve(&mut self, speed: f64, tag: Option<u64>) {
        let Some(object) = self.ladder.as_ref().and_then(|l| self.document().object(l.object)).cloned()
        else {
            return;
        };
        self.set_curve("Adapt layer heights", tag, |ladder| {
            let facets = ladder.facets.get_or_insert_with(|| {
                FacetSlopes::new(object.solids().flat_map(|part| {
                    let place = ladder.transform * part.transform;
                    let mesh = part.mesh.mesh();
                    (0..mesh.triangles().len()).map(move |i| {
                        mesh.corners(i).map(|p| place.transform_point3(p.as_dvec3()).as_vec3().to_array())
                    })
                }))
            });
            ladder.profile = HeightProfile::adaptive(&ladder.params, facets, speed, &ladder.ranges);
        });
    }

    pub fn smooth_curve(&mut self) {
        self.set_curve("Smooth layer heights", None, |ladder| {
            ladder.profile = ladder.profile.smoothed(&ladder.params, Smoothing::default());
        });
    }

    /// Back to what the settings and the ranges say.
    pub fn drop_curve(&mut self) {
        let Some(id) = self.ladder.as_ref().map(|ladder| ladder.object) else { return };
        self.edit("Reset layer heights", None, |document| {
            if let Some(object) = document.object_mut(id) {
                object.layer_heights = Shared::default();
            }
        });
    }

    // ---- Ranges ----

    /// Adds a range to an object, above those that it has, and selects it.
    pub fn add_range(&mut self, id: ObjectId) {
        let Some(object) = self.document().object(id) else { return };
        let Some(copy) = object.instances.first() else { return };
        let top = object.bounds(&copy.transform).max.z;
        // The largest gap that is left.
        let mut free = Vec::new();
        let mut from = 0.0;
        for range in &object.height_ranges {
            free.push((from, range.from));
            from = range.to;
        }
        free.push((from, top));
        let largest = free.into_iter().max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)));
        let Some((from, to)) = largest.filter(|(from, to)| to - from >= LEAST) else {
            return self.fail("There is no room for another range.");
        };
        let third = ((to - from) / 3.0 * 10.0).round() / 10.0;
        let (from, to) = if third >= LEAST { (from + third, from + 2.0 * third) } else { (from, to) };
        let height = object.settings.get(keys::LAYER_HEIGHT);
        let height = height.unwrap_or_else(|| self.config().get_or_default(keys::LAYER_HEIGHT));
        let mut settings = DynamicConfig::default();
        settings.set(keys::LAYER_HEIGHT, height);
        let index = object.height_ranges.partition_point(|range| range.from < from);
        self.edit("Add height range", None, |document| {
            if let Some(object) = document.object_mut(id) {
                object.height_ranges.insert(index, HeightRange { from, to, settings });
                object.layer_heights = Shared::default();
            }
        });
        self.select_range(id, index);
    }

    /// Selects a range, so that the panel shows its settings.
    pub fn select_range(&mut self, object: ObjectId, index: usize) {
        self.select_object(object, false);
        self.selection.range = Some(index);
    }

    /// The range that is selected.
    pub fn selected_range(&self) -> Option<(ObjectId, usize)> {
        let index = self.selection.range?;
        let object = *self.selected_objects().first()?;
        self.document().object(object)?.height_ranges.get(index).map(|_| (object, index))
    }

    /// Moves the ends of a range, as far as its neighbours leave room.
    pub fn move_range(&mut self, id: ObjectId, index: usize, from: f64, to: f64, tag: Option<u64>) {
        let Some(object) = self.document().object(id) else { return };
        let ranges = &object.height_ranges;
        let below = index.checked_sub(1).and_then(|i| ranges.get(i)).map_or(0.0, |range| range.to);
        let above = ranges.get(index + 1).map_or(f64::INFINITY, |range| range.from);
        let Some(was) = ranges.get(index) else { return };
        // The end that was moved gives way.
        let (from, to) = if from != was.from {
            (from.min(to - LEAST).max(below), to)
        } else {
            (from, to.max(from + LEAST).min(above))
        };
        if (from, to) == (was.from, was.to) || to - from < LEAST - 1e-9 {
            return;
        }
        self.edit("Change height range", tag, |document| {
            if let Some(object) = document.object_mut(id) {
                (object.height_ranges[index].from, object.height_ranges[index].to) = (from, to);
                object.layer_heights = Shared::default();
            }
        });
    }

    pub fn remove_range(&mut self, id: ObjectId, index: usize) {
        self.selection.range = None;
        self.edit("Remove height range", None, |document| {
            if let Some(object) = document.object_mut(id)
                && index < object.height_ranges.len()
            {
                object.height_ranges.remove(index);
                object.layer_heights = Shared::default();
            }
        });
    }
}
