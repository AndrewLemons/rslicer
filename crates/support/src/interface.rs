//! Makes support near the object denser.

use rayon::prelude::*;
use rslicer_config::enums::SupportStyle;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};

use crate::params::Params;
use crate::stack::{Kind, Slab, Stack};
use crate::util::{SQUARE, add, smooth_outward};

/// Turns base within a few layers of contacts into interface.
// Orca: SupportCommon.cpp::generate_interface_layers
pub fn split(stack: &mut Stack, params: &Params) {
    if stack.base.is_empty() || !params.has_interfaces() {
        return;
    }
    let (top_layers, top_only) = params.top.below_contact();
    let (bottom_layers, bottom_only) = params.bottom.below_contact();
    let line = mm_to_units_f64(params.interface_flow.spacing());
    // Grid cells are regular already, and their holes are meant.
    let smooth = params.style != SupportStyle::Grid;
    let regularize = |areas: &[&MultiPolygon], density: f64| {
        if areas.is_empty() {
            return MultiPolygon::new();
        }
        if !smooth {
            return areas.snug();
        }
        let closing = 1.5 * line;
        smooth_outward(&areas.offset_twice(closing + line / density, -closing, SQUARE), closing)
    };

    let heights: Vec<(f64, f64)> = stack.base.iter().map(|b| (b.bottom_z, b.print_z)).collect();
    let last = heights.len() - 1;
    let (tops, overhangs, bottoms) = (&stack.top_contacts, &stack.overhangs, &stack.bottom_contacts);
    let split = |(i, base): (usize, &mut Slab)| {
        let mut top = [Vec::new(), Vec::new()];
        if top_layers > 0 {
            let highest = heights[(i + top_layers - 1).min(last)].1;
            let highest_dense = match top_only {
                n if n == top_layers => f64::INFINITY,
                0 => f64::NEG_INFINITY,
                n => heights[(i + n - 1).min(last)].1,
            };
            let first = tops.partition_point(|t| t.print_z < base.print_z);
            for (t, contact) in tops.iter().enumerate().skip(first) {
                if contact.bottom_z - EPSILON_MM > highest {
                    break;
                }
                // Overhangs of different layers join without a gap, contacts of snug support may not.
                let area = if params.style == SupportStyle::Snug { &overhangs[t] } else { &contact.area };
                top[usize::from(contact.bottom_z - EPSILON_MM > highest_dense)].push(area);
            }
        }
        let mut bottom = [Vec::new(), Vec::new()];
        if bottom_layers > 0 {
            let lowest = heights[(i + 1).saturating_sub(bottom_layers)].0;
            let lowest_dense = match bottom_only {
                n if n == bottom_layers => f64::NEG_INFINITY,
                0 => f64::INFINITY,
                n => heights[i.saturating_sub(n)].0,
            };
            let first = bottoms.partition_point(|b| b.print_z < lowest - EPSILON_MM);
            for contact in bottoms[first..].iter().take_while(|b| b.print_z - EPSILON_MM <= base.bottom_z) {
                bottom[usize::from(contact.print_z - EPSILON_MM <= lowest_dense)].push(&contact.area);
            }
        }
        let mut take = |top: &[&MultiPolygon], bottom: &[&MultiPolygon], kind: Kind| {
            if top.is_empty() && bottom.is_empty() || base.area.is_empty() {
                return None;
            }
            let mut dense = regularize(top, params.top.density);
            add(&mut dense, regularize(bottom, params.bottom.density));
            let area = dense.intersection(&base.area);
            if area.is_empty() {
                return None;
            }
            base.area = base.area.difference(&area);
            Some(Slab { kind, area, ..base.clone() })
        };
        let kind = if top[0].is_empty() { Kind::BottomInterface } else { Kind::TopInterface };
        // Base interface comes second, so it only gets what is left.
        (take(&top[0], &bottom[0], kind), take(&top[1], &bottom[1], Kind::BaseInterface))
    };
    let (interfaces, base_interfaces): (Vec<_>, Vec<_>) =
        stack.base.par_iter_mut().enumerate().map(split).unzip();
    stack.interfaces = interfaces.into_iter().flatten().collect();
    stack.base_interfaces = base_interfaces.into_iter().flatten().collect();
}
