use rslicer_geometry::{Point, Vector, glam::DVec2};

use super::node::{Forest, NodeId, NodeKind};

const ROUNDS: usize = 100;

/// Straightens branches from their feet up to their tips.
// Orca: TreeSupport.cpp::TreeSupport::smooth_nodes
pub fn smooth(nodes: &[Vec<NodeId>], forest: &mut Forest) {
    let mut smoothed = vec![false; forest.nodes.len()];
    let (mut now, mut next): (Vec<(DVec2, f64)>, Vec<(DVec2, f64)>) = (Vec::new(), Vec::new());
    let mut branch: Vec<NodeId> = Vec::new();
    for &foot in nodes.iter().flatten() {
        if smoothed[foot as usize] {
            continue;
        }
        branch.clear();
        // Where a branch joins another, that end stays. Columns can be far away from the branches they took in.
        branch.extend(forest[foot].child.filter(|&c| forest[c].kind == NodeKind::Circle));
        let mut id = Some(foot);
        while let Some(node) = id.filter(|&n| !smoothed[n as usize]) {
            branch.push(node);
            id = forest[node].parent;
        }
        if branch.len() < 3 {
            continue;
        }
        now.clear();
        now.extend(branch.iter().map(|&n| (forest[n].position.as_f64(), forest[n].radius)));
        next.clone_from(&now);
        for round in 1..=ROUNDS {
            for (out, around) in next[1..].iter_mut().zip(now.windows(3)) {
                *out = (
                    (around[0].0 + around[1].0 + around[2].0) / 3.0,
                    (around[0].1 + around[1].1 + around[2].1) / 3.0,
                );
            }
            if round < ROUNDS {
                std::mem::swap(&mut now, &mut next);
            }
        }
        for i in 1..branch.len() - 1 {
            let node = &mut forest[branch[i]];
            node.position = Point::from_f64(next[i].0);
            node.radius = next[i].1;
            node.movement = Vector::from_f64((now[i + 1].0 - now[i - 1].0) / 2.0);
            smoothed[branch[i] as usize] = true;
        }
    }
}
