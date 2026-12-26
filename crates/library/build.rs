//! Packs `library/` of this repository.

use std::error::Error;
use std::io::Read;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize()?;
    let folder = root.join("library");
    println!("cargo::rerun-if-changed={}", folder.display());
    let packed = match rslicer_presets::pack::pack(&folder) {
        Ok(packed) => packed,
        Err(error) => {
            println!("cargo::error=the library of presets cannot be packed: {error}");
            return Ok(());
        }
    };
    let out = std::env::var("OUT_DIR")?;
    std::fs::write(Path::new(&out).join("presets.pack"), packed.presets)?;
    std::fs::write(Path::new(&out).join("assets.pack"), packed.assets)?;
    let names = std::fs::read(folder.join("interop/orca.toml"))?;
    let mut packed = Vec::new();
    // The largest window makes no difference for two megabytes of similar lines.
    brotli::CompressorReader::new(&*names, 1 << 16, 11, 22).read_to_end(&mut packed)?;
    std::fs::write(Path::new(&out).join("orca.toml.br"), packed)?;
    Ok(())
}
