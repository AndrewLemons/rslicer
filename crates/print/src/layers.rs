use std::ops::{Index, IndexMut};
use std::sync::Arc;

use rslicer_config::{Step, Steps};
use rslicer_geometry::{MultiPolygon, Point, Rect};

use crate::{IslandId, LayerId, LayerPlan, RegionAreas, Surfaces, Toolpaths};

/// One item for each object layer, from the bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layered<T>(Vec<T>);

impl<T> Layered<T> {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, id: LayerId) -> Option<&T> {
        self.0.get(id.index())
    }

    pub fn below(&self, id: LayerId) -> Option<&T> {
        self.get(id.below()?)
    }

    pub fn above(&self, id: LayerId) -> Option<&T> {
        self.get(id.above())
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (LayerId, &T)> + DoubleEndedIterator + Clone {
        self.0.iter().enumerate().map(|(i, item)| (LayerId::from_index(i), item))
    }

    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

impl<T> From<Vec<T>> for Layered<T> {
    fn from(items: Vec<T>) -> Self {
        Self(items)
    }
}

impl<T> FromIterator<T> for Layered<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self(items.into_iter().collect())
    }
}

impl<T> Index<LayerId> for Layered<T> {
    type Output = T;

    fn index(&self, id: LayerId) -> &T {
        &self.0[id.index()]
    }
}

impl<T> IndexMut<LayerId> for Layered<T> {
    fn index_mut(&mut self, id: LayerId) -> &mut T {
        &mut self.0[id.index()]
    }
}

/// The separate areas of a layer, all regions merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IslandLayer {
    areas: MultiPolygon,
    /// One per area.
    bounds: Vec<Rect>,
}

impl IslandLayer {
    pub fn new(mut areas: MultiPolygon) -> Self {
        areas.shrink_to_fit();
        let bounds = areas.iter().map(|a| a.bounds()).collect();
        Self { areas, bounds }
    }

    pub fn areas(&self) -> &MultiPolygon {
        &self.areas
    }

    pub fn bounds(&self, island: IslandId) -> Rect {
        self.bounds[island.index()]
    }

    /// The island that contains `p`, its boundary included.
    pub fn at(&self, p: Point) -> Option<IslandId> {
        let mut islands = self.areas.iter().zip(&self.bounds);
        islands.position(|(area, bounds)| bounds.contains(p) && area.contains(p)).map(IslandId::from_index)
    }
}

/// What walls leave for the steps after them, separated by region.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WallAreas {
    /// The area within the walls to be filled, with the overlap of infill and walls.
    pub fill: RegionAreas,
    /// The same without that overlap.
    pub without_overlap: RegionAreas,
}

/// Lines that bridging infill could not anchor, as pairs of points. Support has to hold them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BridgeEdges(pub Vec<[Point; 2]>);

/// A support or raft layer. Their heights are independent of the object's layers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportLayer {
    /// Top of the layer in mm above the bed.
    pub print_z: f64,
    pub height: f64,
    /// Part of the raft, below the object.
    pub raft: bool,
    pub toolpaths: Toolpaths,
    /// The area covered, to keep travel moves and skirts clear of it.
    pub islands: MultiPolygon,
}

/// Places on a layer that a travel move had better avoid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hazards {
    /// Overhangs, which may have curled up.
    pub overhangs: MultiPolygon,
    /// Lines estimated to have curled up, and by how much in mm.
    pub curled: Vec<([Point; 2], f32)>,
}

macro_rules! outputs {
    ($($(#[$doc:meta])* $name:ident, $field:ident: $type:ty, $from:ident => [$($to:ident),*];)*) => {
        /// The results of the steps, which are kept and dropped one by one.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Output {
            $($(#[$doc])* $name,)*
        }

        impl Output {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The step that makes the output.
            pub const fn producer(self) -> Step {
                match self {
                    $(Self::$name => Step::$from,)*
                }
            }

            /// The steps that read the output. Once they are done it can go.
            pub const fn consumers(self) -> Steps {
                match self {
                    $(Self::$name => Steps::of(&[$(Step::$to),*]),)*
                }
            }
        }

        /// The results for one object. Each is immutable once made, and shared, so that steps can run while others
        /// are cached or dropped.
        #[derive(Clone, Debug, Default)]
        pub struct ObjectLayers {
            $($(#[$doc])* pub $field: Option<Arc<$type>>,)*
        }

        impl ObjectLayers {
            pub fn has(&self, output: Output) -> bool {
                match output {
                    $(Output::$name => self.$field.is_some(),)*
                }
            }

            pub fn drop_output(&mut self, output: Output) {
                match output {
                    $(Output::$name => self.$field = None,)*
                }
            }
        }
    };
}

outputs! {
    /// Heights of the layers.
    Plan, plan: LayerPlan, Slice => [Walls, Shells, Infill, Support, Tools, SkirtBrim, Gcode];
    /// The separate areas of each layer.
    Islands, islands: Layered<IslandLayer>, Slice => [Walls, Shells, Infill, Support, SkirtBrim, Gcode];
    /// The outline of each region.
    Outlines, outlines: Layered<RegionAreas>, Slice => [Walls, Shells, Infill, Support, Tools, SkirtBrim, Gcode];
    /// Walls, with gap fill.
    Walls, walls: Layered<Toolpaths>, Walls => [Support, Tools, Gcode];
    /// The room that walls leave.
    WallAreas, wall_areas: Layered<WallAreas>, Walls => [Shells, Infill];
    /// Places that travel moves avoid.
    Hazards, hazards: Layered<Hazards>, Walls => [Gcode];
    /// What is open above or below, before walls are taken off. Ironing and support start from these.
    Exposed, exposed: Layered<Surfaces>, Shells => [Infill, Support, Gcode];
    /// The areas to fill, within the walls.
    FillSurfaces, fill_surfaces: Layered<Surfaces>, Shells => [Infill, Support, Gcode];
    /// Unanchored ends of bridges.
    BridgeEdges, bridge_edges: Layered<BridgeEdges>, Shells => [Support];
    /// Infill and ironing.
    Fills, fills: Layered<Toolpaths>, Infill => [Support, Tools, Gcode];
    /// Support and raft, by height.
    Support, support: Vec<SupportLayer>, Support => [Tools, SkirtBrim, Gcode];
}

impl ObjectLayers {
    /// Drops the outputs whose readers are all in `done`. Call it when nothing is to be kept for a quick re-slice.
    pub fn release(&mut self, done: Steps) {
        for &output in Output::ALL {
            if output.consumers().iter().all(|step| done.contains(step)) {
                self.drop_output(output);
            }
        }
    }

    /// Drops the outputs of steps that have to run again.
    pub fn invalidate(&mut self, steps: Steps) {
        for &output in Output::ALL {
            if steps.contains(output.producer()) {
                self.drop_output(output);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{ExPolygon, Polygon};

    use super::*;

    #[test]
    fn outputs_live_as_long_as_they_are_read() {
        let mut layers = ObjectLayers {
            islands: Some(Arc::default()),
            wall_areas: Some(Arc::default()),
            fills: Some(Arc::default()),
            ..ObjectLayers::default()
        };
        layers.release(Steps::of(&[Step::Slice, Step::Walls, Step::Shells]));
        assert!(layers.has(Output::WallAreas), "infill still reads it");
        layers.release(Steps::of(&[Step::Slice, Step::Walls, Step::Shells, Step::Infill]));
        assert!(!layers.has(Output::WallAreas) && layers.has(Output::Islands));
        layers.invalidate(Step::Infill.affected());
        assert!(!layers.has(Output::Fills) && layers.has(Output::Islands));
    }

    #[test]
    fn consumers_come_after_producers() {
        for &output in Output::ALL {
            assert!(!output.consumers().is_empty());
            assert!(output.consumers().iter().all(|s| s as u8 > output.producer() as u8), "{output:?}");
        }
    }

    #[test]
    fn finds_islands() {
        let square = |x: i32| {
            let corners = [(x, 0), (x + 10, 0), (x + 10, 10), (x, 10)].map(Point::from);
            ExPolygon::new(Polygon::new(corners.to_vec()))
        };
        let (a, b) = (square(0), square(20));
        let layer = IslandLayer::new([a.as_ref(), b.as_ref()].into_iter().collect());
        assert_eq!(layer.at(Point::new(25, 5)), Some(IslandId(1)));
        assert_eq!(layer.at(Point::new(15, 5)), None);
        assert_eq!(layer.bounds(IslandId(1)).min, Point::new(20, 0));
    }

    #[test]
    fn neighbours() {
        let layers = Layered::from(vec!['a', 'b']);
        assert_eq!((layers.below(LayerId(0)), layers.above(LayerId(0))), (None, Some(&'b')));
        assert_eq!((layers.below(LayerId(1)), layers.above(LayerId(1))), (Some(&'a'), None));
    }
}
