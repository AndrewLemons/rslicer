//! Colours of solids and faces.

use rustc_hash::FxHashMap;

use crate::model::Color;
use crate::p21::{Args, File, Id, Kind};

/// The colours of instances that have one of their own.
pub fn read(file: &File) -> FxHashMap<Id, Color> {
    let mut colors = FxHashMap::default();
    let mut styles: FxHashMap<Id, Option<Color>> = FxHashMap::default();
    // Those that take the place of others come last.
    for kind in [Kind::StyledItem, Kind::OverRidingStyledItem] {
        for id in file.of_kind(kind) {
            // Looks are never a reason to refuse a file.
            let Ok(args) = file.args(id) else { continue };
            let (Ok(of), Some(item)) = (args.get(1).references(), args.get(2).reference_opt()) else {
                continue;
            };
            let found = of.iter().find_map(|style| {
                *styles.entry(*style).or_insert_with(|| {
                    let mut left = 200;
                    color(file, *style, &mut left)
                })
            });
            if let Some(color) = found {
                colors.insert(item, color);
            }
        }
    }
    colors
}

/// The first colour of a surface in a style. Those of lines and points do not count.
fn color(file: &File, id: Id, left: &mut u32) -> Option<Color> {
    *left = left.checked_sub(1)?;
    let args = file.args(id).ok()?;
    match file.kind(id).ok()? {
        Kind::ColourRgb => {
            let [r, g, b] = [1, 2, 3].map(|i| args.get(i).real().unwrap_or(0.0));
            Some([r, g, b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8))
        }
        Kind::DraughtingPreDefinedColour => match args.get(0).text().to_lowercase().as_str() {
            "red" => Some([255, 0, 0]),
            "green" => Some([0, 255, 0]),
            "blue" => Some([0, 0, 255]),
            "yellow" => Some([255, 255, 0]),
            "magenta" => Some([255, 0, 255]),
            "cyan" => Some([0, 255, 255]),
            "black" => Some([0, 0, 0]),
            "white" => Some([255, 255, 255]),
            _ => None,
        },
        Kind::PresentationStyleAssignment
        | Kind::PresentationStyleByContext
        | Kind::SurfaceStyleUsage
        | Kind::SurfaceSideStyle
        | Kind::SurfaceStyleFillArea
        | Kind::FillAreaStyle
        | Kind::FillAreaStyleColour
        | Kind::SurfaceStyleRendering
        | Kind::SurfaceStyleRenderingWithProperties => {
            references(&args).into_iter().find_map(|id| color(file, id, left))
        }
        _ => None,
    }
}

fn references(args: &Args) -> Vec<Id> {
    let of = |arg: crate::p21::Arg| match arg.reference_opt() {
        Some(id) => vec![id],
        None => arg.references().unwrap_or_default(),
    };
    args.iter().flat_map(of).collect()
}
