//! The official library of presets, as it was when the program was built. It is `library/` in this repository, packed by
//! the build script of this crate. That is a crate of its own because only here `rslicer-presets` is needed to build.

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
