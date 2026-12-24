//! What a print takes: time and filament by layer, feature, filament and object.

use std::f64::consts::FRAC_PI_4;
use std::fmt;

use rslicer_config::PrintConfig;
use rslicer_config::enums::{NozzleType, WipeTowerType};
use rslicer_geometry::{Rect, UNITS_PER_MM};
use serde_json::{Value, json};

use crate::collision::Volumes;
use crate::interpreter::{extruder_of, is_bambu};
use crate::{
    Changes, Cmd, Estimate, Feature, Heater, Layer, LayerTimes, Mark, MoveKind, ObjectLabel, Section,
};

/// Used for filaments that do not state theirs, in g/cm³.
const DEFAULT_DENSITY: f64 = 1.25;

/// Time in s, volume of filament in mm³, and its weight in g.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub time: f64,
    pub volume: f64,
    pub weight: f64,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.time += other.time;
        self.volume += other.volume;
        self.weight += other.weight;
    }

    fn json(self) -> Value {
        json!({ "time": rounded(self.time, 3), "volume": rounded(self.volume, 3), "weight": rounded(self.weight, 4) })
    }
}

#[derive(Clone, Debug, Default)]
pub struct LayerUse {
    /// mm
    pub z: f64,
    /// All of the layer.
    pub total: Usage,
    pub travel_time: f64,
    /// Extrusions only, in the order of [`Feature::ALL`].
    pub features: Vec<(Feature, Usage)>,
}

/// Volumes of one filament in mm³.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilamentUse {
    /// The object, skirts, brims, and lines of custom G-code.
    pub model: f64,
    pub support: f64,
    pub tower: f64,
    /// Pushed out to clean the nozzle.
    pub flush: f64,
    /// Highest rate in mm³/s over a move of the slicer.
    pub peak_rate: f64,
    /// Seconds that lines of this filament take.
    pub time: f64,
    /// mm
    pub diameter: f64,
    /// g/cm³, or 0 if not known.
    pub density: f64,
    /// Per kg.
    pub price: f64,
}

impl FilamentUse {
    pub fn total(&self) -> f64 {
        self.model + self.support + self.tower + self.flush
    }

    /// mm of filament with this volume in mm³.
    pub fn length(&self, volume: f64) -> f64 {
        volume / (FRAC_PI_4 * self.diameter * self.diameter)
    }

    /// Weight of a volume in g.
    pub fn weight(&self, volume: f64) -> f64 {
        volume * self.density * 1e-3
    }

    pub fn cost(&self, volume: f64) -> f64 {
        self.weight(volume) * self.price * 1e-3
    }

    fn known_weight(&self, volume: f64) -> f64 {
        volume * if self.density > 0.0 { self.density } else { DEFAULT_DENSITY } * 1e-3
    }
}

/// Something about the finished G-code that the user should know.
#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// The bed is hot enough to soften these filaments, which may clog the extruder.
    BedTooHot { filaments: Vec<u16> },
    /// These filaments wear out the nozzle they are printed with.
    NozzleTooSoft { filaments: Vec<u16> },
    /// The bed cannot carry the print. In g.
    TooHeavy { weight: f64, limit: f64 },
    /// An extruder, counted from 0, moves through a volume that it has to stay out of, at a height in mm.
    Collision { extruder: usize, z: f64 },
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |filaments: &[u16]| {
            let numbers: Vec<String> = filaments.iter().map(|i| (i + 1).to_string()).collect();
            match numbers.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("filaments {} and {last}", rest.join(", ")),
                _ => format!("filament {}", numbers.join("")),
            }
        };
        match self {
            Self::BedTooHot { filaments } => {
                write!(f, "the bed is hot enough to soften {}, which may clog the nozzle", list(filaments))
            }
            Self::NozzleTooSoft { filaments } => {
                let verb = if filaments.len() == 1 { "wears" } else { "wear" };
                write!(f, "{} {verb} out the nozzle, which is not hard enough", list(filaments))
            }
            Self::Collision { extruder, z } => {
                let extruder = extruder + 1;
                write!(f, "extruder {extruder} moves through an excluded volume at a height of {z:.2} mm")
            }
            Self::TooHeavy { weight, limit } => {
                write!(f, "the print weighs {weight:.0} g, but the bed carries {limit:.0} g at most")
            }
        }
    }
}

/// Totals of a print, collected layer by layer.
#[derive(Clone, Debug, Default)]
pub struct Statistics {
    pub layers: Vec<LayerUse>,
    /// Extrusions by [`Feature`].
    pub features: [Usage; Feature::COUNT],
    pub filaments: Vec<FilamentUse>,
    /// By label. Supports count toward the object they hold.
    pub objects: Vec<Usage>,
    /// Seconds and mm.
    pub travel_time: f64,
    pub travel_length: f64,
    /// Volume and time in s of the model up to each color change, and from the last one on.
    pub colors: Vec<(f64, f64)>,
    /// Where the slicer prints, in plate coordinates.
    pub extent: Rect,
    pub hottest_bed: f64,
    pub warnings: Vec<Warning>,
}

impl Statistics {
    pub fn feature(&self, feature: Feature) -> Usage {
        self.features[feature as usize]
    }

    /// Weight in g and cost of all filament.
    pub fn weight_and_cost(&self) -> (f64, f64) {
        self.filaments
            .iter()
            .fold((0.0, 0.0), |sum, f| (sum.0 + f.weight(f.total()), sum.1 + f.cost(f.total())))
    }

    /// The report that the command line writes for other programs.
    // Orca: GCodeStatistics.cpp::gcode_statistics_json
    pub fn json(&self, estimate: &Estimate, objects: &[ObjectLabel], generator: &str) -> Value {
        let features = |uses: &mut dyn Iterator<Item = (Feature, Usage)>| -> Value {
            uses.filter(|u| u.1.volume > 0.0).map(|(f, u)| (f.name().to_owned(), u.json())).collect()
        };
        let part = |f: &FilamentUse, volume: f64| json!({ "volume": rounded(volume, 3), "weight": rounded(f.known_weight(volume), 4) });
        let used = || self.filaments.iter().enumerate().filter(|(_, f)| f.total() > 0.0);
        let filaments: Vec<_> = used()
            .map(|(i, f)| {
                let weight = f.known_weight(f.total());
                json!({
                    "id": i + 1,
                    "length": rounded(f.length(f.total()), 2),
                    "volume": rounded(f.total(), 3),
                    "weight": rounded(weight, 4),
                    "cost": rounded(weight * f.price * 1e-3, 2),
                    "model": part(f, f.model),
                    "support": part(f, f.support),
                    "prime_tower": part(f, f.tower),
                    "flush": part(f, f.flush),
                })
            })
            .collect();
        let sum = |value: fn(&FilamentUse) -> f64| used().map(|(_, f)| value(f)).sum::<f64>();
        let layers: Vec<_> = self
            .layers
            .iter()
            .map(|l| {
                json!({
                    "z": rounded(l.z, 3),
                    "time": rounded(l.total.time, 3),
                    "travel_time": rounded(l.travel_time, 3),
                    "volume": rounded(l.total.volume, 3),
                    "weight": rounded(l.total.weight, 4),
                    "features": features(&mut l.features.iter().copied()),
                })
            })
            .collect();
        let objects: Vec<_> = self
            .objects
            .iter()
            .zip(objects)
            .map(|(u, label)| json!({ "name": label.name, "volume": rounded(u.volume, 3), "weight": rounded(u.weight, 4) }))
            .collect();
        let Changes { filament_changes, extruder_changes, .. } = estimate.changes;
        json!({
            "version": 1,
            "generator": generator,
            "units": { "time": "s", "length": "mm", "volume": "mm3", "weight": "g" },
            "summary": {
                "time": rounded(estimate.normal.time, 3),
                "prepare_time": rounded(estimate.normal.preparing, 3),
                "travel_time": rounded(self.travel_time, 3),
                "travel_distance": rounded(self.travel_length, 2),
                "layer_count": self.layers.len(),
                "volume": rounded(sum(FilamentUse::total), 3),
                "weight": rounded(sum(|f| f.known_weight(f.total())), 4),
                "filament_cost": rounded(sum(|f| f.known_weight(f.total()) * f.price * 1e-3), 2),
                "filament_changes": filament_changes + extruder_changes,
                "filaments": filaments,
                "features": features(&mut Feature::ALL.into_iter().zip(self.features)),
            },
            "layers": layers,
            "objects": objects,
        })
    }
}

fn rounded(value: f64, decimals: i32) -> f64 {
    let scale = 10f64.powi(decimals);
    (value * scale).round() / scale
}

/// Adds up [`Statistics`].
pub struct Counter {
    out: Statistics,
    /// Volume in each nozzle in mm³, which is flushed out after a filament change.
    nozzles: Vec<f64>,
    /// What is left of it, by extruder.
    rests: Vec<f64>,
    extruders: Vec<usize>,
    /// Filament pulled back in custom G-code and lines alike, in mm: how far each has to go before it comes out.
    /// `None` counts all that lines extrude.
    parked: Option<Parked>,
    previous: Option<u16>,
    flushing: bool,
    object: Option<u32>,
    /// °C at which each filament softens, or 0.
    softening: Vec<i32>,
    /// Rockwell hardness of each filament's nozzle, and what the filament needs.
    hardness: Vec<(i32, i32)>,
    color: (f64, f64),
    /// What the bed can carry in g, or 0 if not known.
    max_weight: f64,
    volumes: Option<Volumes>,
    hit: Option<Warning>,
}

/// Printers with one nozzle for many filaments ram, cool and stamp the filament on the prime tower. Those moves count
/// only as far as filament comes out.
struct Parked {
    /// mm
    retracted: Vec<f64>,
    extra_loading: f64,
    changed: bool,
}

impl Parked {
    // Orca: GCodeProcessor.cpp::UsedFilaments::apply_retraction_tracking
    fn comes_out(&mut self, tool: usize, mut e: f64) -> f64 {
        if std::mem::take(&mut self.changed) {
            e -= self.extra_loading;
        }
        let Some(retracted) = self.retracted.get_mut(tool) else { return e };
        *retracted -= e;
        let out = (-*retracted).max(0.0);
        *retracted += out;
        out
    }
}

impl Counter {
    pub fn new(config: &PrintConfig) -> Self {
        let f = &config.filament;
        let count = f.filament_diameter.len().max(1);
        let extruders: Vec<_> = (0..count).map(|i| extruder_of(config, i)).collect();
        let is_parked = config.filament_change.single_extruder_multi_material
            && count > 1
            && config.tower.enable_prime_tower
            && !is_bambu(config)
            && config.tower.wipe_tower_type == WipeTowerType::Type2
            && config.tower.enable_filament_ramming;
        let nozzles = config.extruders.nozzle_diameter.len().max(1);
        // Orca: Print.cpp::Print::get_hrc_by_nozzle_type
        let hardness = |extruder: usize| match config.extruders.nozzle_type.at(extruder) {
            _ if config.extruders.nozzle_hrc > 0 => config.extruders.nozzle_hrc,
            NozzleType::Undefined => 0,
            NozzleType::HardenedSteel => 55,
            NozzleType::StainlessSteel => 20,
            NozzleType::TungstenCarbide => 85,
            NozzleType::Brass => 2,
        };
        Self {
            out: Statistics {
                filaments: (0..count)
                    .map(|i| FilamentUse {
                        diameter: f.filament_diameter.at(i),
                        density: f.filament_density.at(i),
                        price: f.filament_cost.at(i),
                        ..Default::default()
                    })
                    .collect(),
                extent: Rect::EMPTY,
                ..Default::default()
            },
            nozzles: (0..nozzles).map(|e| config.extruders.nozzle_volume.at(e)).collect(),
            rests: vec![0.0; nozzles],
            parked: is_parked.then(|| Parked {
                retracted: vec![config.filament_change.parking_pos_retraction; count],
                extra_loading: config.filament_change.extra_loading_move,
                changed: false,
            }),
            previous: None,
            flushing: false,
            object: None,
            softening: (0..count).map(|i| config.temperature.temperature_vitrification.at(i)).collect(),
            hardness: extruders
                .iter()
                .enumerate()
                .map(|(i, &e)| (hardness(e), f.required_nozzle_hrc.at(i)))
                .collect(),
            extruders,
            color: (0.0, 0.0),
            max_weight: config.limits.machine_max_printed_mass,
            volumes: Volumes::new(config),
            hit: None,
        }
    }

    /// Adds the next layer with the times of its ops.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::process_G1
    pub fn add(&mut self, layer: &Layer, times: &LayerTimes) {
        let mut features = [Usage::default(); Feature::COUNT];
        let mut total = Usage::default();
        let mut travel_time = 0.0;
        let mut state = layer.start.clone();
        for step in layer.steps() {
            let time = times.normal.get(step.index).copied().map_or(0.0, f64::from);
            total.time += time;
            self.color.1 += time;
            // Tools that do not exist count as the last one.
            let tool = usize::from(state.tool).min(self.out.filaments.len() - 1);
            match step.op.cmd() {
                Cmd::Move { kind, to, dz, e } => {
                    if let Some(volumes) = &self.volumes
                        && self.hit.is_none()
                        && layer.section == Section::Layer
                    {
                        let extruder = self.extruders.get(tool).copied().unwrap_or(0);
                        let mm = |z: i32| f64::from(z) / UNITS_PER_MM;
                        if volumes.are_hit(extruder, (state.pos, mm(state.z)), (to, mm(state.z + dz))) {
                            self.hit = Some(Warning::Collision { extruder, z: mm(state.z) });
                        }
                    }
                    let e = f64::from(e);
                    if e != 0.0 {
                        let is_line = kind == MoveKind::Extrude;
                        let volume = self.extrude(tool, e, is_line, state.line.feature);
                        if is_line {
                            let usage =
                                Usage { time, volume, weight: self.out.filaments[tool].known_weight(volume) };
                            features[state.line.feature as usize].add(usage);
                            total.add(Usage { time: 0.0, ..usage });
                            if let Some(object) = self.object {
                                self.out.objects[object as usize].add(usage);
                            }
                            let filament = &mut self.out.filaments[tool];
                            filament.time += time;
                            if !step.is_effect {
                                self.out.extent = self.out.extent.including(to).including(state.pos);
                                let length = state.span(to, dz).length();
                                if length > 0.0 {
                                    let rate = volume / length * f64::from(state.feedrate) / 60.0;
                                    filament.peak_rate = filament.peak_rate.max(rate);
                                }
                            }
                        }
                    }
                    if kind == MoveKind::Travel {
                        travel_time += time;
                        self.out.travel_length += state.span(to, dz).length();
                    }
                }
                Cmd::Filament { e } => {
                    let e = f64::from(e);
                    if self.flushing {
                        if e > 0.0 {
                            self.flush(tool, e);
                        }
                    } else {
                        self.extrude(tool, e, false, state.line.feature);
                    }
                }
                Cmd::Purge(e) => self.flush(tool, e.into()),
                Cmd::Tool(t) if t != state.tool || self.previous.is_none() => {
                    let extruder = self.extruders.get(usize::from(t)).copied().unwrap_or(0);
                    if let (Some(rest), Some(&nozzle)) =
                        (self.rests.get_mut(extruder), self.nozzles.get(extruder))
                    {
                        *rest = nozzle;
                    }
                    self.previous = Some(state.tool);
                    if let Some(parked) = &mut self.parked {
                        parked.changed = true;
                    }
                }
                Cmd::Object { id, start } => {
                    self.object = start.then_some(id).filter(|&id| id < 1 << 20);
                    if let Some(id) = self.object
                        && self.out.objects.len() <= id as usize
                    {
                        self.out.objects.resize(id as usize + 1, Usage::default());
                    }
                }
                Cmd::Mark(Mark::FlushStart) => self.flushing = true,
                Cmd::Mark(Mark::FlushEnd) => self.flushing = false,
                Cmd::Mark(Mark::ColorChange) => self.out.colors.push(std::mem::take(&mut self.color)),
                Cmd::Temperature { heater: Heater::Bed, celsius, .. } => {
                    self.out.hottest_bed = self.out.hottest_bed.max(celsius.into());
                }
                _ => {}
            }
            state.apply(step.op);
        }
        for (sum, usage) in self.out.features.iter_mut().zip(features) {
            sum.add(usage);
        }
        self.out.travel_time += travel_time;
        if layer.section == Section::Layer {
            let features = Feature::ALL.into_iter().zip(features).filter(|(_, u)| u.volume > 0.0);
            self.out.layers.push(LayerUse { z: layer.z, total, travel_time, features: features.collect() });
        }
    }

    /// Counts `e` mm and returns the volume that a line gets.
    fn extrude(&mut self, tool: usize, e: f64, is_line: bool, feature: Feature) -> f64 {
        let filament = &mut self.out.filaments[tool];
        let area = FRAC_PI_4 * filament.diameter * filament.diameter;
        let e = match &mut self.parked {
            Some(parked) if !self.flushing => parked.comes_out(tool, e),
            Some(_) => 0.0,
            None if is_line => e,
            None => 0.0,
        };
        let volume = e * area;
        match feature {
            _ if feature.is_support() => filament.support += volume,
            Feature::PrimeTower => filament.tower += volume,
            _ => {
                filament.model += volume;
                self.color.0 += volume;
            }
        }
        volume
    }

    /// First comes out what the nozzle holds of the last filament.
    fn flush(&mut self, tool: usize, e: f64) {
        let filament = &mut self.out.filaments[tool];
        let volume = e * FRAC_PI_4 * filament.diameter * filament.diameter;
        let old = match self.rests.get_mut(self.extruders[tool]) {
            Some(rest) => {
                let old = rest.min(volume);
                *rest -= old;
                old
            }
            None => 0.0,
        };
        filament.flush += volume - old;
        let previous = self.previous.map_or(tool, usize::from).min(self.out.filaments.len() - 1);
        self.out.filaments[previous].flush += old;
    }

    // Orca: GCodeProcessor.cpp::GCodeProcessor::update_slice_warnings
    pub fn finish(mut self) -> Statistics {
        self.out.colors.push(self.color);
        let used = |test: &dyn Fn(usize) -> bool| -> Vec<u16> {
            let is_used = |i: &usize| self.out.filaments[*i].total() > 0.0 && test(*i);
            (0..self.out.filaments.len()).filter(is_used).map(|i| i as u16).collect()
        };
        let bed = self.out.hottest_bed;
        let hot = used(&|i| self.softening[i] > 0 && bed >= f64::from(self.softening[i]));
        let soft = used(&|i| self.hardness[i].0 > 0 && self.hardness[i].0 < self.hardness[i].1);
        if !hot.is_empty() {
            self.out.warnings.push(Warning::BedTooHot { filaments: hot });
        }
        if !soft.is_empty() {
            self.out.warnings.push(Warning::NozzleTooSoft { filaments: soft });
        }
        self.out.warnings.extend(self.hit);
        // What is flushed does not stay on the bed.
        // Orca: GCode.cpp::GCode::do_export
        let weight: f64 = self.out.filaments.iter().map(|f| f.weight(f.total() - f.flush)).sum();
        if self.max_weight > 0.0 && weight > self.max_weight {
            self.out.warnings.push(Warning::TooHeavy { weight, limit: self.max_weight });
        }
        self.out
    }
}
