use rslicer_config::{ObjectConfig, PrintConfig};
use rslicer_geometry::EPSILON_MM;

use crate::{FilamentId, Tools};

mod plan;
mod profile;

pub use plan::{LayerPlan, LayerSpan, PlanOptions};
pub use profile::{FacetSlopes, HeightEdit, HeightProfile, HeightRange, Knot, Smoothing};

/// The most layers of an object, raft included. The tallest printers have half of that with thin layers. Without an end, a
/// model in the wrong unit or a typo takes all memory.
pub const MAX_LAYERS: u32 = 100_000;

/// The tallest object in mm. Coordinates end soon after.
const MAX_HEIGHT: f64 = 20_000.0;

#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum HeightError {
    #[error("the object is more than {MAX_HEIGHT} mm tall, and may be in the wrong unit")]
    TooTall(f64),
    #[error("the object would have more than {MAX_LAYERS} layers")]
    TooManyLayers,
    #[error("a layer height of {0} mm is not possible")]
    LayerHeight(f64),
    #[error("the object has no height ({0} mm)")]
    ObjectHeight(f64),
    #[error(
        "the slicing plane {offset} mm above the bottom of a layer is outside of a layer {height} mm high"
    )]
    SliceOffset { offset: f64, height: f64 },
}

/// The gap between support and object.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contact {
    /// In mm.
    pub gap: f64,
    /// The interface touches the object, as with soluble support. It is printed as solid layers without bridging.
    pub touching: bool,
}

/// A raft: layers under the object. All lengths are in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raft {
    pub base_layers: u32,
    /// Denser layers above the base, the contact layer included.
    pub interface_layers: u32,
    pub base_height: f64,
    pub interface_height: f64,
    /// Height of the topmost layer.
    pub contact_height: f64,
    /// Top of the base.
    pub base_top: f64,
    /// Top of the interface layers but for the contact layer.
    pub interface_top: f64,
    pub contact_top: f64,
    pub contact: Contact,
}

impl Raft {
    pub const fn layers(&self) -> u32 {
        self.base_layers + self.interface_layers
    }
}

/// Everything that the heights of object, raft and support layers follow from. All lengths are in mm.
// Orca: Slicing.hpp::SlicingParameters
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlicingParams {
    pub layer_height: f64,
    /// Limits for variable layer height, which suit every nozzle that prints the object.
    pub min_layer_height: f64,
    pub max_layer_height: f64,
    /// Limit for support, if there is any.
    pub max_support_layer_height: Option<f64>,
    /// Height of the layer on the bed, whether it belongs to the object or to the raft.
    pub first_layer_height: f64,
    /// Height of the object's first layer.
    pub first_object_layer_height: f64,
    pub raft: Option<Raft>,
    /// Under support that stands on the object.
    pub support_bottom: Contact,
    /// Over support that holds the object.
    pub support_top: Contact,
    /// Height of the model.
    pub object_height: f64,
    /// Factor on Z that makes up for shrinkage.
    pub z_scale: f64,
}

impl SlicingParams {
    /// `filaments` are those the object prints with, `z_scale` makes up for their shrinkage.
    // Orca: Slicing.cpp::SlicingParameters::create_from_config
    pub fn new(
        print: &PrintConfig,
        object: &ObjectConfig,
        tools: &Tools,
        filaments: &[FilamentId],
        object_height: f64,
        z_scale: f64,
    ) -> Result<Self, HeightError> {
        let layer_height = object.slicing.layer_height;
        if !(layer_height > EPSILON_MM && layer_height.is_finite()) {
            return Err(HeightError::LayerHeight(layer_height));
        }
        if !(object_height > 0.0 && (object_height * z_scale).is_finite() && z_scale > 0.0) {
            return Err(HeightError::ObjectHeight(object_height * z_scale));
        }
        let printed_height = object_height * z_scale;
        if object_height.max(printed_height) > MAX_HEIGHT {
            return Err(HeightError::TooTall(object_height.max(printed_height)));
        }
        let raft_layers = u32::try_from(object.support.raft_layers).unwrap_or(0);
        if printed_height / layer_height + f64::from(raft_layers) > f64::from(MAX_LAYERS) {
            return Err(HeightError::TooManyLayers);
        }
        let first_layer_height = match print.first_layer.initial_layer_print_height {
            height if height > 0.0 => height,
            _ => layer_height,
        };
        let support = &object.support;
        let support_nozzle = tools.nozzle(tools.filament(support.support_filament));
        let interface_nozzle = tools.nozzle(tools.filament(support.support_interface_filament));

        let has_support = support.enable_support || raft_layers > 0 || support.enforce_support_layers > 0;
        let support_nozzles = [support_nozzle, interface_nozzle].into_iter().filter(|_| has_support);
        let first_filament = [FilamentId::default()];
        let filaments = if filaments.is_empty() { &first_filament } else { filaments };
        let nozzles = support_nozzles.clone().chain(filaments.iter().map(|&f| tools.nozzle(f)));
        let min_layer_height = nozzles.clone().map(|n| n.min_layer_height).fold(0.0, f64::max);
        let max_layer_height = nozzles.map(|n| n.max_layer_height).fold(f64::INFINITY, f64::min);
        let max_support_layer_height =
            support_nozzles.map(|n| n.max_layer_height).reduce(f64::min).filter(|_| has_support);

        let top_touches = support.support_top_z_distance == 0.0;
        let top_interface = support.support_interface_top_layers;
        let bottom_interface = match support.support_interface_bottom_layers {
            same_as_top if same_as_top < 0 => top_interface,
            layers => layers,
        };
        let contact = |gap: f64, touching: bool| {
            let gap = if touching {
                0.0
            } else if print.tower.independent_support_layer_height {
                gap
            } else {
                // The bias rounds halves up in spite of representation errors.
                (gap / layer_height + EPSILON_MM).round() * layer_height
            };
            Contact { gap, touching }
        };

        let raft = (raft_layers > 0).then(|| {
            let interface_layers = raft_layers.div_ceil(2);
            let base_layers = raft_layers - interface_layers;
            let base_height = layer_height.max(0.75 * support_nozzle.diameter);
            let interface_height = layer_height.max(0.75 * interface_nozzle.diameter);
            let gap = support.raft_contact_distance;
            let contact = contact(gap, gap == 0.0 || top_touches);
            if raft_layers == 1 {
                // The contact layer is the first layer.
                return Raft {
                    base_layers,
                    interface_layers,
                    base_height,
                    interface_height,
                    contact_height: first_layer_height,
                    base_top: 0.0,
                    interface_top: 0.0,
                    contact_top: first_layer_height,
                    contact,
                };
            }
            // The first layer is one of the base layers, and the contact layer one of the interface layers.
            let base_top = first_layer_height + f64::from(base_layers - 1) * base_height;
            let interface_top = base_top + f64::from(interface_layers - 1) * interface_height;
            Raft {
                base_layers,
                interface_layers,
                base_height,
                interface_height,
                contact_height: interface_height,
                base_top,
                interface_top,
                contact_top: interface_top + interface_height,
                contact,
            }
        });
        let bottom_gap = support.support_bottom_z_distance;
        Ok(Self {
            layer_height,
            min_layer_height: min_layer_height.min(layer_height),
            max_layer_height: max_layer_height.max(layer_height),
            max_support_layer_height,
            first_layer_height,
            first_object_layer_height: if raft.is_some() { layer_height } else { first_layer_height },
            raft,
            support_bottom: contact(bottom_gap, bottom_interface > 0 && (bottom_gap == 0.0 || top_touches)),
            support_top: contact(support.support_top_z_distance, top_interface > 0 && top_touches),
            object_height,
            z_scale,
        })
    }

    /// Height of the printed object, which differs from that of the model where shrinkage is made up for.
    pub fn printed_height(&self) -> f64 {
        self.object_height * self.z_scale
    }

    /// Height above the bed at which the object starts.
    pub fn object_bottom(&self) -> f64 {
        self.raft.map_or(0.0, |r| r.contact_top + r.contact.gap)
    }

    pub fn raft_layers(&self) -> u32 {
        self.raft.map_or(0, |r| r.layers())
    }

    /// Whether the object's first layer has a height of its own, because it is on the bed.
    pub fn has_first_layer(&self) -> bool {
        self.raft.is_none()
    }

    fn clamp(&self, height: f64) -> f64 {
        height.clamp(self.min_layer_height, self.max_layer_height)
    }
}

#[cfg(test)]
mod tests;
