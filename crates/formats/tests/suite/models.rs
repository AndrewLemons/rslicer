//! Files with models, of all formats but 3MF.

use crate::common;

use std::path::{Path, PathBuf};

use common::{from_env, mangle, random};
use rslicer_config::names::MAX_NAME;
use rslicer_formats::{
    Contents, Format, FormatError, Options, ProblemKind, Scene, StepOptions, read, read_scene, write_drc,
    write_obj, write_stl, write_stl_text,
};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec2, Vec3};
use rslicer_mesh::{Mesh, shapes};
use rslicer_model::{Color, Unit};

fn load(data: &[u8], format: Format) -> Result<Scene, FormatError> {
    read_scene(data, format, "file", None, Options::default())
}

fn mesh(scene: &Scene) -> &Mesh {
    scene.objects[0].parts[0].mesh.mesh()
}

fn size(scene: &Scene) -> DVec3 {
    scene.objects[0].bounds(&DAffine3::IDENTITY).size()
}

/// A folder that is gone after the test.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rslicer-models-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(path: &Path) -> Scene {
    match read(path, Options::default()).unwrap() {
        Contents::Scene(scene) => scene,
        Contents::Project(_) => panic!("not a project"),
    }
}

fn cube() -> Mesh {
    shapes::cuboid(20.0, 20.0, 20.0)
}

fn png(pixels: &[[u8; 3]]) -> Vec<u8> {
    let image = image::RgbImage::from_fn(pixels.len() as u32, 1, |x, _| image::Rgb(pixels[x as usize]));
    let mut data = std::io::Cursor::new(Vec::new());
    image.write_to(&mut data, image::ImageFormat::Png).unwrap();
    data.into_inner()
}

// test_stl.cpp: Reading an STL file
#[test]
fn stl_text_can_have_any_line_breaks_and_odd_endings() {
    let mut text = Vec::new();
    write_stl_text(&cube(), "vertex of the solid", &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    let odd = text
        .replace("endloop", "endloop of a facet")
        .replace("normal", "NORMAL inf nan")
        .replace("vertex 0", "VERTEX\t+0.0e0");
    for text in [text.clone(), text.replace('\n', "\r\n"), text.replace('\n', "\r"), odd] {
        let scene = load(text.as_bytes(), Format::Stl).unwrap();
        assert_eq!(mesh(&scene).triangles().len(), 12);
        assert_eq!(mesh(&scene).vertices().len(), 8);
        assert_eq!(size(&scene), DVec3::splat(20.0));
    }
}

/// Binary files are read in parts, and from memory as a whole.
#[test]
fn large_stl_files_give_the_same_from_disk_and_memory() {
    let ball = rslicer_mesh::shapes::sphere(20.0, 1100);
    assert!(ball.triangles().len() > 1 << 20);
    let mut data = Vec::new();
    write_stl(&ball, &mut data).unwrap();
    let folder = Folder::new("large");
    let from_disk = open(&folder.write("ball.stl", &data));
    let from_memory = read_scene(&data, Format::Stl, "ball.stl", None, Options::default()).unwrap();
    let mesh = |scene: &Scene| scene.objects[0].parts[0].mesh.mesh().clone();
    assert_eq!(mesh(&from_disk), mesh(&from_memory));
    assert_eq!(mesh(&from_disk).triangles().len(), ball.triangles().len());
    assert!(mesh(&from_disk).stats().is_manifold());
    // Not all of it is there.
    let path = folder.write("cut.stl", &data[..data.len() - 60]);
    assert!(read(&path, Options::default()).is_err());
}

// test_stl.cpp: umlauts in the path of a binary STL file, Czech characters in the file name
#[test]
fn paths_can_have_any_characters() {
    let folder = Folder::new("Geräte");
    let mut data = Vec::new();
    write_stl(&cube(), &mut data).unwrap();
    let path = folder.write("20mmbox-čřšřěá.STL", data);
    let scene = open(&path);
    let object = &scene.objects[0];
    assert_eq!(object.name, "20mmbox-čřšřěá.STL");
    assert_eq!(object.file.as_deref(), Some(path.as_path()));
    assert_eq!(object.parts[0].origin.file.as_deref(), Some(path.as_path()));
    assert_eq!(size(&scene), DVec3::splat(20.0));
}

// test_stl.cpp: A binary STL whose facet bytes never exceed 127 is read as binary
#[test]
fn binary_stl_that_looks_like_text_is_read_as_binary() {
    let mesh_in = shapes::cuboid(10.0, 10.0, 10.0);
    let mut data = Vec::new();
    write_stl(&mesh_in, &mut data).unwrap();
    for triangle in data[84..].chunks_mut(50) {
        triangle[..12].fill(0);
    }
    data[..80].fill(b' ');
    data[..5].copy_from_slice(b"solid");
    assert!(data[84..].iter().all(|c| *c < 128));
    assert_eq!(size(&load(&data, Format::Stl).unwrap()), DVec3::splat(10.0));
}

#[test]
fn stl_need_not_say_how_many_triangles_it_has() {
    let mut data = Vec::new();
    write_stl(&cube(), &mut data).unwrap();
    let whole = load(&data, Format::Stl).unwrap();
    // Unknown count, and rubbish after the last triangle.
    let mut unknown = data.clone();
    unknown[80..84].fill(0xff);
    assert_eq!(mesh(&load(&unknown, Format::Stl).unwrap()), mesh(&whole));
    let mut longer = data.clone();
    longer.extend([1, 2, 3]);
    assert_eq!(mesh(&load(&longer, Format::Stl).unwrap()), mesh(&whole));
    assert!(matches!(load(&data[..data.len() - 3], Format::Stl), Err(FormatError::Damaged { .. })));
    // A longer header.
    let mut long = vec![0; 176];
    long.extend(&data);
    assert_eq!(mesh(&load(&long, Format::Oltp).unwrap()), mesh(&whole));
    for data in [&b""[..], b"solid x\nendsolid x\n", b"what is this"] {
        assert!(matches!(load(data, Format::Stl), Err(FormatError::Empty)));
    }
    assert!(load(b"solid\nvertex 1 2\n", Format::Stl).is_err());
    assert!(load(b"solid\nvertex 1 2 3\nvertex 1 2 4\n", Format::Stl).is_err());
}

#[test]
fn coordinates_that_are_not_finite_are_refused() {
    let mut data = Vec::new();
    write_stl(&cube(), &mut data).unwrap();
    data[96..100].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(load(&data, Format::Stl).is_err());
    assert!(load(b"v 0 0 0\nv 1e39 0 0\nv 0 1 0\nf 1 2 3", Format::Obj).is_err());
}

#[test]
fn written_meshes_can_be_read() {
    let sphere = shapes::sphere(7.3, 40);
    let [mut binary, mut text, mut obj, mut exact, mut rounded] = [const { Vec::new() }; 5];
    write_stl(&sphere, &mut binary).unwrap();
    write_stl_text(&sphere, "Ball\n1", &mut text).unwrap();
    write_obj([("Ball\n1", &sphere), ("2", &sphere)], &mut obj).unwrap();
    write_drc(&sphere, 0, &mut exact).unwrap();
    write_drc(&sphere, 14, &mut rounded).unwrap();
    assert!(rounded.len() < exact.len() && exact.len() < binary.len() / 2);
    for (data, format, copies) in [
        (&binary, Format::Stl, 1),
        (&text, Format::Stl, 1),
        (&obj, Format::Obj, 2),
        (&exact, Format::Draco, 1),
    ] {
        let scene = load(data, format).unwrap();
        let read = mesh(&scene);
        assert_eq!(read.vertices().len(), sphere.vertices().len(), "{format}");
        assert_eq!(read.triangles().len(), sphere.triangles().len() * copies, "{format}");
        assert_eq!(read.bounds(), sphere.bounds(), "{format}");
        assert!((read.volume() / sphere.volume() - copies as f64).abs() < 1e-6, "{format}");
    }
    let scene = load(&rounded, Format::Draco).unwrap();
    assert!((mesh(&scene).volume() / sphere.volume() - 1.0).abs() < 1e-3);
}

const TETRAHEDRON: &str = "v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\n";
const REST: &str = "f 1/1 2/1 4/1\nf 1/1 4/1 3/1\nf 2/1 3/1 4/1\n";

/// Reads an OBJ file with a material `a` that has an image.
fn textured(name: &str, body: &str) -> Scene {
    let folder = Folder::new(name);
    folder.write("a.png", png(&[[255, 0, 0], [0, 0, 255]]));
    folder.write("a.mtl", "newmtl a\nKd 1 0 0\nmap_Kd -s 1 1 1 -clamp on a.png\n");
    open(&folder.write("a.obj", format!("mtllib a.mtl\n{body}")))
}

/// Texture coordinates as they are in the file, where V points up.
fn uvs(scene: &Scene, triangle: usize) -> [Vec2; 3] {
    scene.surfaces[0].looks.uvs[triangle].map(|uv| Vec2::new(uv.x, 1.0 - uv.y))
}

// test_obj.cpp: An out-of-range texture index falls back to a zero UV and keeps the geometry, and those after it
#[test]
fn obj_texture_coordinates_are_optional_and_can_count_back() {
    let (low, high) = (Vec2::new(0.25, 0.5), Vec2::new(0.75, 1.0));
    // Zero where there is none; that is the top left corner of the image.
    let none = Vec2::new(0.0, 1.0);
    let plain = "vt 0.25 0.5\nvt 0.75 1\n";
    let deep = "vt 0.25 0.5 0\nvt 0.75 1 0\n";
    for (index, (first, coordinates, expected)) in [
        ("f 1/1000000000 3/1 2/1", plain, [none, low, low]),
        ("f 1 3 2", plain, [none; 3]),
        ("f 1/-2 3/-1 2/-1", plain, [low, high, high]),
        ("f 1/1 3/2 2/2", deep, [low, high, high]),
        ("f 1/2/7 3/3/7 2/-1/7", "vt 0.1 0.2 0\nvt 0.25 0.5\nvt 0.75 1\n", [low, high, high]),
    ]
    .into_iter()
    .enumerate()
    {
        let scene =
            textured(&format!("uv{index}"), &format!("{TETRAHEDRON}{coordinates}usemtl a\n{first}\n{REST}"));
        assert_eq!(mesh(&scene).triangles().len(), 4);
        assert_eq!(scene.surfaces[0].looks.uvs.len(), 4);
        for (uv, expected) in uvs(&scene, 0).iter().zip(expected) {
            assert!(uv.abs_diff_eq(expected, 1e-6), "{first}: {uv} is not {expected}");
        }
        assert!(uvs(&scene, 1)[0].x > 0.05);
        let image = scene.surfaces[0].looks.materials[0].image.as_ref().unwrap();
        assert_eq!(image.dimensions(), (2, 1));
    }
}

// test_obj.cpp: Both triangles of a quad take the texture coordinates of their own corners, Texture coordinates follow the
// corners of a mesh that is flipped on load
#[test]
fn obj_texture_coordinates_stay_with_their_corners() {
    let coordinates = "vt 0.1 0.05\nvt 0.2 0.1\nvt 0.3 0.15\nvt 0.4 0.2\n";
    let corner = |uv: Vec2| (uv.x * 10.0).round() as usize - 1;
    // Closed solids of quads and triangles, facing in or out.
    let inwards = "f 1/1 2/2 3/3\nf 1/1 4/4 2/2\nf 1/1 3/3 4/4\nf 2/2 4/4 3/3\n";
    let places = [Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0, Vec3::Z * 10.0];
    let scene = textured("flipped", &format!("{TETRAHEDRON}{coordinates}usemtl a\n{inwards}"));
    let read = mesh(&scene);
    assert!(read.volume() > 0.0);
    for triangle in 0..4 {
        assert_eq!(uvs(&scene, triangle).map(|uv| places[corner(uv)]), read.corners(triangle));
    }
    let scene = textured("quad", &format!("{TETRAHEDRON}{coordinates}usemtl a\nf 1/1 2/2 3/3 4/4\n"));
    let corners = [0, 1].map(|triangle| uvs(&scene, triangle).map(corner));
    let read = mesh(&scene);
    for (triangle, corners) in corners.iter().enumerate() {
        assert_eq!(corners.map(|c| places[c]), read.corners(triangle));
    }
    assert_eq!(read.triangles().len(), 2);
}

#[test]
fn obj_colors_come_from_vertices_or_materials() {
    let faces = "f 1 3 2\nf 1 2 4\nusemtl b c\nf 1 4 3\nusemtl unknown\nf 2 3 4\n";
    let folder = Folder::new("colors");
    folder.write("My Lib.mtl", "newmtl a\nKa 0.1 0 0\nKd 0.5 0.25 0.125\nnewmtl b c\nKa 1 1 1\nKd 0 1 0\n");
    let scene = open(&folder.write("a.obj", format!("mtllib My Lib.mtl\n{TETRAHEDRON}usemtl a\n{faces}")));
    let looks = &scene.surfaces[0].looks;
    let colors: Vec<_> = looks.material_of.iter().map(|m| looks.materials[*m as usize].color).collect();
    let first = Color::rgb(153, 64, 32);
    assert_eq!(colors, [first, first, Color::rgb(0, 255, 0), Color::rgb(255, 255, 255)]);

    let colored =
        "v 0 0 0 1 0 0\nv 10 0 0 0 1 0\nv 0 10 0\nv 0 0 10 1 0 2\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";
    let scene = load(colored.as_bytes(), Format::Obj).unwrap();
    assert_eq!(scene.surfaces[0].looks.corner_colors[0], [Vec3::X, Vec3::ONE, Vec3::Y]);
    assert_eq!(scene.surfaces[0].looks.corner_colors[1][2], Vec3::new(1.0, 0.0, 1.0));

    // The library is not in reach of a file without a folder.
    let scene =
        load(format!("mtllib a.mtl\n{TETRAHEDRON}usemtl a\n{faces}").as_bytes(), Format::Obj).unwrap();
    assert!(scene.surfaces.is_empty());
    assert_eq!(scene.problems[0].kind, ProblemKind::Missing);
    assert_eq!(scene.problems[0].details, ["a.mtl"]);
}

#[test]
fn obj_polygons_can_have_any_shape() {
    // The letter L, 3 high, with its dent, written around and backward.
    let outline = [[0, 0], [2, 0], [2, 1], [1, 1], [1, 3], [0, 3]];
    let mut text = String::new();
    for z in [0, 5] {
        outline.iter().for_each(|[x, y]| text += &format!("v {x} {y} {z}\n"));
    }
    text += "f 6 5 4 3 2 1 # a comment\nf 10 11 12 7 8 9\n";
    (0..6).for_each(|i| text += &format!("f {} {} {} {}\n", i + 1, (i + 1) % 6 + 1, (i + 1) % 6 + 7, i + 7));
    let scene = load(text.as_bytes(), Format::Obj).unwrap();
    assert_eq!(mesh(&scene).triangles().len(), 20);
    assert!((mesh(&scene).volume() - 20.0).abs() < 1e-5);
    assert!(mesh(&scene).stats().is_manifold());
}

#[test]
fn obj_with_wrong_numbers_is_refused() {
    for faces in ["f 1 2 5", "f 0 1 2", "f 1 2 x", "f -5 1 2", "f 1 2 99999999999999999999", "v 1 2"] {
        assert!(load(format!("{TETRAHEDRON}{faces}").as_bytes(), Format::Obj).is_err(), "{faces}");
    }
    assert!(matches!(load(TETRAHEDRON.as_bytes(), Format::Obj), Err(FormatError::Empty)));
}

/// Large enough to be read in several pieces.
#[test]
fn obj_is_read_the_same_in_pieces() {
    let sphere = shapes::sphere(10.0, 300);
    let mut text = String::new();
    for (index, v) in sphere.vertices().iter().enumerate() {
        text += &format!("v {:?} {:?} {:?}\n", v.x, v.y, v.z);
        // Faces between the vertices, that count back from them.
        if index % 1000 == 999 {
            text += "f -1 -500 -900\n";
        }
    }
    let extra = sphere.vertices().len() / 1000;
    for [a, b, c] in sphere.triangles() {
        text += &format!("f {} {} {}\n", a + 1, b + 1, c + 1);
    }
    assert!(text.len() > 3 << 20);
    let scene = load(text.as_bytes(), Format::Obj).unwrap();
    let read = mesh(&scene);
    assert_eq!(read.triangles().len(), sphere.triangles().len() + extra);
    let all = |mesh: &Mesh, from: usize| {
        (from..mesh.triangles().len()).map(|t| mesh.corners(t)).collect::<Vec<_>>()
    };
    assert_eq!(all(read, extra), all(&sphere, 0));
    assert_eq!(read.corners(1), [1999, 1500, 1100].map(|v| sphere.vertices()[v]));
}

fn amf(before: &str, metadata: &str) -> String {
    let vertex = |[x, y, z]: [u8; 3]| {
        format!("<vertex><coordinates><x>{x}</x><y>{y}</y><z>{z}</z></coordinates></vertex>")
    };
    let vertices: String = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(vertex).concat();
    let triangle =
        |[a, b, c]: [u8; 3]| format!("<triangle><v1>{a}</v1><v2>{b}</v2><v3>{c}</v3></triangle>\n");
    let triangles: String = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]].map(triangle).concat();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{before}<amf unit=\"millimeter\">\n <object id=\"0\">\n{metadata}\n\
         <mesh>\n<vertices>{vertices}</vertices>\n<volume>{triangles}</volume></mesh></object>\n</amf>\n"
    )
}

// test_amf.cpp: An AMF object metadata element with no type attribute is rejected
#[test]
fn amf_metadata_needs_a_type() {
    let scene = load(amf("", "<metadata type=\"name\">tetra</metadata>").as_bytes(), Format::Amf).unwrap();
    assert_eq!(scene.objects.len(), 1);
    assert_eq!(scene.objects[0].name, "tetra");
    assert!((mesh(&scene).volume() - 1.0 / 6.0).abs() < 1e-6);
    assert!(load(amf("", "<metadata>tetra</metadata>").as_bytes(), Format::Amf).is_err());
}

// test_amf.cpp: AMF rejects an XML entity amplification bomb, AMF still expands an ordinary internal entity
#[test]
fn amf_entities_work_but_cannot_explode() {
    let name = "<metadata type=\"name\">&name;&#33;</metadata>";
    let file = amf("<!DOCTYPE amf [\n<!ENTITY name \"hello\">\n]>\n", name);
    assert_eq!(load(file.as_bytes(), Format::Amf).unwrap().objects[0].name, "hello!");
    // References to itself, or to files.
    let file =
        amf("<!DOCTYPE amf [<!ENTITY name \"a&name;\"><!ENTITY x SYSTEM \"file:///etc/passwd\">]>", name);
    assert_eq!(load(file.as_bytes(), Format::Amf).unwrap().objects[0].name, "a&name;!");

    let mut entities = "<!ENTITY e1 \"AAAAAAAAAA\">".to_owned();
    for level in 2..=9 {
        entities += &format!("<!ENTITY e{level} \"{}\">", format!("&e{};", level - 1).repeat(10));
    }
    for used in ["&e9;", "nothing", &"&e6;".repeat(100)] {
        let file = amf(
            &format!("<!DOCTYPE amf [{entities}]>"),
            &format!("<metadata type=\"name\">{used}</metadata>"),
        );
        assert!(matches!(load(file.as_bytes(), Format::Amf), Err(FormatError::TooLarge(_))));
    }
}

#[test]
fn amf_has_units_colors_copies_and_volumes() {
    let volume = "<volume materialid=\"7\"><metadata type=\"name\">Second</metadata><triangle><v1>0</v1><v2>1</v2>\
        <v3>3</v3></triangle></volume></mesh>";
    let after = "</object><material id=\"7\"><color><r>1</r><g>0.5</g><b>0</b></color></material><constellation id=\"2\">\
        <instance objectid=\"0\"/><instance objectid=\"0\"><deltax>2</deltax><rz>1.5707963267948966</rz><scale>3</scale>\
        <printable>0</printable></instance><instance objectid=\"9\"><deltax>2</deltax></instance></constellation>";
    let file =
        amf("", "").replace("millimeter", "inch").replace("</mesh>", volume).replace("</object>", after);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("model.amf", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, file.as_bytes()).unwrap();
    for data in [file.as_bytes(), &zip.finish().unwrap().into_inner()] {
        let scene = load(data, Format::Amf).unwrap();
        let object = &scene.objects[0];
        assert!(size(&scene).abs_diff_eq(DVec3::splat(25.4), 1e-9));
        assert_eq!(object.parts.len(), 2);
        assert_eq!(object.parts[1].name, "Second");
        assert_eq!(object.parts[1].mesh.vertices().len(), 3);
        assert_eq!(object.parts[0].origin.unit, Unit::Inch);
        assert_eq!((scene.surfaces.len(), scene.surfaces[0].part), (1, 1));
        assert_eq!(scene.surfaces[0].looks.materials[0].color, Color::rgb(255, 128, 0));
        assert_eq!(object.instances.len(), 1);
        let instance = &object.instances[0];
        assert!(!instance.printable && instance.plate.is_none());
        let bounds = object.bounds(&instance.transform);
        assert!(bounds.min.abs_diff_eq(DVec3::new(-3.0 + 2.0, 0.0, 0.0) * 25.4, 1e-6), "{}", bounds.min);
        assert!(bounds.max.abs_diff_eq(DVec3::new(2.0, 3.0, 3.0) * 25.4, 1e-6), "{}", bounds.max);
    }
}

#[test]
fn damaged_amf_is_refused() {
    let good = amf("", "");
    for (from, to) in [
        ("<v1>0</v1>", ""),
        ("<v1>0</v1>", "<v1>4</v1>"),
        ("<v1>0</v1>", "<v1>-1</v1>"),
        ("</amf>", ""),
        ("</amf>", "</amf><amf>"),
        ("</vertices>", ""),
        ("<amf ", "<stl "),
        (" id=\"0\"", ""),
    ] {
        assert!(load(good.replacen(from, to, 1).as_bytes(), Format::Amf).is_err(), "{from} {to}");
    }
}

/// A GLB file with a description and data.
fn glb(json: &serde_json::Value, data: &[u8]) -> Vec<u8> {
    let mut json = json.to_string().into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend((json.len() as u32 + data.len() as u32 + 28).to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(json);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(data);
    out
}

/// A tetrahedron 1 wide, 2 high (along Y) and 3 deep, as positions and indices.
fn gltf() -> (serde_json::Value, Vec<u8>) {
    let mut data = Vec::new();
    for v in [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 3.0]] {
        v.iter().for_each(|n| data.extend(n.to_le_bytes()));
    }
    for i in [0u16, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3] {
        data.extend(i.to_le_bytes());
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scenes": [{ "nodes": [0] }],
        "nodes": [
            { "name": "Root", "children": [1, 2] },
            { "name": "One", "mesh": 0 },
            { "mesh": 0, "translation": [5, 0, 0], "scale": [2, 2, 2] }
        ],
        "meshes": [{ "name": "Mesh", "primitives": [
            { "attributes": { "POSITION": 0 }, "indices": 1, "material": 0 }
        ] }],
        "materials": [{ "name": "Red", "pbrMetallicRoughness": { "baseColorFactor": [1, 0.2140411, 0, 1] } }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5123, "count": 12, "type": "SCALAR" }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 48 }, { "buffer": 0, "byteOffset": 48, "byteLength": 24 }
        ],
        "buffers": [{ "byteLength": 72 }]
    });
    (json, data)
}

#[test]
fn gltf_nodes_become_parts_that_stand_up() {
    let (json, data) = gltf();
    let scene = load(&glb(&json, &data), Format::Gltf).unwrap();
    let object = &scene.objects[0];
    assert_eq!(object.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["One", "Mesh"]);
    assert!(object.parts[0].mesh.is_same(&object.parts[1].mesh));
    assert!(size(&scene).abs_diff_eq(DVec3::new(7.0, 6.0, 4.0), 1e-9), "{}", size(&scene));
    assert!((object.volume() - 9.0).abs() < 1e-6);
    assert_eq!(scene.surfaces[1].looks.materials[0].color, Color::rgb(255, 127, 0));
}

#[test]
fn gltf_can_be_in_several_files() {
    let (mut json, data) = gltf();
    let folder = Folder::new("gltf");
    folder.write("the data.bin", &data);
    json["buffers"][0]["uri"] = "the%20data.bin".into();
    let scene = open(&folder.write("a.gltf", json.to_string()));
    assert_eq!(scene.objects[0].parts.len(), 2);
    json["buffers"][0]["uri"] = "../the%20data.bin2".into();
    assert!(read(&folder.write("a.gltf", json.to_string()), Options::default()).is_err());
}

#[test]
fn gltf_uses_draco_strips_and_replaced_values() {
    let (json, data) = gltf();
    let expected = load(&glb(&json, &data), Format::Gltf).unwrap().objects[0].volume();

    let mut packed = Vec::new();
    let read_back = load(&glb(&json, &data), Format::Gltf).unwrap();
    write_drc(mesh(&read_back), 0, &mut packed).unwrap();
    let mut draco = json.clone();
    draco["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"]);
    draco["bufferViews"] = serde_json::json!([{ "buffer": 0, "byteLength": packed.len() }]);
    draco["meshes"][0]["primitives"][0]["extensions"] = serde_json::json!({
        "KHR_draco_mesh_compression": { "bufferView": 0, "attributes": { "POSITION": 0 } }
    });
    assert!((load(&glb(&draco, &packed), Format::Gltf).unwrap().objects[0].volume() - expected).abs() < 1e-6);

    // The four triangles of a tetrahedron as a strip.
    let mut strip = json.clone();
    let mut strip_data = data[..48].to_vec();
    [0u8, 2, 1, 3, 0, 2].iter().for_each(|i| strip_data.push(*i));
    strip["meshes"][0]["primitives"][0]["mode"] = 5.into();
    strip["accessors"][1] =
        serde_json::json!({ "bufferView": 1, "componentType": 5121, "count": 6, "type": "SCALAR" });
    strip["bufferViews"][1]["byteLength"] = 6.into();
    let scene = load(&glb(&strip, &strip_data), Format::Gltf).unwrap();
    assert!((scene.objects[0].volume() - expected).abs() < 1e-6);
    assert!(mesh(&scene).stats().is_manifold());

    // The last corner twice as far away.
    let mut sparse = json.clone();
    let mut sparse_data = data.clone();
    sparse_data.extend([3, 0, 0, 0]);
    [0f32, 0.0, 6.0].iter().for_each(|n| sparse_data.extend(n.to_le_bytes()));
    sparse["bufferViews"].as_array_mut().unwrap().extend([
        serde_json::json!({ "buffer": 0, "byteOffset": 72, "byteLength": 1 }),
        serde_json::json!({ "buffer": 0, "byteOffset": 76, "byteLength": 12 }),
    ]);
    sparse["accessors"][0]["sparse"] = serde_json::json!({
        "count": 1, "indices": { "bufferView": 2, "componentType": 5121 }, "values": { "bufferView": 3 }
    });
    let scene = load(&glb(&sparse, &sparse_data), Format::Gltf).unwrap();
    assert!((scene.objects[0].volume() - expected * 2.0).abs() < 1e-5);
}

#[test]
fn damaged_gltf_is_refused() {
    let (good, data) = gltf();
    let refuse = |path: &str, value: serde_json::Value| {
        let mut json = good.clone();
        *json.pointer_mut(path).unwrap() = value;
        assert!(load(&glb(&json, &data), Format::Gltf).is_err(), "{path}");
    };
    refuse("/nodes/1/mesh", 1.into());
    refuse("/nodes/0/children/1", 0.into());
    refuse("/nodes/0/children/1", 1.into());
    refuse("/nodes/0/children/1", 9.into());
    refuse("/accessors/0/count", 5.into());
    refuse("/accessors/0/count", u64::MAX.into());
    refuse("/accessors/0", serde_json::json!({ "count": 1u64 << 40, "componentType": 5126, "type": "VEC3" }));
    refuse("/accessors/1/componentType", 5126.into());
    refuse("/bufferViews/1/byteOffset", u64::MAX.into());
    refuse("/bufferViews/1/buffer", 1.into());
    refuse("/meshes/0/primitives/0/indices", 2.into());
    refuse("/meshes/0/primitives/0/material", 2.into());
    refuse("/asset/version", "1.0".into());
    let mut json = good.clone();
    json["extensionsRequired"] = serde_json::json!(["EXT_meshopt_compression"]);
    assert!(matches!(load(&glb(&json, &data), Format::Gltf), Err(FormatError::Unsupported(_))));
    let file = glb(&good, &data);
    for end in (0..file.len()).step_by(5) {
        assert!(load(&file[..end], Format::Gltf).is_err());
    }
}

// test_drc.cpp: A Draco mesh without a POSITION attribute fails to load, A Draco face referencing a missing point fails
#[test]
fn damaged_draco_is_refused() {
    let mut data = Vec::new();
    write_drc(&shapes::sphere(5.0, 12), 0, &mut data).unwrap();
    assert!(load(&data, Format::Draco).is_ok());
    for end in 0..data.len() - 1 {
        assert!(load(&data[..end], Format::Draco).is_err(), "{end}");
    }
}

#[test]
fn drawings_become_solids() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='40mm' height='20mm' viewBox='0 0 40 20'>\
        <path d='M0 0H10V20H0Z'/><rect x='20' width='20' height='20' fill='red'/></svg>";
    let scene = load(svg.as_bytes(), Format::Svg).unwrap();
    let object = &scene.objects[0];
    assert_eq!(object.parts.len(), 2);
    assert_eq!(object.parts[1].name, "part_2");
    assert!(size(&scene).abs_diff_eq(DVec3::new(40.0, 20.0, 10.0), 1e-3), "{}", size(&scene));
    assert!((object.volume() - 6000.0).abs() < 1.0);
    assert!(load(b"<svg xmlns='http://www.w3.org/2000/svg'/>", Format::Svg).is_err());
    assert!(scene.problems.is_empty());
    let faint = svg.replace("fill='red'", "opacity='0.5'");
    assert_eq!(load(faint.as_bytes(), Format::Svg).unwrap().problems.len(), 1);
    assert!(load(b"<nothing", Format::Svg).is_err());
}

#[test]
fn unknown_files_are_refused() {
    let folder = Folder::new("unknown");
    for name in ["a.fbx", "a", "stl"] {
        assert!(matches!(
            read(&folder.write(name, ""), Options::default()),
            Err(FormatError::Unsupported(_))
        ));
    }
    assert!(matches!(read(&folder.0.join("none.stl"), Options::default()), Err(FormatError::Io(_))));
    std::fs::create_dir(folder.0.join("folder.stl")).unwrap();
    assert!(read(&folder.0.join("folder.stl"), Options::default()).is_err());
}

#[test]
fn reading_can_be_canceled() {
    let mut data = Vec::new();
    write_stl(&cube(), &mut data).unwrap();
    let options = Options {
        monitor: rslicer_mesh::Monitor { canceled: Some(&|| true), progress: None },
        ..Options::default()
    };
    assert!(matches!(read_scene(&data, Format::Stl, "a", None, options), Err(FormatError::Canceled)));
}

/// Files of the reference: `cargo nextest run -p rslicer-formats --run-ignored all reference`.
#[test]
#[ignore = "needs .reference"]
fn models_of_the_reference_can_be_read() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/orca-v2.5.4");
    let mut open_folders = vec![root.join("tests/data"), root.join("resources")];
    let mut count = std::collections::BTreeMap::new();
    let mut failed = Vec::new();
    while let Some(folder) = open_folders.pop() {
        for entry in folder.read_dir().unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open_folders.push(path);
                continue;
            }
            let format = Format::of(&path);
            // Icons are not meant to be printed.
            let is_icon = format == Some(Format::Svg) && !path.starts_with(root.join("tests"));
            let Some(format) = format.filter(|f| !is_icon && !matches!(f, Format::ThreeMf | Format::Step))
            else {
                continue;
            };
            *count.entry(format.to_string()).or_insert(0) += 1;
            match read(&path, Options::default()) {
                Ok(Contents::Scene(scene)) if scene.objects[0].triangles() > 0 => {}
                other => failed.push(format!("{}: {:?}", path.display(), other.err())),
            }
        }
    }
    println!("{count:?}");
    assert!(failed.is_empty(), "{failed:#?}");
    let data = root.join("tests/data");
    for name in ["ASCII/20mmbox-LF", "ASCII/20mmbox-CRLF", "ASCII/20mmbox-CR", "ASCII/20mmbox-nonstandard"] {
        assert!(
            size(&open(&data.join(format!("test_stl/{name}.stl")))).abs_diff_eq(DVec3::splat(20.0), 1e-4)
        );
    }
    // test_texture_import.cpp
    let textures = data.join("texture_import");
    for name in
        ["two_color_jpeg.glb", "two_color_png.glb", "two_color_sphere/test_two_color_sphere_textured.obj"]
    {
        let scene = open(&textures.join(name));
        let looks = &scene.surfaces[0].looks;
        assert!(looks.materials.iter().all(|m| m.image.is_some()), "{name}");
        assert_eq!(looks.uvs.len(), mesh(&scene).triangles().len());
    }
    let filaments = [Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)];
    for name in [
        "two_color_jpeg.glb",
        "two_color_png.glb",
        "two_color_sphere/test_two_color_sphere_textured.obj",
        "two_color_sphere/test_two_color_sphere.obj",
    ] {
        let mut scene = open(&textures.join(name));
        let palette = scene.palette(16, 0.2, Default::default()).unwrap();
        let slots = palette.nearest(&filaments);
        println!("{name}: {:?} {slots:?}", palette.colors);
        assert!(slots.contains(&0) && slots.contains(&1));
        palette.apply(&mut scene, &slots);
        assert_eq!(scene.objects[0].parts[0].paint.color.states().collect::<Vec<_>>(), [1, 2]);
    }
    let scene = open(&textures.join("two_color_sphere/test_two_color_sphere.obj"));
    let colors: Vec<_> = scene.surfaces[0].looks.materials.iter().map(|m| m.color).collect();
    assert_eq!(colors, [Color::rgb(191, 64, 64), Color::rgb(18, 54, 179)]);
}

/// The area of each state of the paint of the first part, in mm².
fn painted(scene: &Scene) -> Vec<f64> {
    let part = &scene.objects[0].parts[0];
    let facets = part.paint.color.facets(part.mesh.mesh());
    let mut areas = vec![0.0; 40];
    for facet in 0..facets.len() as u32 {
        let [a, b, c] = facets.corners(facet);
        areas[facets.state(facet) as usize] += ((b - a).cross(c - a).length() / 2.0) as f64;
    }
    areas
}

#[test]
fn images_become_paint_with_sharp_edges() {
    // A square of 40 mm that is red up to a quarter and blue after that.
    let folder = Folder::new("palette");
    folder.write("a.png", png(&[[250, 10, 10], [10, 10, 250], [10, 10, 250], [12, 10, 250]]));
    folder.write("a.mtl", "newmtl a\nmap_Kd a.png\n");
    let square = "mtllib a.mtl\nv 0 0 0\nv 40 0 0\nv 40 40 0\nv 0 40 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl a\nf 1/1 2/2 3/3 4/4\n";
    let mut scene = open(&folder.write("a.obj", square));
    let palette = scene.palette(16, 0.2, Default::default()).unwrap();
    assert_eq!(palette.colors.len(), 2, "{:?}", palette.colors);
    let filaments = ["#FFFFFF", "#0000FF", "#00FF00", "#FF0000"].map(|c| Color::parse(c).unwrap());
    let slots = palette.nearest(&filaments);
    let mut sorted = slots.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [1, 3]);
    palette.apply(&mut scene, &slots);
    let areas = painted(&scene);
    assert!((areas[4] - 400.0).abs() < 10.0 && (areas[2] - 1200.0).abs() < 10.0, "{areas:?}");
    assert!(scene.palette(1, 0.2, Default::default()).unwrap().colors.len() == 1);
}

#[test]
fn colors_of_materials_and_vertices_become_filaments() {
    let folder = Folder::new("filaments");
    let library = (0..5).map(|i| format!("newmtl m{i}\nKd {} 0.{i} 0\n", i as f32 / 4.0)).collect::<String>();
    folder.write("a.mtl", library);
    let faces = "usemtl m0\nf 1 3 2\nusemtl m1\nf 1 2 4\nusemtl m2\nf 1 4 3\nusemtl m4\nf 2 3 4\n";
    let mut scene = open(&folder.write("a.obj", format!("mtllib a.mtl\n{TETRAHEDRON}{faces}")));
    let palette = scene.palette(32, 0.2, Default::default()).unwrap();
    assert_eq!(palette.colors.len(), 4);
    assert!(palette.colors.contains(&Color::rgb(64, 26, 0)), "{:?}", palette.colors);
    palette.apply(&mut scene, &[2, 20, 4, 31]);
    assert_eq!(scene.objects[0].parts[0].paint.color.states().collect::<Vec<_>>(), [3, 5, 21, 32]);

    // One color needs no paint.
    let mut scene = open(&folder.write(
        "b.obj",
        format!("mtllib a.mtl\n{TETRAHEDRON}usemtl m2\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n"),
    ));
    let palette = scene.palette(32, 0.2, Default::default()).unwrap();
    palette.apply(&mut scene, &[6]);
    let part = &scene.objects[0].parts[0];
    assert!(part.paint.is_empty());
    assert_eq!(part.filament(), Some(6));

    // From red to blue, with the border in the middle.
    let text = "v 0 0 0 1 0 0\nv 40 0 0 0 0 1\nv 40 40 0 0 0 1\nv 0 40 0 1 0 0\nf 1 2 3 4\n";
    let mut scene = load(text.as_bytes(), Format::Obj).unwrap();
    let palette = scene.palette(2, 0.2, Default::default()).unwrap();
    palette.apply(&mut scene, &[0, 1]);
    let areas = painted(&scene);
    assert!(areas[1] > 500.0 && areas[2] > 500.0 && (areas[1] + areas[2] - 1600.0).abs() < 0.1, "{areas:?}");
}

#[test]
fn deep_and_repeated_things_do_no_harm() {
    let svg =
        |body: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' width='9mm' height='9mm'>{body}</svg>");
    let deep = |count: usize| {
        svg(&format!(
            "{}<path d='M0 0H9V9Z'/>{}",
            "<g transform='scale(1)'>".repeat(count),
            "</g>".repeat(count)
        ))
    };
    assert!(load(deep(100).as_bytes(), Format::Svg).is_ok());
    for count in [2000, 10_000, 100_000] {
        assert!(load(deep(count).as_bytes(), Format::Svg).is_err());
    }
    // Each group shows the one before ten times.
    let mut groups = "<g id='g0'><path d='M0 0H9V9Z'/></g>".to_owned();
    for level in 1..12 {
        groups += &format!("<g id='g{level}'>{}</g>", format!("<use href='#g{}'/>", level - 1).repeat(10));
    }
    assert!(load(svg(&groups).as_bytes(), Format::Svg).is_err());
    let dashes = svg("<path d='M0 0H9000' stroke='red' stroke-dasharray='0.00001'/>");
    let _ = load(dashes.as_bytes(), Format::Svg);

    for (json, part) in [("{\"a\":", "}"), ("[", "]")] {
        let json = format!("{}1{}", json.repeat(100_000), part.repeat(100_000));
        assert!(load(json.as_bytes(), Format::Gltf).is_err());
    }
    let nested = format!("<amf>{}{}</amf>", "<x>".repeat(100_000), "</x>".repeat(100_000));
    assert!(load(nested.as_bytes(), Format::Amf).is_err());
}

/// Changes files at random. `FUZZ=100000 cargo nextest run -p rslicer-formats mangled` tries more.
#[test]
fn mangled_files_do_no_harm() {
    let rounds = from_env("FUZZ", 300) as usize;
    let ball = shapes::sphere(5.0, 8);
    let [mut binary, mut text, mut obj, mut exact, mut rounded] = [const { Vec::new() }; 5];
    write_stl(&ball, &mut binary).unwrap();
    write_stl_text(&ball, "a", &mut text).unwrap();
    write_obj([("a", &ball)], &mut obj).unwrap();
    obj.extend(b"vt 1 1\nusemtl a\nf -1/1 -2/1 3/-1 4 5 6 7\n");
    write_drc(&ball, 0, &mut exact).unwrap();
    write_drc(&ball, 10, &mut rounded).unwrap();
    let (json, data) = gltf();
    let ply = "element vertex 4\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\n\
        property uchar green\nproperty uchar blue\nelement face 2\nproperty list uchar int vertex_indices\nend_header\n";
    let ply_text = format!(
        "ply\nformat ascii 1.0\n{ply}0 0 0 1 2 3\n1 0 0 1 2 3\n0 1 0 1 2 3\n0 0 1 1 2 3\n3 0 1 2\n4 0 1 2 3\n"
    );
    let mut ply_binary = format!("ply\nformat binary_little_endian 1.0\n{ply}").into_bytes();
    ply_binary.extend([1; 4 * 15]);
    ply_binary.extend([3, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]);
    let entity = amf(
        "<!DOCTYPE amf [<!ENTITY a \"b\"><!ENTITY c \"&a;&a;\">]>",
        "<metadata type=\"name\">&c;</metadata>",
    );
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='40mm' viewBox='0 0 40 20'><path stroke='red' \
        d='M0 0H10C1 2 3 4 5 6A5 5 0 0 0 9 9Z'/><g transform='scale(2)'><circle r='3'/></g></svg>";
    let binary_gltf = glb(&json, &data);
    let mut json = json;
    let bytes: String = data.iter().map(|byte| format!("%{byte:02x}")).collect();
    json["buffers"][0]["uri"] = format!("data:,{bytes}").into();
    let text_gltf = json.to_string();
    let seeds: [(&[u8], Format); 11] = [
        (&binary, Format::Stl),
        (&text, Format::Stl),
        (&obj, Format::Obj),
        (&exact, Format::Draco),
        (&rounded, Format::Draco),
        (&binary_gltf, Format::Gltf),
        (text_gltf.as_bytes(), Format::Gltf),
        (ply_text.as_bytes(), Format::Ply),
        (&ply_binary, Format::Ply),
        (entity.as_bytes(), Format::Amf),
        (svg.as_bytes(), Format::Svg),
    ];
    let mut random = random();
    for (seed, format) in seeds {
        let (mut good, begin) = (0, std::time::Instant::now());
        for _ in 0..rounds {
            let mut data = seed.to_vec();
            mangle(&mut data, &mut random);
            let start = std::time::Instant::now();
            good += load(&data, format).is_ok() as usize;
            assert!(start.elapsed().as_secs() < 5, "{format}: {data:?}");
        }
        println!(
            "{format}: {good} of {rounds} could still be read, at {:.0?} each",
            begin.elapsed() / rounds as u32
        );
    }
}

#[test]
fn step_files_become_parts_of_one_object() {
    let data = include_bytes!("../../../step/tests/data/utf8_part_names.step");
    let options = Options::default();
    let scene = read_scene(data, Format::Step, "case.step", None, options).unwrap();
    let names: Vec<_> = scene.objects[0].parts.iter().map(|part| part.name.as_str()).collect();
    assert_eq!((scene.objects.len(), names), (1, vec!["pièce", "Gehäuse", "bracket"]));
    let error = read_scene(&data[..200], Format::Step, "case.step", None, options).unwrap_err();
    assert!(matches!(error, FormatError::Empty), "{error}");
}

#[test]
fn lost_faces_of_step_files_are_told() {
    let text = include_str!("../../../step/tests/data/utf8_part_names.step");
    let load = |text: &str, step| {
        read_scene(text.as_bytes(), Format::Step, "case.step", None, Options { step, ..Options::default() })
    };
    assert!(load(text, StepOptions::default()).unwrap().problems.is_empty());
    let split = load(text, StepOptions { split: true, ..StepOptions::default() }).unwrap();
    assert!(split.objects[0].parts[0].name.ends_with("-SOLID-1"), "{}", split.objects[0].parts[0].name);
    assert!(load(text, StepOptions { deflection: 0.0, ..StepOptions::default() }).is_err());

    // Without the surface of its first face.
    let damaged = text.replacen("= PLANE(", "= PLAIN(", 1);
    assert_ne!(damaged, text);
    let scene = load(&damaged, StepOptions::default()).unwrap();
    let missing = scene.problems.iter().find(|p| p.kind == ProblemKind::Missing).unwrap();
    assert!(!missing.part.is_empty() && missing.text.starts_with("1 shape is of a kind"), "{missing}");
    assert_eq!(missing.details.len(), 1);
}

#[test]
fn gaps_are_found_in_every_format() {
    let mut cube = cube();
    let mut data = Vec::new();
    write_stl(&cube, &mut data).unwrap();
    assert!(load(&data, Format::Stl).unwrap().problems.is_empty());
    let (vertices, mut triangles) = cube.into_parts();
    triangles.pop();
    cube = Mesh::new(vertices, triangles).unwrap();
    data.clear();
    write_stl(&cube, &mut data).unwrap();
    let mut scene = load(&data, Format::Stl).unwrap();
    assert_eq!(scene.problems.iter().map(|p| p.kind).collect::<Vec<_>>(), [ProblemKind::Open]);
    let closed = rslicer_model::edit::repair(&scene.objects[0], rslicer_mesh::Monitor::NONE).unwrap();
    scene.objects[0] = closed.unwrap().0;
    scene.find_gaps();
    assert!(scene.problems.is_empty());
}

#[test]
fn names_are_cut() {
    let long = "x".repeat(100_000);
    let (mut json, data) = gltf();
    for list in ["nodes", "meshes"] {
        json[list].as_array_mut().unwrap().iter_mut().for_each(|item| item["name"] = long.as_str().into());
    }
    let name = format!("<metadata type=\"name\">{long}</metadata>");
    let amf = amf("", &name).replace("<volume>", &format!("<volume>{name}"));
    let scenes = [
        load(&glb(&json, &data), Format::Gltf).unwrap(),
        load(amf.as_bytes(), Format::Amf).unwrap(),
        read_scene(
            b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n",
            Format::Obj,
            &long,
            None,
            Options::default(),
        )
        .unwrap(),
    ];
    for scene in scenes {
        for object in &scene.objects {
            assert!(object.name.len() <= MAX_NAME);
            assert!(
                object.parts.iter().all(|part| part.name.len() == MAX_NAME),
                "{}",
                object.parts[0].name.len()
            );
        }
    }
    json["materials"][0]["name"] = long.as_str().into();
    let folder = Folder::new("names");
    folder.write("a.mtl", format!("newmtl {long}\nKd 1 0 0\n"));
    let text = format!(
        "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nusemtl {long}\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n"
    );
    for scene in [load(&glb(&json, &data), Format::Gltf).unwrap(), open(&folder.write("a.obj", text))] {
        assert_eq!(scene.surfaces[0].looks.materials[0].name.len(), MAX_NAME);
    }
}
