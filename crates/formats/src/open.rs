//! One way to read them all.

use std::fmt;
use std::path::Path;

use rslicer_geometry::glam::DVec2;
use rslicer_mesh::Monitor;

use crate::error::{FormatError, Result, check};
use crate::files::{Folder, read_file};
use crate::scene::{Notes, Scene};
use crate::step::{self, StepOptions};
use crate::threemf::{self, Package, Project};
use crate::{amf, drc, gltf, obj, ply, stl, svg};

/// A kind of file with models in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    ThreeMf,
    Stl,
    /// STL with a longer header.
    Oltp,
    Obj,
    Amf,
    Ply,
    Gltf,
    Draco,
    Svg,
    /// See [`Options::step`].
    Step,
}

/// How to read a file.
#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// See [`threemf::Options::bed`].
    pub bed: Option<DVec2>,
    pub step: StepOptions,
    pub monitor: Monitor<'a>,
}

/// What is in a file.
#[derive(Debug)]
pub enum Contents {
    /// From 3MF files. Those of programs without plates have [`Program::has_plates`](threemf::Program::has_plates) unset,
    /// and are better taken as models to add to what is there.
    Project(Box<Project>),
    Scene(Scene),
}

/// No model is larger.
const MAX_SIZE: u64 = 16 << 30;

impl Format {
    /// File name extensions, in lower case, and the formats that they stand for.
    pub const EXTENSIONS: [(&str, Self); 14] = [
        ("3mf", Self::ThreeMf),
        ("stl", Self::Stl),
        ("oltp", Self::Oltp),
        ("obj", Self::Obj),
        ("amf", Self::Amf),
        ("ply", Self::Ply),
        ("glb", Self::Gltf),
        ("gltf", Self::Gltf),
        ("drc", Self::Draco),
        ("svg", Self::Svg),
        ("svgz", Self::Svg),
        ("step", Self::Step),
        ("stp", Self::Step),
        ("p21", Self::Step),
    ];

    /// Judges by the extension of the file.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::EXTENSIONS
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(extension))
            .map(|(_, format)| *format)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::ThreeMf => "3MF",
            Self::Stl => "STL",
            Self::Oltp => "OLTP",
            Self::Obj => "OBJ",
            Self::Amf => "AMF",
            Self::Ply => "PLY",
            Self::Gltf => "glTF",
            Self::Draco => "Draco",
            Self::Svg => "SVG",
            Self::Step => "STEP",
        })
    }
}

/// Reads a file of any format.
pub fn read(path: &Path, options: Options) -> Result<Contents> {
    let format = Format::of(path).ok_or_else(|| {
        let extension = path.extension().unwrap_or_default().to_string_lossy();
        FormatError::Unsupported(format!("files with the extension `{extension}`"))
    })?;
    check(options.monitor)?;
    let mut contents = if format == Format::ThreeMf {
        let project_options = threemf::Options { bed: options.bed, monitor: options.monitor };
        Contents::Project(Box::new(Package::open(path)?.project(project_options)?))
    } else {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let scene = match read_large(path, format, &name, options.monitor) {
            Ok(Some(scene)) => Ok(scene),
            Ok(None) => read_scene(&read_file(path, MAX_SIZE)?, format, &name, path.parent(), options),
            Err(error @ FormatError::Io(_)) => return Err(error),
            Err(error) => Err(error),
        };
        Contents::Scene(scene.map_err(|error| error.at(&format.to_string()))?)
    };
    if let Contents::Scene(scene) = &mut contents {
        scene.set_file(path);
    }
    Ok(contents)
}

/// Reads formats of which files are often large, and that need not be in memory as a whole. `None` for all others.
fn read_large(path: &Path, format: Format, name: &str, monitor: Monitor) -> Result<Option<Scene>> {
    let header = match format {
        Format::Stl => stl::HEADER,
        Format::Oltp => stl::LONG_HEADER,
        _ => return Ok(None),
    };
    let Some(pieces) = stl::read_binary(path, header, monitor)? else { return Ok(None) };
    let mut scene = Scene::of_pieces(pieces, name)?;
    scene.find_gaps();
    Ok(Some(scene))
}

/// Reads the contents of a file of any format but 3MF. Images and the like are looked for in `folder` only.
pub fn read_scene(
    data: &[u8],
    format: Format,
    name: &str,
    folder: Option<&Path>,
    options: Options,
) -> Result<Scene> {
    let monitor = options.monitor;
    check(monitor)?;
    let (folder, mut notes) = (Folder::new(folder), Notes::default());
    let mut scene = match format {
        Format::ThreeMf => Err(FormatError::Unsupported("3MF projects as a scene".into())),
        Format::Stl => Scene::of_pieces(stl::read(data, stl::HEADER, monitor)?, name),
        Format::Oltp => Scene::of_pieces(stl::read(data, stl::LONG_HEADER, monitor)?, name),
        Format::Obj => Scene::of_solid(obj::read(data, &folder, &mut notes, monitor)?, name),
        Format::Ply => Scene::of_solid(ply::read(data, monitor)?, name),
        Format::Draco => Scene::of_solid(drc::read(data)?, name),
        Format::Amf => amf::read(data, name, monitor),
        Format::Gltf => Scene::of_tree(name, &gltf::read(data, &folder, &mut notes, monitor)?),
        Format::Svg => Scene::of_tree(name, &svg::read(data, &mut notes, monitor)?),
        Format::Step => step::read(data, name, &options.step, monitor),
    }?;
    scene.problems.append(&mut notes.0);
    scene.find_gaps();
    Ok(scene)
}
