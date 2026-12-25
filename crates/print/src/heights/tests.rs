//! Numbers in here come from the reference: snippets compiled against its libslic3r with `tools/oracle`.

use std::f64::consts::PI;

use rslicer_config::List;

use super::*;
use crate::LayerId;

#[track_caller]
fn assert_close(a: f64, b: f64) {
    assert!((a - b).abs() < 1.5e-5, "{a} != {b}");
}

#[track_caller]
fn assert_profile(profile: &HeightProfile, expected: &[(f64, f64)]) {
    let knots = profile.knots();
    assert_eq!(knots.len(), expected.len(), "{knots:?}");
    for (i, (knot, &(z, height))) in knots.iter().zip(expected).enumerate() {
        let close = |a: f64, b: f64| (a - b).abs() < 2e-5;
        assert!(close(knot.z, z) && close(knot.height, height), "knot {i}: {knot:?} != {:?}", (z, height));
    }
}

#[track_caller]
fn assert_tops(plan: &LayerPlan, expected: &[f64]) {
    assert_eq!(plan.len(), expected.len());
    plan.layers().iter().zip(expected).for_each(|(l, &top)| assert_close(l.print_z, top));
}

struct Case {
    object_height: f64,
    raft_layers: i32,
    support: bool,
    first_layer: f64,
    z_scale: f64,
    independent: bool,
    top_gap: f64,
}

const PLAIN: Case = Case {
    object_height: 2.0,
    raft_layers: 0,
    support: false,
    first_layer: 0.3,
    z_scale: 1.0,
    independent: true,
    top_gap: 0.2,
};

impl Case {
    fn params(&self) -> SlicingParams {
        let (mut print, mut object) = (PrintConfig::default(), ObjectConfig::default());
        print.extruders.nozzle_diameter = List::from(vec![0.4]);
        print.extruders.min_layer_height = List::from(vec![0.08]);
        print.extruders.max_layer_height = List::from(vec![0.28]);
        print.first_layer.initial_layer_print_height = self.first_layer;
        print.tower.independent_support_layer_height = self.independent;
        object.slicing.layer_height = 0.2;
        object.support.raft_layers = self.raft_layers;
        object.support.enable_support = self.support;
        object.support.support_top_z_distance = self.top_gap;
        object.support.support_bottom_z_distance = 0.13;
        object.support.raft_contact_distance = 0.1;
        object.support.support_interface_top_layers = 2;
        object.support.support_interface_bottom_layers = -1;
        let tools = Tools::new(&print, false);
        let filaments = [FilamentId(0)];
        SlicingParams::new(&print, &object, &tools, &filaments, self.object_height, self.z_scale).unwrap()
    }
}

fn plan(params: &SlicingParams, profile: &HeightProfile, precise_height: bool) -> LayerPlan {
    LayerPlan::new(params, profile, PlanOptions { precise_height, slice_offset: None }).unwrap()
}

#[test]
fn params_without_raft() {
    let p = PLAIN.params();
    assert_eq!((p.min_layer_height, p.max_layer_height, p.max_support_layer_height), (0.08, 0.28, None));
    assert_eq!((p.first_object_layer_height, p.object_bottom(), p.raft), (0.3, 0.0, None));
    assert_eq!(p.support_bottom, Contact { gap: 0.13, touching: false });
    assert_eq!(p.support_top, Contact { gap: 0.2, touching: false });
}

#[test]
fn params_with_raft() {
    let p = Case { raft_layers: 1, ..PLAIN }.params();
    let raft = p.raft.unwrap();
    assert_eq!((raft.base_layers, raft.interface_layers, raft.contact_height), (0, 1, 0.3));
    assert_close(raft.contact_top, 0.3);
    assert_close(p.object_bottom(), 0.4);
    assert_eq!((p.first_object_layer_height, p.max_support_layer_height), (0.2, Some(0.28)));

    let p = Case { raft_layers: 5, support: true, ..PLAIN }.params();
    let raft = p.raft.unwrap();
    assert_eq!((raft.base_layers, raft.interface_layers, p.raft_layers()), (2, 3, 5));
    assert_close(raft.base_height, 0.3);
    for (z, expected) in [(raft.base_top, 0.6), (raft.interface_top, 1.2), (raft.contact_top, 1.5)] {
        assert_close(z, expected);
    }
    assert_close(p.object_bottom(), 1.6);
}

#[test]
fn support_gaps() {
    // Without independent layers, gaps are whole layers: 0.1, 0.13 and 0.3 mm at 0.2 mm.
    let p = Case { raft_layers: 3, support: true, independent: false, top_gap: 0.3, ..PLAIN }.params();
    assert_close(p.raft.unwrap().contact.gap, 0.2);
    assert_close(p.support_bottom.gap, 0.2);
    assert_close(p.support_top.gap, 0.4);
    // No gap on top means none below either.
    let p = Case { support: true, top_gap: 0.0, ..PLAIN }.params();
    let touching = Contact { gap: 0.0, touching: true };
    assert_eq!((p.support_top, p.support_bottom), (touching, touching));
}

#[test]
fn refuses_impossible_heights() {
    let tools = Tools::new(&PrintConfig::default(), false);
    let params = |layer_height: f64, object_height: f64| {
        let mut object = ObjectConfig::default();
        object.slicing.layer_height = layer_height;
        SlicingParams::new(&PrintConfig::default(), &object, &tools, &[], object_height, 1.0)
    };
    assert_eq!(params(0.0, 1.0), Err(HeightError::LayerHeight(0.0)));
    assert!(params(f64::NAN, 1.0).is_err());
    assert_eq!(params(0.2, 0.0), Err(HeightError::ObjectHeight(0.0)));
}

#[test]
fn refuses_endless_layers_before_it_makes_them() {
    let tools = Tools::new(&PrintConfig::default(), false);
    let params = |layer_height: f64, raft_layers: i32, object_height: f64, z_scale: f64| {
        let mut object = ObjectConfig::default();
        object.slicing.layer_height = layer_height;
        object.support.raft_layers = raft_layers;
        SlicingParams::new(&PrintConfig::default(), &object, &tools, &[], object_height, z_scale)
    };
    assert_eq!(params(0.2, 0, 1e7, 1.0), Err(HeightError::TooTall(1e7)));
    assert_eq!(params(0.2, 0, 10.0, 1e8), Err(HeightError::TooTall(1e9)));
    assert_eq!(params(1e-3, 0, 200.0, 1.0), Err(HeightError::TooManyLayers));
    assert_eq!(params(0.2, i32::MAX, 10.0, 1.0), Err(HeightError::TooManyLayers));
    // A curve can ask for more than the normal layers.
    let params = params(0.2, 0, 5000.0, 1.0).unwrap();
    let thin = HeightProfile::from_ranges(&params, &[HeightRange { from: 1.0, to: 5000.0, height: 1e-9 }]);
    assert_eq!(LayerPlan::new(&params, &thin, PlanOptions::default()), Err(HeightError::TooManyLayers));
    let usual = HeightProfile::from_ranges(&params, &[]);
    assert_eq!(LayerPlan::new(&params, &usual, PlanOptions::default()).unwrap().len(), 25_000);
}

#[test]
fn uniform_layers() {
    let params = PLAIN.params();
    let profile = HeightProfile::from_ranges(&params, &[]);
    assert_profile(&profile, &[(0.0, 0.3), (0.3, 0.3), (0.3, 0.2), (2.0, 0.2)]);
    assert!(profile.is_uniform(&params));
    assert_tops(&plan(&params, &profile, false), PLAIN_LAYERS);
    assert_tops(&plan(&params, &profile, true), PLAIN_PRECISE);

    let shrunk = Case { support: true, first_layer: 0.0, z_scale: 1.01, top_gap: 0.0, ..PLAIN }.params();
    let profile = HeightProfile::from_ranges(&shrunk, &[]);
    assert_profile(&profile, &[(0.0, 0.2), (2.0, 0.2)]);
    assert!(profile.is_uniform(&shrunk));
    assert_tops(&plan(&shrunk, &profile, false), SHRUNK_LAYERS);
    assert_tops(&plan(&shrunk, &profile, true), SHRUNK_PRECISE);
}

#[test]
fn layers_stand_on_the_raft() {
    let params = Case { raft_layers: 5, ..PLAIN }.params();
    let plan = plan(&params, &HeightProfile::from_ranges(&params, &[]), false);
    assert_eq!(plan.len(), 10);
    let first = plan[LayerId(0)];
    assert_close(first.print_z, 1.8);
    assert_close(first.bottom_z(), 1.6);
    assert_close(first.slice_z, 0.1);
    assert_eq!(plan.number_from_bed(LayerId(2)), 7);
    assert_eq!((plan.first_above(1.8), plan.first_above(99.0)), (Some(LayerId(1)), None));
}

#[test]
fn precise_height_respects_the_limits() {
    let layers = |object_height: f64| {
        let params = Case { object_height, ..PLAIN }.params();
        let ranges = [HeightRange { from: 1.1, to: 9.0, height: 0.27 }];
        let profile = HeightProfile::from_ranges(&params, &ranges);
        (plan(&params, &profile, false), plan(&params, &profile, true))
    };
    // 0.1 mm are missing. The two layers of 0.27 mm take 0.01 mm each, and three of 0.2 mm the rest.
    let (_, exact) = layers(1.74);
    assert_close(exact.layers().last().unwrap().print_z, 1.74);
    let heights: Vec<_> = exact.layers().iter().map(|l| l.height).collect();
    let grown = 0.2 + 0.08 / 3.0;
    assert_eq!(heights.len(), 7);
    for (&height, expected) in heights.iter().zip([0.3, 0.2, grown, grown, grown, 0.28, 0.28]) {
        assert_close(height, expected);
    }
    // 0.12 mm are missing, but five layers of 0.27 mm only have room for 0.05 mm.
    let (rough, exact) = layers(2.57);
    assert_close(rough.layers().last().unwrap().print_z, 2.45);
    assert_eq!(rough, exact);
}

#[test]
fn slices_at_an_offset() {
    let params = PLAIN.params();
    let profile = HeightProfile::from_ranges(&params, &[]);
    let options = |offset| PlanOptions { precise_height: false, slice_offset: Some(offset) };
    let plan = LayerPlan::new(&params, &profile, options(0.06)).unwrap();
    assert_close(plan[LayerId(0)].slice_z, 0.15);
    assert_close(plan[LayerId(1)].slice_z, 0.36);
    assert!(matches!(LayerPlan::new(&params, &profile, options(0.5)), Err(HeightError::SliceOffset { .. })));
}

const HIGHER: Case = Case { object_height: 3.0, ..PLAIN };

fn increased(params: &SlicingParams) -> HeightProfile {
    let mut profile = HeightProfile::from_ranges(params, &[]);
    assert!(profile.edit(params, &[], HeightEdit::Increase, 1.5, 0.05, 1.0));
    profile
}

#[test]
fn ranges() {
    let params = HIGHER.params();
    let range = |from, to, height| HeightRange { from, to, height };
    let ranges = [range(2.0, 9.0, 0.15), range(0.1, 1.0, 0.1), range(0.8, 1.5, 0.25)];
    let profile = HeightProfile::from_ranges(&params, &ranges);
    assert_profile(&profile, RANGES);
    assert!(!profile.is_uniform(&params));
    assert_tops(&plan(&params, &profile, false), RANGE_LAYERS);
    assert!(
        !profile.clone().edit(&params, &ranges, HeightEdit::Increase, 1.2, 0.02, 1.0),
        "ranges are fixed"
    );
}

#[test]
fn ranges_may_leave_the_limits() {
    let params = HIGHER.params();
    let layers = |height| {
        let ranges = [HeightRange { from: 1.0, to: 3.0, height }];
        plan(&params, &HeightProfile::from_ranges(&params, &ranges), false)
    };
    assert_close(layers(0.35).layers()[6].height, 0.35);
    assert!(layers(1e-9).len() < 250);
}

#[test]
fn edits() {
    let params = HIGHER.params();
    let base = increased(&params);
    assert_profile(&base, INCREASED);
    assert_tops(&plan(&params, &base, false), INCREASED_LAYERS);
    for (edit, z, delta, band, expected) in [
        (HeightEdit::Reduce, 1.4, 0.03, 0.6, REDUCED),
        (HeightEdit::Smooth, 1.4, 0.03, 0.6, SMOOTHED),
        (HeightEdit::Decrease, 2.9, 0.05, 1.0, DECREASED_AT_TOP),
    ] {
        let mut profile = base.clone();
        assert!(profile.edit(&params, &[], edit, z, delta, band));
        assert_profile(&profile, expected);
    }
    assert!(!base.clone().edit(&params, &[], HeightEdit::Increase, 5.0, 0.05, 1.0), "above the object");
}

#[test]
fn smoothing() {
    let params = HIGHER.params();
    let base = increased(&params);
    assert_profile(&base.smoothed(&params, Smoothing::default()), BLURRED);
    assert_profile(&base.smoothed(&params, Smoothing { radius: 3, keep_min: true }), BLURRED_KEEPING_MIN);
}

/// The sphere of the reference's `make_sphere`, standing on the bed.
fn sphere(radius: f64) -> Vec<[[f32; 3]; 3]> {
    let vertex = |stack: u32, sector: u32| {
        let (polar, turn) = (PI * f64::from(stack) / 8.0, PI * f64::from(sector) / 8.0);
        [polar.sin() * turn.cos(), polar.sin() * turn.sin(), 1.0 + polar.cos()].map(|v| (radius * v) as f32)
    };
    let quads = (0..8).flat_map(|stack| (0..16).map(move |sector| (stack, sector)));
    quads
        .flat_map(|(i, j)| {
            let (a, b, c, d) = (vertex(i, j), vertex(i + 1, j), vertex(i + 1, j + 1), vertex(i, j + 1));
            [(i < 7).then_some([a, b, c]), (i > 0).then_some([a, c, d])]
        })
        .flatten()
        .collect()
}

#[test]
fn adaptive_heights() {
    let params = Case { object_height: 10.0, first_layer: 0.2, ..PLAIN }.params();
    let facets = FacetSlopes::new(sphere(5.0));
    for (quality, expected) in [(0.2, ADAPTIVE_FINE), (0.5, ADAPTIVE_NORMAL), (0.9, ADAPTIVE_COARSE)] {
        let profile = HeightProfile::adaptive(&params, &facets, quality, &[]);
        assert_profile(&profile, expected);
        assert!(HeightProfile::from_knots(profile.knots().to_vec(), &params).is_some());
    }
}

#[test]
fn stored_profiles_have_to_fit() {
    let params = PLAIN.params();
    let knots = HeightProfile::from_ranges(&params, &[]).knots().to_vec();
    assert!(HeightProfile::from_knots(knots.clone(), &params).is_some());
    assert!(HeightProfile::from_knots(knots, &HIGHER.params()).is_none(), "the object has grown");
    assert!(HeightProfile::from_knots(Vec::new(), &params).is_none());
}

const RANGES: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.1),
    (1.0, 0.1),
    (1.0, 0.25),
    (1.5, 0.25),
    (1.5, 0.2),
    (2.0, 0.2),
    (2.0, 0.15),
    (3.0, 0.15),
];
const RANGE_LAYERS: &[f64] =
    &[0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.25, 1.5, 1.7, 1.9, 2.1, 2.25, 2.4, 2.55, 2.7, 2.85, 3.0];
const INCREASED: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.2),
    (1.0, 0.2),
    (1.1, 0.204775),
    (1.2, 0.217275),
    (1.3, 0.232725),
    (1.4, 0.245225),
    (1.5, 0.25),
    (1.6, 0.245225),
    (1.7, 0.232725),
    (1.8, 0.217275),
    (1.9, 0.204775),
    (3.0, 0.2),
];
const REDUCED: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.2),
    (1.0, 0.2),
    (1.1, 0.204775),
    (1.2, 0.209775),
    (1.3, 0.210225),
    (1.4, 0.215225),
    (1.5, 0.2275),
    (1.6, 0.237725),
    (1.7, 0.232725),
    (1.8, 0.217275),
    (1.9, 0.204775),
    (3.0, 0.2),
];
const SMOOTHED: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.2),
    (1.0, 0.2),
    (1.1, 0.204775),
    (1.2, 0.217582),
    (1.3, 0.228905),
    (1.4, 0.237196),
    (1.5, 0.241968),
    (1.6, 0.241898),
    (1.7, 0.232725),
    (1.8, 0.217275),
    (1.9, 0.204775),
    (3.0, 0.2),
];
const DECREASED_AT_TOP: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.2),
    (1.0, 0.2),
    (1.1, 0.204775),
    (1.2, 0.217275),
    (1.3, 0.232725),
    (1.4, 0.245225),
    (1.5, 0.25),
    (1.6, 0.245225),
    (1.7, 0.232725),
    (1.8, 0.217275),
    (1.9, 0.204775),
    (2.4, 0.202604),
    (2.5, 0.197396),
    (2.6, 0.184462),
    (2.7, 0.168577),
    (2.8, 0.155643),
    (2.9, 0.150434),
    (3.0, 0.154775),
];
const BLURRED: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.217526),
    (1.0, 0.217925),
    (1.1, 0.218459),
    (1.2, 0.219119),
    (1.3, 0.219845),
    (1.4, 0.220542),
    (1.5, 0.221122),
    (1.6, 0.221512),
    (1.7, 0.221718),
    (1.8, 0.221785),
    (1.9, 0.221773),
    (3.0, 0.221729),
];
const BLURRED_KEEPING_MIN: &[(f64, f64)] = &[
    (0.0, 0.3),
    (0.3, 0.3),
    (0.3, 0.2),
    (1.0, 0.2),
    (1.1, 0.204775),
    (1.2, 0.21111),
    (1.3, 0.215998),
    (1.4, 0.219595),
    (1.5, 0.220963),
    (1.6, 0.219743),
    (1.7, 0.216242),
    (1.8, 0.211723),
    (1.9, 0.204775),
    (3.0, 0.2),
];
const INCREASED_LAYERS: &[f64] =
    &[0.3, 0.5, 0.7, 0.9, 1.1, 1.30977, 1.54872, 1.79449, 2.00745, 2.21158, 2.41483, 2.6172, 2.81869, 3.0193];
const ADAPTIVE_FINE: &[(f64, f64)] = &[
    (0.0, 0.2),
    (0.2, 0.2),
    (0.2, 0.16),
    (0.36, 0.12),
    (0.48, 0.152136),
    (0.632136, 0.152136),
    (0.784272, 0.152136),
    (0.936408, 0.152136),
    (1.08854, 0.152136),
    (1.24068, 0.152136),
    (1.39282, 0.152136),
    (1.54495, 0.192136),
    (1.73709, 0.227687),
    (1.96477, 0.227687),
    (2.19246, 0.227687),
    (2.42015, 0.227687),
    (2.64784, 0.227687),
    (2.87552, 0.227687),
    (3.10321, 0.267687),
    (3.3709, 0.28),
    (3.6509, 0.28),
    (3.9309, 0.28),
    (4.2109, 0.28),
    (4.4909, 0.28),
    (4.7709, 0.28),
    (5.0509, 0.28),
    (5.3309, 0.28),
    (5.6109, 0.28),
    (5.8909, 0.28),
    (6.1709, 0.28),
    (6.4509, 0.28),
    (6.7309, 0.24),
    (6.9709, 0.227688),
    (7.19859, 0.227688),
    (7.42627, 0.227688),
    (7.65396, 0.227688),
    (7.88165, 0.227688),
    (8.10934, 0.227688),
    (8.33702, 0.198509),
    (8.53553, 0.158509),
    (8.69404, 0.152136),
    (8.84618, 0.152136),
    (8.99832, 0.152136),
    (9.15045, 0.152136),
    (9.30259, 0.152136),
    (9.45472, 0.152136),
    (9.60686, 0.112136),
    (9.71899, 0.0830073),
    (9.802, 0.0830073),
    (9.88501, 0.0830073),
    (9.96802, 0.0830073),
    (10.0, 0.08),
];
const ADAPTIVE_NORMAL: &[(f64, f64)] = &[
    (0.0, 0.2),
    (0.2, 0.2),
    (0.2, 0.16),
    (0.36, 0.129699),
    (0.489699, 0.169699),
    (0.659398, 0.209699),
    (0.869097, 0.237712),
    (1.10681, 0.237712),
    (1.34452, 0.237712),
    (1.58223, 0.277712),
    (1.85995, 0.28),
    (2.13995, 0.28),
    (2.41995, 0.28),
    (2.69995, 0.28),
    (2.97995, 0.28),
    (3.25995, 0.28),
    (3.53995, 0.28),
    (3.81995, 0.28),
    (4.09995, 0.28),
    (4.37995, 0.28),
    (4.65995, 0.28),
    (4.93995, 0.28),
    (5.21995, 0.28),
    (5.49995, 0.28),
    (5.77995, 0.28),
    (6.05995, 0.28),
    (6.33995, 0.28),
    (6.61995, 0.28),
    (6.89995, 0.28),
    (7.17995, 0.28),
    (7.45995, 0.28),
    (7.73995, 0.28),
    (8.01995, 0.28),
    (8.29995, 0.24),
    (8.53995, 0.237712),
    (8.77766, 0.237712),
    (9.01537, 0.237712),
    (9.25308, 0.237712),
    (9.4908, 0.197712),
    (9.68851, 0.157712),
    (9.84622, 0.129699),
    (9.97592, 0.129699),
    (10.0, 0.08),
];
const ADAPTIVE_COARSE: &[(f64, f64)] = &[
    (0.0, 0.2),
    (0.2, 0.2),
    (0.2, 0.171202),
    (0.371202, 0.171202),
    (0.542405, 0.211203),
    (0.753607, 0.251202),
    (1.00481, 0.28),
    (1.28481, 0.28),
    (1.56481, 0.28),
    (1.84481, 0.28),
    (2.12481, 0.28),
    (2.40481, 0.28),
    (2.68481, 0.28),
    (2.96481, 0.28),
    (3.24481, 0.28),
    (3.52481, 0.28),
    (3.80481, 0.28),
    (4.08481, 0.28),
    (4.36481, 0.28),
    (4.64481, 0.28),
    (4.92481, 0.28),
    (5.20481, 0.28),
    (5.48481, 0.28),
    (5.76481, 0.28),
    (6.04481, 0.28),
    (6.32481, 0.28),
    (6.60481, 0.28),
    (6.88481, 0.28),
    (7.16481, 0.28),
    (7.44481, 0.28),
    (7.72481, 0.28),
    (8.00481, 0.28),
    (8.28481, 0.28),
    (8.56481, 0.28),
    (8.84481, 0.28),
    (9.12481, 0.28),
    (9.40481, 0.24),
    (9.64481, 0.2),
    (9.84481, 0.171202),
    (10.0, 0.15519),
];
const PLAIN_LAYERS: &[f64] = &[0.3, 0.5, 0.7, 0.9, 1.1, 1.3, 1.5, 1.7, 1.9, 2.1];
const PLAIN_PRECISE: &[f64] = &[0.3, 0.5, 0.7, 0.9, 1.1, 1.28, 1.46, 1.64, 1.82, 2.0];
const SHRUNK_LAYERS: &[f64] = &[0.2, 0.4, 0.6, 0.8, 1.0, 1.2, 1.4, 1.6, 1.8, 2.0];
const SHRUNK_PRECISE: &[f64] = &[0.2, 0.4, 0.6, 0.8, 1.0, 1.204, 1.408, 1.612, 1.816, 2.02];
