//! The official library of presets, as it was when the program was built. It is `library/` in this repository, packed by
//! the build script of this crate. That is a crate of its own because only here `rslicer-presets` is needed to build.

use std::io::Read;
use std::sync::{Arc, OnceLock};

use rslicer_presets::Library;

const PRESETS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/presets.pack"));

fn presets() -> Library {
    Library::from_pack(PRESETS).expect("it was packed by the version that reads it")
}

/// The presets alone, for programs that show no pictures. Its index is read once.
pub fn official() -> Arc<Library> {
    static LIBRARY: OnceLock<Arc<Library>> = OnceLock::new();
    LIBRARY.get_or_init(|| Arc::new(presets())).clone()
}

/// The presets with the pictures and bed models that they name. Programs that never call this do not contain those files.
pub fn official_with_assets() -> Arc<Library> {
    static LIBRARY: OnceLock<Arc<Library>> = OnceLock::new();
    let open = || {
        let assets = include_bytes!(concat!(env!("OUT_DIR"), "/assets.pack"));
        let library = presets().with_assets(&assets[..]);
        Arc::new(library.expect("it was packed by the version that reads it"))
    };
    LIBRARY.get_or_init(open).clone()
}

/// What printers of Bambu Lab call filaments (`GFA00`), with the ids that Orca has for them in projects (`OFoiVqVM`).
///
// Orca: resources/printers/bambu_filament_ids.json
pub fn bambu_filament_ids() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../data/bambu_filament_ids.tsv").lines().filter_map(|line| {
        let mut fields = line.split('\t');
        Some((fields.next()?, fields.next()?))
    })
}

/// The text of `interop/orca.toml`: what OrcaSlicer calls these presets. It is unpacked each time, because it is large and
/// only needed to open and save files of that program.
pub fn orca_names() -> String {
    let packed = include_bytes!(concat!(env!("OUT_DIR"), "/orca.toml.br"));
    let mut text = String::new();
    let mut reader = brotli_decompressor::Decompressor::new(&packed[..], 1 << 16);
    reader.read_to_string(&mut text).expect("it was packed when the program was built");
    text
}
