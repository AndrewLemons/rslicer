//! Sliced plates in the form in which printers take them.

use std::fs::File;
use std::path::{Path, PathBuf};

use rslicer_engine::package::{PackageError, PackedPlate, save_package};
use rslicer_mesh::Monitor;
use tempfile::TempDir;

use super::{EngineError, JobCtx, Scripting, SliceRequest, Sliced, open};

/// A file that was made to be sent, in a folder that goes with it.
#[derive(Debug)]
pub struct Parcel {
    pub folder: TempDir,
    pub file: PathBuf,
}

/// Writes a plate as plain G-code, or with `is_bundle` as `.gcode.3mf` with everything that printers of Bambu Lab show
/// and check.
pub fn pack(
    job: &SliceRequest,
    sliced: &Sliced,
    thumbnails: &str,
    is_bundle: bool,
    scripting: &Scripting,
    ctx: &JobCtx,
) -> Result<Parcel, EngineError> {
    let failed = |source| EngineError::Write { path: "the file for the printer".into(), source };
    let folder = tempfile::Builder::new().prefix("rslicer-").tempdir().map_err(failed)?;
    let gcode = sliced.gcode.save(thumbnails, &folder.path().join("plate.gcode"), scripting, ctx)?;
    if !is_bundle {
        return Ok(Parcel { folder, file: gcode });
    }
    let Some(print) = sliced.gcode.print() else {
        return Err(EngineError::Other("Only plates that were sliced here can be packed.".into()));
    };
    let file = folder.path().join("plate.gcode.3mf");
    let document = &job.project.document;
    let packed = PackedPlate {
        plate: job.plate,
        print,
        gcode: Box::new(File::open(&gcode).map_err(failed)?),
        // One of them has the number of each copy as its colour and must match the view of another exactly.
        pictures: None,
    };
    let cancelled = || ctx.check().is_err();
    let progress = |done: f32| ctx.progress(0.5 + done / 2.0, "Packing");
    let monitor = Monitor { cancelled: Some(&cancelled), progress: Some(&progress) };
    save_package(document, vec![packed], &file, monitor).map_err(|error| match error {
        PackageError::Format(error) => open::failed(Path::new("the file for the printer"), error, true),
        error => EngineError::Other(error.to_string()),
    })?;
    _ = std::fs::remove_file(gcode);
    Ok(Parcel { folder, file })
}

#[cfg(test)]
mod tests {
    use rslicer_formats::threemf;

    use super::*;
    use crate::engine::{Engine, tests::job};
    use crate::state::project::tests::project;

    #[test]
    fn a_plate_is_packed_for_printers_of_bambu_lab() {
        let job = job(project());
        let ctx = JobCtx::detached();
        let sliced = Engine::default().slice(&job, &ctx).unwrap();
        let parcel = pack(&job, &sliced, "", true, &Scripting::Skip, &ctx).unwrap();
        assert_eq!(std::fs::read_dir(parcel.folder.path()).unwrap().count(), 1, "only what is sent");
        let package = threemf::Package::open(&parcel.file).unwrap();
        let infos = package.sliced().unwrap();
        assert_eq!(infos.len(), 1);
        // The project of the app has to say enough for the printer to recognize itself and its spools.
        let info = &infos[0];
        assert_eq!((info.plate, info.objects.len(), info.filaments.len()), (1, 1, 1));
        assert!(!info.printer_model.is_empty() && info.has_labels);
        assert!(info.filaments[0].code.starts_with("GF"), "{}", info.filaments[0].code);
        assert!(info.filaments[0].grams > 1.0 && info.seconds > 300);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut package.gcode(1).unwrap(), &mut text).unwrap();
        assert!(text.contains("G1 "));
        let folder = parcel.folder.path().to_owned();
        drop(parcel);
        assert!(!folder.exists());
    }
}
