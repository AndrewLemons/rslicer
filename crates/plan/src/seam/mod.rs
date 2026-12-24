//! Where loops start and end.

use rslicer_print::{ChainBuf, ChainPoint, LayerId};

/// The seams of an object.
#[derive(Debug)]
pub struct Seams {}

/// A seam on a loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub at: ChainPoint,
    /// How far in mm the wall hangs over the layer below there.
    pub overhang: f64,
}

impl Seams {
    /// The seam for the loop in `buf`, wall `chain` of a layer. `from` is where the nozzle is.
    pub fn place(
        &self,
        _layer: LayerId,
        _chain: usize,
        _buf: &ChainBuf,
        _from: rslicer_geometry::Point,
    ) -> Option<Placement> {
        None
    }
}
