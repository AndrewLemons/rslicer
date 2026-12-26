#![allow(dead_code)]

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use rslicer_config::{
    CustomGcode, CustomGcodeItem, CustomGcodeKind, DynamicConfig, Loader, Lookup, ToolMode, keys,
};
use rslicer_formats::threemf::{Export, Package, Project};
use rslicer_geometry::glam::{DAffine3, DMat3, DVec2, DVec3, EulerRot};
use rslicer_mesh::{ConnectorKind, Mesh, Paint, shapes};
use rslicer_model::*;
use rslicer_presets::{LibraryId, Reference};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

pub fn settings(entries: &[(&str, &str)]) -> DynamicConfig {
    let mut loader = Loader::new();
    entries.iter().for_each(|(key, value)| loader.add(key, value));
    let (settings, report) = loader.finish();
    assert!(report.is_clean(), "{report:?}");
    settings
}

pub fn cube(size: f64) -> Mesh {
    shapes::cuboid(size, size, size)
}

/// Gives a project settings for as many filaments as they have colours. The presets are nowhere.
pub fn set_up(document: &mut Document, project: DynamicConfig) {
    let filaments = project.get(keys::PROJECT_FILAMENT_COLORS).map_or(1, |colors| colors.len());
    let key = |text: &str| text.parse::<Reference>().unwrap().within(&LibraryId::new("rslicer").unwrap());
    let mut setup = Setup::new(key("printer"), key("process"), vec![key("filament"); filaments]);
    setup.project = project;
    document.set_setup(setup);
}

/// A project with a cube on one plate, painted with filament 2 on triangle 1 and filament 3 on triangle 5.
pub fn painted_cube() -> Document {
    let mut document = Document::default();
    let mut part = Part::new("Cube", cube(10.0));
    part.paint.color = paint(&[(1, 2), (5, 3)]).into();
    set_up(&mut document, settings(&[("filament_colour", "#FF0000;#00FF00;#0000FF")]));
    add(&mut document, "Cube", [part], &[[50.0, 50.0]]);
    document
}

pub fn add<const N: usize>(
    document: &mut Document,
    name: &str,
    parts: [Part; N],
    at: &[[f64; 2]],
) -> ObjectId {
    let plate = document.plates[0].id;
    let mut object = Object::new(name, parts);
    for [x, y] in at {
        object.instances.push(Instance::new(plate, DAffine3::from_translation(DVec3::new(*x, *y, 5.0))));
    }
    document.append(object)
}

pub fn paint(states: &[(u32, u8)]) -> Paint {
    let mut paint = Paint::default();
    states.iter().for_each(|(triangle, state)| paint.set(*triangle, *state));
    paint
}

pub fn write(document: &Document) -> Vec<u8> {
    let project = document.project();
    let settings = (!project.is_empty()).then_some(project);
    Export::new(document, settings).write(Cursor::new(Vec::new())).unwrap().into_inner()
}

#[track_caller]
pub fn read(data: Vec<u8>) -> Project {
    Package::new(data, "Test").unwrap().project(Default::default()).unwrap()
}

/// Files of an archive with their contents.
pub fn unzip(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(data)).unwrap();
    let files = 0..archive.len();
    files
        .map(|index| {
            let mut file = archive.by_index(index).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().to_string(), data)
        })
        .collect()
}

pub fn zip<N: AsRef<str>, D: AsRef<[u8]>>(files: &[(N, D)]) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        out.start_file(name.as_ref(), SimpleFileOptions::default()).unwrap();
        out.write_all(data.as_ref()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// The text of a file in an archive.
#[track_caller]
pub fn entry(data: &[u8], name: &str) -> String {
    let files = unzip(data);
    let (_, data) =
        files.into_iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("there is no {name}"));
    String::from_utf8(data).unwrap()
}

/// Changes a file in an archive, which must have an effect.
#[track_caller]
pub fn edit(data: &[u8], name: &str, change: impl Fn(&str) -> String) -> Vec<u8> {
    let mut files = unzip(data);
    let (_, data) = files.iter_mut().find(|(n, _)| n == name).unwrap_or_else(|| panic!("there is no {name}"));
    let old = String::from_utf8(std::mem::take(data)).unwrap();
    let new = change(&old);
    assert_ne!(old, new);
    *data = new.into_bytes();
    zip(&files)
}

/// The same document without its setup and with ids in the order of things, so that projects from different sources can be compared.
pub fn numbered(document: &Document) -> Document {
    let mut new = Document::default();
    new.clear_setup(document.filament_count());
    new.plates = document.plates.iter().map(|p| Plate { id: PlateId::default(), ..(**p).clone() }).collect();
    new.info = document.info.clone();
    new.repair();
    for object in &document.objects {
        let mut object = (**object).clone();
        for index in 0..object.instances.len() {
            let instance = object.instances.at_mut(index);
            let plate = instance.plate.and_then(|id| document.plates.index_of(id));
            instance.plate = plate.map(|index| new.plates[index].id);
        }
        new.append(object);
    }
    new
}

/// Fails with the first lines that differ.
#[track_caller]
pub fn assert_same(a: &Document, b: &Document) {
    let (a, b) = (numbered(a), numbered(b));
    if a == b {
        return;
    }
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    let lines = a.lines().zip(b.lines()).filter(|(a, b)| a != b).take(10);
    let lines: Vec<_> = lines.map(|(a, b)| format!("- {}\n+ {}", a.trim(), b.trim())).collect();
    panic!("the documents differ:\n{}", lines.join("\n"));
}

pub fn png(color: u8) -> Arc<[u8]> {
    let mut out = Cursor::new(Vec::new());
    let picture = image::RgbaImage::from_pixel(64, 64, image::Rgba([color, 100, 50, 255]));
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner().into()
}

/// A project with something of everything.
pub fn rich() -> Document {
    let project = settings(&[
        // The reference moves everything to the middle if these are missing.
        ("printable_area", "0x0,256x0,256x256,0x256"),
        ("printable_height", "250"),
        ("bed_exclude_area", "0x0"),
        ("printer_settings_id", "Some printer 0.4"),
        ("print_settings_id", "0.20 mm & more"),
        ("filament_settings_id", "PLA red;PETG \"white\""),
        ("filament_colour", "#FF0000;#FFFFFFFF"),
        ("filament_type", "PLA;PETG"),
        ("nozzle_diameter", "0.4"),
        ("layer_height", "0.2"),
        ("wall_loops", "3"),
        ("sparse_infill_density", "15%"),
        ("wipe_tower_x", "15,20,30"),
        ("wipe_tower_y", "220,210,200"),
        ("machine_pause_gcode", "M400 U1"),
        ("flush_volumes_matrix", "0,280,140,0"),
        ("machine_start_gcode", "G28\nM117 \"Hello\" ; <home>"),
    ]);
    let mut document = Document::default();
    set_up(&mut document, project);
    document.add_plate();
    document.add_plate();
    let plates: Vec<PlateId> = document.plates.iter().map(|plate| plate.id).collect();
    for (index, [x, y]) in [[15.0, 220.0], [20.0, 210.0], [30.0, 200.0]].into_iter().enumerate() {
        document.plates.at_mut(index).tower = Some(DVec2::new(x, y));
    }
    let item = |print_z, kind, color: &str, extra: &str| CustomGcodeItem {
        print_z,
        kind,
        extruder: 2,
        color: color.into(),
        extra: extra.into(),
    };
    let plate = document.plates.at_mut(1);
    plate.name = "Second <plate>".into();
    plate.locked = true;
    plate.settings = settings(&[
        ("curr_bed_type", "Textured PEI Plate"),
        ("print_sequence", "by object"),
        ("spiral_mode", "1"),
        ("skirt_start_angle", "12.5"),
        ("first_layer_print_sequence", "2,1"),
        ("filament_map_mode", "Manual"),
        ("filament_map", "1,1"),
    ]);
    plate.custom_gcode = CustomGcode {
        mode: Some(ToolMode::MultiExtruder),
        items: vec![
            item(1.2, CustomGcodeKind::ToolChange, "#FFFFFF", ""),
            item(2.0, CustomGcodeKind::Pause, "", "Insert the \"nut\" & go on"),
            item(3.4, CustomGcodeKind::Custom, "", "M104 S200\nG4 P1"),
        ],
    };
    plate.thumbnails = Some(
        Thumbnails { plate: Some(png(1)), no_light: Some(png(2)), top: Some(png(3)), pick: Some(png(4)) }
            .into(),
    );

    // Parts of all kinds, with a mesh that several of them share.
    let shared = SharedMesh::from(shapes::cylinder(3.0, 8.0, 24));
    let turned = |x: f64, y: f64| {
        let turn = DMat3::from_euler(EulerRot::ZYX, 0.3, 0.2, 0.1)
            * DMat3::from_diagonal(DVec3::new(1.0, 1.5, -0.5));
        DAffine3::from_mat3_translation(turn, DVec3::new(x, y, 5.0))
    };
    let mut body = Part::new("Body \"1\"", cube(20.0));
    body.settings = settings(&[("extruder", "2"), ("wall_loops", "5")]);
    body.paint.supports = paint(&[(0, 1), (3, 2)]).into();
    body.paint.seam = paint(&[(2, 1)]).into();
    body.paint.color = paint(&[(4, 2)]).into();
    body.paint.fuzzy = paint(&[(7, 1)]).into();
    body.origin = Origin {
        file: Some(std::path::Path::new("body.stl").into()),
        object: Some(0),
        part: Some(0),
        offset: DVec3::new(1.5, 2.5, -3.25),
        unit: Unit::Inch,
    };
    let kinds = [
        PartKind::Negative,
        PartKind::Modifier,
        PartKind::SupportBlocker,
        PartKind::SupportEnforcer,
        PartKind::Seam(SeamModifier::Left),
        PartKind::Seam(SeamModifier::Blocked),
    ];
    let mut parts = vec![body];
    for (index, kind) in kinds.into_iter().enumerate() {
        let part = Part::new(format!("{kind:?}"), shared.clone()).with_kind(kind);
        parts.push(part.with_transform(turned(index as f64 * 4.0, 1.0 / 3.0)));
    }
    parts[2].settings = settings(&[("sparse_infill_density", "55%"), ("extruder", "1")]);
    parts[5].settings = settings(&[("wall_loops", "7")]);
    let mut object = Object::new("Everything & <more>", parts);
    object.settings = settings(&[("extruder", "1"), ("enable_support", "1"), ("brim_type", "brim_ears")]);
    object.module = "Module".into();
    object.floats = true;
    object.height_ranges = vec![
        HeightRange { from: 0.0, to: 4.5, settings: settings(&[("layer_height", "0.1")]) },
        HeightRange {
            from: 5.0,
            to: 8.0,
            settings: settings(&[("layer_height", "0.3"), ("wall_loops", "9")]),
        },
    ];
    let knots = [(0.0, 0.2), (5.0, 0.2), (12.0, 0.08), (20.0, 0.28)];
    object.layer_heights = knots.map(|(z, height)| Knot { z, height }).to_vec().into();
    object.brim_ears = vec![
        BrimEar { position: DVec3::new(-10.0, -10.0, -10.0), radius: 5.0 },
        BrimEar { position: DVec3::new(10.0, 10.0, -10.0), radius: 7.5 },
    ];
    for (plate, x) in [(0, 60.0), (1, 70.0), (2, 80.0)] {
        let place = DAffine3::from_translation(DVec3::new(x, 100.5, 10.0)) * turned(0.0, 0.0);
        object.instances.push(Instance::new(plates[plate], place));
    }
    object.instances.at_mut(1).printable = false;
    object.instances.at_mut(2).assembly = Some(turned(33.0, 1.0 / 3.0));
    document.append(object);

    // Text and drawings.
    let mut text = Part::new("Text", shapes::cuboid(12.0, 4.0, 1.0));
    text.emboss = Some(
        Emboss {
            shape: EmbossShape { scale: 0.01, depth: 1.5, on_surface: true, ..EmbossShape::default() },
            text: Some(TextStyle {
                text: "Hello\n<World> & \"you\" ä".into(),
                name: "Style".into(),
                font: "Arial".into(),
                font_kind: "wxFontDescriptor_Linux".into(),
                size: 7.5,
                char_gap: Some(-3),
                line_gap: Some(5),
                boldness: Some(0.25),
                skew: Some(-0.1),
                per_glyph: true,
                align: [0, 2],
                collection: Some(1),
                family: Some("Arial".into()),
                face: Some("Bold".into()),
                style: Some("Italic".into()),
                weight: Some("bold".into()),
                shaping: Some("full kern liga".into()),
                variations: Some("wght=700,wdth=80".into()),
            }),
        }
        .into(),
    );
    let mut drawing = Part::new("Drawing", shapes::cuboid(5.0, 5.0, 2.0)).with_kind(PartKind::Negative);
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0 0H9V9Z\"/></svg>";
    drawing.emboss = Some(
        Emboss {
            shape: EmbossShape {
                scale: 0.5,
                depth: 2.0,
                is_healed: false,
                file: Some(SvgFile {
                    path: "logo.svg".into(),
                    entry: "3D/svg/logo.svg".into(),
                    data: Some(svg.as_bytes().into()),
                }),
                ..EmbossShape::default()
            },
            text: None,
        }
        .into(),
    );
    let mut textured = Part::new("Textured", cube(6.0));
    let image = "Metadata/texture_displacement/1.png";
    textured.texture = Some(
        TextureDisplacement {
            settings: format!(
                "{{\"layers\":[{{\"slot\":1,\"name\":\"Bark\",\"path_in_3mf\":\"{image}\"}}]}}"
            ),
            masks: vec![Paint::default(), paint(&[(1, 1), (8, 1)])],
            images: vec![(image.into(), png(9))],
        }
        .into(),
    );
    let place = DAffine3::from_translation(DVec3::new(30.0, 40.0, 2.0));
    let mut object = Object::new("Embossed", [Part::new("Base", cube(20.0)), text, drawing, textured]);
    object.settings = settings(&[("extruder", "2")]);
    object.instances.push(Instance::new(plates[1], place));
    document.append(object);

    // Pieces of a cut.
    for name in ["Upper", "Lower"] {
        let mut plug = Part::new("Plug", shared.clone()).with_kind(PartKind::Negative);
        let connector =
            PartConnector { kind: ConnectorKind::Dowel, radius_tolerance: 0.1, depth_tolerance: 0.2 };
        plug.cut = Some(CutRole { from_upper: false, connector: Some(connector) });
        let mut object = Object::new(name, [Part::new(name, cube(15.0)), plug]);
        object.settings = settings(&[("extruder", "1")]);
        object.cut = Some(CutGroup { id: 1234567, pieces: 2, connectors: 1 });
        object.instances.push(Instance::new(plates[2], place));
        document.append(object);
    }

    // The reader notes where solids come from.
    document.objects.edit_where(
        |_| true,
        |object| {
            object.parts.edit_where(
                |part| part.is_solid() && part.origin == Origin::default(),
                |part| part.origin.file = Some(std::path::Path::new("model.stl").into()),
            );
        },
    );

    let info = document.info.edit();
    info.metadata = [
        ("Description", "<p>Two &amp; two</p>"),
        ("Designer", "Someone"),
        ("License", "CC BY"),
        ("Title", "A \"rich\" project"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .to_vec();
    let preset = "{\"type\":\"filament\",\"filament_settings_id\":[\"PLA red\"],\"name\":\"PLA red\",\"inherits\":\"\"}";
    info.presets.push(EmbeddedPreset { kind: PresetKind::Filament, json: preset.into() });
    info.files = vec![
        Attachment { path: "Auxiliaries/Model Pictures/front.png".into(), data: png(20) },
        Attachment { path: "Metadata/orca_cad.bin".into(), data: b"\0recipe\xff\r\n"[..].into() },
    ];
    document
}

pub fn from_env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default)
}

/// Random numbers below the given one, the same each time unless `SEED` says otherwise.
pub fn random() -> impl FnMut(usize) -> usize {
    let mut state = from_env("SEED", 1);
    move |below| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 20) as usize % below.max(1)
    }
}

/// Changes a file in up to four places.
pub fn mangle(data: &mut Vec<u8>, random: &mut impl FnMut(usize) -> usize) {
    let odd = ["-1", "0", "4294967295", "99999999999999999999", "1e38", "nan", "<", "\"", "\n", "/", "-", ""];
    for _ in 0..1 + random(4) {
        let at = random(data.len());
        let end = (at + random(40)).min(data.len());
        match random(6) {
            0 => data.truncate(at),
            1 => data.iter_mut().skip(at).take(1).for_each(|c| *c ^= 1 << random(8)),
            2 => data.iter_mut().skip(at).take(4).for_each(|c| *c = [0, 0xff, 0x7f, 0x80][random(4)]),
            3 => {
                drop(data.splice(at..(at + 1 + random(6)).min(data.len()), odd[random(odd.len())].bytes()));
            }
            4 => drop(data.drain(at..end)),
            _ => {
                let piece = data[at..end].to_vec();
                let place = random(data.len());
                data.splice(place..place, piece);
            }
        }
    }
}
