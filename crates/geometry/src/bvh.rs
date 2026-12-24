//! The bounding volume hierarchy behind [`crate::SegmentTree`] and [`crate::TriangleTree`].

use std::ops::ControlFlow;

use glam::Vec3;

use crate::{Aabb, Rect};

pub(crate) trait Volume: Copy {
    const EMPTY: Self;
    const AXES: usize;
    fn union(self, other: Self) -> Self;
    fn center(&self, axis: usize) -> f64;
}

impl Volume for Rect {
    const EMPTY: Self = Self::EMPTY;
    const AXES: usize = 2;

    fn union(self, other: Self) -> Self {
        Self::union(self, other)
    }

    fn center(&self, axis: usize) -> f64 {
        let (lo, hi) = if axis == 0 { (self.min.x, self.max.x) } else { (self.min.y, self.max.y) };
        f64::from(lo) + f64::from(hi)
    }
}

impl Volume for Aabb<Vec3> {
    const EMPTY: Self = Self::EMPTY;
    const AXES: usize = 3;

    fn union(self, other: Self) -> Self {
        Self::union(self, other)
    }

    fn center(&self, axis: usize) -> f64 {
        f64::from(self.min[axis]) + f64::from(self.max[axis])
    }
}

/// A limit for [`Bvh::descend`] over squared distances that still admits an item exactly `distance` away, although that
/// distance was rounded when its root was taken.
pub(crate) fn just_above_square(distance: f64) -> f64 {
    (distance * distance * (1.0 + 4.0 * f64::EPSILON)).next_up()
}

const LEAF_SIZE: usize = 4;
/// Traversal pushes at most one node per level, and `u32` items make at most 30 levels.
const MAX_DEPTH: usize = 32;

/// A balanced binary tree over items sorted into *slots*.
///
/// The shape follows from the number of items alone, so nodes store only their volume, in depth-first order.
#[derive(Clone, Debug)]
pub(crate) struct Bvh<V> {
    nodes: Vec<V>,
    /// Item in each slot.
    order: Vec<u32>,
}

#[derive(Clone, Copy, Default)]
struct Node {
    index: u32,
    first: u32,
    end: u32,
}

impl Node {
    /// The two halves, or `None` for a leaf.
    #[inline]
    fn children(self) -> Option<(Self, Self)> {
        let leaves = (self.end - self.first).div_ceil(LEAF_SIZE as u32);
        if leaves <= 1 {
            return None;
        }
        let left_leaves = leaves.div_ceil(2);
        let split = self.first + left_leaves * LEAF_SIZE as u32;
        Some((
            Self { index: self.index + 1, first: self.first, end: split },
            Self { index: self.index + 2 * left_leaves, first: split, end: self.end },
        ))
    }
}

struct Stack<T> {
    items: [T; MAX_DEPTH],
    len: usize,
}

impl<T: Copy + Default> Stack<T> {
    fn new() -> Self {
        Self { items: [T::default(); MAX_DEPTH], len: 0 }
    }

    #[inline]
    fn push(&mut self, item: T) {
        self.items[self.len] = item;
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) -> Option<T> {
        self.len = self.len.checked_sub(1)?;
        Some(self.items[self.len])
    }
}

impl<V: Volume> Bvh<V> {
    pub fn build(volumes: &[V]) -> Self {
        let count = u32::try_from(volumes.len()).expect("more than 4 billion items");
        let mut order: Vec<u32> = (0..count).collect();
        let mut nodes = vec![V::EMPTY; (2 * volumes.len().div_ceil(LEAF_SIZE)).saturating_sub(1)];
        if count > 0 {
            Self::build_node(volumes, &mut order, &mut nodes, Node { index: 0, first: 0, end: count });
        }
        Self { nodes, order }
    }

    fn build_node(volumes: &[V], order: &mut [u32], nodes: &mut [V], node: Node) -> V {
        let items = &mut order[node.first as usize..node.end as usize];
        let volume = if let Some((left, right)) = node.children() {
            let extent = |axis: usize| {
                let (lo, hi) = items.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &i| {
                    let c = volumes[i as usize].center(axis);
                    (lo.min(c), hi.max(c))
                });
                hi - lo
            };
            let axis = (0..V::AXES).max_by(|&a, &b| extent(a).total_cmp(&extent(b))).unwrap_or(0);
            // Ties break by index, which makes the tree deterministic.
            items.select_nth_unstable_by((right.first - node.first) as usize, |&a, &b| {
                let key = |i: u32| volumes[i as usize].center(axis);
                key(a).total_cmp(&key(b)).then(a.cmp(&b))
            });
            let left = Self::build_node(volumes, order, nodes, left);
            left.union(Self::build_node(volumes, order, nodes, right))
        } else {
            items.iter().fold(V::EMPTY, |v, &i| v.union(volumes[i as usize]))
        };
        nodes[node.index as usize] = volume;
        volume
    }

    /// Item stored in a slot.
    #[inline]
    pub fn item(&self, slot: usize) -> u32 {
        self.order[slot]
    }

    pub fn order(&self) -> &[u32] {
        &self.order
    }

    pub fn volume(&self) -> V {
        self.nodes.first().copied().unwrap_or(V::EMPTY)
    }

    fn root(&self) -> Option<Node> {
        (!self.nodes.is_empty()).then_some(Node { index: 0, first: 0, end: self.order.len() as u32 })
    }

    /// Calls `visit` for each slot below the volumes that `enter` accepts.
    pub fn visit(
        &self,
        mut enter: impl FnMut(&V) -> bool,
        mut visit: impl FnMut(usize) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let mut stack = Stack::new();
        if let Some(root) = self.root() {
            stack.push(root);
        }
        while let Some(node) = stack.pop() {
            if !enter(&self.nodes[node.index as usize]) {
                continue;
            }
            match node.children() {
                Some((left, right)) => {
                    stack.push(right);
                    stack.push(left);
                }
                None => (node.first..node.end).try_for_each(|slot| visit(slot as usize))?,
            }
        }
        ControlFlow::Continue(())
    }

    /// Visits slots roughly nearest first, skipping volumes whose lower `bound` is not below the current limit.
    /// `visit` returns the new limit.
    pub fn descend(
        &self,
        mut limit: f64,
        bound: impl Fn(&V) -> f64,
        mut visit: impl FnMut(usize, f64) -> f64,
    ) {
        let mut stack = Stack::new();
        if let Some(root) = self.root() {
            stack.push((root, bound(&self.nodes[0])));
        }
        while let Some((node, lower)) = stack.pop() {
            if lower >= limit {
                continue;
            }
            match node.children() {
                Some((left, right)) => {
                    let left = (left, bound(&self.nodes[left.index as usize]));
                    let right = (right, bound(&self.nodes[right.index as usize]));
                    let (near, far) = if right.1 < left.1 { (right, left) } else { (left, right) };
                    stack.push(far);
                    stack.push(near);
                }
                None => {
                    for slot in node.first..node.end {
                        limit = visit(slot as usize, limit);
                    }
                }
            }
        }
    }
}
