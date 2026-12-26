//! The moves of a print in the form that the viewport draws.

use std::ops::Range;

use glam::Vec3;
use rslicer_gcode::{Detail, Feature as F, Layer, LayerTimes, PreviewKind, PreviewMove, Section, preview};

use rslicer_render::{Feature, Kind, Move, ToolState, Toolpath, ToolpathBuilder};

use super::{Cancelled, JobCtx};

/// Which layers of the stream belong to each layer of the toolpath: what comes before the first and after the last layer is
/// shown with those.
pub type Parts = Vec<Range<usize>>;

/// What the moves come to.
pub struct Built {
    pub toolpath: Toolpath,
    pub parts: Parts,
    /// Seconds for changing filaments: the change itself, all moves until the print goes on, and the prime tower.
    pub changing: f32,
    /// The part of `changing` that is not lines, by what the moves do.
    pub changing_moves: [f32; Kind::ALL.len()],
    /// Seconds of the sparse infill of each layer.
    pub infill: Vec<f32>,
}

pub fn build(layers: &[Layer], times: &[LayerTimes], ctx: &JobCtx) -> Result<Built, Cancelled> {
    let parts = parts(layers);
    let mut builder = ToolpathBuilder::default();
    let (mut seconds, mut infill) = (Vec::with_capacity(parts.len()), Vec::with_capacity(parts.len()));
    let (mut changing, mut is_changing) = (0.0_f32, false);
    let mut changing_moves = [0.0; Kind::ALL.len()];
    let unknown = LayerTimes::default();
    let detail = Detail::of(layers);
    for part in &parts {
        ctx.check()?;
        let mut layers_here = layers[part.clone()].iter();
        let shown = layers_here.clone().find(|l| l.section == Section::Layer).or(layers_here.next());
        let Some(shown) = shown else { continue };
        builder.begin_layer(shown.z as f32, shown.height);
        let (mut total, mut sparse) = (0.0, 0.0);
        for i in part.clone() {
            let times = times.get(i).unwrap_or(&unknown);
            // Heating and homing would make the first layer look slow.
            if layers[i].section == Section::Layer {
                total += times.total();
            }
            preview(&layers[i], times, detail, |state, m| {
                builder.set_state(ToolState {
                    tool: state.tool.min(63) as u8,
                    temperature: state.nozzle(),
                    fan: state.fans[0],
                    acceleration: state.print_acceleration,
                    jerk: state.jerk,
                    pressure_advance: state.pressure_advance,
                });
                // The first filament has to be loaded in any case.
                is_changing |=
                    matches!(m.kind, PreviewKind::ToolChange) && layers[i].section == Section::Layer;
                let is_tower = matches!(m.feature, F::PrimeTower);
                let is_line = matches!(m.kind, PreviewKind::Extrude);
                is_changing &= !is_line || is_tower;
                if is_line && matches!(m.feature, F::SparseInfill) {
                    sparse += m.seconds;
                }
                let shape = shape(&m);
                if is_changing || is_line && is_tower {
                    changing += m.seconds;
                    if !is_line {
                        changing_moves[shape.kind as usize] += m.seconds;
                    }
                }
                builder.push_timed(shape, m.seconds);
            });
        }
        seconds.push(total as f32);
        infill.push(sparse);
    }
    let mut toolpath = builder.finish();
    toolpath.set_layer_seconds(&seconds);
    Ok(Built { toolpath, parts, changing, changing_moves, infill })
}

fn parts(layers: &[Layer]) -> Parts {
    let is_layer = |l: &Layer| l.section == Section::Layer;
    let Some(first) = layers.iter().position(is_layer) else {
        // A file without layers, such as one that only heats the bed.
        return std::iter::once(0..layers.len()).filter(|all| !all.is_empty()).collect();
    };
    let last = layers.iter().rposition(is_layer).unwrap_or(first);
    let mut parts: Parts = (first..=last).map(|i| i..i + 1).collect();
    parts[0].start = 0;
    let end = parts.len() - 1;
    parts[end].end = layers.len();
    parts
}

fn shape(m: &PreviewMove) -> Move {
    Move {
        to: Vec3::from(m.to),
        width: m.width,
        height: m.height,
        speed: m.speed,
        feature: feature(m.feature),
        kind: match m.kind {
            PreviewKind::Extrude => Kind::Extrude,
            PreviewKind::Travel => Kind::Travel,
            PreviewKind::Wipe => Kind::Wipe,
            PreviewKind::Retract => Kind::Retract,
            PreviewKind::Unretract => Kind::Unretract,
            PreviewKind::Seam => Kind::Seam,
            PreviewKind::ToolChange => Kind::ToolChange,
            PreviewKind::ColorChange => Kind::ColorChange,
            PreviewKind::Pause => Kind::Pause,
            PreviewKind::CustomGcode => Kind::CustomGcode,
        },
    }
}

fn feature(of: F) -> Feature {
    match of {
        F::Unknown => Feature::Unknown,
        F::OuterWall => Feature::OuterWall,
        F::InnerWall => Feature::InnerWall,
        F::OverhangWall => Feature::OverhangWall,
        F::SparseInfill => Feature::SparseInfill,
        F::SolidInfill => Feature::SolidInfill,
        F::TopSurface => Feature::TopSurface,
        F::BottomSurface => Feature::BottomSurface,
        F::Ironing => Feature::Ironing,
        F::Bridge => Feature::Bridge,
        F::InternalBridge => Feature::InternalBridge,
        F::GapFill => Feature::GapInfill,
        F::Skirt => Feature::Skirt,
        F::Brim => Feature::Brim,
        F::Support => Feature::Support,
        F::SupportInterface => Feature::SupportInterface,
        F::SupportTransition => Feature::SupportTransition,
        F::PrimeTower => Feature::PrimeTower,
        F::Custom => Feature::Custom,
        F::Mixed => Feature::Mixed,
    }
}
