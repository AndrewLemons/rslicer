//! A stand-in engine: real geometry in, plausible toolpaths out.
//!
//! It slices real triangles into walls, infill and simple supports, fast and without the care a printer needs, so that every
//! part of the interface has honest data to work with. [`EngineApi::notice`] says so on screen and in exported files.

pub mod check;
pub mod gcode;
pub mod import;
pub mod place;
pub mod shapes;
pub mod slicer;

use std::path::Path;
use std::sync::Arc;

use glam::{Quat, Vec3};

use super::*;

#[derive(Default)]
pub struct MockEngine;

#[derive(serde::Serialize, serde::Deserialize)]
struct Project<D> {
    format: String,
    document: D,
}

const FORMAT: &str = "rslicer demo project 1";

impl EngineApi for MockEngine {
    fn notice(&self) -> Option<&'static str> {
        Some("Demo engine. Its toolpaths are for trying out the interface, not for printing.")
    }

    fn catalogue(&self) -> Result<Catalogue, EngineError> {
        Catalogue::reference().map_err(|e| EngineError::Other(format!("Broken setting catalogue: {e}")))
    }

    fn library(&self) -> Result<Library, EngineError> {
        Library::reference().map_err(|e| EngineError::Other(format!("Broken printer library: {e}")))
    }

    fn import_extensions(&self) -> &'static [&'static str] {
        &["stl", "obj"]
    }

    fn import(&self, path: &Path, ctx: &JobCtx) -> Result<Vec<ImportedObject>, EngineError> {
        import::read(path, ctx)
    }

    fn shape(&self, shape: Shape) -> Arc<Mesh> {
        shapes::shape(shape)
    }

    fn project_extension(&self) -> &'static str {
        "rslicer"
    }

    fn load_project(&self, path: &Path, ctx: &JobCtx) -> Result<Document, EngineError> {
        let read = |source| EngineError::Read { path: path.into(), source };
        let bytes = std::fs::read(path).map_err(read)?;
        ctx.check()?;
        let format = |reason: String| EngineError::Format { path: path.into(), reason };
        let project: Project<Document> = serde_json::from_slice(&bytes).map_err(|e| format(e.to_string()))?;
        if project.format != FORMAT {
            return Err(format(format!("it was saved as “{}”", project.format)));
        }
        let mut document = project.document;
        document.repair();
        Ok(document)
    }

    fn save_project(&self, document: &Document, path: &Path, ctx: &JobCtx) -> Result<(), EngineError> {
        let write = |source| EngineError::Write { path: path.into(), source };
        // Written beside the target and renamed, so a crash cannot leave half a project behind.
        let partial = path.with_extension("rslicer-partial");
        let file = std::fs::File::create(&partial).map_err(write)?;
        let mut out = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut out, &Project { format: FORMAT.into(), document })
            .map_err(|e| write(e.into()))?;
        out.flush().map_err(write)?;
        if let Err(cancelled) = ctx.check() {
            _ = std::fs::remove_file(&partial);
            return Err(cancelled.into());
        }
        std::fs::rename(&partial, path).map_err(write)
    }

    fn check(&self, job: &SliceRequest) -> Vec<Problem> {
        check::check(job)
    }

    fn slice(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError> {
        slicer::slice(job, ctx)
    }

    fn arrange(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Vec<(Id, Transform)>, EngineError> {
        place::arrange(job, ctx)
    }

    fn orient(&self, object: &Object, ctx: &JobCtx) -> Result<Quat, EngineError> {
        place::orient(object, ctx)
    }

    fn calibration(&self, kind: Calibration, job: &SliceRequest) -> Result<Vec<ImportedObject>, EngineError> {
        let block = |name: &str, size: Vec3| ImportedObject {
            name: name.into(),
            parts: vec![(name.into(), shapes::cube(size))],
            changes: Values::default(),
        };
        Ok(match kind {
            Calibration::FlowRate => {
                let ratio = job.number(Scope::Print, "print_flow_ratio");
                (-4..=4)
                    .map(|step| {
                        let mut tile = block(&format!("Flow {:+}%", step * 5), Vec3::new(30.0, 30.0, 1.4));
                        let ratio = ratio * (1.0 + step as f64 * 0.05);
                        tile.changes.set("print_flow_ratio", format!("{ratio:.3}"));
                        tile
                    })
                    .collect()
            }
            Calibration::PressureAdvance => vec![block("Pressure advance", Vec3::new(110.0, 0.9, 60.0))],
            Calibration::Tolerance => vec![block("Tolerance", Vec3::new(90.0, 30.0, 6.0))],
            Calibration::Retraction => vec![block("Retraction", Vec3::new(60.0, 10.0, 40.0))],
            Calibration::MaxFlow => vec![block("Maximum flow", Vec3::new(120.0, 30.0, 50.0))],
            Calibration::Temperature => vec![block("Temperature", Vec3::new(40.0, 12.0, 90.0))],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::document::tests::document;

    #[test]
    fn projects_survive_a_round_trip() {
        let dir = std::env::temp_dir().join(format!("rslicer-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rslicer");
        let mut d = document();
        d.changes.set("wall_loops", "5");
        let ctx = JobCtx::detached();
        MockEngine.save_project(&d, &path, &ctx).unwrap();
        let mut back = MockEngine.load_project(&path, &ctx).unwrap();
        assert_eq!(back.changes, d.changes);
        assert_eq!(back.objects[0].copies, d.objects[0].copies);
        assert_eq!(back.objects[0].parts[0].mesh.triangles(), d.objects[0].parts[0].mesh.triangles());
        assert_eq!(back.new_id(), d.new_id());
        std::fs::write(&path, "{}").unwrap();
        assert!(matches!(MockEngine.load_project(&path, &ctx), Err(EngineError::Format { .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
