use rayon::prelude::*;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon};

use super::{Contact, Normal};
use crate::clearance::cut_contacts;
use crate::stack::{Kind, Slab};

/// A height that a layer has to end at: the bottom of a top contact or the top of a bottom contact.
#[derive(Clone, Copy, Debug)]
enum End {
    Top(usize),
    Bottom(usize),
}

impl Normal<'_> {
    /// Splits the heights between contacts into layers of equal height, and gives contacts theirs if they have none.
    // Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::raft_and_intermediate_support_layers
    pub fn plan_base(&self, contacts: &mut [Contact], bottoms: &[Slab]) -> Vec<Slab> {
        let slicing = &self.object.slicing;
        let first_height = slicing.first_layer_height;
        let raft_top = slicing.raft.map_or(0.0, |r| r.interface_top);
        let max_height = slicing.max_support_layer_height.unwrap_or(slicing.layer_height);
        let min_height = self.params.min_layer_height;

        let mut ends: Vec<(f64, End)> = Vec::with_capacity(contacts.len() + bottoms.len());
        ends.extend(contacts.iter().enumerate().map(|(i, c)| (c.slab.bottom_z, End::Top(i))));
        ends.extend(bottoms.iter().enumerate().map(|(i, b)| (b.print_z, End::Bottom(i))));
        // Stable, so tops stay in front of bottoms.
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        if ends.first().is_some_and(|e| (e.0 - raft_top).abs() < EPSILON_MM) {
            // The raft's own contact.
            ends.remove(0);
        }

        let mut base: Vec<Slab> = Vec::new();
        let slab = |bottom_z: f64, print_z: f64| Slab::new(Kind::Base, bottom_z, print_z);
        let mut previous: Option<(f64, End)> = None;
        for &(z, end) in &ends {
            let last = previous.replace((z, end));
            if (z - first_height).abs() < EPSILON_MM {
                if base.last().is_none_or(|b| b.print_z < first_height) {
                    base.push(slab(0.0, first_height));
                }
                continue;
            }
            let mut from = last.map_or(raft_top, |l| l.0);
            if from.abs() < EPSILON_MM {
                base.push(slab(0.0, first_height));
                from = first_height;
            }
            if z == from {
                continue;
            }
            if !self.object.print.tower.independent_support_layer_height {
                self.add_object_layers(&mut base, from, z);
                continue;
            }
            // The bias keeps rounding errors from splitting a gap of just the largest height.
            let count = |distance: f64| ((distance - EPSILON_MM) / max_height).ceil().max(0.0) as usize;
            let mut layers = count(z - from);
            let mut step = (z - from) / layers.max(1) as f64;
            if let Some((_, End::Top(i))) = last {
                let top = &contacts[i].slab;
                if top.print_z + min_height > top.bottom_z + step {
                    // Go beside the contact, or the next layer would end just above it.
                    base.push(Slab { height: top.height, ..slab(top.bottom_z, top.print_z) });
                    from = top.print_z;
                    layers = count(z - from);
                    if layers == 0 {
                        continue;
                    }
                    step = (z - from) / layers as f64;
                }
            }
            let mut to = z;
            if let End::Top(i) = end
                && !slicing.support_top.touching
            {
                let top = &mut contacts[i].slab;
                top.height = step;
                top.bottom_z = top.print_z - step;
                to = top.bottom_z;
                previous = Some((to, end));
                layers = layers.saturating_sub(1);
            }
            for i in 0..layers {
                let bottom = from + i as f64 * step;
                base.push(slab(bottom, if i + 1 == layers { to } else { bottom + step }));
            }
        }
        base
    }

    fn add_object_layers(&self, base: &mut Vec<Slab>, from: f64, to: f64) {
        let layers = self.object.plan.layers();
        let first = layers.partition_point(|l| l.print_z < from + EPSILON_MM);
        if let Some(raft) = self.object.slicing.raft
            && first == 0
            && from == raft.interface_top
        {
            base.push(Slab::new(Kind::Base, raft.interface_top, self.object.slicing.object_bottom()));
        }
        for i in first..layers.partition_point(|l| l.print_z < to + EPSILON_MM) {
            let bottom = i.checked_sub(1).map_or(layers[i].bottom_z(), |below| layers[below].print_z);
            base.push(Slab { height: layers[i].height, ..Slab::new(Kind::Base, bottom, layers[i].print_z) });
        }
    }

    /// Gives base layers the area of the columns at their height, without the contacts.
    // Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::generate_base_layers
    pub fn fill_base(&self, base: &mut [Slab], tops: &[Slab], bottoms: &[Slab], columns: &[MultiPolygon]) {
        let layers = self.object.plan.layers();
        base.par_iter_mut().for_each(|slab| {
            let end = tops.partition_point(|t| t.bottom_z <= slab.print_z - EPSILON_MM);
            slab.area =
                match layers.partition_point(|l| l.print_z <= slab.print_z + EPSILON_MM).checked_sub(1) {
                    Some(layer) => columns[layer].clone(),
                    None => {
                        // Below the object's first layer, columns do not know about contacts beside that layer yet.
                        let beside =
                            tops[end..].iter().take_while(|t| t.print_z <= layers[0].print_z + EPSILON_MM);
                        let beside: Vec<&MultiPolygon> = beside.map(|t| &t.area).collect();
                        if beside.is_empty() { columns[0].clone() } else { (&columns[0], &beside).merged() }
                    }
                };
            if slab.area.is_empty() {
                return;
            }
            // Slabs that only overlap in part share the height, see `toolpaths`.
            let inside = |other: &Slab, bottom: f64| {
                slab.print_z <= other.print_z + EPSILON_MM && slab.bottom_z >= bottom - EPSILON_MM
            };
            let mut contacts: Vec<&Slab> = tops[..end]
                .iter()
                .rev()
                .take_while(|t| t.print_z >= slab.bottom_z + EPSILON_MM)
                .filter(|t| inside(t, t.bottom_z))
                .collect();
            let end = bottoms.partition_point(|b| b.line_bottom() <= slab.print_z - EPSILON_MM);
            contacts.extend(
                bottoms[..end]
                    .iter()
                    .rev()
                    .take_while(|b| b.print_z >= slab.bottom_z + EPSILON_MM)
                    .filter(|b| inside(b, b.line_bottom())),
            );
            cut_contacts(slab, &contacts);
        });
    }
}
