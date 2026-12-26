//! Pictures of plates that printers show next to the file name. Drawn without a GPU, which servers often lack.

use std::io::Cursor;

use image::{ImageError, ImageFormat, Rgba, RgbaImage};
use rslicer_config::color::parse_color;
use rslicer_config::{DynamicConfig, Lookup, ThumbnailError, keys, parse_thumbnails};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3, Vec2, Vec3};
use rslicer_mesh::Mesh;
use rslicer_model::{BuildVolume, Document, PlateId, Thumbnails};

/// Each pixel is the mean of this many squared.
const SAMPLES: u32 = 2;
/// Part of the picture that stays free on each side.
const MARGIN: f32 = 0.05;
/// Where the light comes from, as the viewer sees it.
const LIGHT: Vec3 = Vec3::new(-0.35, 0.6, 0.72);
const AMBIENT: f32 = 0.35;
/// The darkest colour, so that black can be seen on dark displays.
const DARKEST: f32 = 51.0;
/// The sides of the pictures in packages, which are square.
const SIDE: u32 = 512;

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error(transparent)]
    Setting(#[from] ThumbnailError),
    #[error("a picture cannot be written: {0}")]
    Encoding(#[from] ImageError),
}

struct Body<'a> {
    mesh: std::borrow::Cow<'a, Mesh>,
    /// To what the viewer sees: X to the right, Y up and Z to the viewer.
    transform: DAffine3,
    color: Vec3,
    /// Lies on the surface of another body.
    is_skin: bool,
    /// The number of the copy it belongs to.
    number: u32,
}

/// How bodies are coloured.
#[derive(Clone, Copy, PartialEq)]
enum Shade {
    Lit,
    Plain,
    /// The colour is the number of the copy.
    Number,
}

/// The pictures that the settings ask for, as comments for the G-code.
pub fn gcode_pictures(
    document: &Document,
    plate: PlateId,
    config: &DynamicConfig,
) -> Result<String, PictureError> {
    let format = config.get_or_default(keys::OUTPUT_THUMBNAIL_FORMAT);
    let wanted = parse_thumbnails(&config.get_or_default(keys::OUTPUT_THUMBNAILS), format)?;
    let bodies = bodies(document, plate, config);
    let pictures = wanted.iter().map(|w| {
        let size = [w.width, w.height].map(|side| side.max(1.0) as u32);
        (w.format, draw(&bodies, from_the_front(), None, size, Shade::Lit))
    });
    Ok(rslicer_gcode::write_thumbnails(&pictures.collect::<Vec<_>>())?)
}

/// The pictures that go in a package for a printer. Its display shows the first; the last lets the user pick objects to
/// skip, each of which has the colour of its number.
// Orca: Plater.cpp::Plater::export_3mf, GLCanvas3D.cpp::GLCanvas3D::render_thumbnail_internal
pub fn package_pictures(
    document: &Document,
    plate: PlateId,
    config: &DynamicConfig,
) -> Result<Thumbnails, PictureError> {
    let bodies = bodies(document, plate, config);
    let bed = BuildVolume::of(config).outline.bounds();
    let (middle, half) = (bed.center(), DVec2::splat(bed.size().max_element() / 2.0));
    let bed = Some([(middle - half).as_vec2(), (middle + half).as_vec2()]);
    let png = |view: DAffine3, frame, shade| {
        let mut out = Cursor::new(Vec::new());
        draw(&bodies, view, frame, [SIDE; 2], shade).write_to(&mut out, ImageFormat::Png)?;
        Ok::<_, PictureError>(Some(out.into_inner().into()))
    };
    Ok(Thumbnails {
        plate: png(from_the_front(), None, Shade::Lit)?,
        no_light: png(from_the_front(), None, Shade::Plain)?,
        top: png(DAffine3::IDENTITY, bed, Shade::Lit)?,
        pick: png(DAffine3::IDENTITY, bed, Shade::Number)?,
    })
}

fn bodies<'a>(document: &'a Document, plate: PlateId, config: &DynamicConfig) -> Vec<Body<'a>> {
    use std::borrow::Cow;

    let colors = config.get_or_default(keys::PROJECT_FILAMENT_COLORS);
    let color = |slot: usize| {
        let color = Vec3::from(parse_color(&colors.at(slot)).map(f32::from));
        if color.max_element() < DARKEST { Vec3::splat(DARKEST) } else { color }
    };
    let mut bodies = Vec::new();
    for (object, copy) in document.on_plate(plate).filter(|(_, copy)| copy.printable) {
        for part in object.solids() {
            let transform = copy.transform * part.transform;
            let body = |mesh, slot, is_skin| Body {
                mesh,
                transform,
                color: color(slot),
                is_skin,
                number: copy.id.0,
            };
            bodies.push(body(Cow::Borrowed(&**part.mesh.mesh()), object.filament_of(part), false));
            for patch in part.paint.color.patches(part.mesh.mesh()) {
                bodies.push(body(Cow::Owned(patch.mesh), usize::from(patch.state) - 1, true));
            }
        }
    }
    bodies
}

/// Looks at the plate from above its front left corner.
fn from_the_front() -> DAffine3 {
    let back = DVec3::new(-1.0, -1.0, 0.9).normalize();
    let right = DVec3::Z.cross(back).normalize();
    DAffine3::from_mat3(DMat3::from_cols(right, back.cross(right), back).transpose())
}

/// Draws what is seen through `view`. `frame` are the corners of the picture; without it, the bodies fill it.
fn draw(
    bodies: &[Body],
    view: DAffine3,
    frame: Option<[Vec2; 2]>,
    [width, height]: [u32; 2],
    shade: Shade,
) -> RgbaImage {
    /// How much nearer paint is than the surface it is on, in pixels.
    const SKIN: f32 = 0.5;
    let points = |body: &Body| -> Vec<Vec3> {
        let transform = view * body.transform;
        body.mesh.vertices().iter().map(|v| transform.transform_point3(v.as_dvec3()).as_vec3()).collect()
    };
    let margin = if frame.is_some() { 0.0 } else { MARGIN };
    let [min, max] = frame.unwrap_or_else(|| {
        let (mut min, mut max) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for body in bodies.iter().filter(|b| !b.is_skin) {
            for point in points(body) {
                min = min.min(point.truncate());
                max = max.max(point.truncate());
            }
        }
        [min, max]
    });
    // Mixed colours would be other numbers.
    let samples = if shade == Shade::Number { 1 } else { SAMPLES };
    let size = Vec2::new((width * samples) as f32, (height * samples) as f32);
    let scale = (size * (1.0 - 2.0 * margin) / (max - min).max(Vec2::splat(1e-3))).min_element();
    let mut canvas = Canvas::new(width * samples, height * samples);
    for body in bodies {
        let color = match shade {
            Shade::Number => Vec3::from([0, 8, 16].map(|bits| (body.number >> bits & 255) as f32)),
            _ => body.color,
        };
        let skin = if body.is_skin { SKIN } else { 0.0 };
        let mut points = points(body);
        for point in &mut points {
            let at = (point.truncate() - (min + max) / 2.0) * scale;
            *point = Vec3::new(size.x / 2.0 + at.x, size.y / 2.0 - at.y, point.z * scale + skin);
        }
        for triangle in body.mesh.triangles() {
            canvas.fill(triangle.map(|i| points[i as usize]), color, shade == Shade::Lit);
        }
    }
    canvas.picture(width, height, samples)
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

    fn fill(&mut self, [a, b, c]: [Vec3; 3], color: Vec3, is_lit: bool) {
        let normal = (b - a).cross(c - a);
        if normal.z == 0.0 || !normal.is_finite() {
            return;
        }
        // Rows count down. Mirrored and open meshes show their back.
        let toward = Vec3::new(normal.x, -normal.y, normal.z).normalize_or_zero() * normal.z.signum();
        let light = AMBIENT + (1.0 - AMBIENT) * toward.dot(LIGHT.normalize()).max(0.0);
        let light = if is_lit { light } else { 1.0 };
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

    fn picture(&self, width: u32, height: u32, samples: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let (mut sum, mut count) = ([0; 3], 0);
            for i in 0..samples * samples {
                let (x, y) = (x * samples + i % samples, y * samples + i / samples);
                let (color, near) = self.samples[y as usize * self.width + x as usize];
                if near > f32::NEG_INFINITY {
                    count += 1;
                    (0..3).for_each(|i| sum[i] += u32::from(color[i]));
                }
            }
            let [r, g, b] = sum.map(|c| (c / count.max(1)) as u8);
            Rgba([r, g, b, (255 * count / (samples * samples)) as u8])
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
            mesh: std::borrow::Cow::Borrowed(&mesh),
            transform: DAffine3::from_translation(DVec3::Z * height),
            color,
            is_skin: false,
            number: 0x030201 + height as u32,
        };
        // Seen from above, the slanted side covers half of the square.
        let (red, green) = (Vec3::new(255.0, 0.0, 0.0), Vec3::new(0.0, 255.0, 0.0));
        let bodies = [body(green, 5.0), body(red, 0.0)];
        let view = DAffine3::IDENTITY;
        let picture = draw(&bodies, view, None, [40, 40], Shade::Lit);
        let pixel = picture.get_pixel(10, 30);
        assert!(pixel[1] > 100 && pixel[0] == 0, "the nearer one is seen: {pixel:?}");
        assert_eq!(pixel[3], 255);
        assert_eq!(picture.get_pixel(35, 5)[3], 0, "the rest is transparent");
        assert!(draw(&[], view, None, [4, 4], Shade::Lit).pixels().all(|p| p[3] == 0));

        let frame = Some([Vec2::ZERO, Vec2::splat(20.0)]);
        let picture = draw(&bodies, view, frame, [40, 40], Shade::Number);
        assert_eq!(*picture.get_pixel(1, 38), Rgba([6, 2, 3, 255]), "the number is the colour");
        assert_eq!(*picture.get_pixel(1, 18), Rgba([0; 4]), "the frame stays");
        let others = picture.pixels().filter(|p| ![Rgba([6, 2, 3, 255]), Rgba([0; 4])].contains(p));
        assert_eq!(others.count(), 0, "edges are sharp");
    }
}
