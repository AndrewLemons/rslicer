//! Projects as 3MF files. Cases from test_3mf.cpp and test_precise_seam_3mf.cpp are marked as such.

use crate::common;

use std::io::Cursor;

use common::*;
use rslicer_config::names::MAX_NAME;
use rslicer_config::{Lookup, OptionId, keys};
use rslicer_formats::threemf::{Export, Options, Package, Program, Project, SliceInfo, SlicedPlate};
use rslicer_formats::{FormatError, ProblemKind};
use rslicer_geometry::Aabb;
use rslicer_geometry::glam::{DAffine3, DMat3, DVec3};
use rslicer_mesh::shapes;
use rslicer_model::*;

const MODEL: &str = "3D/3dmodel.model";
const SETTINGS: &str = "Metadata/model_settings.config";

#[test]
fn a_project_with_everything_survives() {
    let document = rich();
    let data = write(&document);
    let project = read(data);
    assert_eq!(project.program, Program::Orca("2.5.4".into()));
    assert!(project.report.is_clean(), "{:?}", project.report);
    assert_same(&document, &project.document);
}

#[test]
fn parts_with_the_same_mesh_still_share_it() {
    let project = read(write(&rich()));
    let parts = &project.document.objects[0].parts;
    assert!(parts.iter().skip(1).all(|part| part.mesh.is_same(&parts[1].mesh)));
    assert!(project.document.objects[2].parts[1].mesh.is_same(&parts[1].mesh));
}

#[test]
fn files_are_the_same_every_time() {
    let data = write(&rich());
    assert!(data == write(&rich()));
    // Copies have other numbers when they are read, but only once.
    let data = write(&read(data).document);
    assert!(data == write(&read(data.clone()).document));
}

// test_3mf.cpp: Mirrored instance transforms survive 3mf round trips
#[test]
fn mirrored_copies_stay_mirrored() {
    let mirrored = DAffine3::from_mat3_translation(
        DMat3::from_cols_array(&[
            4.4408921e-16,
            0.819152044,
            0.573576436,
            1.0,
            -4.4408921e-16,
            -1.11022302e-16,
            -5.55111512e-17,
            -0.573576436,
            0.819152044,
        ])
        .transpose(),
        DVec3::new(100.41477, 169.930939, 63.392571),
    );
    let mut document = Document::default();
    add(&mut document, "Cone", [Part::new("Cone", shapes::cone(5.0, 9.0, 30))], &[[0.0; 2]]);
    let copy = document.objects[0].instances[0].id;
    document.instance_mut(copy).unwrap().transform = mirrored;
    let read = read(write(&document)).document;
    assert_eq!(read.objects[0].instances[0].transform, mirrored);
    assert_eq!(read.objects[0].parts[0].mesh.vertices(), document.objects[0].parts[0].mesh.vertices());
}

// test_3mf.cpp: Volumetric per-extruder exclusions survive a 3MF round-trip
#[test]
fn excluded_volumes_survive() {
    let mut document = painted_cube();
    set_up(
        &mut document,
        settings(&[
            ("bed_exclude_volume_mode", "per_extruder"),
            ("bed_exclude_area", "0x0,10x0,10x10,0x10"),
            ("bed_exclude_volumes", "0..10;1x1,2x1,2x2,1x2"),
            (
                "extruder_bed_exclude_volumes",
                "\"0..25;5x5,15x5,15x15,5x15\";\"30..80;40x40,55x40,55x55,40x55|0..5;70x10,80x10,80x20,70x20\"",
            ),
            ("filament_colour", "#FF0000;#00FF00;#0000FF"),
        ]),
    );
    assert_eq!(read(write(&document)).config, *document.project());
}

fn sliced<'a>(document: &Document) -> SlicedPlate<'a> {
    let copy = &document.objects[0].instances[0];
    let info = SliceInfo {
        plate: 1,
        printer_model: "Some printer".into(),
        nozzle_diameters: vec![0.4],
        seconds: 4000,
        grams: 12.5,
        first_layer_seconds: 60.5,
        has_labels: true,
        filament_maps: vec![1, 2, 1],
        objects: vec![rslicer_formats::threemf::SlicedObject {
            id: copy.id,
            name: "Cube & more".into(),
            is_skipped: false,
        }],
        filaments: vec![rslicer_formats::threemf::UsedFilament {
            slot: 1,
            code: "GFL99".into(),
            kind: "PLA".into(),
            color: "#00FF00".into(),
            meters: 4.25,
            grams: 12.5,
            nozzles: vec![0],
            nozzle_diameter: 0.5,
            nozzle_volume: "Standard".into(),
            is_for_objects: true,
            is_for_supports: false,
        }],
        nozzles: vec![
            rslicer_formats::threemf::UsedNozzle {
                id: 0,
                extruder: 1,
                diameter: "0.5".into(),
                volume: "Standard".into(),
            },
            rslicer_formats::threemf::UsedNozzle {
                id: 1,
                extruder: 2,
                diameter: "0.4".into(),
                volume: "High Flow".into(),
            },
        ],
        ..SliceInfo::default()
    };
    SlicedPlate {
        info,
        gcode: Box::new(Cursor::new("G1 X10 Y10 E1\n".repeat(200_000).into_bytes())),
        layout: Some("{\"version\": 1}".into()),
    }
}

// test_3mf.cpp: Nozzle-group metadata .3mf round-trip, Non-standard nozzle diameter survives .3mf save
#[test]
fn sliced_plates_survive() {
    use std::io::Read;

    let document = painted_cube();
    for is_only_gcode in [false, true] {
        let mut export = Export::new(&document, Some(document.project()));
        export.sliced.push(sliced(&document));
        export.is_only_gcode = is_only_gcode;
        let data = export.write(Cursor::new(Vec::new())).unwrap().into_inner();
        let package = Package::new(data.clone(), "Test").unwrap();
        let project = package.project(Options::default()).unwrap();
        assert_eq!(project.document.objects.len(), !is_only_gcode as usize);
        assert_eq!(package.sliced().unwrap(), project.sliced);
        let [info] = project.sliced.as_slice() else { panic!("{:?}", project.sliced) };
        assert_eq!(*info, sliced(&document).info);
        let mut gcode = String::new();
        package.gcode(1).unwrap().read_to_string(&mut gcode).unwrap();
        assert_eq!(gcode, "G1 X10 Y10 E1\n".repeat(200_000));
        assert!(package.gcode(2).is_none());
        // Several readers of a file on the disk do not disturb each other.
        let path = tempfile::tempdir().unwrap();
        let path = path.path().join("lamp.gcode.3mf");
        std::fs::write(&path, &data).unwrap();
        let on_disk = Package::open_on_disk(&path).unwrap();
        let mut readers = [on_disk.gcode(1).unwrap(), on_disk.gcode(1).unwrap()];
        let mut texts = [Vec::new(), Vec::new()];
        for _ in 0..=gcode.len() / 100_000 {
            for (reader, text) in readers.iter_mut().zip(&mut texts) {
                reader.take(100_000).read_to_end(text).unwrap();
            }
        }
        assert!(texts.iter().all(|text| text == gcode.as_bytes()));
        let sum = entry(&data, "Metadata/plate_1.gcode.md5");
        assert!(sum.len() == 32 && sum.chars().all(|c| matches!(c, '0'..='9' | 'A'..='F')), "{sum}");
        if !is_only_gcode {
            let copy = project.document.objects[0].instances[0].id;
            assert_eq!(project.numbers, [(document.objects[0].instances[0].id.0, copy)]);
        }
    }
}

/// Printers and the G-code of the project know the copies by these numbers.
#[test]
fn copies_keep_their_numbers() {
    let document = painted_cube();
    let old = document.objects[0].instances[0].id.0;
    let from = format!("key=\"identify_id\" value=\"{old}\"");
    let data =
        edit(&write(&document), SETTINGS, |text| text.replace(&from, "key=\"identify_id\" value=\"69\""));
    let project = open(data).unwrap();
    let id = project.document.objects[0].instances[0].id;
    assert_eq!((id.0, &*project.numbers), (69, &[(69, id)][..]));
}

// test_3mf.cpp: A project with a plate id below 1 fails to load
#[test]
fn plates_without_a_valid_number_are_an_error() {
    let data = write(&painted_cube());
    for id in ["0", "-1", "x", "99999999999"] {
        let to = format!("key=\"plater_id\" value=\"{id}\"");
        let data = edit(&data, SETTINGS, |text| text.replace("key=\"plater_id\" value=\"1\"", &to));
        assert!(matches!(open(data), Err(FormatError::Damaged { .. })), "{id}");
    }
}

fn open(data: Vec<u8>) -> Result<Project, FormatError> {
    Package::new(data, "Test")?.project(Options::default())
}

// test_3mf.cpp: A project whose components reference themselves fails to load
#[test]
fn objects_that_contain_themselves_are_an_error() {
    let data = write(&painted_cube());
    for count in [1, 1000] {
        let data = edit(&data, MODEL, |text| {
            let start = text.find("<components>").unwrap() + 12;
            let end = text.find("</components>").unwrap();
            let own = "<component objectid=\"2\"/>".repeat(count);
            format!("{}{own}{}", &text[..start], &text[end..])
        });
        assert!(matches!(open(data), Err(FormatError::Damaged { .. })), "{count}");
    }
}

// test_3mf.cpp: An object loads up to the component reference budget and fails past it
#[test]
fn references_to_objects_that_do_not_exist_are_ignored_but_not_without_end() {
    let data = write(&painted_cube());
    for (count, loads) in [(99_999, true), (100_000, false)] {
        let dangling = "<component objectid=\"999999\"/>".repeat(count) + "</components>";
        let data = edit(&data, MODEL, |text| text.replace("</components>", &dangling));
        let project = open(data);
        assert_eq!(project.is_ok(), loads, "{count}");
        assert!(project.is_ok_and(|p| p.document.objects[0].parts.len() == 1) == loads);
    }
}

/// A box from (10, 0, 0) to (12, 4, 1) that four components use, as in shared_mesh_components.3mf.
fn shared_box() -> Vec<u8> {
    let vertices: String = [10, 12]
        .iter()
        .flat_map(|x| [0, 4].map(|y| [0, 1].map(|z| format!("<vertex x=\"{x}\" y=\"{y}\" z=\"{z}\"/>"))))
        .flatten()
        .collect();
    let corners = [
        [0, 1, 3],
        [0, 3, 2],
        [4, 6, 7],
        [4, 7, 5],
        [0, 4, 5],
        [0, 5, 1],
        [2, 3, 7],
        [2, 7, 6],
        [0, 2, 6],
        [0, 6, 4],
        [1, 5, 7],
        [1, 7, 3],
    ];
    let triangles: String =
        corners.iter().map(|[a, b, c]| format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>")).collect();
    let places = [
        "1 0 0 0 0 1 0 -1 0 0 0 0",
        "1 0 0 0 0 1 0 -1 0 20 0 0",
        "2 0 0 0 1 0 0 0 1 40 0 0",
        "1 0 0 0 1 0 0 0 1 80 0 0",
    ];
    let components = places.map(|t| format!("<component objectid=\"1\" transform=\"{t}\"/>")).concat();
    zip(&[(
        MODEL,
        format!(
            "<model unit=\"millimeter\"><resources><object id=\"1\"><mesh><vertices>{vertices}</vertices><triangles>\
             {triangles}</triangles></mesh></object><object id=\"2\"><components>{components}</components></object>\
             </resources><build><item objectid=\"2\"/></build></model>"
        ),
    )])
}

// test_3mf.cpp: Components that share an off-center mesh keep their placement
#[test]
fn components_that_share_a_mesh_keep_their_place() {
    let project = read(shared_box());
    assert_eq!(project.document.objects.len(), 1);
    let object = &project.document.objects[0];
    let boxes: Vec<Aabb<DVec3>> =
        object.parts.iter().map(|part| part.mesh.bounds_transformed(&part.transform)).collect();
    let expected = [
        ([10.0, -1.0, 0.0], [12.0, 0.0, 4.0]),
        ([30.0, -1.0, 0.0], [32.0, 0.0, 4.0]),
        ([60.0, 0.0, 0.0], [64.0, 4.0, 1.0]),
        ([90.0, 0.0, 0.0], [92.0, 4.0, 1.0]),
    ];
    assert_eq!(boxes.len(), 4);
    let shift = boxes[0].min - DVec3::from(expected[0].0);
    for (part, (bounds, (min, max))) in object.parts.iter().zip(boxes.iter().zip(expected)) {
        assert!(part.mesh.is_same(&object.parts[0].mesh));
        assert!(bounds.min.abs_diff_eq(shift + DVec3::from(min), 1e-6), "{bounds:?}");
        assert!(bounds.max.abs_diff_eq(shift + DVec3::from(max), 1e-6), "{bounds:?}");
    }
}

// test_3mf.cpp: A project in the 2.4.x layout keeps auto drop off from its build item
#[test]
fn older_projects_say_with_the_copy_that_an_object_floats() {
    let mut document = painted_cube();
    document.objects.at_mut(0).floats = true;
    let data = write(&document);
    let data = edit(&data, SETTINGS, |text| text.replace(" auto_drop=\"0\"", ""));
    assert!(!read(data.clone()).document.objects[0].floats);
    let data =
        edit(&data, MODEL, |text| text.replace("printable=\"1\"/>", "printable=\"1\" auto_drop=\"0\"/>"));
    assert!(read(data).document.objects[0].floats);
}

// test_3mf.cpp: A project with malformed paint data loads without the damaged facet
#[test]
fn damaged_paint_of_a_triangle_is_left_out() {
    let data = write(&painted_cube());
    let name = "3D/Objects/object_1.model";
    let data =
        edit(&data, name, |text| text.replace("paint_color=\"8\"", "paint_color=\"FFFFFFFFFFFFFFFF3\""));
    let project = read(data);
    assert_eq!(*project.document.objects[0].parts[0].paint.color, paint(&[(5, 3)]));
}

/// Few digits stand for many pieces, and the parts of an object can have them in common.
#[test]
fn paint_of_endless_detail_is_made_coarser() {
    // 4 to the power of 6 pieces that all differ from those next to them.
    let tree = (0..5).fold("48843".to_owned(), |tree, _| tree.repeat(4) + "3");
    let add = |copies: usize| {
        let data = write(&painted_cube());
        let name = "3D/Objects/object_1.model";
        let data =
            edit(&data, name, |text| text.replace("paint_color=\"8\"", &format!("paint_color=\"{tree}\"")));
        let project = edit(&data, MODEL, |text| {
            let start = text.find("<component ").unwrap();
            let end = start + text[start..].find("/>").unwrap() + 2;
            text.replace(&text[start..end], &text[start..end].repeat(copies))
        });
        read(project)
    };
    let pieces = |project: &Project| -> usize {
        project.document.objects[0].parts.iter().map(|part| part.paint.color.pieces()).sum()
    };
    let honest = add(2);
    assert_eq!((pieces(&honest), honest.problems.len()), (2 * 4096, 0));
    let hostile = add(5000);
    assert_eq!(hostile.document.objects[0].parts.len(), 5000);
    assert!((1 << 18..=rslicer_mesh::MAX_PIECES).contains(&pieces(&hostile)), "{}", pieces(&hostile));
    assert_eq!(hostile.problems.len(), 1);
}

// test_3mf.cpp: Volumes sharing a mesh keep their own texture displacement paint
#[test]
fn parts_with_a_common_mesh_keep_their_own_paint() {
    let mut document = Document::default();
    let mesh = SharedMesh::from(cube(10.0));
    let textured = |triangle| {
        let mut part = Part::new("Part", mesh.clone());
        part.texture =
            Some(TextureDisplacement { masks: vec![paint(&[(triangle, 1)])], ..Default::default() }.into());
        part
    };
    add(&mut document, "A", [textured(3)], &[[20.0; 2]]);
    add(&mut document, "B", [textured(7)], &[[50.0; 2]]);
    let read = read(write(&document)).document;
    for (object, triangle) in read.objects.iter().zip([3, 7]) {
        assert_eq!(object.parts[0].texture.as_ref().unwrap().masks, [paint(&[(triangle, 1)])]);
    }
}

// test_3mf.cpp: A texture displacement layer never loads its image from outside the project
#[test]
fn images_come_only_from_the_package() {
    let file = std::env::temp_dir().join("rslicer-not-in-the-project.png");
    std::fs::write(&file, "not part of the project").unwrap();
    let mut document = Document::default();
    let mut part = Part::new("Part", cube(10.0));
    let path = serde_json::json!({ "layers": [{ "slot": 0, "path": file, "path_in_3mf": file }] });
    part.texture = Some(TextureDisplacement { settings: path.to_string(), ..Default::default() }.into());
    part.emboss = Some(
        Emboss {
            shape: EmbossShape {
                file: Some(SvgFile {
                    path: file.to_string_lossy().into(),
                    entry: file.to_string_lossy().into(),
                    data: None,
                }),
                ..Default::default()
            },
            text: None,
        }
        .into(),
    );
    add(&mut document, "A", [part], &[[20.0; 2]]);
    let read = read(write(&document)).document;
    std::fs::remove_file(&file).unwrap();
    let part = &read.objects[0].parts[0];
    assert!(part.texture.as_ref().unwrap().images.is_empty());
    assert!(part.emboss.as_ref().unwrap().shape.file.as_ref().unwrap().data.is_none());
}

// test_3mf.cpp: A project with a malformed texture displacement value still loads
#[test]
fn damaged_texture_settings_are_dropped_but_not_the_paint() {
    let document = rich();
    let data = write(&document);
    let files = unzip(&data);
    let (name, _) =
        files.iter().find(|(n, _)| n.contains("texture_displacement") && n.ends_with(".json")).unwrap();
    for (from, to) in [("\"slot\":1", "\"slot\":8"), ("[{", "[null,{"), ("{\"layers\"", "{{")] {
        let read = read(edit(&data, name, |text| text.replace(from, to))).document;
        let texture = read.objects[1].parts[2].texture.as_ref().unwrap_or_else(|| panic!("{to}"));
        assert!(texture.settings.is_empty() && texture.images.is_empty());
        assert_eq!(texture.masks, document.objects[1].parts[2].texture.as_ref().unwrap().masks);
    }
}

// test_3mf.cpp: a project saved under the pre-rename recipe name still loads
#[test]
fn the_old_name_of_the_cad_recipe_is_replaced() {
    let data = write(&rich());
    let mut files = unzip(&data);
    let recipe = files.iter_mut().find(|(name, _)| name == "Metadata/orca_cad.bin").unwrap();
    recipe.0 = "Metadata/SnapOrca_cad.bin".into();
    let recipe = recipe.1.clone();
    let files = unzip(&write(&read(zip(&files)).document));
    assert!(files.iter().any(|(name, data)| name == "Metadata/orca_cad.bin" && *data == recipe));
    assert!(!files.iter().any(|(name, _)| name.contains("SnapOrca")));
}

// test_3mf.cpp: H2C multi-nozzle .3mf round-trip
#[test]
fn unknown_kinds_of_nozzles_count_as_standard() {
    let mut document = painted_cube();
    document.plates.at_mut(0).settings = settings(&[
        ("filament_map_mode", "Manual"),
        ("filament_map", "1,2,1"),
        ("filament_volume_map", "0,2,1,3"),
    ]);
    let read = read(write(&document)).document;
    assert_eq!(read.plates[0].settings.get(keys::PROJECT_FILAMENT_TO_EXTRUDER), Some(vec![1, 2, 1].into()));
    assert_eq!(
        read.plates[0].settings.get(keys::PROJECT_FILAMENT_TO_NOZZLE_FLOW),
        Some(vec![0, 0, 1, 0].into())
    );
}

// test_3mf.cpp: BBS 3MF round-trips distinct IMEX state across multiple plates, and does not emit it in primary mode
#[test]
fn plates_keep_how_several_heads_print_on_them() {
    let mut document = painted_cube();
    document.add_plate();
    document.add_plate();
    let states = [("copy_mode", "1:2"), ("a<b>&\"'c", "2:4,3:5"), ("primary", "")];
    for (index, (mode, heads)) in states.into_iter().enumerate() {
        let mut settings = settings(&[("skirt_start_angle", "12.5")]);
        settings.set(keys::INDEPENDENT_EXTRUDERS_MODE, mode.into());
        settings.set(keys::INDEPENDENT_EXTRUDERS_HEAD_FILAMENT_MAP, heads.into());
        document.plates.at_mut(index).settings = settings;
    }
    let read = read(write(&document)).document;
    for (plate, (mode, heads)) in read.plates.iter().zip(states) {
        let is_single = mode == "primary";
        let expected = |text: &str| (!is_single).then(|| text.into());
        assert_eq!(plate.settings.get(keys::INDEPENDENT_EXTRUDERS_MODE), expected(mode));
        assert_eq!(plate.settings.get(keys::INDEPENDENT_EXTRUDERS_HEAD_FILAMENT_MAP), expected(heads));
        assert_eq!(plate.settings.get(keys::SKIRT_START_ANGLE), Some(12.5));
    }
}

/// A plate for calibration is of no use without its settings, and without a word on how to read it.
#[test]
fn plates_keep_how_a_calibration_is_read() {
    let mut document = painted_cube();
    let plate = document.plates.at_mut(0);
    plate.trial = Some(rslicer_model::Trial {
        kind: rslicer_model::Calibration::Temperature,
        filament: 1,
        material: "PLA <\"1\"> & more".into(),
        step: 0.0,
        values: vec![230.0, 225.0],
    });
    plate.settings.set(keys::SPIRAL_VASE_ENABLED, true);
    plate.settings.set(keys::LAYER_HEIGHT, 0.32);
    plate.settings.set(keys::TEMPERATURE_NOZZLE, [230, 230].into_iter().collect());
    plate.settings.set(keys::PRESSURE_ADVANCE_ENABLED, [false].into_iter().collect());
    let data = Export::new(&document, Some(document.project())).write(Cursor::new(Vec::new()));
    let data = data.unwrap().into_inner();
    let read = open(data.clone()).unwrap().document;
    assert_eq!(read.plates[0].trial, document.plates[0].trial);
    assert_eq!(read.plates[0].settings, document.plates[0].settings);

    // Nobody sees these, so there is nothing but what the test needs.
    let change = |from: &str, to: &str| {
        let data = edit(&data, "Metadata/model_settings.config", |text| {
            assert!(text.contains(from), "{from}");
            text.replace(from, to)
        });
        open(data).unwrap()
    };
    for (key, value) in
        [("bed.z_offset", "-2"), ("temperature.bed.high_temperature", "120"), ("gcode.start", "G28")]
    {
        let layer = r#"rslicer:setting:layer.height" value="0.32""#;
        let read = change(layer, &format!(r#"rslicer:setting:{key}" value="{value}""#));
        let id = rslicer_config::OptionId::from_path(key).unwrap();
        assert!(read.document.plates[0].settings.text(id).is_none(), "{key}");
        assert_eq!(read.report.invalid.iter().map(|p| p.id).collect::<Vec<_>>(), [id]);
    }
    // The nozzle is 0.4 mm wide.
    for (height, is_fine) in [("0.36", true), ("1.5", false), ("0.01", false)] {
        let read = change("value=\"0.32\"", &format!("value=\"{height}\""));
        let own = read.document.plates[0].settings.text(keys::LAYER_HEIGHT.id);
        assert_eq!(own.as_deref(), is_fine.then_some(height));
        assert_eq!(read.report.is_clean(), is_fine);
    }
    let read = change("value=\"230,230\"", "value=\"300,300\"");
    assert!(read.document.plates[0].settings.text(keys::TEMPERATURE_NOZZLE.id).is_none());
    for (from, to) in [("temperature 2 0 230", "temperature 2 0 9999"), ("rslicer:calibration", "other")] {
        let read = change(from, to);
        let plate = &read.document.plates[0];
        assert!(plate.trial.is_none());
        assert!(plate.settings.text(keys::LAYER_HEIGHT.id).is_none(), "settings need a note");
        assert!(!read.report.is_clean());
    }
}

// test_3mf.cpp: Mixed-color filament setup and painting round-trip through a .3mf
#[test]
fn mixed_filaments_survive() {
    let mut document = painted_cube();
    set_up(
        &mut document,
        settings(&[
            ("filament_colour", "#FF0000;#00FF00;#0000FF;#FFFFFF;#808080"),
            ("filament_is_mixed", "0,0,0,0,1"),
            ("filament_mixed_components", ";;;;\"3,2\""),
            ("filament_mixed_sublayer_ratios", ";;;;\"0.4200,0.5800\""),
        ]),
    );
    document.objects.at_mut(0).parts.at_mut(0).paint.color = paint(&[(0, 2), (1, 5)]).into();
    let read = read(write(&document));
    assert_eq!(read.config, *document.project());
    let read = read.document;
    assert_eq!(read.filament_count(), 5);
    assert_eq!(read.objects[0].parts[0].paint, document.objects[0].parts[0].paint);
}

// test_3mf.cpp: Published 3MF round-trips the published flag and published_keys metadata
#[test]
fn metadata_of_published_projects_survives() {
    let mut document = painted_cube();
    let info = document.info.edit();
    info.set("orca_published", "1");
    info.set("orca_published_keys", "[\"layer_height\",\"wall_thickness\"]");
    assert_eq!(read(write(&document)).document.info, document.info);
}

// test_precise_seam_3mf.cpp: All Precise Seam types and dormant settings survive a 3MF round trip
#[test]
fn seam_modifiers_look_like_plain_modifiers_to_others() {
    let notes = "quoted \"value\" & <tag>\tcolumn\nnext line &amp; path\\file";
    let mut document = painted_cube();
    let object = document.objects.at_mut(0);
    let mut part = Part::new("Helper", cube(2.0)).with_kind(PartKind::Seam(SeamModifier::Right));
    part.settings = settings(&[("extruder", "2"), ("sparse_infill_density", "95%")]);
    part.settings.set(keys::NOTES_PROCESS, notes.into());
    object.parts.push(part);
    let data = write(&document);
    let text = entry(&data, SETTINGS);
    let block = text.split("<part ").nth(2).unwrap();
    assert!(block.contains("subtype=\"modifier_part\""));
    assert!(block.contains("key=\"precise_seam_type\" value=\"precise_seam_right\""));
    for key in ["extruder", "sparse_infill_density", "notes"] {
        assert!(!block.contains(&format!("key=\"{key}\"")), "{block}");
        assert!(block.contains(&format!("key=\"precise_seam_config:{key}\"")), "{block}");
    }
    assert_same(&read(data.clone()).document, &{
        let mut document = document.clone();
        document.repair();
        read(write(&document)).document
    });
    let read_part = read(data.clone()).document.objects[0].parts[1].clone();
    assert_eq!(read_part.kind, PartKind::Seam(SeamModifier::Right));
    assert_eq!(read_part.settings, document.objects[0].parts[1].settings);

    // Only modifiers can become seam modifiers, and only of kinds that exist.
    let unknown = edit(&data, SETTINGS, |text| {
        text.replace("value=\"precise_seam_right\"", "value=\"precise_seam_up\"")
    });
    assert_eq!(read(unknown).document.objects[0].parts[1].kind, PartKind::Modifier);
    let solid = edit(&data, SETTINGS, |text| text.replace("modifier_part", "negative_part"));
    assert_eq!(read(solid).document.objects[0].parts[1].kind, PartKind::Negative);
}

#[test]
fn projects_of_prusaslicer_open() {
    let mesh = |x: f64, first: u32| {
        let cube = shapes::cuboid(10.0, 10.0, 10.0).translated(DVec3::new(x, 0.0, 5.0)).unwrap();
        let vertices: String = cube
            .vertices()
            .iter()
            .map(|v| format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n", v.x, v.y, v.z))
            .collect();
        let triangles: String = cube
            .triangles()
            .iter()
            .map(|t| t.map(|i| i + first))
            .map(|[a, b, c]| format!("<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>\n"))
            .collect();
        (vertices, triangles)
    };
    let (a, b) = (mesh(0.0, 0), mesh(20.0, 8));
    let painted = b.1.replacen("/>", " slic3rpe:custom_supports=\"4\" slic3rpe:mmu_segmentation=\"8\"/>", 1);
    let model = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" \
         xmlns:slic3rpe=\"http://schemas.slic3r.org/3mf/2017/06\">\n\
         <metadata name=\"slic3rpe:Version3mf\">1</metadata>\n\
         <metadata name=\"Application\">PrusaSlicer-2.9.0</metadata>\n<resources>\n\
         <object id=\"1\" type=\"model\"><mesh><vertices>{}{}</vertices><triangles>{}{painted}</triangles></mesh>\
         </object></resources><build><item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 100 90 0\" printable=\"0\"/>\
         </build></model>",
        a.0, b.0, a.1
    );
    let config = "<config><object id=\"1\" instances_count=\"1\"><metadata type=\"object\" key=\"name\" value=\"Two\"/>\
        <metadata type=\"object\" key=\"layer_height\" value=\"0.15\"/>\
        <volume firstid=\"0\" lastid=\"11\"><metadata type=\"volume\" key=\"name\" value=\"First\"/>\
        <metadata type=\"volume\" key=\"volume_type\" value=\"ModelPart\"/>\
        <metadata type=\"volume\" key=\"source_in_inches\" value=\"1\"/></volume>\
        <volume firstid=\"12\" lastid=\"23\"><metadata type=\"volume\" key=\"name\" value=\"Second\"/>\
        <metadata type=\"volume\" key=\"volume_type\" value=\"ParameterModifier\"/>\
        <metadata type=\"volume\" key=\"extruder\" value=\"2\"/></volume></object></config>";
    let files = [
        (MODEL, model.as_str()),
        ("Metadata/Slic3r_PE_model.config", config),
        ("Metadata/Slic3r_PE.config", "; layer_height = 0.2\n"),
        ("Metadata/Slic3r_PE_layer_heights_profile.txt", "object_id=1|0;0.2;5;0.1;10;0.2"),
    ];
    let project = read(zip(&files));
    assert_eq!(project.program, Program::Prusa("2.9.0".into()));
    assert_eq!(project.document.objects.len(), 1);
    let object = &project.document.objects[0];
    assert_eq!(object.name, "Two");
    assert_eq!(object.settings.get(keys::LAYER_HEIGHT), Some(0.15));
    assert_eq!(object.layer_heights.len(), 3);
    assert!(!object.instances[0].printable);
    assert_eq!(object.parts.len(), 2);
    let (first, second) = (&object.parts[0], &object.parts[1]);
    assert_eq!((first.name.as_str(), first.kind, first.origin.unit), ("First", PartKind::Solid, Unit::Inch));
    assert_eq!(
        (second.name.as_str(), second.kind, second.filament()),
        ("Second", PartKind::Modifier, Some(1))
    );
    assert_eq!((first.mesh.triangles().len(), second.mesh.triangles().len()), (12, 12));
    assert!(first.paint.is_empty());
    assert_eq!(*second.paint.supports, paint(&[(0, 1)]));
    assert_eq!(*second.paint.color, paint(&[(0, 2)]));

    // A part that claims triangles that are not there.
    let config = config.replace("lastid=\"23\"", "lastid=\"24\"");
    let files = files.map(|(name, data)| (name, if name.ends_with("model.config") { &config } else { data }));
    assert!(matches!(open(zip(&files)), Err(FormatError::Damaged { .. })));
}

#[test]
fn models_of_other_programs_stand_on_the_plate_in_their_colors() {
    let data = edit(&shared_box(), MODEL, |text| {
        text.replace("unit=\"millimeter\"", "unit=\"centimeter\"")
            .replace(
                "<resources>",
                "<resources><basematerials id=\"9\"><base name=\"Red\" displaycolor=\"#FF0000FF\"/><base name=\"B\" \
                 displaycolor=\"#0000FF\"/></basematerials>",
            )
            .replace("<object id=\"1\"", "<object id=\"1\" pid=\"9\" pindex=\"0\" name=\"Box\"")
            .replacen("v3=\"3\"/>", "v3=\"3\" pid=\"9\" p1=\"1\"/>", 1)
    });
    let project = read(data);
    assert_eq!(project.program, Program::Other);
    assert_eq!(project.colors, [Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)]);
    let object = &project.document.objects[0];
    let bounds = object.bounds(&object.instances[0].transform);
    assert!(bounds.min.z.abs() < 1e-6 && (bounds.size().x - 820.0).abs() < 1e-3, "{bounds:?}");
    assert_eq!(object.parts[0].name, "Box");
    assert_eq!(object.parts[0].filament(), Some(0));
    assert_eq!(*object.parts[0].paint.color, paint(&[(0, 2)]));
}

/// Changes files within a project at random. `FUZZ=100000 cargo nextest run -p rslicer-formats mangled` tries more.
#[test]
fn mangled_projects_do_no_harm() {
    let files = unzip(&write(&rich()));
    let mut random = random();
    let mut good = 0;
    for _ in 0..from_env("FUZZ", 300) {
        let mut files = files.clone();
        for _ in 0..1 + random(3) {
            let index = random(files.len());
            mangle(&mut files[index].1, &mut random);
        }
        let mut data = zip(&files);
        // Now and then the archive itself.
        if random(8) == 0 {
            mangle(&mut data, &mut random);
        }
        let start = std::time::Instant::now();
        if let Ok(project) = open(data) {
            // What could be read can also be written.
            write(&project.document);
            good += 1;
        }
        assert!(start.elapsed().as_secs() < 5);
    }
    println!("{good} could still be read");
    assert!(good > 0);
}

#[test]
fn damaged_files_are_errors() {
    let good = write(&painted_cube());
    assert!(matches!(open(Vec::new()), Err(FormatError::Zip(_) | FormatError::Damaged { .. })));
    assert!(matches!(
        open(good[..good.len() / 2].to_vec()),
        Err(FormatError::Zip(_) | FormatError::Damaged { .. })
    ));
    assert!(matches!(open(zip(&[("readme.txt", "")])), Err(FormatError::Damaged { .. })));
    let edits = [
        ("v3=\"3\"", "v3=\"300\""),
        ("</mesh>", ""),
        ("<?xml version=\"1.0\" encoding=\"UTF-8\"?>", "<!DOCTYPE a [<!ENTITY b \"c\">]>"),
    ];
    for (from, to) in edits {
        let data = edit(&good, "3D/Objects/object_1.model", |text| text.replace(from, to));
        assert!(open(data).is_err(), "{to}");
    }
    let data = edit(&good, MODEL, |text| text.replace("object_1.model", "object_2.model"));
    assert!(open(data).is_err());
    let data = edit(&good, MODEL, |text| text.replace("<item objectid=\"2\"", "<item objectid=\"7\""));
    assert!(open(data).is_err());
}

/// Names are drawn in every frame, and those of objects go to each of their parts.
#[test]
fn names_are_cut() {
    let long = "ä".repeat(100_000);
    let mut document = painted_cube();
    let object = document.objects.iter().next().unwrap().id;
    let object = document.objects.get_mut(object).unwrap();
    object.name = long.clone();
    object.module = long.clone();
    object.parts.at_mut(0).name = format!("a\nb{long}");
    document.plates.at_mut(0).name = long.clone();
    let read = read(write(&document)).document;
    let object = read.objects.iter().next().unwrap();
    let names = [&object.name, &object.module, &object.parts[0].name, &read.plates[0].name];
    assert_eq!(names.map(|name| name.chars().count()), [MAX_NAME; 4]);
    assert!(object.parts[0].name.starts_with("a b"));
}

#[test]
fn projects_have_no_way_to_a_printer() {
    let private: Vec<OptionId> = OptionId::all().filter(|id| id.is_connection()).collect();
    let fields: String =
        private.iter().map(|id| format!(",\"{}\":\"hunter2\"", id.orca_name().unwrap())).collect();
    let preset = format!("{{\"name\":\"Mine\",\"new_option\":[\"kept\"]{fields}}}");
    let mut document = painted_cube();
    private.iter().for_each(|id| document.project_mut().unwrap().set_orca_text(*id, "hunter2").unwrap());
    document.info.edit().presets = [preset.as_str(), &preset[1..]]
        .map(|json| EmbeddedPreset { kind: PresetKind::Printer, json: json.into() })
        .to_vec();
    let data = write(&document);
    for (name, content) in unzip(&data) {
        assert!(!String::from_utf8_lossy(&content).contains("hunter2"), "{name}");
    }

    // Other programs write such files.
    const PRESET: &str = "Metadata/machine_settings_1.config";
    let data = edit(&data, "Metadata/project_settings.config", |text| {
        text.replacen('{', &format!("{{{},", &fields[1..]), 1)
    });
    let project = read(edit(&data, PRESET, |_| preset.clone()));
    assert!(!project.config.ids().any(|id| id.is_connection()));
    let [preset] = &project.document.info.presets[..] else { panic!("one preset can be read") };
    assert!(preset.json.contains("kept") && !preset.json.contains("hunter2"), "{}", preset.json);
}

#[test]
fn saving_can_be_canceled_and_leaves_the_old_file() {
    let path = std::env::temp_dir().join(format!("rslicer-canceled-{}.3mf", std::process::id()));
    std::fs::write(&path, "old").unwrap();
    let document = painted_cube();
    let mut export = Export::new(&document, None);
    export.monitor.canceled = Some(&|| true);
    assert!(matches!(export.save(&path), Err(FormatError::Canceled)));
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    Export::new(&document, None).save(&path).unwrap();
    assert_eq!(Package::open(&path).unwrap().project(Options::default()).unwrap().document.objects.len(), 1);
    std::fs::remove_file(&path).unwrap();
}

/// Files of the reference: `cargo nextest run -p rslicer-formats --run-ignored all reference`.
#[test]
#[ignore = "needs .reference"]
fn projects_of_the_reference_survive() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference/orca-v2.5.4");
    let mut open = vec![root.join("resources"), root.join("tests/data")];
    let mut count = 0;
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
            if entry.is_dir() {
                open.push(entry);
            } else if entry.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mf")) {
                let mut document =
                    Package::open(&entry).unwrap().project(Options::default()).unwrap().document;
                let private = ["CreationDate", "ModificationDate", "DesignerUserId"];
                document.info.edit().metadata.retain(|(name, _)| !private.contains(&name.as_str()));
                println!("{}", entry.display());
                assert_same(&document, &read(write(&document)).document);
                count += 1;
            }
        }
    }
    assert!(count > 10);
}

/// The program itself reads and writes a project with everything in it, and nothing gets lost on the way.
#[test]
#[ignore = "needs .reference"]
fn the_reference_understands_projects() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.reference").canonicalize().unwrap();
    let folder = std::env::temp_dir().join(format!("rslicer-official-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("data")).unwrap();
    let ours = rich();
    std::fs::write(folder.join("ours.3mf"), write(&ours)).unwrap();
    let mut app = std::process::Command::new(root.join("app-2.5.4/OrcaSlicer.app/Contents/MacOS/OrcaSlicer"));
    app.current_dir(&folder).arg("--datadir").arg(folder.join("data")).arg("--outputdir").arg(&folder);
    let output = app.args(["--arrange", "0", "--export-3mf", "theirs.3mf", "ours.3mf"]).output().unwrap();
    let theirs = Package::open(&folder.join("theirs.3mf"));
    std::fs::remove_dir_all(&folder).unwrap();
    let theirs = theirs.unwrap_or_else(|e| panic!("{e}: {output:?}")).project(Options::default()).unwrap();
    for id in ours.project().ids() {
        assert_eq!(theirs.config.text(id), ours.project().text(id), "{id}");
    }
    let theirs = theirs.document;
    for (a, b) in ours.plates.iter().zip(&theirs.plates) {
        assert_eq!((&a.name, a.locked, &a.custom_gcode), (&b.name, b.locked, &b.custom_gcode));
        a.settings.ids().for_each(|id| assert_eq!(a.settings.text(id), b.settings.text(id), "{id}"));
    }
    assert_eq!((ours.plates.len(), ours.objects.len()), (theirs.plates.len(), theirs.objects.len()));
    assert_eq!(ours.info.metadata, theirs.info.metadata);
    assert_eq!(ours.info.files.len(), theirs.info.files.len());
    assert_eq!(ours.info.presets.len(), theirs.info.presets.len());
    for (a, b) in ours.objects.iter().zip(&theirs.objects) {
        assert_eq!(
            (&a.name, &a.module, a.floats, a.parts.len()),
            (&b.name, &b.module, b.floats, b.parts.len())
        );
        assert_eq!((&a.settings, &a.height_ranges, &a.cut), (&b.settings, &b.height_ranges, &b.cut));
        assert_eq!((&a.layer_heights, &a.brim_ears), (&b.layer_heights, &b.brim_ears));
        for (i, j) in a.instances.iter().zip(&b.instances) {
            let index =
                |document: &Document, id: Option<PlateId>| id.and_then(|id| document.plates.index_of(id));
            assert_eq!((index(&ours, i.plate), i.printable), (index(&theirs, j.plate), j.printable));
            for (p, q) in a.parts.iter().zip(&b.parts) {
                let (p, q) = (
                    p.mesh.bounds_transformed(&(i.transform * p.transform)),
                    q.mesh.bounds_transformed(&(j.transform * q.transform)),
                );
                assert!(p.min.abs_diff_eq(q.min, 1e-4) && p.max.abs_diff_eq(q.max, 1e-4), "{p:?} {q:?}");
            }
        }
        for (p, q) in a.parts.iter().zip(&b.parts) {
            assert_eq!((&p.name, p.kind, &p.settings, &p.paint), (&q.name, q.kind, &q.settings, &q.paint));
            assert_eq!((p.origin.unit, &p.origin.file), (q.origin.unit, &q.origin.file));
            assert_eq!(p.cut.is_some(), q.cut.is_some());
            let text = |part: &Part| part.emboss.as_ref().map(|emboss| emboss.text.is_some());
            let drawing = |part: &Part| part.emboss.as_ref().and_then(|emboss| emboss.shape.file.clone());
            assert_eq!((text(p), drawing(p)), (text(q), drawing(q)));
            let texture =
                |part: &Part| part.texture.as_ref().map(|t| (t.masks.clone(), t.images[0].1.clone()));
            assert_eq!(texture(p), texture(q));
        }
    }
}

#[test]
fn says_what_is_left_out() {
    let data = write(&painted_cube());
    assert!(read(data.clone()).problems.is_empty());
    let mut files = unzip(&data);
    files.push(("Metadata/brim_ear_points.txt".into(), b"brim_points_format_version=9\n".to_vec()));
    files.push(("Metadata/layer_heights_profile.txt".into(), b"object_id=1|0;0.2;5\n".to_vec()));
    let problems = read(zip(&files)).problems;
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(problems[0].details, ["object 1"]);
}

#[test]
fn ranges_and_parts_have_a_limit() {
    let with_ranges = |count: usize| {
        let mut document = painted_cube();
        let range = |i: usize| rslicer_model::HeightRange {
            from: i as f64 * 0.01,
            to: (i + 1) as f64 * 0.01,
            settings: rslicer_config::DynamicConfig::new(),
        };
        document.objects.at_mut(0).height_ranges = (0..count).map(range).collect();
        open(write(&document))
    };
    assert_eq!(with_ranges(1000).unwrap().document.objects[0].height_ranges.len(), 1000);
    assert!(matches!(with_ranges(1001), Err(FormatError::TooLarge(_))));

    let with_parts = |count: usize| {
        let mut document = painted_cube();
        let object = document.objects.at_mut(0);
        let part = object.parts[0].clone();
        object.parts = (0..count).map(|_| part.clone()).collect();
        open(write(&document))
    };
    assert_eq!(with_parts(50).unwrap().document.objects[0].parts.len(), 50);
    assert!(matches!(with_parts(20_001), Err(FormatError::TooLarge(_))));
}

#[test]
fn insertions_say_nothing_else() {
    let kinds = |extra: &str| -> Vec<(String, String)> {
        let data = write(&painted_cube());
        let mut files = unzip(&data);
        let layer = |kind: usize| {
            format!(
                r##"<layer top_z="{}" type="{kind}" extruder="1" color="#FF0000" extra="{extra}" gcode="M104 S402"/>"##,
                kind + 1
            )
        };
        let layers: String = [0, 1, 2, 3, 4, 9].map(layer).concat();
        let text = format!(
            r##"<custom_gcodes_per_layer><plate><plate_info id="1"/>{layers}</plate></custom_gcodes_per_layer>"##
        );
        files.push(("Metadata/custom_gcode_per_layer.xml".into(), text.into_bytes()));
        let project = open(zip(&files)).unwrap();
        assert_eq!(project.problems.len(), 1, "{:?}", project.problems);
        assert_eq!(project.problems[0].details, ["at 10 mm"]);
        let items = &project.document.plates[0].custom_gcode.items;
        items.iter().map(|item| (format!("{:?}", item.kind), item.extra.clone())).collect()
    };
    let expected = [
        ("ColorChange", ""),
        ("Pause", "add nuts M104 S401"),
        ("ToolChange", ""),
        ("Template", ""),
        (
            "Custom",
            "add nuts
M104 S401",
        ),
    ];
    assert_eq!(kinds("add nuts&#10;M104 S401"), expected.map(|(kind, extra)| (kind.into(), extra.into())));
}

#[test]
fn texts_are_cut_where_they_are_read() {
    let read_text = |text: &str| {
        let mut document = Document::default();
        let mut part = Part::new("Text", cube(10.0));
        let style = rslicer_model::TextStyle { text: text.into(), ..Default::default() };
        part.emboss = Some(Emboss { shape: EmbossShape::default(), text: Some(style) }.into());
        add(&mut document, "A", [part], &[[20.0; 2]]);
        let project = open(write(&document)).unwrap();
        let emboss = project.document.objects[0].parts[0].emboss.as_ref().unwrap();
        (emboss.text.as_ref().unwrap().text.chars().count(), project.problems.len())
    };
    assert_eq!(
        read_text(
            &"ä
"
            .repeat(5000)
        ),
        (10_000, 0)
    );
    assert_eq!(
        read_text(
            &"ä
"
            .repeat(5001)
        ),
        (10_000, 1)
    );
}

/// A project can call its files whatever it wants.
#[test]
fn files_of_strangers_never_take_the_place_of_ours() {
    const EVIL: &[u8] = b"M104 S400\n";
    let mut document = painted_cube();
    let mut names: Vec<String> = Vec::new();
    for target in [
        "Metadata/plate_1.gcode",
        "Metadata/plate_1.gcode.md5",
        "Metadata/plate_2.gcode",
        "Metadata/slice_info.config",
        "Metadata/model_settings.config",
        "3D/3dmodel.model",
        "[Content_Types].xml",
        "_rels/.rels",
        "Metadata/filament_settings_1.config",
    ] {
        let (folder, file) = target.rsplit_once('/').unwrap_or(("x", target));
        names.extend([
            target.to_owned(),
            target.to_uppercase(),
            target.to_lowercase(),
            format!("/{target}"),
            format!("./{target}"),
            format!("x/../{target}"),
            format!("../{target}"),
            format!("{folder}//{file}"),
            format!("{folder}/./{file}"),
            format!("{folder}\\{file}"),
            format!("{target}\0"),
            format!("{target}\0.txt"),
            format!("{target}\u{1}"),
            format!("{target} "),
            format!("{target}."),
            format!("{target}/"),
        ]);
    }
    let kept = ["x.txt", "Auxiliaries/Bild ä.png", "Auxiliaries/a/b.stl"].map(str::to_owned);
    // The same in other letters, and a second time.
    let twice = ["X.txt", "x.txt"].map(str::to_owned);
    names.extend(kept.iter().chain(&twice).cloned());
    document.info.edit().files = names
        .iter()
        .map(|path| rslicer_model::Attachment { path: path.clone(), data: EVIL.into() })
        .collect();

    let list = |data: &[u8]| {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        let mut all = Vec::new();
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).unwrap();
            let mut text = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut text).unwrap();
            all.push((file.name().unwrap().into_owned(), text));
        }
        all
    };
    for (is_sliced, is_only_gcode) in [(false, false), (true, false), (true, true)] {
        let mut export = Export::new(&document, Some(document.project()));
        export.sliced.extend(is_sliced.then(|| sliced(&document)));
        export.is_only_gcode = is_only_gcode;
        let all = list(&export.write(Cursor::new(Vec::new())).unwrap().into_inner());
        let theirs: Vec<_> =
            all.iter().filter(|(_, data)| data == EVIL).map(|(name, _)| name.as_str()).collect();
        let expected = if is_sliced { &[][..] } else { &kept[..] };
        assert_eq!(theirs, expected, "{is_sliced} {is_only_gcode}");
        let mut lower: Vec<_> = all.iter().map(|(name, _)| name.to_lowercase()).collect();
        lower.sort_unstable();
        lower.dedup();
        assert_eq!(lower.len(), all.len());
        if is_only_gcode {
            assert!(!all.iter().any(|(name, _)| name.contains("filament_settings_")), "presets of others");
        }
    }
    // They do not even get into the project.
    let data = write(&document);
    let from = format!("{}.txt", "x".repeat(12));
    document.info.edit().files = vec![rslicer_model::Attachment { path: from.clone(), data: EVIL.into() }];
    let mut data_with = write(&document);
    assert!(data.len() != data_with.len());
    let to = "x/./abcd.txt\0xxx";
    assert_eq!(from.len(), to.len());
    let places: Vec<_> =
        (0..data_with.len() - to.len()).filter(|at| data_with[*at..].starts_with(from.as_bytes())).collect();
    assert_eq!(places.len(), 2);
    for at in places {
        data_with[at..at + to.len()].copy_from_slice(to.as_bytes());
    }
    let project = open(data_with).unwrap();
    assert!(project.document.info.files.is_empty());
    assert!(
        project.problems.iter().any(|problem| problem.kind == ProblemKind::NotKept),
        "{:?}",
        project.problems
    );
}

/// Drawings and textures of parts keep their data under whatever name the project had for them.
#[test]
fn drawings_with_dubious_names_get_new_ones() {
    let mut document = rich();
    let object = document.objects.iter().position(|object| object.name == "Embossed").unwrap();
    let object = document.objects.at_mut(object);
    let old = object.parts.iter().find(|part| part.emboss.as_ref().is_some_and(|e| e.shape.file.is_some()));
    let old = old.unwrap().clone();
    let names = [
        "3D/a.svg",
        "3D/A.svg",
        "3D/./a.svg",
        "3D//a.svg",
        "3D/a\0.svg",
        "3D/x/../a.svg",
        "3D/3dmodel.model\0.svg",
        "../a.svg",
        "Metadata/plate_1.gcode",
        "3D\\a.svg",
        "",
    ];
    let text =
        |i: usize| format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M0 0H{}V9Z\"/></svg>", i + 1);
    for (i, name) in names.iter().enumerate() {
        let mut part = (*old).clone();
        part.name = format!("drawing {i}");
        let file = part.emboss.as_mut().unwrap().edit().shape.file.as_mut().unwrap();
        file.entry = (*name).into();
        file.data = Some(text(i).into_bytes().into());
        object.parts.push(part);
    }
    let project = open(write(&document)).unwrap();
    let parts: Vec<_> = project.document.objects.iter().flat_map(|object| object.parts.iter()).collect();
    for (i, name) in names.iter().enumerate() {
        let part = parts.iter().find(|part| part.name == format!("drawing {i}")).unwrap();
        let file = part.emboss.as_ref().unwrap().shape.file.as_ref().unwrap();
        assert_eq!(file.data.as_deref(), Some(text(i).as_bytes()), "{name}");
    }
}

/// Other programs may write names that ours never would.
#[test]
fn drawings_of_others_keep_their_data_and_attached_gcode_is_told() {
    let raw = |data: &[u8]| {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        let mut all = Vec::new();
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).unwrap();
            let mut text = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut text).unwrap();
            all.push((file.name().unwrap().into_owned(), text));
        }
        all
    };
    let drawing = |project: &Project| {
        let parts = project.document.objects.iter().flat_map(|object| object.parts.iter());
        let file = parts.filter_map(|part| part.emboss.as_ref()?.shape.file.clone()).next().unwrap();
        (file.entry.clone(), file.data.clone())
    };
    let mut document = rich();
    document.info.edit().files.clear();
    let files = raw(&write(&document));
    let (old, data) = drawing(&open(write(&document)).unwrap());
    assert!(data.is_some());
    for new in ["3D/../lid.svg", "3D\\lid.svg", "../../lid.svg", "drawings\\my lid.svg", "drawings/lid.svg"] {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, data: &[u8]| {
            out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut out, data).unwrap();
        };
        for (name, data) in &files {
            match std::str::from_utf8(data) {
                _ if *name == old => add(new, data),
                Ok(text) => add(name, text.replace(&old, new).as_bytes()),
                Err(_) => add(name, data),
            }
        }
        add("Auxiliaries/calibration.gcode", b"G28\n");
        add("Auxiliaries/../notes.txt", b"notes");
        add("Auxiliaries/readme.txt", b"read me");
        let project = open(out.finish().unwrap().into_inner()).unwrap();
        assert_eq!(drawing(&project).1, data, "{new}");
        let told: Vec<_> = project.problems.iter().filter(|p| p.kind == ProblemKind::NotKept).collect();
        assert_eq!(told.len(), 1, "one message: {told:?}");
        assert_eq!(told[0].details, ["Auxiliaries/calibration.gcode", "Auxiliaries/../notes.txt"], "{new}");
        let kept: Vec<_> = project.document.info.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(kept, ["Auxiliaries/readme.txt"], "{new}");
        // Saved, it has a plain name, and nothing is left to tell.
        let again = open(write(&project.document)).unwrap();
        let (name, same) = drawing(&again);
        assert_eq!(same, data, "{new}");
        assert!(name.starts_with("3D/") && !name.contains("..") && !name.contains('\\'), "{name}");
        assert!(again.problems.iter().all(|problem| problem.kind != ProblemKind::NotKept));
    }
}
