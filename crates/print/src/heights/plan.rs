use std::ops::Index;

use rslicer_geometry::EPSILON_MM;

use super::{HeightError, HeightProfile, MAX_LAYERS, SlicingParams};
use crate::LayerId;
use crate::context::MIN_LAYER_HEIGHT;

/// The heights of an object layer in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerSpan {
    /// Top of the layer above the bed: where the nozzle is.
    pub print_z: f64,
    pub height: f64,
    /// Where the model is cut, above the bottom of the object.
    pub slice_z: f64,
}

impl LayerSpan {
    pub fn bottom_z(&self) -> f64 {
        self.print_z - self.height
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlanOptions {
    /// Spread the difference between the layers and the object's height over the last layers.
    pub precise_height: bool,
    /// Cut the model this many mm above the bottom of each layer but the first, instead of in the middle. Contouring
    /// in Z needs it.
    pub slice_offset: Option<f64>,
}

/// The layers of an object, from the bottom. Raft and support layers are not included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerPlan {
    layers: Vec<LayerSpan>,
    raft_layers: u32,
}

impl LayerPlan {
    // Orca: PrintObjectSlice.cpp::new_layers
    pub fn new(
        params: &SlicingParams,
        profile: &HeightProfile,
        options: PlanOptions,
    ) -> Result<Self, HeightError> {
        let mut tops = layer_tops(params, profile)?;
        if options.precise_height {
            fit_height(params, &mut tops);
        }
        let mut bottom = 0.0;
        let layers = tops
            .iter()
            .enumerate()
            .map(|(i, &top)| {
                let height = top - bottom;
                let offset = options.slice_offset.filter(|_| i > 0).unwrap_or(0.5 * height);
                if !(0.0..=height).contains(&offset) {
                    return Err(HeightError::SliceOffset { offset, height });
                }
                let span =
                    LayerSpan { print_z: params.object_bottom() + top, height, slice_z: bottom + offset };
                bottom = top;
                Ok(span)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { layers, raft_layers: params.raft_layers() })
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Drops the layers above the first `len`, for models that end below their bounds.
    pub fn truncate(&mut self, len: usize) {
        self.layers.truncate(len);
    }

    pub fn layers(&self) -> &[LayerSpan] {
        &self.layers
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (LayerId, &LayerSpan)> + DoubleEndedIterator + Clone {
        self.layers.iter().enumerate().map(|(i, span)| (LayerId::from_index(i), span))
    }

    /// Position of a layer counted from the bed, raft included. Patterns that alternate go by this.
    pub fn number_from_bed(&self, layer: LayerId) -> u32 {
        self.raft_layers + layer.0
    }

    /// The first layer whose top is above `print_z`, with a margin for rounding.
    pub fn first_above(&self, print_z: f64) -> Option<LayerId> {
        let i = self.layers.partition_point(|l| l.print_z <= print_z + EPSILON_MM);
        (i < self.layers.len()).then(|| LayerId::from_index(i))
    }
}

impl Index<LayerId> for LayerPlan {
    type Output = LayerSpan;

    fn index(&self, id: LayerId) -> &LayerSpan {
        &self.layers[id.index()]
    }
}

/// The tops of the object's layers above its bottom.
// Orca: Slicing.cpp::generate_object_layers
fn layer_tops(params: &SlicingParams, profile: &HeightProfile) -> Result<Vec<f64>, HeightError> {
    let top = params.printed_height();
    let mut tops = Vec::new();
    let mut z = 0.0;
    if params.has_first_layer() {
        z = params.first_object_layer_height;
        tops.push(z);
    }
    let mut cursor = 0;
    // Ranges may leave the limits of the nozzle, as the user wishes, but a typo must not make a million layers.
    let thinnest = MIN_LAYER_HEIGHT.min(params.min_layer_height);
    loop {
        // A layer is as high as the profile is at the middle of the thinnest layer that could be there.
        let probe = z + 0.5 * params.min_layer_height;
        if probe >= top {
            break;
        }
        let height = profile.height_from(probe / params.z_scale, &mut cursor).max(thinnest);
        if z + 0.5 * height >= top {
            break;
        }
        // Ranges and edits can be far thinner than the normal layers.
        if tops.len() >= MAX_LAYERS as usize {
            return Err(HeightError::TooManyLayers);
        }
        z += height;
        tops.push(z);
    }
    Ok(tops)
}

/// Makes the last layers higher or thinner, so that the topmost one ends at the top of the object. Leaves them alone if
/// they cannot make up for all of the difference.
// Orca: Slicing.cpp::adjust_layer_series_to_align_object_height. There, layers that have reached the limit still take
// their share in later rounds.
fn fit_height(params: &SlicingParams, tops: &mut [f64]) {
    const ADJUSTED: usize = 5;
    // The first layer has to stay as it is.
    let Some(start) = tops.len().checked_sub(ADJUSTED).filter(|&s| s > 0) else { return };
    let mut gap = params.printed_height() - tops[tops.len() - 1];
    let mut heights = [0.0; ADJUSTED];
    for (i, h) in heights.iter_mut().enumerate() {
        *h = tops[start + i] - tops[start + i - 1];
    }
    let limit = if gap > 0.0 { params.max_layer_height } else { params.min_layer_height };
    let mut free = [true; ADJUSTED];
    while gap.abs() > EPSILON_MM {
        let count = free.iter().filter(|&&f| f).count();
        if count == 0 {
            return;
        }
        let share = gap / count as f64;
        gap = 0.0;
        for (h, free) in heights.iter_mut().zip(&mut free).filter(|(_, free)| **free) {
            let room = limit - *h;
            if room.abs() <= share.abs() || room * share < 0.0 {
                gap += share - room;
                *h = limit;
                *free = false;
            } else {
                *h += share;
            }
        }
    }
    let mut z = tops[start - 1];
    for (top, h) in tops[start..].iter_mut().zip(heights) {
        z += h;
        *top = z;
    }
}
