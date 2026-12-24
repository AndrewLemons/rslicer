use rslicer_geometry::{EPSILON_MM, MultiPolygon};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    RaftBase,
    RaftInterface,
    /// Stands on the object.
    BottomContact,
    BottomInterface,
    /// Filled columns.
    Base,
    /// Hollow, walls only.
    Branch,
    /// A branch that leans so far that one wall would not hold it.
    LeaningBranch,
    /// As dense as the interface but of the base's filament, so that the two hold together.
    BaseInterface,
    TopInterface,
    /// The lowest layer of interface on branches, which has to span the gaps between them.
    InterfaceDeck,
    /// The same, of the base's filament.
    BaseInterfaceDeck,
    /// Carries the object.
    TopContact,
}

/// Support of one kind at one height. Several can end at the same height, and they may differ in thickness.
// Orca: SupportLayer.hpp::SupportGeneratorLayer
#[derive(Clone, Debug)]
pub struct Slab {
    pub kind: Kind,
    /// Where the nozzle is, in mm above the bed.
    pub print_z: f64,
    /// Lower than `print_z - height` over a gap.
    pub bottom_z: f64,
    pub height: f64,
    /// Printed as round threads across the gap to the object below.
    pub bridging: bool,
    pub area: MultiPolygon,
}

impl Slab {
    pub fn new(kind: Kind, bottom_z: f64, print_z: f64) -> Self {
        Self {
            kind,
            print_z,
            bottom_z,
            height: print_z - bottom_z,
            bridging: false,
            area: MultiPolygon::new(),
        }
    }

    /// Bottom of the lines.
    pub fn line_bottom(&self) -> f64 {
        self.print_z - self.height
    }
}

/// All support of an object by kind. Every list goes up.
#[derive(Debug, Default)]
pub struct Stack {
    pub raft: Vec<Slab>,
    /// Columns of support that go through the raft's interface layers, as the only thing there that is not interface.
    pub raft_columns: MultiPolygon,
    pub bottom_contacts: Vec<Slab>,
    pub top_contacts: Vec<Slab>,
    /// For each top contact, the overhangs it carries. Snug interfaces and contact loops follow them.
    pub overhangs: Vec<MultiPolygon>,
    pub base: Vec<Slab>,
    pub interfaces: Vec<Slab>,
    pub base_interfaces: Vec<Slab>,
}

impl Stack {
    pub fn is_empty(&self) -> bool {
        self.raft.is_empty()
            && self.top_contacts.is_empty()
            && self.base.is_empty()
            && self.interfaces.is_empty()
    }
}

/// All slabs that end at one height.
#[derive(Debug)]
pub struct StackLayer<'a> {
    pub print_z: f64,
    /// Of the thinnest slab.
    pub height: f64,
    pub slabs: Vec<&'a Slab>,
}

impl Stack {
    /// Every slab with an area, by height.
    // Orca: SupportCommon.cpp::generate_support_layers
    pub fn layers(&self) -> Vec<StackLayer<'_>> {
        let lists = [
            &self.raft,
            &self.bottom_contacts,
            &self.top_contacts,
            &self.base,
            &self.interfaces,
            &self.base_interfaces,
        ];
        let mut slabs: Vec<&Slab> = lists.into_iter().flatten().filter(|s| !s.area.is_empty()).collect();
        slabs.sort_by(|a, b| a.print_z.total_cmp(&b.print_z).then(b.height.total_cmp(&a.height)));
        slabs
            .chunk_by(|a, b| b.print_z <= a.print_z + EPSILON_MM)
            .map(|same| StackLayer {
                print_z: f64::midpoint(same[0].print_z, same[same.len() - 1].print_z),
                height: same.iter().map(|s| s.height).fold(f64::INFINITY, f64::min),
                slabs: same.to_vec(),
            })
            .collect()
    }
}

/// Index of the first slab that ends at `z` or above.
pub fn first_at(slabs: &[Slab], z: f64) -> usize {
    slabs.partition_point(|s| s.print_z < z - EPSILON_MM)
}

/// The slab that ends at `z`.
pub fn at(slabs: &[Slab], z: f64) -> Option<usize> {
    let i = first_at(slabs, z);
    slabs.get(i).is_some_and(|s| s.print_z < z + EPSILON_MM).then_some(i)
}
