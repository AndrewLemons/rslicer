//! Parts of the build volume that must stay free.

use std::sync::Arc;

use glam::DVec2;
use rslicer_compat::parse_f64;

use crate::dynamic::{DynamicConfig, Lookup};
use crate::enums::{BedExcludeVolumeMode, BeltRotationAxis, FilamentAssignment};
use crate::value::List;
use crate::{PrintConfig, keys};

/// Why a [`ExcludedVolume`] is off limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exclusion {
    /// No plastic may be placed here, as in the corner where some printers cut the filament, or where they look for
    /// filament that has wrapped around the nozzle.
    Material,
    /// Something is in the way of the toolhead.
    Collision,
}

/// A prism in the build volume, in millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcludedVolume {
    /// Counter-clockwise.
    pub outline: Vec<DVec2>,
    pub z_min: f64,
    pub z_max: f64,
    pub kind: Exclusion,
    /// Whether the user limited the height; otherwise it is the whole printable height.
    pub has_z_range: bool,
}

impl ExcludedVolume {
    /// Whether the volume reaches down to the build plate.
    ///
    /// Orca: PrintConfig.cpp::get_bed_excluded_area
    pub fn touches_bed(&self) -> bool {
        (!self.has_z_range || self.z_min <= 1e-4) && self.z_max > 1e-4
    }
}

/// The options that exclusions depend on.
#[derive(Clone, Debug)]
pub struct Exclusions {
    height: f64,
    area: List<DVec2>,
    /// Where the printer probes for clumps, if it does.
    clumping: List<DVec2>,
    shared: Arc<str>,
    per_extruder: List<Arc<str>>,
    mode: BedExcludeVolumeMode,
    offsets: List<DVec2>,
    nozzles: usize,
    /// Index of the extruder that toolhead-relative volumes are measured from.
    reference: usize,
    /// How much a belt printer's tilt shortens each axis of the bed.
    tilt: DVec2,
}

impl From<&PrintConfig> for Exclusions {
    fn from(config: &PrintConfig) -> Self {
        let (bed, clumping_detection, extruder, belt) =
            (&config.bed, &config.clumping_detection, &config.extruder, &config.belt);
        Self {
            height: bed.printable_height.max(0.0),
            area: bed.excluded_area.clone(),
            clumping: match clumping_detection.enabled {
                true => clumping_detection.excluded_area.clone(),
                false => List::default(),
            },
            shared: bed.excluded_volumes.clone(),
            per_extruder: extruder.excluded_volumes.clone(),
            mode: bed.excluded_volume_mode,
            offsets: extruder.offset.clone(),
            nozzles: config.nozzle.diameter.len(),
            reference: reference(config.extruder.main),
            tilt: tilt(belt.enabled, belt.tilt_axis, belt.tilt_angle),
        }
    }
}

fn reference(master_extruder: i32) -> usize {
    usize::try_from(master_extruder - 1).unwrap_or(0)
}

/// Orca: BeltTransform.hpp::BeltTransformPipeline::physical_tilt
fn tilt(is_belt: bool, axis: BeltRotationAxis, degrees: f64) -> DVec2 {
    let shortened = degrees.to_radians().cos();
    match axis {
        _ if !is_belt => DVec2::ONE,
        BeltRotationAxis::X => DVec2::new(1.0, shortened),
        BeltRotationAxis::Y => DVec2::new(shortened, 1.0),
        BeltRotationAxis::None | BeltRotationAxis::Z => DVec2::ONE,
    }
}

impl Exclusions {
    /// Options that are not set have no effect.
    pub fn of(config: &impl Lookup) -> Self {
        let axis = config.get(keys::BELT_TILT_AXIS).unwrap_or(BeltRotationAxis::None);
        Self {
            height: config.get(keys::BED_PRINTABLE_HEIGHT).unwrap_or(0.0).max(0.0),
            area: config.get(keys::BED_EXCLUDED_AREA).unwrap_or_default(),
            clumping: match config.get(keys::CLUMPING_DETECTION_ENABLED).unwrap_or(false) {
                true => config.get(keys::CLUMPING_DETECTION_EXCLUDED_AREA).unwrap_or_default(),
                false => List::default(),
            },
            shared: config.get(keys::BED_EXCLUDED_VOLUMES).unwrap_or_default(),
            per_extruder: config.get(keys::EXTRUDER_EXCLUDED_VOLUMES).unwrap_or_default(),
            mode: config.get(keys::BED_EXCLUDED_VOLUME_MODE).unwrap_or(BedExcludeVolumeMode::Shared),
            offsets: config.get(keys::EXTRUDER_OFFSET).unwrap_or_default(),
            nozzles: config.get(keys::NOZZLE_DIAMETER).map_or(0, |l| l.len()),
            reference: reference(config.get(keys::EXTRUDER_MAIN).unwrap_or(1)),
            tilt: tilt(
                config.get(keys::BELT_ENABLED).unwrap_or(false),
                axis,
                config.get(keys::BELT_TILT_ANGLE).unwrap_or(0.0),
            ),
        }
    }

    /// Whether there are collision volumes, valid or not.
    ///
    /// Orca: PrintConfig.cpp::has_bed_exclude_volumes
    pub fn has_volumes(&self) -> bool {
        let is_set = |text: &Arc<str>| !text.trim().is_empty();
        match self.mode {
            BedExcludeVolumeMode::PerExtruder => self.per_extruder.iter().any(is_set),
            _ => is_set(&self.shared),
        }
    }

    /// How collision volumes apply to extruders; `Shared` if there are none.
    ///
    /// Orca: PrintConfig.cpp::active_bed_exclude_volume_mode
    pub fn mode(&self) -> BedExcludeVolumeMode {
        if self.has_volumes() { self.mode } else { BedExcludeVolumeMode::Shared }
    }

    /// What each extruder has to avoid, in the coordinates of the model.
    ///
    /// Orca: PrintConfig.cpp::get_bed_excluded_regions_by_extruder
    pub fn by_extruder(&self) -> Vec<Vec<ExcludedVolume>> {
        let extruders = self.nozzles.max(self.offsets.len()).max(self.per_extruder.len()).max(1);
        (0..extruders).map(|e| self.for_extruder(e)).collect()
    }

    fn for_extruder(&self, extruder: usize) -> Vec<ExcludedVolume> {
        let mut out: Vec<_> = self.material().collect();
        match self.mode() {
            BedExcludeVolumeMode::Shared => out.extend(parse_volumes(&self.shared, self.height)),
            BedExcludeVolumeMode::PerExtruder => {
                if let Some(text) = self.per_extruder.get(extruder) {
                    out.extend(parse_volumes(text, self.height));
                }
            }
            BedExcludeVolumeMode::ToolheadOffset => {
                // The obstacle is described as the reference nozzle meets it. Another nozzle meets it where its own
                // offset puts it, as G-code positions are model positions minus the offset.
                let reference = self.reference.min(self.offsets.len().saturating_sub(1));
                let shift = match (self.offsets.get(extruder), self.offsets.get(reference)) {
                    (Some(own), Some(reference)) => *own - *reference,
                    _ => DVec2::ZERO,
                };
                out.extend(parse_volumes(&self.shared, self.height).map(|mut volume| {
                    volume.outline.iter_mut().for_each(|p| *p += shift);
                    volume
                }));
            }
        }
        out
    }

    /// `bed.excluded_area` and `clumping_detection.excluded_area`, which apply to all extruders and lie on the bed
    /// even if that is tilted.
    fn material(&self) -> impl Iterator<Item = ExcludedVolume> {
        [&self.area, &self.clumping].into_iter().filter(|points| points.len() >= 3).map(|points| {
            let mut outline: Vec<_> = points.iter().map(|p| *p * self.tilt).collect();
            if area(&outline) < 0.0 {
                outline.reverse();
            }
            let kind = Exclusion::Material;
            ExcludedVolume { outline, z_min: 0.0, z_max: self.height, kind, has_z_range: false }
        })
    }

    /// Everything that some extruder has to avoid.
    ///
    /// Orca: PrintConfig.cpp::get_bed_excluded_regions
    pub fn all(&self) -> Vec<ExcludedVolume> {
        if self.mode() == BedExcludeVolumeMode::Shared {
            return self.for_extruder(0);
        }
        let mut out: Vec<_> = self.material().collect();
        let volumes = self.by_extruder().into_iter().flatten();
        out.extend(volumes.filter(|v| v.kind == Exclusion::Collision));
        out
    }
}

/// Twice the signed area.
fn area(outline: &[DVec2]) -> f64 {
    let next = outline.iter().cycle().skip(1);
    outline.iter().zip(next).map(|(a, b)| a.perp_dot(*b)).sum()
}

/// Reads one volume: an optional `from..to` height and the outline as `XxY,XxY,...`, separated by a semicolon.
fn parse_volume(text: &str, height: f64) -> Option<ExcludedVolume> {
    let (mut z_min, mut z_max, mut has_z_range) = (0.0, height, false);
    let mut points = "";
    for field in text.split(';').map(str::trim).filter(|f| !f.is_empty()) {
        if let Some((from, to)) = field.split_once("..").filter(|_| !field.contains('x')) {
            let limit = |t: &str, default| {
                if t.trim().is_empty() { Some(default) } else { parse_f64(t) }
            };
            z_min = limit(from, 0.0)?.clamp(0.0, height);
            z_max = limit(to, height)?.clamp(0.0, height);
            has_z_range = true;
            continue;
        }
        let without = |prefix: &str| {
            field
                .get(..prefix.len())
                .filter(|p| p.eq_ignore_ascii_case(prefix))
                .map(|_| &field[prefix.len()..])
        };
        points = without("points=").or_else(|| without("polygon=")).unwrap_or(field);
    }
    if z_min >= z_max {
        return None;
    }
    let point = |t: &str| {
        let (x, y) = t.split_once('x')?;
        Some(DVec2::new(parse_f64(x)?, parse_f64(y)?))
    };
    let mut outline = points.split(',').map(point).collect::<Option<Vec<_>>>()?;
    // Points on a line can have a tiny area because of rounding.
    let area = area(&outline);
    if outline.len() < 3 || area.abs() < 1e-9 {
        return None;
    }
    if area < 0.0 {
        outline.reverse();
    }
    Some(ExcludedVolume { outline, z_min, z_max, kind: Exclusion::Collision, has_z_range })
}

/// None if the text is longer than any printer needs, as each volume is compared with everything on the plate.
fn volume_texts(text: &str) -> impl Iterator<Item = &str> {
    const LONGEST: usize = 16 << 10;
    let text = if text.len() > LONGEST { "" } else { text };
    text.split(['|', '\n']).map(str::trim).filter(|t| !t.is_empty())
}

/// Reads the volumes in the text of `bed.excluded_volumes`, skipping invalid ones.
///
/// Orca: PrintConfig.cpp::append_bed_exclusion_volume_regions
pub fn parse_volumes(text: &str, printable_height: f64) -> impl Iterator<Item = ExcludedVolume> {
    volume_texts(text).filter_map(move |t| parse_volume(t, printable_height.max(0.0)))
}

/// Whether the text of `bed.excluded_volumes` is empty or a list of valid volumes.
///
/// Orca: PrintConfig.cpp::is_valid_bed_exclude_volumes_string
pub fn are_valid_volumes(text: &str, printable_height: f64) -> bool {
    text.is_empty()
        || volume_texts(text).next().is_some()
            && volume_texts(text).all(|t| parse_volume(t, printable_height.max(0.0)).is_some())
}

/// Whether text meant for `bed.excluded_area` is in the format of `bed.excluded_volumes`.
///
/// Orca: PrintConfig.cpp::is_bed_exclusion_volume_syntax
pub fn is_volume_syntax(text: &str) -> bool {
    text.contains('|') || text.contains("..") && text.contains(';')
}

/// Adds collision volumes to a printer; to every extruder if they have volumes of their own.
///
/// Orca: PrintConfig.cpp::append_bed_exclude_volumes
pub fn add_volumes(printer: &mut DynamicConfig, text: &str) {
    if text.is_empty() {
        return;
    }
    let append =
        |old: &str| -> Arc<str> { if old.is_empty() { text.into() } else { format!("{old}|{text}").into() } };
    let current = Exclusions::of(printer);
    if current.mode != BedExcludeVolumeMode::PerExtruder {
        printer.set(keys::BED_EXCLUDED_VOLUMES, append(&current.shared));
        return;
    }
    let extruders = current.nozzles.max(1);
    let old = |i| current.per_extruder.get(i).map_or("", |t: &Arc<str>| &**t);
    let texts = (0..extruders.max(current.per_extruder.len()))
        .map(|i| if i < extruders { append(old(i)) } else { old(i).into() });
    printer.set(keys::EXTRUDER_EXCLUDED_VOLUMES, texts.collect());
}

/// The extruder that will print a filament, as far as it is known before slicing.
///
/// `is_resolved` tells whether `map`, whose extruders count from one, is the outcome of assigning filaments
/// automatically rather than a starting value.
///
/// Orca: PrintConfig.cpp::bed_exclusion_extruder_for_filament
pub fn extruder_for_filament(
    filament: usize,
    map: &[i32],
    mode: FilamentAssignment,
    is_bambu: bool,
    is_resolved: bool,
    extruders: usize,
) -> Option<usize> {
    let same = (filament < extruders).then_some(filament);
    let is_automatic = matches!(mode, FilamentAssignment::AutoForFlush | FilamentAssignment::AutoForMatch);
    if is_automatic && is_bambu && !is_resolved {
        return None;
    }
    // Other brands load each filament in its own tool, but their projects contain Bambu's starting value.
    if is_automatic && !is_bambu && same.is_some() {
        return same;
    }
    let mapped = map.get(filament).and_then(|e| usize::try_from(e - 1).ok()).filter(|e| *e < extruders);
    mapped.or(same)
}
