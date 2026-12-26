//! Brim ears: discs under corners that keep them from lifting.

use std::hash::{DefaultHasher, Hash, Hasher};

use rslicer_config::Lookup;
use rslicer_config::enums::BrimType;
use rslicer_geometry::{AreaOps, MultiPolygon, Point, mm_to_units_f64};
use rslicer_mesh::{Monitor, SliceParams, slice};
use rslicer_model::{BrimEar, PartKind};

use super::*;

/// Where the outline to put ears on is taken, in mm above the bed.
// Orca: GLGizmoBrimEars.cpp::GLGizmoBrimEars::first_layer_slicer
const HEIGHT: f32 = 0.1;
/// Below this, in mm, a point belongs to the first layer.
const ON_BED: f64 = 1e-3;

/// The object that gets ears.
pub struct EarWork {
    pub object: ObjectId,
    pub copy: InstanceId,
    /// What touches the bed, in the world.
    pub outline: MultiPolygon,
    placement: DAffine3,
    key: u64,
}

impl EarWork {
    /// The nearest point on the outline, and how far away it is in mm. Corners attract.
    pub fn snap(&self, at: DVec2, reach: f64) -> Option<(DVec2, f64)> {
        let point = Point::from_mm(at);
        let closest = self.outline.iter().filter_map(|area| area.closest_point(point));
        let nearest = closest.map(Point::to_mm).min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)))?;
        let corners = self.outline.rings().flat_map(|ring| {
            let ring = ring.to_polygon();
            let turns: Vec<Point> =
                ring.left_turns(0.35).chain(ring.right_turns(0.35)).map(|i| ring[i]).collect();
            turns
        });
        let corner = corners.map(Point::to_mm).min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)));
        let to = corner.filter(|corner| corner.distance(nearest) < reach).unwrap_or(nearest);
        Some((to, nearest.distance(at)))
    }

    /// Where an ear is in the world. `None` if it is not on the bed as the object lies now.
    pub fn place(&self, ear: &BrimEar) -> Option<DVec2> {
        let at = self.placement.transform_point3(ear.position);
        (at.z.abs() < ON_BED).then_some(at.truncate())
    }

    fn position(&self, at: DVec2) -> DVec3 {
        self.placement.inverse().transform_point3(at.extend(0.0))
    }
}

impl Workspace {
    pub(super) fn sync_ears(&mut self) {
        if self.tool != Tool::Ears {
            self.ears = None;
            return;
        }
        let document = self.document().clone();
        let Some((object, copy)) = self.selected().next().and_then(|id| document.instance(id)) else {
            self.ears = None;
            return;
        };
        let placement = self.placement(copy);
        let mut hash = DefaultHasher::new();
        (object.id, copy.id).hash(&mut hash);
        placement.to_cols_array().map(f64::to_bits).hash(&mut hash);
        for part in &object.parts {
            (part.mesh.version(), part.id).hash(&mut hash);
            part.transform.to_cols_array().map(f64::to_bits).hash(&mut hash);
        }
        let key = hash.finish();
        if self.ears.as_ref().is_some_and(|ears| ears.key == key) {
            return;
        }
        let of_kind = |kind| {
            let mut area = MultiPolygon::new();
            for part in object.parts.iter().filter(|part| part.kind == kind) {
                let params = SliceParams {
                    transform: placement * part.transform,
                    closing_radius: 0.1,
                    resolution: 0.01,
                    ..SliceParams::default()
                };
                if let Ok(layers) = slice(part.mesh.mesh(), &[HEIGHT], &params, Monitor::default())
                    && let Some(layer) = layers.first()
                {
                    area = area.union(layer);
                }
            }
            area
        };
        let outline = of_kind(PartKind::Solid).difference(&of_kind(PartKind::Negative));
        self.ears = Some(EarWork { object: object.id, copy: copy.id, outline, placement, key });
    }

    pub fn brim_ears(&self) -> &[BrimEar] {
        let object = self.ears.as_ref().and_then(|ears| self.document().object(ears.object));
        object.map_or(&[], |object| object.brim_ears.as_slice())
    }

    /// Changes the ears of the object. They count only with the right kind of brim, which comes and goes with them.
    fn edit_ears(&mut self, label: &str, tag: Option<u64>, change: impl FnOnce(&mut Vec<BrimEar>)) {
        let Some(id) = self.ears.as_ref().map(|ears| ears.object) else { return };
        let of_print = self.config().get_or_default(keys::BRIM_TYPE);
        self.edit(label, tag, |document| {
            let Some(object) = document.object_mut(id) else { return };
            change(&mut object.brim_ears);
            let own = object.settings.get(keys::BRIM_TYPE);
            let painted = BrimType::Painted;
            if object.brim_ears.is_empty() {
                if own == Some(painted) {
                    object.settings.remove(keys::BRIM_TYPE.id);
                }
            } else if own.unwrap_or(of_print) != painted {
                object.settings.set(keys::BRIM_TYPE, painted);
            }
        });
    }

    pub fn add_ear(&mut self, at: DVec2, radius: f64) {
        let Some(position) = self.ears.as_ref().map(|ears| ears.position(at)) else { return };
        self.edit_ears("Add brim ear", None, |ears| ears.push(BrimEar { position, radius }));
    }

    pub fn move_ear(&mut self, index: usize, at: DVec2, tag: u64) {
        let Some(position) = self.ears.as_ref().map(|ears| ears.position(at)) else { return };
        self.edit_ears("Move brim ear", Some(tag), |ears| {
            if let Some(ear) = ears.get_mut(index) {
                ear.position = position;
            }
        });
    }

    pub fn remove_ear(&mut self, index: usize) {
        self.edit_ears("Remove brim ear", None, |ears| {
            if index < ears.len() {
                ears.remove(index);
            }
        });
    }

    pub fn remove_ears(&mut self) {
        self.edit_ears("Remove brim ears", None, Vec::clear);
    }

    pub fn resize_ears(&mut self, radius: f64, tag: Option<u64>) {
        if !self.brim_ears().is_empty() {
            self.edit_ears("Change size of brim ears", tag, |ears| {
                ears.iter_mut().for_each(|ear| ear.radius = radius);
            });
        }
    }

    /// The corners that are sharper than `angle` degrees and have no ear yet. Bumps smaller than `detail`, in mm, do not count.
    // Orca: GLGizmoBrimEars.cpp::GLGizmoBrimEars::auto_generate
    pub fn free_corners(&self, angle: f64, detail: f64, radius: f64) -> Vec<DVec2> {
        let Some(work) = &self.ears else { return Vec::new() };
        let min_turn = (180.0 - angle).to_radians();
        let taken: Vec<DVec2> = self.brim_ears().iter().filter_map(|ear| work.place(ear)).collect();
        let mut free = Vec::new();
        for ring in work.outline.rings() {
            let mut ring = ring.to_polygon();
            if detail > 0.0 {
                let simple = ring.simplified(mm_to_units_f64(detail));
                if simple.len() >= 4 {
                    ring = simple;
                }
            }
            let corners = ring.left_turns(min_turn).map(|i| ring[i].to_mm());
            free.extend(corners.filter(|at| taken.iter().all(|other| other.distance(*at) > radius * 0.5)));
        }
        free
    }

    /// Puts ears on all of [`Self::free_corners`]. Returns how many there are.
    pub fn add_ears_at_corners(&mut self, angle: f64, detail: f64, radius: f64) -> usize {
        let corners = self.free_corners(angle, detail, radius);
        let Some(work) = &self.ears else { return 0 };
        let new: Vec<_> =
            corners.into_iter().map(|at| BrimEar { position: work.position(at), radius }).collect();
        let count = new.len();
        if count > 0 {
            self.edit_ears("Add brim ears", None, |ears| ears.extend(new));
        }
        count
    }
}
