//! A stand-in engine: real geometry in, plausible toolpaths out.
//!
//! It slices real triangles into walls, infill and simple supports, fast and without the care a printer needs, so that every
//! part of the interface has honest data to work with. [`EngineApi::notice`] says so on screen and in exported files.

pub mod check;
pub mod gcode;
pub mod import;
pub mod slicer;

use std::path::Path;

use rslicer_config::{OptionId, Value};
use rslicer_model::Part;

use super::*;

#[derive(Default)]
pub struct MockEngine;

impl EngineApi for MockEngine {
    fn notice(&self) -> Option<&'static str> {
        Some("Demo engine. Its toolpaths are for trying out the interface, not for printing.")
    }

    fn import_extensions(&self) -> &'static [&'static str] {
        &["stl", "obj"]
    }

    fn import(&self, path: &Path, ctx: &JobCtx) -> Result<Vec<Object>, EngineError> {
        import::read(path, ctx)
    }

    fn project_extension(&self) -> &'static str {
        "3mf"
    }

    fn load_project(&self, path: &Path, _: &JobCtx) -> Result<Project, EngineError> {
        let reason = "projects cannot be read yet".into();
        Err(EngineError::Format { path: path.into(), reason })
    }

    fn save_project(&self, _: &Project, path: &Path, _: &JobCtx) -> Result<(), EngineError> {
        let source = std::io::Error::new(std::io::ErrorKind::Unsupported, "projects cannot be saved yet");
        Err(EngineError::Write { path: path.into(), source })
    }

    fn check(&self, job: &SliceRequest) -> Vec<Problem> {
        check::check(job)
    }

    fn slice(&self, job: &SliceRequest, ctx: &JobCtx) -> Result<Sliced, EngineError> {
        slicer::slice(job, ctx)
    }

    fn calibration(&self, kind: Calibration, job: &SliceRequest) -> Result<Vec<Object>, EngineError> {
        let block =
            |name: &str, [x, y, z]: [f64; 3]| Object::new(name, [Part::new(name, shapes::cuboid(x, y, z))]);
        Ok(match kind {
            Calibration::FlowRate => {
                let ratio = job.number(None, "print_flow_ratio");
                let tile = |step: i32| {
                    let mut tile = block(&format!("Flow {:+}%", step * 5), [30.0, 30.0, 1.4]);
                    let ratio = ratio * (1.0 + f64::from(step) * 0.05);
                    if let Some(id) = OptionId::from_key("print_flow_ratio") {
                        // The option is a number, so this cannot fail.
                        _ = tile.settings.set_value(id, Value::Float(ratio));
                    }
                    tile
                };
                (-4..=4).map(tile).collect()
            }
            Calibration::PressureAdvance => vec![block("Pressure advance", [110.0, 0.9, 60.0])],
            Calibration::Tolerance => vec![block("Tolerance", [90.0, 30.0, 6.0])],
            Calibration::Retraction => vec![block("Retraction", [60.0, 10.0, 40.0])],
            Calibration::MaxFlow => vec![block("Maximum flow", [120.0, 30.0, 50.0])],
            Calibration::Temperature => vec![block("Temperature", [40.0, 12.0, 90.0])],
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::project::tests::project;

    pub(crate) fn job(project: Project) -> SliceRequest {
        SliceRequest {
            plate: project.document.plates[0].id,
            config: Arc::new(project.presets.full_config()),
            volume: Arc::new(BuildVolume::of(&project.presets.printer)),
            project: Arc::new(project),
        }
    }

    #[test]
    fn settings_of_objects_win() {
        let mut p = project();
        let id = OptionId::from_key("wall_loops").unwrap();
        let object = p.document.objects[0].id;
        p.document.object_mut(object).unwrap().settings.set_value(id, Value::Int(7)).unwrap();
        let job = job(p);
        assert_eq!(job.number(Some(&job.project.document.objects[0]), "wall_loops"), 7.0);
        assert_eq!(job.number(None, "wall_loops"), 2.0);
        assert_eq!(job.number(None, "nozzle_diameter"), 0.4);
    }
}
