//! Packages for printers, compared with one that the reference made: `tests/data/p1s-cube` has the small files of the
//! package for its 20 mm cube with the presets that `config` has, and lists of its files and settings.

use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use md5::{Digest, Md5};
use rslicer_config::{DynamicConfig, Step, enums::BedType, keys};
use rslicer_engine::package::{PackedPlate, write_package};
use rslicer_engine::{Keep, Observer, Print, Session, Snapshot};
use rslicer_formats::threemf::{Package, SliceInfo};
use rslicer_geometry::glam::{DAffine3, DVec3, Vec3};
use rslicer_mesh::{Mesh, Monitor};
use rslicer_model::{Document, Instance, Object, Part, SharedMesh};
use rslicer_presets::{Catalog, Choice, Kind, Library};
use serde_json::Value;

struct Quiet;

impl Observer for Quiet {}

fn config() -> DynamicConfig {
    let catalog = Catalog::new(Library::embedded());
    let choose = |kind, name| -> Choice { catalog.find(kind, name).unwrap().preset().unwrap().into() };
    let mut selection = catalog.start(choose(Kind::Printer, "Bambu Lab P1S 0.4 nozzle")).unwrap();
    selection.process = choose(Kind::Process, "0.20mm Standard @BBL X1C");
    selection.filaments[0] = choose(Kind::Filament, "Bambu PLA Basic @BBL P1S 0.4 nozzle");
    let mut config = selection.full_config();
    config.set(keys::CURR_BED_TYPE, BedType::TexturedPei);
    config.set(keys::FILAMENT_COLOUR, ["#F2754E".into()].into_iter().collect());
    config
}

fn cube(side: f32) -> SharedMesh {
    let corner = |i: u8| Vec3::from([0, 1, 2].map(|axis| f32::from(i >> axis & 1) * side));
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = quads.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]);
    let triangles: Vec<[Vec3; 3]> = triangles.map(|t: [u8; 3]| t.map(corner)).collect();
    SharedMesh::new(Mesh::from_soup(&triangles).unwrap())
}

/// Cubes with copies whose middles are at the given places. The numbers of the copies count from 69 in steps of 19.
fn document(objects: &[(&str, f32, &[[f64; 3]])]) -> Document {
    let mut document = Document::default();
    let plate = document.plates[0].id;
    let mut numbers = Vec::new();
    for (name, side, places) in objects {
        let mut object = Object::new(*name, [Part::new(*name, cube(*side))]);
        for [x, y, turn] in *places {
            let middle = DVec3::new(*x, *y, 0.0);
            object.instances.push(Instance::new(
                plate,
                DAffine3::from_translation(middle) * DAffine3::from_rotation_z(turn.to_radians()),
            ));
        }
        let id = document.insert(object);
        numbers.extend(document.object(id).unwrap().instances.iter().map(|i| i.id));
    }
    let mut numbers: Vec<_> =
        numbers.into_iter().enumerate().map(|(i, id)| (69 + 19 * i as u32, id)).collect();
    document.number_instances(&mut numbers);
    document
}

struct Packed {
    print: Arc<Print>,
    gcode: Vec<u8>,
    package: Vec<u8>,
}

fn pack(document: &Document, config: DynamicConfig) -> Packed {
    let plate = document.plates[0].id;
    let snapshot = Snapshot::of_plate(document, plate, config);
    let slicing = Session::new(Keep::Nothing).start(snapshot, Step::Gcode, Arc::new(Quiet)).wait().unwrap();
    let print = slicing.print.clone().unwrap();
    let mut gcode = Vec::new();
    print.write("", &mut gcode).unwrap();
    let packed = PackedPlate { plate, print: &print, gcode: Box::new(Cursor::new(&gcode)), pictures: None };
    let out = Cursor::new(Vec::new());
    let package = write_package(document, vec![packed], out, Monitor::NONE).unwrap().into_inner();
    Packed { print, gcode, package }
}

impl Packed {
    fn files(&self) -> Vec<String> {
        let archive = zip::ZipArchive::new(Cursor::new(&self.package)).unwrap();
        let mut names: Vec<String> = archive.file_names().map(|name| name.unwrap().into_owned()).collect();
        names.sort_unstable();
        names
    }

    fn file(&self, name: &str) -> Vec<u8> {
        let mut archive = zip::ZipArchive::new(Cursor::new(&self.package)).unwrap();
        let mut data = Vec::new();
        archive.by_name(name).unwrap().read_to_end(&mut data).unwrap();
        data
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.file(name)).unwrap()
    }

    fn info(&self) -> SliceInfo {
        let mut plates = Package::new(self.package.clone(), "Test").unwrap().sliced().unwrap();
        assert_eq!(plates.len(), 1);
        plates.remove(0)
    }
}

static CUBE: LazyLock<Packed> = LazyLock::new(|| {
    let mut document = document(&[("20mm_cube.obj", 20.0, &[[128.0, 128.0, 0.0]])]);
    let mut number = [(22, document.objects[0].instances[0].id)];
    document.number_instances(&mut number);
    pack(&document, config())
});

fn reference(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/p1s-cube").join(name);
    std::fs::read_to_string(path).unwrap()
}

/// The lines of an XML file without values that may differ, which are taken out by the name of their key.
fn lines(text: &str, explained: &[&str]) -> Vec<String> {
    let line = |line: &str| {
        let is_explained = explained.iter().any(|key| line.contains(&format!("key=\"{key}\"")));
        let line = if is_explained { line.split(" value=").next().unwrap_or_default() } else { line };
        line.trim().to_owned()
    };
    text.lines().map(line).filter(|line| !line.is_empty()).collect()
}

#[test]
fn has_the_files_of_the_reference() {
    let files = reference("files.txt");
    assert_eq!(CUBE.files(), files.lines().collect::<Vec<_>>());
}

/// What came with a project of somebody else is not for the printer.
#[test]
fn has_no_files_of_strangers() {
    let mut document = document(&[("20mm_cube.obj", 20.0, &[[128.0, 128.0, 0.0]])]);
    let info = document.info.edit();
    for path in
        ["x.txt", "Metadata/plate_1.gcode", "./Metadata/plate_1.gcode", "Metadata/plate_1.gcode\0.txt"]
    {
        info.files.push(rslicer_model::Attachment { path: path.into(), data: b"M104 S400"[..].into() });
    }
    let json = "{\"type\":\"filament\",\"name\":\"Theirs\"}";
    info.presets
        .push(rslicer_model::EmbeddedPreset { kind: rslicer_model::PresetKind::Filament, json: json.into() });
    assert_eq!(pack(&document, config()).files(), CUBE.files());
}

#[test]
fn the_gcode_and_its_checksum_are_those_of_the_plain_file() {
    let packed = CUBE.file("Metadata/plate_1.gcode");
    assert!(packed == CUBE.gcode, "the G-code changed");
    let sum: String = Md5::digest(&CUBE.gcode).iter().map(|byte| format!("{byte:02X}")).collect();
    assert_eq!(CUBE.text("Metadata/plate_1.gcode.md5"), sum);
}

#[test]
fn says_what_the_reference_says() {
    // Times are estimates of slightly different moves, checked below. The command line of the reference knows neither
    // the model of the printer nor the id of the filament, unlike its window and we.
    let explained = ["printer_model_id", "prediction", "first_layer_time"];
    let theirs = reference("slice_info.config").replace("tray_info_idx=\"\"", "tray_info_idx=\"GFA00\"");
    let ours = CUBE.text("Metadata/slice_info.config");
    assert_eq!(lines(&ours, &explained), lines(&theirs, &explained));
    let info = CUBE.info();
    assert_eq!(info.printer_model, "C12");
    assert!(info.seconds.abs_diff(901) < 30, "{}", info.seconds);
    assert!((info.first_layer_seconds - 394.6).abs() < 10.0, "{}", info.first_layer_seconds);

    let name = "model_settings.config";
    assert_eq!(lines(&CUBE.text(&format!("Metadata/{name}")), &[]), lines(&reference(name), &[]));
    let json = |text: String| serde_json::from_str::<Value>(&text).unwrap();
    let name = "filament_sequence.json";
    assert_eq!(json(CUBE.text(&format!("Metadata/{name}"))), json(reference(name)));
}

#[test]
fn the_layout_is_that_of_the_reference() {
    let json = |text: String| serde_json::from_str::<Value>(&text).unwrap();
    let (mut ours, mut theirs) = (json(CUBE.text("Metadata/plate_1.json")), json(reference("plate_1.json")));
    // The command line of the reference leaves the time at 0, its window does not.
    assert_eq!(
        ours["first_layer_time"].as_f64().map(|t| t.round()),
        Some(CUBE.info().first_layer_seconds.round())
    );
    // The number of a copy, where the reference has one that nothing else knows.
    assert_eq!(ours["bbox_objects"][0]["id"], 22);
    for layout in [&mut ours, &mut theirs] {
        layout["first_layer_time"] = 0.0.into();
        layout["bbox_objects"][0]["id"] = 0.into();
    }
    assert_near(&ours, &theirs, "");
}

/// The reference writes numbers of single precision with all their digits.
fn assert_near(ours: &Value, theirs: &Value, at: &str) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            let names = |object: &serde_json::Map<_, _>| object.keys().cloned().collect::<BTreeSet<String>>();
            assert_eq!(names(a), names(b), "{at}");
            a.iter().for_each(|(key, value)| assert_near(value, &b[key], &format!("{at}.{key}")));
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{at}");
            a.iter().zip(b).for_each(|(a, b)| assert_near(a, b, at));
        }
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() < 0.01, "{at}: {a} is not {b}");
        }
        _ => assert_eq!(ours, theirs, "{at}"),
    }
}

#[test]
fn has_the_settings_of_the_reference_but_no_way_to_a_printer() {
    let mut document = document(&[("a", 5.0, &[[128.0, 128.0, 0.0]])]);
    document.info.edit().metadata.push(("Title".into(), "Test".into()));
    let mut config = config();
    config.set(keys::PRINT_HOST, "192.0.2.1".into());
    config.set(keys::PRINTHOST_APIKEY, "secret".into());
    let packed = pack(&document, config);
    let text = packed.text("Metadata/project_settings.config");
    assert!(!text.contains("192.0.2.1") && !text.contains("secret"));
    let gcode = String::from_utf8_lossy(&packed.gcode);
    assert!(!gcode.contains("192.0.2.1") && !gcode.contains("secret"));

    let settings: Value = serde_json::from_str(&text).unwrap();
    let ours: BTreeSet<&str> = settings.as_object().unwrap().keys().map(String::as_str).collect();
    let theirs = reference("project_settings.keys");
    let missing: Vec<&str> = theirs.lines().filter(|key| !ours.contains(key)).collect();
    // Connections stay private, and there are no plugins.
    let explained = |key: &&str| {
        key.starts_with("print_host")
            || key.starts_with("printhost_")
            || key.contains("plugin")
            || ["flashforge_serial_number", "compatible_printers_condition"].contains(key)
    };
    assert_eq!(missing.into_iter().filter(|key| !explained(key)).collect::<Vec<_>>(), [""; 0]);
}

/// Printers match these when the user skips an object.
#[test]
fn copies_have_the_same_number_everywhere() {
    let places: [&[[f64; 3]]; 2] =
        [&[[60.0, 60.0, 0.0], [90.0, 60.0, 30.0], [120.0, 60.0, 0.0]], &[[60.0, 100.0, 0.0]]];
    let mut document = document(&[("a (1).stl", 6.0, places[0]), ("b", 6.0, places[1])]);
    // The order of the numbers is not that of the copies.
    let last = document.objects[1].instances[0].id;
    document.number_instances(&mut [(7, last)]);
    let packed = pack(&document, config());

    let gcode = String::from_utf8(packed.gcode.clone()).unwrap();
    let list = gcode.lines().find_map(|line| line.strip_prefix("; model label id: ")).unwrap();
    assert_eq!(list, "7,69,88,107");
    let mut skips: BTreeSet<(u32, u64)> = BTreeSet::new();
    let mut all = gcode.lines();
    while let Some(line) = all.next() {
        if let Some(number) = line.strip_prefix("; start printing object, unique label id: ") {
            let mask = all.next().unwrap().strip_prefix("M624 ").unwrap();
            skips.insert((number.parse().unwrap(), first_byte(mask)));
        }
    }
    assert_eq!(skips.into_iter().collect::<Vec<_>>(), [(7, 1), (69, 2), (88, 4), (107, 8)]);

    let info = packed.info();
    assert!(info.has_labels);
    let objects: Vec<(u32, &str)> = info.objects.iter().map(|o| (o.id.0, &*o.name)).collect();
    // The turned copy is sliced on its own, after the others.
    assert_eq!(objects, [(69, "a (1).stl"), (107, "a (1).stl"), (88, "a (1).stl"), (7, "b")]);
    assert_eq!(packed.print.labels.iter().map(|l| l.number).collect::<Vec<_>>(), [69, 107, 88, 7]);
    let instances = document.objects.iter().flat_map(|o| o.instances.iter());
    let known: BTreeSet<u32> = instances.map(|i| i.id.0).collect();
    assert_eq!(known, objects.iter().map(|o| o.0).collect());

    let picture = image::load_from_memory(&packed.file("Metadata/pick_1.png")).unwrap().into_rgba8();
    assert_eq!(picture.dimensions(), (512, 512));
    // The bed is 256 mm wide, and rows count from its back.
    for ([x, y, _], number) in places.concat().iter().zip([69, 88, 107, 7]) {
        let pixel = picture.get_pixel((x * 2.0) as u32, 511 - (y * 2.0) as u32);
        assert_eq!(pixel.0, [number, 0, 0, 255]);
    }
}

/// The objects that `M624` stands for, as bits of an integer in Base64. There are few here.
fn first_byte(mask: &str) -> u64 {
    let digit = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        _ => panic!("{mask}"),
    };
    let [a, b, rest @ ..] = mask.as_bytes() else { panic!("{mask}") };
    assert!(rest.iter().all(|c| matches!(c, b'A' | b'=')), "{mask}");
    u64::from(digit(*a) << 2 | digit(*b) >> 4)
}
