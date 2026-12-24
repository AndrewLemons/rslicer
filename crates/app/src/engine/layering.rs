//! What decides about the layers of an object.

use glam::DAffine3;
use rslicer_config::{Lookup, keys};
use rslicer_engine::Plate;
use rslicer_model::InstanceId;
use rslicer_print::{HeightRange, SlicingParams};

use super::{SliceRequest, slice};

/// The limits and normal heights, how the object is turned to be sliced, and its height ranges. `None` if the settings do
/// not allow to slice it.
pub fn layering(job: &SliceRequest, copy: InstanceId) -> Option<(SlicingParams, DAffine3, Vec<HeightRange>)> {
    // Only this object: others do not matter and may have problems.
    let mut project = (*job.project).clone();
    project.document.remove_instances(|other| other.id != copy);
    project.document.instance_mut(copy)?.printable = true;
    let job = SliceRequest { project: project.into(), ..job.clone() };
    let plate = Plate::new(&slice::snapshot(&job)).ok()?;
    let print = plate.objects.first()?;
    let height = |range: &rslicer_engine::Range| {
        let height = range.config.get(keys::LAYER_HEIGHT)?;
        Some(HeightRange { from: range.from, to: range.to, height })
    };
    Some((print.slicing, print.transform, print.object.ranges.iter().filter_map(height).collect()))
}
