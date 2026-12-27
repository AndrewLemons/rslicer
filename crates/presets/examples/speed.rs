//! Measures opening and resolving with a made-up library of 2,500 presets, and the memory that stays in use.
//!
//! `tools/capped.py --gb 4 --seconds 120 cargo run --profile fast -p rslicer-presets --example speed`

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rslicer_config::{Lookup, keys};
use rslicer_presets::check::check_library;
use rslicer_presets::pack::{Quality, pack, presets};
use rslicer_presets::sources::Sources;
use rslicer_presets::{Kind, Libraries, Library, Setup};

/// Counts the bytes in use.
struct Counting;

static IN_USE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: everything is passed on to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        IN_USE.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `memory` came from `alloc` above.
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const BRANDS: usize = 50;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = tempfile::tempdir()?;
    write(folder.path())?;

    let (time, library) = best(5, || Library::open_folder(folder.path()));
    let library = library?;
    println!("open a folder of {} presets: {time:.2?}", library.entries().len());
    let start = Instant::now();
    let packed = pack(folder.path(), Quality::Small)?.presets;
    println!("pack: {:.2?}, {} kB", start.elapsed(), packed.len() / 1000);
    let (time, fast) = best(5, || presets(&library, Quality::Fast));
    let fast = fast?;
    let opened = best(20, || Library::from_pack(fast.clone())).0;
    println!("pack fast: {time:.2?}, {} kB, open: {opened:.2?}", fast.len() / 1000);
    let start = Instant::now();
    let findings = check_library(folder.path(), &Libraries::new())?;
    println!("check: {:.2?}, {} findings", start.elapsed(), findings.len());

    let data = tempfile::tempdir()?;
    let sources = Sources::open(data.path(), None)?;
    std::fs::rename(folder.path(), sources.own_folder())?;
    let (time, _) = best(5, || sources.disk_state());
    println!("whether the folder changed: {time:.2?}");

    let packed: &'static [u8] = packed.leak();
    let before = IN_USE.load(Ordering::Relaxed);
    let start = Instant::now();
    let library = Library::from_pack(packed);
    let first = start.elapsed();
    let index = IN_USE.load(Ordering::Relaxed) - before;
    let (time, _) = best(20, || Library::from_pack(packed));
    println!(
        "open the pack: {first:.2?} the first time, {time:.2?} after that, {:.2} MB in use",
        index as f64 / 1e6
    );

    let mut libraries = Libraries::new();
    libraries.insert(library?);
    let printers: Vec<_> =
        libraries.all(Kind::Printer).filter(|p| !p.entry().is_abstract).map(|p| p.key()).collect();
    let facts = libraries.facts(&printers[7], None)?;
    let filaments: Vec<_> = libraries.all(Kind::Filament).map(|one| one.key()).collect();
    let resolve_all = || {
        let resolve = |key| libraries.chain(Kind::Filament, key).map(|chain| chain.resolve(&facts).len());
        filaments.iter().map(resolve).sum::<Result<usize, _>>()
    };
    let start = Instant::now();
    let count = resolve_all()?;
    let first = start.elapsed() / filaments.len() as u32;
    let (again, _) = best(5, resolve_all);
    println!(
        "resolve a filament: {first:.2?} the first time, {:.2?} after that, {} settings",
        again / filaments.len() as u32,
        count / filaments.len()
    );
    let all = IN_USE.load(Ordering::Relaxed) - before;
    println!("with all {} filaments loaded: {:.2} MB in use", filaments.len(), all as f64 / 1e6);

    let chain = libraries.chain(Kind::Filament, &filaments[100])?;
    let eight: Vec<_> = (1..=8).map(|i| facts.clone().with_nozzle(f64::from(i) / 5.0)).collect();
    println!("resolve for 8 nozzles: {:.2?}", best(1000, || chain.resolve_each(&eight)).0);
    println!(
        "list what fits a printer: {:.2?}",
        best(50, || libraries.offered(Kind::Filament, &facts).count()).0
    );
    println!(
        "search: {:.2?}",
        best(50, || libraries.search(Kind::Filament, "brand-3 petg", Some(&facts)).count()).0
    );
    let process = libraries.all(Kind::Process).nth(1).expect("there are 500").key();
    for count in [1, 4, 16] {
        let mut setup =
            Setup::new(printers[7].clone(), process.clone(), filaments[1..=count].iter().cloned());
        let (first, composition) = best(20, || libraries.compose(&setup));
        setup.project.set(
            keys::PROJECT_FLUSH_VOLUMES,
            composition?.config.get_or_default(keys::PROJECT_FLUSH_VOLUMES),
        );
        let again = best(20, || libraries.compose(&setup)).0;
        println!("compose with {count} filaments: {first:.2?}, {again:.2?} with known flush volumes");
    }
    Ok(())
}

fn best<T>(times: usize, mut run: impl FnMut() -> T) -> (Duration, T) {
    let mut timed = || {
        let start = Instant::now();
        let result = run();
        (start.elapsed(), result)
    };
    let mut best = timed();
    for _ in 1..times {
        let next = timed();
        best = (best.0.min(next.0), next.1);
    }
    best
}

/// 500 printers, 1,500 filaments and 500 processes, each with about 60 settings in all with what they extend.
fn write(folder: &Path) -> std::io::Result<()> {
    let manifest = "schema = 1\nid = \"test\"\nname = \"Test\"\nversion = \"1\"\n";
    std::fs::write(folder.join("library.toml"), manifest)?;
    for (kind, folder_name, per_brand) in
        [(Kind::Printer, "printers", 10), (Kind::Filament, "filaments", 30), (Kind::Process, "processes", 10)]
    {
        for brand in 0..BRANDS {
            let folder = folder.join(format!("{folder_name}/brand-{brand}"));
            std::fs::create_dir_all(&folder)?;
            std::fs::write(folder.join("base.toml"), preset(kind, brand, None))?;
            for item in 1..per_brand {
                std::fs::write(folder.join(format!("item-{item}.toml")), preset(kind, brand, Some(item)))?;
            }
        }
    }
    Ok(())
}

fn preset(kind: Kind, brand: usize, item: Option<usize>) -> String {
    let id = item.map_or("base".into(), |item| format!("item-{item}"));
    let mut text = format!(
        "schema = 1\nkind = \"{kind}\"\nid = \"brand-{brand}/{id}\"\nname = \"Thing {brand} {id}\"\n"
    );
    match item {
        None => text += "abstract = true\n",
        Some(_) => {
            _ = write!(
                text,
                "extends = \"brand-{brand}/base\"\ndescription = \"Made up to measure how long things take.\"\n"
            );
        }
    }
    if kind == Kind::Printer {
        text += "\n[printer]\nnozzles = [0.2, 0.4, 0.6]\ndefault_nozzle = 0.4\ntags = [\"ams\"]\n";
    } else if item.is_some() {
        _ = write!(text, "\n[for]\nprinter = \"brand-{brand}/base\"\n");
    }
    // Bases state much, the others little, with other numbers.
    let (skip, step) = if item.is_some() { (brand % 5, 7) } else { (0, 2) };
    let numbers = kind.settings().filter_map(|id| {
        let value = rslicer_config::file_value::encode(id, id.default_value()).ok()?;
        let (low, high) = id.def().limits();
        let own =
            value.as_float().or(value.as_integer().map(|v| v as f64))? + (brand + item.unwrap_or(0)) as f64;
        (own > low && own < high).then_some((id, own))
    });
    let numbers: Vec<_> = numbers.skip(skip).step_by(step).take(50).collect();
    text += "\n[settings]\n";
    for (id, value) in &numbers {
        _ = writeln!(text, "{} = {value}", id.name());
    }
    if kind == Kind::Filament {
        let material = ["PLA", "PETG", "ABS"][item.unwrap_or(0) % 3];
        _ = write!(text, "material.type = \"{material}\"\nmaterial.vendor = \"Brand {brand}\"\n");
        text += "gcode.filament_start = '''\n; filament start G-code\nM106 P3 S0\n'''\n";
    }
    for nozzle in ["0.2", "0.6"] {
        _ = write!(text, "\n[[when]]\nnozzle = {nozzle}\n[when.settings]\n");
        for (id, value) in numbers.iter().take(3) {
            _ = writeln!(text, "{} = {}", id.name(), value + 0.5 * f64::from(u8::from(value.fract() != 0.0)));
        }
    }
    text
}
