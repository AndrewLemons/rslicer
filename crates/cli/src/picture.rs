//! Pictures of plates that printers show next to the file name. Drawn without a GPU, which servers often lack.

use image::{Rgba, RgbaImage};
use rslicer_config::color::parse_color;
use rslicer_config::{DynamicConfig, Lookup, keys, parse_thumbnails};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3, Vec2, Vec3};
use rslicer_mesh::Mesh;
use rslicer_model::{Document, PlateId};

/// Each pixel is the mean of this many squared.
const SAMPLES: u32 = 2;
/// Part of the picture that stays free on each side.
const MARGIN: f32 = 0.05;
/// Where the light comes from, as the viewer sees it.
const LIGHT: Vec3 = Vec3::new(-0.35, 0.6, 0.72);
const AMBIENT: f32 = 0.35;

struct Body<'a> {
    mesh: &'a Mesh,
    /// To what the viewer sees: X to the right, Y up and Z to the viewer.
    transform: DAffine3,
    color: Vec3,
}

/// The pictures that the settings ask for, as comments for the G-code.
pub fn pictures(document: &Document, plate: PlateId, config: &DynamicConfig) -> anyhow::Result<String> {
    let format = config.get_or_default(keys::THUMBNAILS_FORMAT);
    let wanted = parse_thumbnails(&config.get_or_default(keys::THUMBNAILS), format)?;
    let colors = config.get_or_default(keys::FILAMENT_COLOUR);
    let mut bodies = Vec::new();
    for (object, copy) in document.on_plate(plate).filter(|(_, copy)| copy.printable) {
        for part in object.solids() {
            let color = parse_color(&colors.at(object.filament_of(part)));
            bodies.push(Body {
                mesh: part.mesh.mesh(),
                transform: from_the_front() * copy.transform * part.transform,
                color: Vec3::from(color.map(f32::from)),
            });
        }
    }
    let pictures = wanted.iter().map(|w| {
        let size = [w.width, w.height].map(|side| side.max(1.0) as u32);
        (w.format, draw(&bodies, size))
    });
    Ok(rslicer_gcode::write_thumbnails(&pictures.collect::<Vec<_>>())?)
}

/// Looks at the plate from above its front left corner.
fn from_the_front() -> DAffine3 {
    let back = DVec3::new(-1.0, -1.0, 0.9).normalize();
    let right = DVec3::Z.cross(back).normalize();
    DAffine3::from_mat3(DMat3::from_cols(right, back.cross(right), back).transpose())
}

fn draw(bodies: &[Body], [width, height]: [u32; 2]) -> RgbaImage {
    let points = |body: &Body| -> Vec<Vec3> {
        body.mesh.vertices().iter().map(|v| body.transform.transform_point3(v.as_dvec3()).as_vec3()).collect()
    };
    let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for body in bodies {
        for point in points(body) {
            min = min.min(point.truncate());
            max = max.max(point.truncate());
        }
    }
    let size = Vec2::new((width * SAMPLES) as f32, (height * SAMPLES) as f32);
    let scale = (size * (1.0 - 2.0 * MARGIN) / (max - min).max(Vec2::splat(1e-3))).min_element();
    let mut canvas = Canvas::new(width * SAMPLES, height * SAMPLES);
    for body in bodies {
        let mut points = points(body);
        for point in &mut points {
            let at = (point.truncate() - (min + max) / 2.0) * scale;
            *point = Vec3::new(size.x / 2.0 + at.x, size.y / 2.0 - at.y, point.z * scale);
        }
        for triangle in body.mesh.triangles() {
            canvas.fill(triangle.map(|i| points[i as usize]), body.color);
        }
    }
    canvas.picture(width, height)
}

struct Canvas {
    width: usize,
    height: usize,
    /// Colour and nearness of what is in front.
    samples: Vec<([u8; 3], f32)>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self { width, height, samples: vec![([0; 3], f32::NEG_INFINITY); width * height] }
    }

    fn fill(&mut self, [a, b, c]: [Vec3; 3], color: Vec3) {
        let normal = (b - a).cross(c - a);
        if normal.z == 0.0 || !normal.is_finite() {
            return;
        }
        // Rows count down. Mirrored and open meshes show their back.
        let toward = Vec3::new(normal.x, -normal.y, normal.z).normalize_or_zero() * normal.z.signum();
        let light = AMBIENT + (1.0 - AMBIENT) * toward.dot(LIGHT.normalize()).max(0.0);
        let color = (color * light).to_array().map(|c| c as u8);

        let cell = |x: f32, side: usize| (x.max(0.0) as usize).min(side);
        let (low, high) = (a.min(b).min(c), a.max(b).max(c));
        for y in cell(low.y, self.height)..cell(high.y.ceil(), self.height) {
            for x in cell(low.x, self.width)..cell(high.x.ceil(), self.width) {
                let at = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let side = |from: Vec3, to: Vec3| (to - from).truncate().perp_dot(at - from.truncate());
                let weights = Vec3::new(side(b, c), side(c, a), side(a, b)) / normal.z;
                let near = weights.dot(Vec3::new(a.z, b.z, c.z));
                let sample = &mut self.samples[y * self.width + x];
                if weights.min_element() >= 0.0 && near > sample.1 {
                    *sample = (color, near);
                }
            }
        }
    }

    fn picture(&self, width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let (mut sum, mut count) = ([0; 3], 0);
            for i in 0..SAMPLES * SAMPLES {
                let (x, y) = (x * SAMPLES + i % SAMPLES, y * SAMPLES + i / SAMPLES);
                let (color, near) = self.samples[y as usize * self.width + x as usize];
                if near > f32::NEG_INFINITY {
                    count += 1;
                    (0..3).for_each(|i| sum[i] += u32::from(color[i]));
                }
            }
            let [r, g, b] = sum.map(|c| (c / count.max(1)) as u8);
            Rgba([r, g, b, (255 * count / (SAMPLES * SAMPLES)) as u8])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_what_is_in_front() {
        let corners = [Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0, Vec3::Z * 10.0];
        let mesh = Mesh::new(corners.to_vec(), vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]).unwrap();
        let body = |color, height| Body {
            mesh: &mesh,
            transform: DAffine3::from_translation(DVec3::Z * height),
            color,
        };
        // Seen from above, the slanted side covers half of the square.
        let (red, green) = (Vec3::new(255.0, 0.0, 0.0), Vec3::new(0.0, 255.0, 0.0));
        let picture = draw(&[body(green, 5.0), body(red, 0.0)], [40, 40]);
        let pixel = picture.get_pixel(10, 30);
        assert!(pixel[1] > 100 && pixel[0] == 0, "the nearer one is seen: {pixel:?}");
        assert_eq!(pixel[3], 255);
        assert_eq!(picture.get_pixel(35, 5)[3], 0, "the rest is transparent");
        assert!(draw(&[], [4, 4]).pixels().all(|p| p[3] == 0));
    }
}
