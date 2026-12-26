//! Soft shadows.
//!
//! egui blurs a rectangle by one wide ring of triangles around it. Where the blur is wider than the rectangle, or its
//! corners have few points, that shows as spokes. So those are replaced here by a fine grid with the darkness worked out
//! at each point, whoever asked for them: our own surfaces, or the menus and tooltips of egui.

use egui::epaint::{ClippedShape, RectShape};
use egui::{Context, FullOutput, Mesh, Shape, pos2};

#[derive(Default)]
pub(crate) struct SoftShadows;

impl egui::Plugin for SoftShadows {
    fn debug_name(&self) -> &'static str {
        "soft shadows"
    }

    fn output_hook(&mut self, _: &Context, output: &mut FullOutput) {
        for ClippedShape { shape, .. } in &mut output.shapes {
            soften(shape);
        }
    }
}

fn soften(shape: &mut Shape) {
    match shape {
        Shape::Vec(shapes) => shapes.iter_mut().for_each(soften),
        Shape::Rect(rect) if rect.blur_width > 0.0 && is_wide(rect) => *shape = Shape::mesh(grid(rect)),
        _ => {}
    }
}

/// Whether the blur is so wide that egui draws it badly. Narrow ones follow the corners better there.
fn is_wide(rect: &RectShape) -> bool {
    let radius = f32::from(rect.corner_radius.nw);
    let across = rect.rect.size().min_elem();
    rect.blur_width > 1.5 * radius || across < 2.0 * (rect.blur_width + radius)
}

/// How much of the way across a blurred edge is done, from 0 to 1 over the width of the blur.
fn ease(t: f32) -> f32 {
    let t = (t + 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where along one axis the darkness is worked out, and how dark it is there.
fn steps(from: f32, to: f32, blur: f32) -> Vec<(f32, f32)> {
    let count = (blur / 3.0).clamp(3.0, 10.0) as i32;
    let across = |edge: f32| (0..=count).map(move |i| edge + blur * (i as f32 / count as f32 - 0.5));
    let mut places: Vec<f32> = across(from).chain(across(to)).collect();
    places.sort_by(f32::total_cmp);
    places.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    // What has no size, as in the first frame of a layout, has no shadow either.
    let dark = |x: f32| (ease((x - from) / blur) - ease((x - to) / blur)).max(0.0);
    places.into_iter().map(|x| (x, dark(x))).collect()
}

fn grid(rect: &RectShape) -> Mesh {
    let (place, blur) = (rect.rect, rect.blur_width);
    // The blur alone rounds a corner about as much as its radius does, so the radius is not looked at.
    let across = steps(place.left(), place.right(), blur);
    let down = steps(place.top(), place.bottom(), blur);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(across.len() * down.len());
    mesh.reserve_triangles(across.len() * down.len() * 2);
    for (y, dark) in &down {
        for (x, share) in &across {
            mesh.colored_vertex(pos2(*x, *y), rect.fill.gamma_multiply(dark * share));
        }
    }
    let width = across.len() as u32;
    for row in 0..down.len() as u32 - 1 {
        for column in 0..width - 1 {
            let at = row * width + column;
            mesh.add_triangle(at, at + 1, at + width);
            mesh.add_triangle(at + 1, at + width, at + width + 1);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Rect, Shadow, vec2};

    use super::*;

    #[test]
    fn a_shadow_fades_evenly_even_when_it_is_wider_than_what_casts_it() {
        let shadow = Shadow { offset: [0, 8], blur: 32, spread: 0, color: Color32::from_black_alpha(46) };
        for size in [vec2(160.0, 24.0), vec2(24.0, 24.0), vec2(400.0, 300.0)] {
            let mesh = grid(&shadow.as_shape(Rect::from_min_size(pos2(50.0, 50.0), size), 10));
            assert!(mesh.is_valid());
            let darkest = mesh.vertices.iter().map(|v| v.color.a()).max().unwrap();
            assert!(darkest <= 46 && darkest > 15, "{size:?}: {darkest}");
            let place = mesh.calc_bounds();
            assert_eq!(place.size(), size + vec2(32.0, 32.0));
            let is_outside = |v: &&egui::epaint::Vertex| !place.shrink(0.01).contains(v.pos);
            assert!(mesh.vertices.iter().filter(is_outside).all(|v| v.color.a() == 0));
        }
    }
}
