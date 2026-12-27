//! Proves that a small file cannot make a reader use much memory, by counting every allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::Instant;

use rslicer_formats::threemf::Package;
use rslicer_formats::{Format, Options, read_scene};
use rslicer_mesh::Monitor;
use rslicer_presets::Libraries;
use zip::write::SimpleFileOptions;

struct Counter;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// What this thread has not told the others yet. Otherwise they would mostly wait for each other to count.
    static OWN: Cell<isize> = const { Cell::new(0) };
}

fn count(change: isize) {
    let change = OWN.try_with(|own| {
        let sum = own.get() + change;
        let is_much = sum.unsigned_abs() >= 64 << 10;
        own.set(if is_much { 0 } else { sum });
        if is_much { sum } else { 0 }
    });
    // Threads that are ending do not count.
    if let Ok(change) = change
        && change != 0
    {
        PEAK.fetch_max(LIVE.fetch_add(change, Relaxed) + change, Relaxed);
    }
}

// SAFETY: everything is passed on to the allocator of the system as it is.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        // SAFETY: the caller keeps the rules of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        // SAFETY: the caller keeps the rules of `dealloc`.
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size as isize);
        count(-(layout.size() as isize));
        // SAFETY: the caller keeps the rules of `realloc`.
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTER: Counter = Counter;

/// A small file, in bytes.
const SMALL: usize = 2 << 20;
/// What reading it may take.
const MOST: usize = 600 << 20;

/// Packs files, each with a start, something that repeats and an end.
fn zip(files: &[(&str, &str, &str, usize, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, start, middle, count, end) in files {
        zip.start_file(*name, SimpleFileOptions::default().large_file(true)).unwrap();
        zip.write_all(start.as_bytes()).unwrap();
        let block = middle.repeat((1 << 20) / middle.len().max(1) + 1);
        let mut left = middle.len() * count;
        while left > 0 {
            let size = left.min(block.len() / middle.len() * middle.len());
            zip.write_all(&block.as_bytes()[..size]).unwrap();
            left -= size;
        }
        zip.write_all(end.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

const MODEL: &str = "3D/3dmodel.model";
const HEAD: &str =
    "<model unit=\"millimeter\"><metadata name=\"Application\">BambuStudio-02.00.00.00</metadata><resources>";
const CUBE: &str = "<object id=\"1\"><mesh><vertices><vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"9\" y=\"0\" z=\"0\"/>\
    <vertex x=\"0\" y=\"9\" z=\"0\"/><vertex x=\"0\" y=\"0\" z=\"9\"/></vertices><triangles>\
    <triangle v1=\"0\" v2=\"2\" v3=\"1\"/><triangle v1=\"0\" v2=\"1\" v3=\"3\"/><triangle v1=\"0\" v2=\"3\" v3=\"2\"/>\
    <triangle v1=\"1\" v2=\"2\" v3=\"3\" paint_color=\"8\"/></triangles></mesh></object>";
const TAIL: &str = "</resources><build><item objectid=\"1\"/></build></model>";

const BUILD_2: &str = "</components></object></resources><build><item objectid=\"2\"/></build></model>";

/// A project with a file that repeats something.
fn with(name: &str, start: &str, middle: &str, count: usize, end: &str) -> Vec<u8> {
    zip(&[(MODEL, &format!("{HEAD}{CUBE}{TAIL}"), "", 0, ""), (name, start, middle, count, end)])
}

fn model(start: &str, middle: &str, count: usize, end: &str) -> Vec<u8> {
    zip(&[(MODEL, start, middle, count, end)])
}

/// Many files of a package that share their data.
fn overlapping() -> Vec<u8> {
    let whole = with("Metadata/a", "", "a", 60 << 20, "");
    let end = whole.len() - 22;
    let number = |at: usize| u32::from_le_bytes(whole[at..at + 4].try_into().unwrap()) as usize;
    let (size, start) = (number(end + 12), number(end + 16));
    let short = |at: usize| u16::from_le_bytes([whole[at], whole[at + 1]]) as usize;
    let first = 46 + short(start + 28) + short(start + 30) + short(start + 32);
    let mut out = whole[..start + first].to_vec();
    let entry = &whole[start + first..start + size];
    for index in 0..1000 {
        let mut entry = entry.to_vec();
        // Names of the same length as `Metadata/a`.
        entry[46..56].copy_from_slice(format!("Meta/{index:05}").as_bytes());
        out.extend(entry);
    }
    let length = out.len() - start;
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(1001u16.to_le_bytes());
    out.extend(1001u16.to_le_bytes());
    out.extend((length as u32).to_le_bytes());
    out.extend((start as u32).to_le_bytes());
    out.extend([0, 0]);
    out
}

/// A project with more copies of presets than any needs.
fn copies(rest: &str) -> Vec<u8> {
    let of_kind = |kind: &str, id: usize| {
        format!("schema=1\nkind=\"{kind}\"\nid=\"a{id}\"\nname=\"A\"\nextends=\"a{}\"\n{rest}", id + 1)
    };
    let setup = "schema=1\nprinter.preset=\"my:a0\"\nprocess.preset=\"my:a0\"\nfilaments=[]\n[[filaments]]\n";
    let setup = setup.replace("filaments=[]\n", "") + "preset=\"my:a0\"\n";
    let mut files = vec![
        (MODEL.to_owned(), format!("{HEAD}{CUBE}{TAIL}")),
        ("Metadata/rslicer/setup.toml".into(), setup),
    ];
    for index in 0..5000 {
        let name = format!("Metadata/rslicer/presets/my/{index}.toml");
        files.push((name, of_kind(["printer", "process", "filament"][index % 3], index / 3)));
    }
    let files: Vec<_> = files.iter().map(|(name, text)| (name.as_str(), text.as_str(), "", 0, "")).collect();
    zip(&files)
}

fn projects() -> Vec<(&'static str, Vec<u8>)> {
    const GB: usize = 1 << 30;
    let settings = "Metadata/model_settings.config";
    let (setup, changes) = ("Metadata/rslicer/setup.toml", "Metadata/rslicer/overrides.toml");
    let vertex = "<vertex x=\"0\" y=\"0\" z=\"0\"/>";
    let mesh = format!("{HEAD}<object id=\"1\"><mesh><vertices>");
    // Objects of ten others each.
    let mut nested = format!("{HEAD}{CUBE}");
    for id in 2..12 {
        let inner = format!("<component objectid=\"{}\"/>", id - 1).repeat(10);
        nested += &format!("<object id=\"{id}\"><components>{inner}</components></object>");
    }
    nested += "</resources><build><item objectid=\"11\"/></build></model>";
    // Parts that all share a painted mesh.
    let many = format!("{HEAD}{CUBE}<object id=\"2\"><components>");
    let painted = "<triangle v1=\"1\" v2=\"2\" v3=\"3\" paint_color=\"8\"/>".repeat(200_000);
    let shared = CUBE.replace("<triangles>", &format!("<triangles>{painted}"));
    let split = "<part firstid=\"0\" lastid=\"200003\"/>";
    let nothing = "</vertices></mesh></object></resources></model>";
    vec![
        ("spaces", model(HEAD, " ", 3 * GB, "")),
        ("text", model("<model><metadata name=\"a\">", "a", 3 * GB, "")),
        ("a tag", model("<model a=\"", "a", 3 * GB, "\">")),
        ("vertices", model(&mesh, vertex, GB / vertex.len(), nothing)),
        ("vertices within limits", model(&mesh, vertex, (100 << 20) / vertex.len(), nothing)),
        ("depth", model("", "<a>", 1 << 20, "")),
        ("components of components", model(&nested, "", 0, "")),
        (
            "components",
            model(
                &many,
                "<component objectid=\"1\"/>",
                4 << 20,
                "</components></object></resources></model>",
            ),
        ),
        (
            "items",
            model(
                &format!("{HEAD}{CUBE}</resources><build>"),
                "<item objectid=\"1\"/>",
                4 << 20,
                "</build></model>",
            ),
        ),
        (
            "items of others",
            model(
                "<model><resources>",
                "",
                0,
                &format!(
                    "{CUBE}</resources><build>{}</build></model>",
                    "<item objectid=\"1\"/>".repeat(3 << 20)
                ),
            ),
        ),
        ("objects", model("<model><resources>", "<object/>", 10 << 20, "")),
        ("metadata", model("<model>", "<metadata name=\"\"/>", 6 << 20, "</model>")),
        ("elements of settings", with(settings, "<config>", "<a/>", 30 << 20, "</config>")),
        (
            "elements of settings within limits",
            with(settings, "<config>", "<a b=\"\"/>", 1 << 20, "</config>"),
        ),
        ("depth of settings", with(settings, "", "<a>", 1 << 20, "")),
        ("plates", with(settings, "<config>", "<plate/>", 1 << 20, "</config>")),
        ("project settings", with("Metadata/project_settings.config", "{\"a\":[", "[],", 300 << 20, "[]]}")),
        (
            "project settings within limits",
            with("Metadata/project_settings.config", "{\"a\":[", "[],", 10 << 20, "[]]}"),
        ),
        (
            "list of settings",
            with("Metadata/project_settings.config", "{\"filament_colour\":[", "\"\",", 10 << 20, "\"\"]}"),
        ),
        ("depth of project settings", with("Metadata/project_settings.config", "", "[", 10 << 20, "")),
        ("layer heights", with("Metadata/layer_heights_profile.txt", "object_id=1|", "0;", 200 << 20, "0")),
        (
            "layer heights within limits",
            with("Metadata/layer_heights_profile.txt", "object_id=1|", "0;", 15 << 20, "0"),
        ),
        ("tables of presets", with(setup, "", "[[a]]\n", 200 << 20, "")),
        ("tables of presets within limits", with(setup, "", "[[a]]\n", (1 << 20) / 6, "")),
        ("list of presets", with(setup, "a=[", "{},", (1 << 20) / 3 - 2, "]")),
        ("depth of presets", with(setup, "", "a.", (1 << 20) / 2 - 2, "a=1")),
        ("depth of tables", with(setup, "[", "a.", (1 << 20) / 2 - 2, "a]")),
        ("depth of lists", with(setup, "a=", "[", (1 << 20) - 9, "")),
        ("changes", with(changes, "schema=1\n", "[[object]]\n", 150_000, "")),
        (
            "changes of a part",
            with(changes, "schema=1\n[[object]]\nnumber=1\n", "[[object.part]]\n", 100_000, ""),
        ),
        ("list of changes", with(changes, "schema=1\na=[", "0,", (1 << 19) - 9, "]")),
        ("depth of changes", with(changes, "schema=1\n", "a.", (1 << 19) - 9, "a=1")),
        ("copies of presets", copies("")),
        ("copies of presets with tables", copies(&"[[a]]\n".repeat(40_000))),
        ("copies of presets with depth", copies(&format!("{}a=1", "a.".repeat(60_000)))),
        ("attachment", with("Auxiliaries/a", "", "a", 3 * GB, "")),
        ("files with the same data", overlapping()),
        (
            "many painted parts",
            model(
                &format!(
                    "{HEAD}{}<object id=\"2\"><components>",
                    shared.replace("paint_color", "paint_texture_1")
                ),
                "<component objectid=\"1\"/>",
                100_000,
                BUILD_2,
            ),
        ),
        (
            "many colored parts",
            model(
                &format!(
                    "{HEAD}<colorgroup id=\"9\"><color color=\"#FF0000\"/><color color=\"#00FF00\"/></colorgroup>{}\
                     <object id=\"2\"><components>",
                    shared.replace("paint_color=\"8\"", "pid=\"9\" p1=\"1\""),
                ),
                "<component objectid=\"1\"/>",
                100_000,
                BUILD_2,
            ),
        ),
        (
            "parts with the same triangles",
            zip(&[
                (MODEL, &format!("{HEAD}{shared}{TAIL}"), "", 0, ""),
                (settings, "<config><object id=\"1\">", split, 20_000, "</object></config>"),
            ]),
        ),
    ]
}

fn models() -> Vec<(&'static str, Vec<u8>, Format)> {
    let header =
        |rest: &str| format!("ply\nformat binary_little_endian 1.0\n{rest}end_header\n").into_bytes();
    let place = "property uchar x\nproperty uchar y\nproperty uchar z\n";
    let mut stl = vec![0; 84];
    stl[80..].fill(0xff);
    let mut polygon = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf".to_vec();
    polygon.extend(b" 1 2 3".repeat(SMALL / 6 - 10));
    let mut points = b"v 0 0 0\nv 1 0 0\nv 0 1 0\n".to_vec();
    points.extend(b"f 1 2 3\n".repeat(SMALL / 8 - 10));
    let mut names = b"v 0 0 0\nv 1 0 0\nv 0 1 0\n".to_vec();
    (0..100_000).for_each(|i| names.extend(format!("usemtl {i}\nf 1 2 3\n").bytes()));

    let mut image = Vec::new();
    let plain = image::RgbImage::new(8000, 8000);
    plain.write_to(&mut Cursor::new(&mut image), image::ImageFormat::Png).unwrap();
    // Everything refers to the same data.
    let positions = [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].map(f32::to_le_bytes).concat();
    let mut binary = positions.repeat(20_000);
    let image_at = binary.len();
    binary.extend(&image);
    let gltf = |meshes: usize, primitives: usize, images: usize, nodes: usize| {
        let list = |item: &str, count: usize| vec![item; count].join(",");
        let primitive = "{\"attributes\":{\"POSITION\":0},\"material\":0}";
        let mesh = format!("{{\"primitives\":[{}]}}", list(primitive, primitives));
        let node = (0..nodes).map(|i| format!("{{\"mesh\":{}}}", i % meshes)).collect::<Vec<_>>().join(",");
        let json = format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"nodes\":[{node}],\"meshes\":[{}],\"images\":[{}],\
             \"textures\":[{{\"source\":0}}],\
             \"materials\":[{{\"pbrMetallicRoughness\":{{\"baseColorTexture\":{{\"index\":0}}}}}}],\
             \"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":60000,\"type\":\"VEC3\"}}],\
             \"bufferViews\":[{{\"buffer\":0,\"byteLength\":{image_at}}},\
             {{\"buffer\":0,\"byteOffset\":{image_at},\"byteLength\":{}}}],\"buffers\":[{{}}]}}",
            list(&mesh, meshes),
            list("{\"bufferView\":1}", images),
            image.len(),
        );
        let mut out = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        out.extend((json.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(json.bytes());
        out.extend((binary.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(&binary);
        out
    };
    let mut draco = Vec::new();
    rslicer_formats::write_drc(&rslicer_mesh::shapes::cuboid(1.0, 1.0, 1.0), 0, &mut draco).unwrap();
    // The numbers of faces and points come first.
    let mut huge = draco.clone();
    huge.splice(12..13, [0xff, 0xff, 0xff, 0x7f]);
    // The same compressed mesh over and over.
    let mut packed = Vec::new();
    rslicer_formats::write_drc(&rslicer_mesh::shapes::sphere(10.0, 300), 0, &mut packed).unwrap();
    let primitive = "{\"attributes\":{\"POSITION\":0},\"extensions\":{\"KHR_draco_mesh_compression\":\
        {\"bufferView\":0,\"attributes\":{\"POSITION\":0}}}}";
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{}]}}],\
         \"accessors\":[{{\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}}],\
         \"bufferViews\":[{{\"buffer\":0,\"byteLength\":{}}}],\"buffers\":[{{}}]}}",
        vec![primitive; 5000].join(","),
        packed.len(),
    );
    let mut repeated = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
    repeated.extend((json.len() as u32).to_le_bytes());
    repeated.extend(b"JSON");
    repeated.extend(json.bytes());
    repeated.extend((packed.len() as u32).to_le_bytes());
    repeated.extend(b"BIN\0");
    repeated.extend(&packed);
    let svg = |body: &str| format!("<svg xmlns='http://www.w3.org/2000/svg'>{body}</svg>").into_bytes();
    let gz = |start: &str, middle: &str, count: usize| {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(start.as_bytes()).unwrap();
        (0..count).for_each(|_| gz.write_all(middle.as_bytes()).unwrap());
        gz.write_all(b"</svg>").unwrap();
        gz.finish().unwrap()
    };
    let start = "<svg xmlns='http://www.w3.org/2000/svg'>";
    let amf = |middle: &str, count: usize| zip(&[("a.amf", "<amf>", middle, count, "</amf>")]);
    vec![
        ("count of triangles", stl, Format::Stl),
        ("polygon", polygon, Format::Obj),
        ("triangles", points, Format::Obj),
        ("materials", names, Format::Obj),
        ("count of vertices", header(&format!("element vertex 99999999999\n{place}")), Format::Ply),
        (
            "list",
            [header("element face 9\nproperty list uint uchar vertex_indices\n"), vec![0xff; 99]].concat(),
            Format::Ply,
        ),
        ("primitives", gltf(1, 20_000, 1, 1), Format::Gltf),
        ("meshes", gltf(2000, 5, 1, 2000), Format::Gltf),
        ("images", gltf(1, 1, 1000, 1), Format::Gltf),
        ("nodes", gltf(1, 10, 1, 50_000), Format::Gltf),
        ("primitives of Draco", repeated, Format::Gltf),
        ("counts of Draco", huge, Format::Draco),
        ("volumes", amf("<object id=''><mesh><volume/></mesh></object>", 4 << 20), Format::Amf),
        ("copies", amf("<instance objectid=''/>", 9 << 20), Format::Amf),
        ("spaces of AMF", amf(" ", 3 << 30), Format::Amf),
        ("depth of AMF", amf("<a>", 9 << 20), Format::Amf),
        ("spaces of SVG", gz(start, &" ".repeat(1 << 20), 2000), Format::Svg),
        ("groups", gz(start, "<g/>", 2 << 20), Format::Svg),
        ("groups within limits", gz(start, &"<path d='M0 0H1V1Z'/>".repeat(1000), 90), Format::Svg),
        ("dashes", svg("<path d='M0 0H9000V9000H0Z' stroke='red' stroke-dasharray='0.00001'/>"), Format::Svg),
        (
            "lines",
            svg(&format!(
                "<path d='M0 0{}'/>",
                (0..100_000).map(|i| format!(" {} {}", i * 7919 % 1009, i % 2 * 999)).collect::<String>()
            )),
            Format::Svg,
        ),
        (
            "bars",
            svg(&(0..20_000)
                .map(|i| format!("<path d='M{i} 0V9000' stroke='red'/><path d='M0 {i}H9000' stroke='red'/>"))
                .collect::<String>()),
            Format::Svg,
        ),
        (
            "clip paths",
            svg(&format!(
                "<clipPath id='a'>{0}</clipPath><g clip-path='url(#a)'>{0}</g>",
                (0..4000).map(|i| format!("<path d='M{i} 0h.5V9000h-.5Z'/>")).collect::<String>()
            )),
            Format::Svg,
        ),
        (
            "copies of copies",
            svg(&format!(
                "<g id='a0'><path d='M0 0H1V1Z'/></g>{}",
                (1..12)
                    .map(|i| format!("<g id='a{i}'>{}</g>", format!("<use href='#a{}'/>", i - 1).repeat(10)))
                    .collect::<String>()
            )),
            Format::Svg,
        ),
        (
            "entities",
            format!(
                "<!DOCTYPE svg [<!ENTITY a0 '<g/>'>{}]><svg xmlns='http://www.w3.org/2000/svg'>&a12;</svg>",
                (1..13)
                    .map(|i| format!("<!ENTITY a{i} '{}'>", format!("&a{};", i - 1).repeat(10)))
                    .collect::<String>()
            )
            .into_bytes(),
            Format::Svg,
        ),
        ("curves", svg(&format!("<path d='M0 0{}'/>", "a9000 9000 0 1 0 1 1".repeat(20_000))), Format::Svg),
    ]
}

/// One test, as others at the same time would count too.
#[test]
fn small_files_need_little_memory() {
    let check = |name: &str, data: Vec<u8>, read: &dyn Fn(Vec<u8>) -> String| {
        assert!(data.len() < 2 * SMALL + (3 << 20), "{name} is not small: {}", data.len());
        let size = data.len();
        let (before, start) = (LIVE.load(Relaxed), Instant::now());
        PEAK.store(before, Relaxed);
        let result = read(data);
        let peak = (PEAK.load(Relaxed) - before) as usize;
        println!("{name}: {} KB, {} MB, {:.0?}: {result:.90}", size >> 10, peak >> 20, start.elapsed());
        assert!(peak < MOST, "{name}: {} MB", peak >> 20);
        assert!(start.elapsed().as_secs() < 120, "{name} takes too long");
    };
    let only = std::env::var("ONLY").unwrap_or_default();
    for (name, data) in projects().into_iter().filter(|(name, _)| name.contains(&only)) {
        check(
            name,
            data,
            &|data| match Package::new(data, "a").and_then(|p| p.project(Default::default())) {
                Ok(project) => {
                    // The settings of a project stand in for presets that are missing.
                    let presets = project.open_presets(&Libraries::new()).map(|opened| match opened {
                        Ok(opened) => format!("{} presets", opened.presets.len()),
                        Err(error) => error.to_string(),
                    });
                    format!("{} objects, {presets:?}", project.document.objects.len())
                }
                Err(error) => error.to_string(),
            },
        );
    }
    for (name, data, format) in models().into_iter().filter(|(name, ..)| name.contains(&only)) {
        check(name, data, &|data| match read_scene(&data, format, "a", None, Options::default()) {
            Ok(scene) => {
                let count = scene.objects.iter().map(|o| o.triangles()).sum::<usize>();
                let colors = scene.palette(16, 0.1, Monitor::NONE).map(|palette| palette.colors.len());
                format!("{count} triangles, colors: {colors:?}")
            }
            Err(error) => error.to_string(),
        });
    }
}
