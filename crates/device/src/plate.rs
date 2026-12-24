//! Takes the G-code of one plate out of a `.gcode.3mf` bundle.

use std::io::{Read, Write};
use std::path::Path;

use tempfile::NamedTempFile;

use crate::error::{Error, Result};
use crate::transfer::Transfer;

/// Protects the disk from a crafted archive. No printer takes larger files.
const MAX_GCODE: u64 = 8 << 30;

/// Unpacks `Metadata/plate_N.gcode` to a temporary file. When the bundle has a single plate, that one is taken
/// whatever its number, because a sliced plate can be exported on its own.
pub(crate) async fn extract(bundle: &Path, plate: Option<u32>, transfer: &Transfer) -> Result<NamedTempFile> {
    let (bundle, transfer) = (bundle.to_owned(), transfer.clone());
    blocking(move || unpack(&bundle, plate, &transfer)).await
}

/// The name of the plate's G-code inside the bundle, for printers that unpack it themselves.
pub(crate) async fn member(bundle: &Path, plate: Option<u32>) -> Result<String> {
    let bundle = bundle.to_owned();
    blocking(move || open(&bundle, plate).map(|(_, name)| name)).await
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|error| Error::File(std::io::Error::other(error)))?
}

fn invalid(error: zip::result::ZipError) -> Error {
    Error::File(std::io::Error::other(error))
}

type Archive = zip::ZipArchive<std::io::BufReader<std::fs::File>>;

fn open(bundle: &Path, plate: Option<u32>) -> Result<(Archive, String)> {
    let source = std::io::BufReader::new(std::fs::File::open(bundle).map_err(Error::File)?);
    let archive = zip::ZipArchive::new(source).map_err(invalid)?;
    let plates: Vec<String> = archive
        .file_names()
        .filter_map(|name| name.ok())
        .filter(|name| name.starts_with("Metadata/plate_") && name.ends_with(".gcode"))
        .map(|name| name.into_owned())
        .collect();
    let plate = plate.unwrap_or(0) + 1;
    let wanted = format!("Metadata/plate_{plate}.gcode");
    let name = match plates.as_slice() {
        plates if plates.contains(&wanted) => wanted,
        [only] => only.clone(),
        _ => return Err(Error::InvalidConfig(format!("plate {plate} has not been sliced"))),
    };
    Ok((archive, name))
}

fn unpack(bundle: &Path, plate: Option<u32>, transfer: &Transfer) -> Result<NamedTempFile> {
    let (mut archive, name) = open(bundle, plate)?;
    let mut entry = archive.by_name(&name).map_err(invalid)?.take(MAX_GCODE);
    let mut target = tempfile::Builder::new().suffix(".gcode").tempfile().map_err(Error::File)?;
    let mut buffer = vec![0; 256 << 10];
    loop {
        if transfer.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let read = entry.read(&mut buffer).map_err(Error::File)?;
        if read == 0 {
            return Ok(target);
        }
        target.write_all(&buffer[..read]).map_err(Error::File)?;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn write_bundle(path: &Path, plates: &[(u32, &str)]) {
        let mut archive = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options =
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (plate, text) in plates {
            archive.start_file(format!("Metadata/plate_{plate}.gcode"), options).unwrap();
            archive.write_all(text.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
    }

    #[tokio::test]
    async fn plates_are_found_by_number_or_when_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.3mf");
        let read = async |plate| -> Result<String> {
            let file = extract(&path, plate, &Transfer::new()).await?;
            Ok(std::fs::read_to_string(file.path()).unwrap())
        };
        write_bundle(&path, &[(1, "one"), (2, "two")]);
        assert_eq!(read(Some(1)).await.unwrap(), "two");
        assert_eq!(read(None).await.unwrap(), "one");
        assert!(matches!(read(Some(2)).await, Err(Error::InvalidConfig(_))));
        write_bundle(&path, &[(3, "three")]);
        assert_eq!(read(Some(0)).await.unwrap(), "three");
        std::fs::write(&path, "no archive").unwrap();
        assert!(matches!(read(None).await, Err(Error::File(_))));
    }
}
