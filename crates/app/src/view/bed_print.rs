//! What is printed on build plates: the vendor's marks, and on those of Bambu Lab printers which kind of plate it is.

use std::sync::Arc;

use glam::{UVec2, Vec2};
use resvg::{tiny_skia, usvg};
use rslicer_config::enums::BedType;
use rslicer_config::{Lookup, keys};
use rslicer_presets::{AssetId, Assets, Format};
use rslicer_render::BedPrint;

use super::gpu::Slot;
use crate::state::workspace::Workspace;

/// Pixels on the longer side: lettering stays sharp until it fills the window.
const PIXELS: f32 = 1536.0;
/// Drawings are mostly light grey, which stands for full ink.
const FULL: f32 = 0.7;

macro_rules! drawings {
    ($($name:literal)*) => {
        &[$(($name, include_bytes!(concat!("../../assets/plates/", $name, ".svg")))),*]
    };
}

const PLATES: &[(&str, &[u8])] = drawings!(
    "ep_bottom" "ep_bottom_n" "ep_left" "ep_left_bottom" "ep_middle"
    "pc_bottom" "pc_left" "pc_left_bottom" "pc_middle" "pct_left"
    "pei_bottom" "pei_bottom_n" "pei_left" "pei_left_bottom" "pei_middle"
    "pte_bottom" "pte_bottom_n" "pte_left" "pte_left_bottom" "pte_middle"
    "st_bottom" "st_bottom_n" "st_left" "st_left_bottom" "st_middle"
);

/// A drawing and its place on the bed: left, front, width and depth in mm.
type Mark = (Drawing, [f32; 4]);

#[derive(Clone, Copy, PartialEq)]
enum Drawing {
    Plate(&'static str),
    Asset(AssetId),
}

impl Drawing {
    fn tree(self) -> Option<usvg::Tree> {
        let bytes = match self {
            Self::Plate(name) => PLATES.iter().find(|(known, _)| *known == name)?.1.into(),
            Self::Asset(id) => Assets::embedded().get(id).ok().filter(|(f, _)| *f == Format::Svg)?.1,
        };
        let read = usvg::Tree::from_data(&bytes, &usvg::Options::default(), &usvg::Resolvers::default());
        read.inspect_err(|error| tracing::warn!(%error, "cannot draw what is on the build plate")).ok()
    }
}

/// The print of the build plate in use. While another is drawn, there is none.
#[derive(Default)]
pub struct BedPrintCache {
    marks: Vec<Mark>,
    slot: Option<Slot<Option<Arc<BedPrint>>>>,
}

impl BedPrintCache {
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, ctx: &egui::Context, w: &Workspace) {
        let marks = marks(w);
        if marks != self.marks {
            self.marks.clone_from(&marks);
            let (device, queue) = (device.clone(), queue.clone());
            let make = move || {
                let print = |(size, ink, rect)| Arc::new(BedPrint::new(&device, &queue, size, ink, rect));
                Ok(draw(&marks).map(print))
            };
            self.slot = (!self.marks.is_empty()).then(|| Slot::start(ctx, make));
        }
        if let Some(slot) = &mut self.slot {
            slot.get();
        }
    }

    pub fn get(&self) -> Option<&Arc<BedPrint>> {
        self.slot.as_ref()?.ready()?.as_ref()
    }

    /// How far marks go beyond the front of the bed.
    pub fn front(&self) -> f32 {
        self.marks.iter().map(|(_, [_, front, ..])| -front).fold(0.0, f32::max)
    }

    pub fn is_settled(&self) -> bool {
        self.slot.as_ref().is_none_or(|slot| !slot.is_pending())
    }

    pub fn memory(&self) -> u64 {
        self.get().map_or(0, |print| print.memory())
    }
}

fn marks(w: &Workspace) -> Vec<Mark> {
    let printer = &w.presets().printer;
    let Some(model) = printer.preset.system(w.catalog.library()).and_then(|preset| preset.model()) else {
        return Vec::new();
    };
    let size = w.bed().size().truncate();
    if !printer.get_or_default(keys::PRINTER_MODEL).starts_with("Bambu Lab") {
        let whole = |id| vec![(Drawing::Asset(id), [0.0, 0.0, size.x, size.y])];
        return model.bed_texture().map(whole).unwrap_or_default();
    }
    let plate = w.presets().project.get_or_default(keys::CURR_BED_TYPE);
    let nozzles = printer.get_or_default(keys::NOZZLE_DIAMETER).len();
    bambu_marks(plate, size, nozzles > 1, |key| model.field(key))
}

/// Where the lettering of the different plates is.
// Orca: PartPlate.cpp::PartPlateList::init_bed_type_info
fn bambu_marks<'a>(
    plate: BedType,
    size: Vec2,
    two_nozzles: bool,
    field: impl Fn(&str) -> Option<&'a str>,
) -> Vec<Mark> {
    let area = |key: &str| {
        let numbers: Vec<f32> = field(key)?.split(',').map_while(|n| n.trim().parse().ok()).collect();
        <[f32; 4]>::try_from(numbers).ok().filter(|area| area[2] > 0.0)
    };
    let ending = field("bottom_texture_end_name").filter(|name| !name.is_empty());
    let is_large = two_nozzles || field("use_double_extruder_default_texture") == Some("true");
    let (name, left) = match plate {
        BedType::Default => return Vec::new(),
        BedType::Cool => ("pc", [10.0, 130.0, 10.0, 110.0]),
        BedType::Engineering => ("ep", [7.5, 90.0, 12.5, 150.0]),
        BedType::HighTemp => ("pei", [7.5, 50.0, 12.5, 190.0]),
        BedType::TexturedPei => ("pte", [10.0, 80.0, 10.0, 160.0]),
        BedType::TexturedCool => ("pct", [10.0, 130.0, 10.0, 110.0]),
        BedType::Supertack => ("st", [9.0, 70.0, 12.5, 170.0]),
    };
    // This one has no lettering of its own in front.
    let below = if name == "pct" { "pc" } else { name };
    let known = |name: &str| PLATES.iter().find(|(known, _)| *known == name).map(|(known, _)| *known);
    // Not every plate exists for the printers with their own lettering.
    let ending = ending.filter(|end| known(&format!("{below}_bottom_{end}")).is_some());
    let marks = if !is_large {
        let bottom = ending.map_or(format!("{below}_bottom"), |end| format!("{below}_bottom_{end}"));
        // Measured on a bed of 256 mm.
        let scale = size / 256.0;
        let scaled = |[x, y, w, h]: [f32; 4]| [x * scale.x, y * scale.y, w * scale.x, h * scale.y];
        [(format!("{name}_left"), scaled(left)), (bottom, scaled([74.0, -10.0, 148.0, 12.0]))]
    } else {
        let side = if name == "pct" {
            ("pct_left".into(), left)
        } else {
            let middle = area("middle_texture_rect").unwrap_or([57.0, 300.0, 236.12, 10.0]);
            (format!("{name}_middle"), middle)
        };
        let is_wide = matches!(name, "st" | "ep");
        let front = match (ending, area("bottom_texture_rect")) {
            (Some(end), Some(area)) => (format!("{below}_bottom_{end}"), area),
            _ => {
                let usual = [45.0, -14.5, if is_wide { 260.0 } else { 70.0 }, 8.0];
                let longer = area("bottom_texture_rect_longer").filter(|_| is_wide);
                (format!("{below}_left_bottom"), longer.unwrap_or(usual))
            }
        };
        [side, front]
    };
    marks.into_iter().filter_map(|(name, area)| Some((Drawing::Plate(known(&name)?), area))).collect()
}

/// The ink on each pixel, and the area that all of them cover.
fn draw(marks: &[Mark]) -> Option<(UVec2, Vec<u8>, [Vec2; 2])> {
    let corners = marks.iter().map(|(_, [x, y, w, h])| [Vec2::new(*x, *y), Vec2::new(x + w, y + h)]);
    let [min, max] = corners.reduce(|[a, b], [c, d]| [a.min(c), b.max(d)])?;
    let scale = PIXELS / (max - min).max_element();
    let size = ((max - min) * scale).ceil().as_uvec2().max(UVec2::ONE);
    let mut picture = tiny_skia::Pixmap::new(size.x, size.y)?;
    for (drawing, [x, y, width, height]) in marks {
        let Some(tree) = drawing.tree() else { continue };
        let own = tree.size();
        let place = tiny_skia::Transform::from_row(
            width * scale / own.width(),
            0.0,
            0.0,
            height * scale / own.height(),
            (x - min.x) * scale,
            (max.y - y - height) * scale,
        );
        resvg::render(&tree, place, &mut picture.as_mut());
    }
    // Colours are premultiplied, so dark backgrounds and what is not drawn are both no ink.
    let ink = |pixel: &tiny_skia::PremultipliedColorU8| {
        let light = pixel.red().max(pixel.green()).max(pixel.blue());
        (f32::from(light) / FULL).min(255.0) as u8
    };
    let ink = picture.pixels().iter().map(ink).collect();
    Some((size, ink, [min, max]))
}

#[cfg(test)]
mod tests {
    use rslicer_config::ConfigEnum;

    use super::*;

    #[test]
    fn every_kind_of_plate_is_lettered() {
        let size = Vec2::splat(256.0);
        for plate in (0..).map_while(BedType::from_index).filter(|plate| *plate != BedType::Default) {
            for (two_nozzles, ending) in [(false, None), (false, Some("n")), (true, None), (true, Some("n"))]
            {
                let area = |key: &str| match key {
                    "bottom_texture_end_name" => ending,
                    "bottom_texture_rect" => Some("74,-10,148,12"),
                    _ => None,
                };
                let marks = bambu_marks(plate, size, two_nozzles, area);
                assert_eq!(marks.len(), 2, "{plate:?} {two_nozzles} {ending:?}");
                assert!(marks.iter().all(|(drawing, _)| drawing.tree().is_some()));
            }
        }
    }

    #[test]
    fn ink_is_where_the_lettering_is() {
        let marks = bambu_marks(BedType::TexturedPei, Vec2::splat(256.0), false, |_| None);
        let (size, ink, [min, max]) = draw(&marks).unwrap();
        assert_eq!((min, max), (Vec2::new(10.0, -10.0), Vec2::new(222.0, 240.0)));
        let inked = |x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
            let to =
                |p: f32, from: f32, to: f32, count: u32| ((p - from) / (to - from) * count as f32) as u32;
            let columns = to(x.start, min.x, max.x, size.x)..to(x.end, min.x, max.x, size.x);
            let rows = to(max.y - y.end, 0.0, max.y - min.y, size.y)
                ..to(max.y - y.start, 0.0, max.y - min.y, size.y);
            rows.flat_map(|row| columns.clone().map(move |column| (row, column)))
                .any(|(row, column)| ink[(row * size.x + column) as usize] > 200)
        };
        assert!(inked(10.0..20.0, 80.0..240.0), "along the left side");
        assert!(inked(74.0..222.0, -10.0..2.0), "in front");
        assert!(!inked(30.0..220.0, 10.0..240.0), "where parts go");
    }
}
