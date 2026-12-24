use rslicer_geometry::{Area, ExPolygonRef, MultiPolygon, Ring};

use crate::RegionId;

/// What an area of a layer has above and below it, which decides how it is filled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SurfaceKind {
    /// Open to the air above.
    Top,
    /// On the bed, or on support with no gap.
    Bottom,
    /// A bottom over air or over support with a gap, or an extra layer over one, printed as a bridge.
    BottomBridge,
    /// Sparse infill.
    Internal,
    /// Solid infill inside of the object: shells, and areas too small for sparse infill.
    InternalSolid,
    /// Solid infill printed as a bridge over sparse infill, or an extra layer over one.
    InternalBridge,
    /// Left empty because a thicker layer of combined infill above covers it.
    Void,
}

// Orca: Surface.hpp. Its stPerimeter is never made, and stInternalAfterExternalBridge and stSecondInternalBridge become
// ordinary bridges before the step that makes them ends.
impl SurfaceKind {
    pub const fn is_top(self) -> bool {
        matches!(self, Self::Top)
    }

    pub const fn is_bottom(self) -> bool {
        matches!(self, Self::Bottom | Self::BottomBridge)
    }

    /// Visible from outside.
    pub const fn is_external(self) -> bool {
        self.is_top() || self.is_bottom()
    }

    pub const fn is_bridge(self) -> bool {
        matches!(self, Self::BottomBridge | Self::InternalBridge)
    }

    pub const fn is_solid(self) -> bool {
        !matches!(self, Self::Internal | Self::Void)
    }
}

/// How an area is to be filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub kind: SurfaceKind,
    /// Layers that one line fills in height. More than 1 where infill is combined.
    pub layers: u16,
    /// Line height in mm: that of the layer, or of the combined layers.
    pub thickness: f32,
    /// Direction of bridging lines in radians, if one was found.
    pub bridge_angle: Option<f32>,
}

impl Surface {
    pub const fn new(kind: SurfaceKind, thickness: f32) -> Self {
        Self { kind, layers: 1, thickness, bridge_angle: None }
    }
}

/// Areas of a layer, separated by region, in one buffer.
///
/// Write the regions in order: [`push`](Self::push) the areas of region 0, call [`end_region`](Self::end_region), and
/// so on. Regions never ended read as empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegionAreas {
    areas: MultiPolygon,
    /// End of each region in `areas`.
    ends: Vec<u32>,
}

impl RegionAreas {
    pub const fn new() -> Self {
        Self { areas: MultiPolygon::new(), ends: Vec::new() }
    }

    /// Collects the areas of each region, in the order of the regions.
    pub fn from_regions<'a, I>(regions: impl IntoIterator<Item = I>) -> Self
    where
        I: IntoIterator<Item = ExPolygonRef<'a>>,
    {
        let mut out = Self::new();
        for region in regions {
            region.into_iter().for_each(|area| out.push(area));
            out.end_region();
        }
        out.shrink_to_fit();
        out
    }

    pub fn push(&mut self, area: ExPolygonRef<'_>) {
        self.areas.push(area);
    }

    /// Ends the current region, and returns its id.
    pub fn end_region(&mut self) -> RegionId {
        self.ends.push(u32::try_from(self.areas.len()).expect("too many areas in a layer"));
        RegionId::from_index(self.ends.len() - 1)
    }

    pub fn region_count(&self) -> usize {
        self.ends.len()
    }

    fn range(&self, region: RegionId) -> std::ops::Range<usize> {
        let end = |i: usize| self.ends.get(i).or(self.ends.last()).map_or(0, |&e| e as usize);
        (if region.0 == 0 { 0 } else { end(region.index() - 1) })..end(region.index())
    }

    pub fn region(&self, region: RegionId) -> AreaSlice<'_> {
        AreaSlice { areas: &self.areas, range: self.range(region) }
    }

    pub fn regions(&self) -> impl ExactSizeIterator<Item = (RegionId, AreaSlice<'_>)> {
        (0..self.ends.len()).map(|i| (RegionId::from_index(i), self.region(RegionId::from_index(i))))
    }

    /// The areas of all regions together.
    pub fn all(&self) -> &MultiPolygon {
        &self.areas
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    pub fn shrink_to_fit(&mut self) {
        self.areas.shrink_to_fit();
        self.ends.shrink_to_fit();
    }
}

/// Some consecutive areas of a [`MultiPolygon`].
#[derive(Clone, Debug)]
pub struct AreaSlice<'a> {
    areas: &'a MultiPolygon,
    range: std::ops::Range<usize>,
}

impl<'a> AreaSlice<'a> {
    pub fn len(&self) -> usize {
        self.range.len()
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = ExPolygonRef<'a>> + Clone + use<'a> {
        let areas = self.areas;
        self.range.clone().map(move |i| areas.get(i).expect("the range is within the areas"))
    }

    /// All rings, contours and holes.
    pub fn rings(&self) -> impl Iterator<Item = &'a Ring> + Clone + use<'a> {
        self.iter().flat_map(|a| a.rings())
    }

    /// Area in square units.
    pub fn area(&self) -> f64 {
        self.iter().map(|a| a.area()).sum()
    }

    pub fn to_multi_polygon(&self) -> MultiPolygon {
        self.iter().collect()
    }
}

/// Lets [`AreaOps`](rslicer_geometry::AreaOps) work on the areas of a region without a copy.
impl Area for AreaSlice<'_> {
    fn outlines(&self) -> impl Iterator<Item = &Ring> + Clone {
        self.rings()
    }
}

/// The surfaces of a layer, separated by region. Written like [`RegionAreas`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surfaces {
    areas: RegionAreas,
    /// One per area.
    surfaces: Vec<Surface>,
}

impl Surfaces {
    pub const fn new() -> Self {
        Self { areas: RegionAreas::new(), surfaces: Vec::new() }
    }

    pub fn push(&mut self, surface: Surface, area: ExPolygonRef<'_>) {
        self.areas.push(area);
        self.surfaces.push(surface);
    }

    pub fn end_region(&mut self) -> RegionId {
        self.areas.end_region()
    }

    pub fn region(
        &self,
        region: RegionId,
    ) -> impl ExactSizeIterator<Item = (Surface, ExPolygonRef<'_>)> + Clone {
        let range = self.areas.range(region);
        self.surfaces[range].iter().copied().zip(self.areas.region(region).iter())
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (Surface, ExPolygonRef<'_>)> + Clone {
        self.surfaces.iter().copied().zip(self.areas.areas.iter())
    }

    /// The areas alone.
    pub fn areas(&self) -> &RegionAreas {
        &self.areas
    }

    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }

    pub fn shrink_to_fit(&mut self) {
        self.areas.shrink_to_fit();
        self.surfaces.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{AreaOps, ExPolygon, Point, Polygon};

    use super::*;

    fn square(size: i32) -> ExPolygon {
        ExPolygon::new(Polygon::new([(0, 0), (size, 0), (size, size), (0, size)].map(Point::from).to_vec()))
    }

    #[test]
    fn regions_stay_apart() {
        let (a, b) = (square(10), square(20));
        let areas = RegionAreas::from_regions([vec![a.as_ref()], vec![], vec![b.as_ref(), a.as_ref()]]);
        let sizes = |r| areas.region(RegionId(r)).iter().map(|a| a.area()).collect::<Vec<_>>();
        assert_eq!((sizes(0), sizes(1), sizes(2)), (vec![100.0], vec![], vec![400.0, 100.0]));
        assert!(areas.region(RegionId(3)).is_empty(), "a region that was never written");
        assert!(RegionAreas::new().region(RegionId(0)).is_empty());
        let common = areas.region(RegionId(2)).intersection(&areas.region(RegionId(0)));
        assert_eq!(common.area(), 100.0);
        assert_eq!(areas.regions().map(|(_, r)| r.len()).sum::<usize>(), areas.all().len());
    }

    #[test]
    fn surfaces_keep_their_attributes() {
        let (a, b) = (square(10), square(20));
        let mut s = Surfaces::new();
        s.end_region();
        s.push(Surface::new(SurfaceKind::Top, 0.2), a.as_ref());
        s.push(
            Surface { bridge_angle: Some(1.0), ..Surface::new(SurfaceKind::BottomBridge, 0.2) },
            b.as_ref(),
        );
        s.end_region();
        assert_eq!(s.region(RegionId(0)).len(), 0);
        let (surface, area) = s.region(RegionId(1)).nth(1).unwrap();
        assert_eq!(
            (surface.kind, surface.bridge_angle, area.area()),
            (SurfaceKind::BottomBridge, Some(1.0), 400.0)
        );
        assert!(size_of::<Surface>() <= 16, "the reference's Surface takes 96 bytes before its points");
    }
}
