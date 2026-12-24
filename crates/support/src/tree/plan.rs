use rslicer_geometry::EPSILON_MM;

use super::Tree;
use super::node::{Forest, NodeId};

/// A layer of support, and the object layer at its height.
#[derive(Clone, Copy, Debug)]
pub struct TreeLayer {
    pub print_z: f64,
    pub height: f64,
    pub object: usize,
}

impl Tree<'_> {
    /// Plans layers that end at the tips, and moves `nodes` from object layers to these.
    // Orca: TreeSupport.cpp::TreeSupport::plan_layer_heights
    pub fn plan(&self, nodes: &mut Vec<Vec<NodeId>>, forest: &mut Forest) -> Vec<TreeLayer> {
        let object = self.object.plan.layers();
        let mut layers = Vec::new();
        if self.object.print.tower.independent_support_layer_height {
            let slicing = &self.object.slicing;
            let max_height = slicing.max_support_layer_height.unwrap_or(slicing.layer_height);
            let first = &object[0];
            // (height, top or bottom of tips), without duplicates.
            let mut ends = vec![first.print_z];
            for tips in nodes.iter().skip(1) {
                if let Some(&tip) = tips.first() {
                    let tip = &forest[tip];
                    ends.push(tip.print_z);
                    ends.push(first.print_z.max(tip.print_z - tip.height));
                }
            }
            ends.sort_by(f64::total_cmp);
            ends.dedup();
            layers.push((first.print_z, first.height));
            let mut from = ends[0];
            for &to in &ends[1..] {
                let distance = to - from;
                if distance < slicing.min_layer_height - EPSILON_MM {
                    continue;
                }
                let count = (distance / max_height - 1e-9).ceil().max(1.0);
                let step = distance / count;
                layers.extend((1..=count as usize).map(|i| (from + i as f64 * step, step)));
                from = to;
            }
        } else {
            layers.extend(object.iter().map(|l| (l.print_z, l.height)));
        }
        let object_at = |z: f64| object.partition_point(|l| l.print_z < z).min(object.len() - 1);
        let layers: Vec<TreeLayer> = layers
            .into_iter()
            .map(|(print_z, height)| TreeLayer { print_z, height, object: object_at(print_z - height / 2.0) })
            .collect();

        let mut moved = vec![Vec::new(); layers.len()];
        for tips in std::mem::take(nodes) {
            let Some(&tip) = tips.first() else { continue };
            let z = forest[tip].print_z;
            let above = layers.partition_point(|l| l.print_z < z).min(layers.len() - 1);
            let nearest = match above.checked_sub(1) {
                Some(below) if z - layers[below].print_z <= (layers[above].print_z - z).abs() => below,
                _ => above,
            };
            moved[nearest].extend(tips);
        }
        // The gap to the object may take several layers now.
        for (i, tips) in moved.iter().enumerate() {
            let Some(&tip) = tips.first() else { continue };
            let gap = forest[tip].height;
            let height = layers[i].height;
            if (gap - height).abs() < EPSILON_MM || self.gap < EPSILON_MM && gap < EPSILON_MM {
                continue;
            }
            let mut total = 0.0;
            let mut count = 0;
            for layer in layers[..=i].iter().rev() {
                total += layer.height;
                count += 1;
                if total > gap - EPSILON_MM {
                    break;
                }
            }
            for &tip in tips {
                forest[tip].height = height;
                forest[tip].level = -count;
            }
        }
        *nodes = moved;
        layers
    }
}
