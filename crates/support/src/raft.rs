//! The layers on the bed: a raft, or a wide foot for the columns of support.

use rslicer_config::enums::BrimType;
use rslicer_geometry::{AreaOps, EPSILON, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::ObjectContext;

use crate::SupportInput;
use crate::params::Params;
use crate::stack::{Kind, Slab, Stack};
use crate::util::{SQUARE, cut};

/// How much wider a raft is than what stands on it, in mm.
const MARGIN: f64 = 0.5;

/// Adds the layers of the raft below the contact layer. Without a raft, widens the lowest support.
// Orca: SupportCommon.cpp::generate_raft_base
pub fn add_raft(stack: &mut Stack, object: &ObjectContext, input: &SupportInput, params: &Params) {
    let slicing = &object.slicing;
    let raft = slicing.raft.filter(|r| r.layers() > 1);
    let (interface_top, contact_top) = slicing.raft.map_or((0.0, 0.0), |r| (r.interface_top, r.contact_top));
    let lowest = |slabs: &mut Vec<Slab>, top: fn(&Slab) -> f64, highest: f64| {
        slabs.first().is_some_and(|s| top(s) <= highest + EPSILON_MM)
    };
    let margin = if raft.is_some() { mm_to_units_f64(MARGIN) } else { f64::from(EPSILON) };
    let expansion = (mm_to_units_f64(object.config.support.raft_first_layer_expansion) - margin).max(0.0);

    // What there is of each kind right on the raft or the bed.
    let has_contact =
        lowest(&mut stack.top_contacts, |s| s.print_z, slicing.first_layer_height.max(contact_top));
    let has_interface = lowest(&mut stack.interfaces, Slab::line_bottom, interface_top);
    let has_base_interface = lowest(&mut stack.base_interfaces, Slab::line_bottom, interface_top);
    let has_base = lowest(&mut stack.base, Slab::line_bottom, interface_top);
    let dense: Vec<MultiPolygon> = [
        (has_contact, &stack.top_contacts),
        (has_interface, &stack.interfaces),
        (has_base_interface, &stack.base_interfaces),
    ]
    .into_iter()
    .filter(|(present, slabs)| *present && !slabs[0].area.is_empty())
    .map(|(_, slabs)| slabs[0].area.offset_with(margin, SQUARE))
    .collect();

    if let Some(raft) = raft {
        let dense = dense.merged();
        let mut base = MultiPolygon::new();
        // Trees reach through the raft to the bed.
        let mut trunks = MultiPolygon::new();
        if has_base {
            let slab = &stack.base[0];
            if slab.line_bottom() > interface_top - EPSILON_MM {
                base = slab.area.clone();
                stack.raft_columns = base.difference(&dense);
            } else {
                trunks = slab.area.clone();
            }
        }
        let base = base.union(&dense);
        let first = trunks.union(&base);
        let mut slab = Slab::new(
            if raft.base_layers > 0 { Kind::RaftBase } else { Kind::RaftInterface },
            0.0,
            slicing.first_layer_height,
        );
        slab.area = if expansion > 0.0 { first.offset(expansion) } else { first };
        let bases = (1..raft.base_layers).map(|_| (Kind::RaftBase, raft.base_height, &base));
        let interfaces =
            (1..raft.interface_layers).map(|_| (Kind::RaftInterface, raft.interface_height, &dense));
        stack.raft.push(slab);
        for (kind, height, area) in bases.chain(interfaces) {
            let bottom = stack.raft.last().map_or(0.0, |s| s.print_z);
            stack.raft.push(Slab { area: area.clone(), ..Slab::new(kind, bottom, bottom + height) });
        }
        return;
    }

    let brim = brim_area(object, input);
    if has_base {
        let area = &mut stack.base[0].area;
        let obstacle = input.island(0).offset_with(mm_to_units_f64(params.first_gap_xy), SQUARE);
        if expansion > f64::from(EPSILON) {
            // One large step could reach the inside of thin-walled parts.
            let steps = (expansion / mm_to_units_f64(params.first_flow.width())).ceil().max(5.0);
            for _ in 0..steps as usize {
                *area = area.offset(expansion / steps).difference(&obstacle);
            }
        } else {
            cut(area, &obstacle);
        }
        if !dense.is_empty() {
            *area = area.difference(&dense);
        }
    }
    if brim.is_empty() {
        return;
    }
    let lists = [
        (has_base, &mut stack.base),
        (has_contact, &mut stack.top_contacts),
        (has_interface, &mut stack.interfaces),
        (has_base_interface, &mut stack.base_interfaces),
    ];
    for (_, slabs) in lists.into_iter().filter(|(present, _)| *present) {
        cut(&mut slabs[0].area, &brim);
    }
}

/// The object with the gap to its brim, which support must leave free.
fn brim_area(object: &ObjectContext, input: &SupportInput) -> MultiPolygon {
    let brim = &object.config.brim;
    let has_brim =
        brim.brim_type == BrimType::Auto || brim.brim_type != BrimType::None && brim.brim_width > 0.0;
    if !has_brim || object.slicing.raft.is_some() {
        return MultiPolygon::new();
    }
    let gap = mm_to_units_f64(brim.brim_object_gap);
    let islands = input.island(0);
    let outer = matches!(brim.brim_type, BrimType::Outer | BrimType::OuterAndInner | BrimType::LeadingEdge);
    let inner = matches!(brim.brim_type, BrimType::Inner | BrimType::OuterAndInner);
    if !outer && !inner || gap == 0.0 {
        return islands.clone();
    }
    let grown = islands.offset(gap);
    if outer && inner {
        return grown;
    }
    let filled = |area: &MultiPolygon| -> MultiPolygon {
        area.iter().map(|i| i.contour().to_polygon()).collect::<Vec<_>>().merged()
    };
    let (contours, holes) = if outer { (&grown, islands) } else { (islands, &grown) };
    filled(contours).difference(&filled(holes).difference(holes))
}
