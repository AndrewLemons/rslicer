use std::sync::Arc;

use rslicer_geometry::{MultiPolygon, Point, Vector};

pub type NodeId = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NodeKind {
    #[default]
    Circle,
    /// Goes straight down with the outline of the overhang, as normal support does.
    Column,
}

/// A cross section of a branch on a layer. Lengths are in mm.
// Orca: TreeSupport.hpp::SupportNode
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub position: Point,
    /// From the node above.
    pub movement: Vector,
    /// 0 if it follows from the depth.
    pub radius: f64,
    /// How far the next node may be.
    pub reach: f64,
    pub kind: NodeKind,
    /// Below a tip of the object that is weak itself, which the support has to come close to.
    pub under_tip: bool,
    /// Layers below the first one printed. Negative in the gap to the object.
    pub level: i32,
    /// Distance to the overhang.
    pub depth: f64,
    /// How many more layers, this one included, belong to the interface.
    pub interface: i32,
    pub to_bed: bool,
    pub height: f64,
    pub print_z: f64,
    /// Where the painted face looks that this branch supports.
    pub direction: Vector,
    pub overhang: Arc<MultiPolygon>,
    /// Merged into another one, or at its end.
    pub is_done: bool,
    /// Found to have no way down, so not to be printed.
    pub is_pruned: bool,
    /// The node above that this one continues.
    pub parent: Option<NodeId>,
    /// All nodes above that end here.
    pub parents: Vec<NodeId>,
    pub child: Option<NodeId>,
    /// Nodes of the same layer that this one stands for.
    pub merged: Vec<NodeId>,
}

#[derive(Debug, Default)]
pub struct Forest {
    pub nodes: Vec<Node>,
}

impl std::ops::Index<NodeId> for Forest {
    type Output = Node;
    fn index(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }
}

impl std::ops::IndexMut<NodeId> for Forest {
    fn index_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id as usize]
    }
}

impl Forest {
    pub fn add(&mut self, node: Node) -> NodeId {
        self.nodes.push(node);
        (self.nodes.len() - 1) as NodeId
    }

    /// Adds the node that continues `parent`, and what merged into it, on a layer of `height` ending at `print_z`.
    pub fn extend(
        &mut self,
        parent: NodeId,
        position: Point,
        (print_z, height): (f64, f64),
        to_bed: bool,
        growth: f64,
    ) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let above = &mut self[parent];
        above.child = Some(id);
        let depth = above.depth + above.height;
        let mut parents = vec![parent];
        parents.extend(&above.merged);
        let node = Node {
            position,
            movement: position - above.position,
            radius: if above.radius > 0.0 { above.radius + (depth - above.depth) * growth } else { 0.0 },
            reach: 0.0,
            kind: above.kind,
            under_tip: above.under_tip,
            level: above.level + 1,
            depth,
            interface: above.interface - i32::from(above.level >= 0),
            to_bed,
            height,
            print_z,
            direction: above.direction,
            overhang: above.overhang.clone(),
            is_done: false,
            is_pruned: false,
            parent: Some(parent),
            child: None,
            merged: Vec::new(),
            parents,
        };
        for &other in &node.parents[1..] {
            self.nodes[other as usize].child = Some(id);
        }
        self.add(node)
    }

    /// Takes a branch without a way down out of the forest, with all that merged into it.
    pub fn prune(&mut self, leaf: NodeId) {
        let mut leaves = vec![leaf];
        while let Some(leaf) = leaves.pop() {
            let mut next = Some(leaf);
            while let Some(id) = next.filter(|&id| !self[id].is_pruned) {
                let Node { parent, child, .. } = self[id];
                if parent.is_some() {
                    for above in self[id].parents.clone() {
                        if self[above].child == Some(id) {
                            self[above].child = child;
                        }
                    }
                }
                if let Some(child) = child {
                    let parents = self[id].parents.clone();
                    let below = &mut self[child];
                    if below.parent == Some(id) {
                        below.parent = parent;
                    }
                    below.parents.retain(|&p| p != id);
                    below.parents.extend(parents);
                }
                self[id].is_pruned = true;
                for i in 0..self[id].merged.len() {
                    let other = self[id].merged[i];
                    if !self[other].is_pruned {
                        leaves.push(other);
                    }
                }
                next = parent;
            }
        }
    }
}
