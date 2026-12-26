//! 3MF: projects of OrcaSlicer, Bambu Studio and PrusaSlicer, models of other programs, and sliced plates (`.gcode.3mf`).
//!
//! A 3MF file is an archive. [`Package`] opens one:
//!
//! ```no_run
//! # use rslicer_formats::threemf::Package;
//! # fn main() -> Result<(), rslicer_formats::FormatError> {
//! let package = Package::open("benchy.3mf".as_ref())?;
//! let project = package.project(Default::default())?;
//! println!("{} objects by {:?}", project.document.objects.len(), project.program);
//! # Ok(()) }
//! ```
//!
//! [`Export`] writes one. What it writes, the reference reads without losses, and the other way round.
//!
//! # Settings
//!
//! Projects of ours say everything about their settings twice. `Metadata/rslicer/` has the presets by name, what was changed
//! about them, and copies of those that others may not have; [`Project::presets`] is that, and `docs/PRESETS.md` describes it.
//! The files of OrcaSlicer next to it have the configuration that follows, so that it and Bambu Studio open the project with
//! the same values. [`Export::foreign`] is what they want to know besides.
//!
//! Projects of others have only the configuration. Taking it apart into presets needs those of OrcaSlicer, so that is up to
//! the caller: [`Project::document`] has all values in `profiles.project`, the profiles have only their names, and
//! `info.presets` has the presets that came along.

mod anew;
mod extras;
mod model;
mod native;
mod read;
mod settings;
mod slice_info;
mod write;

use std::borrow::Cow;

use rslicer_config::OptionId;

pub use anew::write_anew;
pub use read::{Options, Package, Program, Project};
pub use slice_info::{
    LayerFilaments, MixedFilament, Sequence, SliceInfo, SlicedObject, UsedFilament, UsedNozzle, Warning,
};
pub use write::{Export, Foreign, SlicedPlate};

/// The version of Bambu Studio whose files these are, for programs that ask.
const STUDIO_VERSION: &str = "02.08.01.55";
const ORCA_VERSION: &str = "2.5.4";

const MODEL: &str = "3D/3dmodel.model";
const MODEL_SETTINGS: &str = "Metadata/model_settings.config";
const PROJECT_SETTINGS: &str = "Metadata/project_settings.config";
const SLICE_INFO: &str = "Metadata/slice_info.config";
const SEQUENCES: &str = "Metadata/filament_sequence.json";
const LAYER_HEIGHTS: &str = "Metadata/layer_heights_profile.txt";
const RANGES: &str = "Metadata/layer_config_ranges.xml";
const BRIM_EARS: &str = "Metadata/brim_ear_points.txt";
const CUSTOM_GCODE: &str = "Metadata/custom_gcode_per_layer.xml";
const CUTS: &str = "Metadata/cut_information.xml";
const TEXTURES: &str = "Metadata/texture_displacement/";

const MODEL_RELATION: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";

/// Names of the pictures of a plate, before its number.
const PICTURES: [&str; 4] = ["plate_", "plate_no_light_", "top_", "pick_"];

/// Metadata about the file itself, which every program writes anew.
const OWN_METADATA: [&str; 6] = [
    "Application",
    "OrcaSlicer",
    "BambuStudio:3mfVersion",
    "slic3rpe:Version3mf",
    // Copied by the reference from the relations of the package.
    "Thumbnail_Middle",
    "Thumbnail_Small",
];

/// The JSON of a preset without how to reach a printer, passwords above all. The rest stays as it is, even what this version
/// does not know. `None` for damaged text that seems to have such settings.
fn without_connections(json: &str) -> Option<Cow<'_, str>> {
    let private = || OptionId::all().filter(|id| id.is_connection()).map(OptionId::key);
    match serde_json::from_str(json) {
        Ok(serde_json::Value::Object(mut fields)) => {
            let count = fields.len();
            fields.retain(|key, _| !private().any(|private| key == private));
            let is_clean = fields.len() == count;
            Some(if is_clean { json.into() } else { serde_json::Value::Object(fields).to_string().into() })
        }
        _ => (!private().any(|key| json.contains(key))).then(|| json.into()),
    }
}
