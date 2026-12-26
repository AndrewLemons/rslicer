//! Toolpaths for display: a compact copy of the engine's move stream, and its GPU form.
//!
//! Moves are cut into chunks of 2¹⁸. A move takes 12 bytes in memory (position, flags, width, height, speed) and 12 on the
//! GPU (position, flags, width, height, color value). Everything that rarely changes along the path, such as temperature
//! or fan speed, is run-length encoded on the CPU and only reaches the GPU as the color value of the current mode.

use std::ops::Range;
use std::sync::Arc;

use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::Aabb;
use crate::upload::{UploadError, filled};

/// What an extrusion is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum Feature {
    Unknown,
    OuterWall,
    InnerWall,
    OverhangWall,
    SparseInfill,
    SolidInfill,
    TopSurface,
    BottomSurface,
    Ironing,
    Bridge,
    InternalBridge,
    GapInfill,
    Skirt,
    Brim,
    Support,
    SupportInterface,
    SupportTransition,
    PrimeTower,
    Custom,
    Mixed,
}

impl Feature {
    pub const ALL: [Feature; 20] = {
        use Feature::*;
        [
            Unknown,
            OuterWall,
            InnerWall,
            OverhangWall,
            SparseInfill,
            SolidInfill,
            TopSurface,
            BottomSurface,
            Ironing,
            Bridge,
            InternalBridge,
            GapInfill,
            Skirt,
            Brim,
            Support,
            SupportInterface,
            SupportTransition,
            PrimeTower,
            Custom,
            Mixed,
        ]
    };

    pub fn label(self) -> &'static str {
        use Feature::*;
        match self {
            Unknown => "Other lines",
            OuterWall => "Outer wall",
            InnerWall => "Inner wall",
            OverhangWall => "Overhang wall",
            SparseInfill => "Sparse infill",
            SolidInfill => "Internal solid infill",
            TopSurface => "Top surface",
            BottomSurface => "Bottom surface",
            Ironing => "Ironing",
            Bridge => "Bridge",
            InternalBridge => "Internal bridge",
            GapInfill => "Gap infill",
            Skirt => "Skirt",
            Brim => "Brim",
            Support => "Support",
            SupportInterface => "Support interface",
            SupportTransition => "Support transition",
            PrimeTower => "Prime tower",
            Custom => "Inserted G-code",
            Mixed => "Mixed",
        }
    }
}

/// What a move does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum Kind {
    Extrude,
    Travel,
    Wipe,
    Retract,
    Unretract,
    Seam,
    ToolChange,
    ColorChange,
    Pause,
    CustomGcode,
}

impl Kind {
    pub const ALL: [Kind; 10] = {
        use Kind::*;
        [Extrude, Travel, Wipe, Retract, Unretract, Seam, ToolChange, ColorChange, Pause, CustomGcode]
    };

    pub fn label(self) -> &'static str {
        match self {
            Kind::Extrude => "Extrusion",
            Kind::Travel => "Travel",
            Kind::Wipe => "Wipe",
            Kind::Retract => "Retraction",
            Kind::Unretract => "Refill after travel",
            Kind::Seam => "Seams",
            Kind::ToolChange => "Filament change",
            Kind::ColorChange => "Color change",
            Kind::Pause => "Pause",
            Kind::CustomGcode => "G-code at a layer",
        }
    }
}

/// One step of the nozzle, from wherever it was.
#[derive(Clone, Copy, Debug)]
pub struct Move {
    /// Nozzle position in mm; Z is the top of the extruded line.
    pub to: Vec3,
    /// Of the extruded line. Events in place, such as seams, take the size of the line before them.
    pub width: f32,
    pub height: f32,
    /// mm/s.
    pub speed: f32,
    pub feature: Feature,
    pub kind: Kind,
}

/// Machine state that holds until changed.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct ToolState {
    pub tool: u8,
    /// °C.
    pub temperature: f32,
    /// 0 to 100.
    pub fan: f32,
    /// mm/s².
    pub acceleration: f32,
    /// mm/s.
    pub jerk: f32,
    pub pressure_advance: f32,
}

impl ToolState {
    fn bits(&self) -> [u32; 6] {
        let Self { tool, temperature, fan, acceleration, jerk, pressure_advance } = *self;
        let [a, b, c, d, e] = [temperature, fan, acceleration, jerk, pressure_advance].map(f32::to_bits);
        [tool.into(), a, b, c, d, e]
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layer {
    /// Index of the first move.
    pub first: u32,
    /// Top of the layer, mm.
    pub z: f32,
    pub height: f32,
    pub seconds: f32,
}

/// What toolpath colors stand for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ColorMode {
    #[default]
    Feature,
    Filament,
    Speed,
    Flow,
    LayerTime,
    LayerTimeLog,
    Height,
    Width,
    Fan,
    Temperature,
    Acceleration,
    Jerk,
    PressureAdvance,
}

impl ColorMode {
    pub const ALL: [ColorMode; 13] = {
        use ColorMode::*;
        [
            Feature,
            Filament,
            Speed,
            Flow,
            LayerTime,
            LayerTimeLog,
            Height,
            Width,
            Fan,
            Temperature,
            Acceleration,
            Jerk,
            PressureAdvance,
        ]
    };

    pub fn is_categorical(self) -> bool {
        matches!(self, Self::Feature | Self::Filament)
    }

    /// Name and unit.
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Feature => ("Feature", ""),
            Self::Filament => ("Filament", ""),
            Self::Speed => ("Speed", "mm/s"),
            Self::Flow => ("Flow", "mm³/s"),
            Self::LayerTime => ("Layer time", "s"),
            Self::LayerTimeLog => ("Short layers", "s"),
            Self::Height => ("Layer height", "mm"),
            Self::Width => ("Line width", "mm"),
            Self::Fan => ("Fan speed", "%"),
            Self::Temperature => ("Temperature", "°C"),
            Self::Acceleration => ("Acceleration", "mm/s²"),
            Self::Jerk => ("Jerk", "mm/s"),
            Self::PressureAdvance => ("Pressure advance", ""),
        }
    }
}

/// Bounds of a numeric color mode.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ValueRange {
    pub min: f32,
    pub max: f32,
}

/// Which moves are shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Visibility {
    features: u32,
    kinds: u32,
}

impl Default for Visibility {
    /// Everything printed, plus seams; no travel.
    fn default() -> Self {
        Self { features: !0, kinds: 1 << Kind::Extrude as u32 | 1 << Kind::Seam as u32 }
    }
}

impl Visibility {
    pub fn feature(&self, feature: Feature) -> bool {
        self.features >> feature as u32 & 1 == 1
    }

    pub fn set_feature(&mut self, feature: Feature, on: bool) {
        self.features = self.features & !(1 << feature as u32) | (on as u32) << feature as u32;
    }

    /// Whether anything shows that is not a move, such as seams.
    pub(crate) fn has_events(&self) -> bool {
        self.kinds >> Kind::Retract as u32 != 0
    }

    pub fn kind(&self, kind: Kind) -> bool {
        self.kinds >> kind as u32 & 1 == 1
    }

    pub fn set_kind(&mut self, kind: Kind, on: bool) {
        self.kinds = self.kinds & !(1 << kind as u32) | (on as u32) << kind as u32;
    }

    pub fn only(feature: Feature) -> Self {
        Self { features: 1 << feature as u32, ..Self::default() }
    }

    pub(crate) fn masks(&self) -> [u32; 2] {
        [self.features, self.kinds]
    }
}

/// Totals for one feature.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub seconds: f32,
    /// mm³.
    pub volume: f32,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Point {
    position: [u16; 3],
    /// Feature (5 bits), kind (4), tool (6).
    flags: u16,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Size {
    /// Units of 10 µm, enough for lines up to 2.55 mm wide.
    width: u8,
    height: u8,
}

const CHUNK: usize = 1 << 18;
/// States that are looked for among the known ones.
const MOST_PLACES: usize = 1 << 16;
const POSITION_STEP: f32 = 0.01;
const SIZE_STEP: f32 = 0.01;
const SPEED_STEP: f32 = 0.1;

struct Chunk {
    origin: Vec3,
    /// mm per position unit: 10 µm unless the chunk spans more than 655 mm.
    step: f32,
    /// One more than there are moves: the first is where the chunk starts from.
    points: Box<[Point]>,
    sizes: Box<[Size]>,
    speeds: Box<[u16]>,
}

/// An immutable, compact toolpath.
pub struct Toolpath {
    chunks: Vec<Chunk>,
    layers: Vec<Layer>,
    /// Changes of state: the first move they apply to, and which of `known` comes then.
    states: Vec<(u32, u32)>,
    /// Prints go back and forth between few states.
    known: Vec<ToolState>,
    /// A bit for each [`Kind`] that there is.
    kinds: u16,
    count: usize,
    bounds: Aabb,
    usage: [Usage; Feature::ALL.len()],
    /// What takes time besides extruding, by [`Kind`].
    kind_seconds: [f32; Kind::ALL.len()],
}

/// Collects moves in print order.
pub struct ToolpathBuilder {
    done: Toolpath,
    pending: Vec<Vec3>,
    flags: Vec<u16>,
    sizes: Vec<Size>,
    speeds: Vec<u16>,
    state: ToolState,
    /// Where states are in `known`.
    places: FxHashMap<[u32; 6], u32>,
    /// Size of the last line.
    line: Size,
}

impl Default for ToolpathBuilder {
    fn default() -> Self {
        Self::new(Vec3::ZERO)
    }
}

impl ToolpathBuilder {
    pub fn new(start: Vec3) -> Self {
        let done = Toolpath {
            chunks: Vec::new(),
            layers: Vec::new(),
            states: vec![(0, 0)],
            known: vec![ToolState::default()],
            kinds: 0,
            count: 0,
            bounds: Aabb::EMPTY,
            usage: Default::default(),
            kind_seconds: Default::default(),
        };
        let mut pending = Vec::with_capacity(CHUNK + 1);
        pending.push(start);
        Self {
            done,
            pending,
            flags: Vec::new(),
            sizes: Vec::new(),
            speeds: Vec::new(),
            state: ToolState::default(),
            places: FxHashMap::from_iter([(ToolState::default().bits(), 0)]),
            line: Size { width: 40, height: 20 },
        }
    }

    pub fn begin_layer(&mut self, z: f32, height: f32) {
        self.done.layers.push(Layer { first: self.done.count as u32, z, height, seconds: 0.0 });
    }

    pub fn set_state(&mut self, state: ToolState) {
        if state != self.state {
            self.state = state;
            let at = self.done.count as u32;
            let known = &mut self.done.known;
            // Where all states differ, looking for equal ones only costs memory.
            if self.places.len() >= MOST_PLACES {
                self.places = FxHashMap::default();
            }
            let place = *self.places.entry(state.bits()).or_insert_with(|| {
                known.push(state);
                known.len() as u32 - 1
            });
            match self.done.states.last_mut() {
                Some(last) if last.0 == at => last.1 = place,
                _ => self.done.states.push((at, place)),
            }
        }
    }

    /// Adds a move that takes as long as its speed says.
    pub fn push(&mut self, m: Move) {
        let length = self.position().distance(m.to);
        self.push_timed(m, if m.speed > 0.0 { length / m.speed } else { 0.0 });
    }

    /// Where the last move ended.
    fn position(&self) -> Vec3 {
        *self.pending.last().expect("a chunk always has a start point")
    }

    /// Adds a move whose time is known from a better estimate.
    pub fn push_timed(&mut self, m: Move, seconds: f32) {
        if self.done.layers.is_empty() {
            self.begin_layer(m.to.z, m.height);
        }
        let from = self.position();
        let length = from.distance(m.to);
        if let Some(layer) = self.done.layers.last_mut() {
            layer.seconds += seconds;
        }
        if m.kind == Kind::Extrude {
            let usage = &mut self.done.usage[m.feature as usize];
            usage.seconds += seconds;
            usage.volume += length * area(m.width, m.height);
            let half = Vec3::new(m.width * 0.5, m.width * 0.5, 0.0);
            let foot = Vec3::new(0.0, 0.0, m.height);
            for p in [from, m.to] {
                self.done.bounds = self.done.bounds.union(Aabb::new(p - half - foot, p + half));
            }
        } else {
            self.done.kind_seconds[m.kind as usize] += seconds;
        }
        self.done.kinds |= 1 << m.kind as u16;
        self.pending.push(m.to);
        self.flags.push(m.feature as u16 | (m.kind as u16) << 5 | (self.state.tool as u16 & 63) << 9);
        let byte = |mm: f32| (mm / SIZE_STEP).round().clamp(0.0, 255.0) as u8;
        let size = Size { width: byte(m.width), height: byte(m.height) };
        self.sizes.push(match m.kind {
            Kind::Extrude => {
                self.line = size;
                size
            }
            Kind::Travel | Kind::Wipe => size,
            _ => self.line,
        });
        self.speeds.push((m.speed / SPEED_STEP).round().clamp(0.0, 65535.0) as u16);
        self.done.count += 1;
        if self.flags.len() == CHUNK {
            self.seal();
        }
    }

    fn seal(&mut self) {
        let Some(&end) = self.pending.last().filter(|_| !self.flags.is_empty()) else { return };
        let bounds = Aabb::from_points(self.pending.iter().copied());
        let step = (bounds.size().max_element() / 65535.0).max(POSITION_STEP);
        let first = std::iter::once(0).chain(self.flags.drain(..));
        let points = self
            .pending
            .drain(..)
            .zip(first)
            .map(|(p, flags)| {
                let q = ((p - bounds.min) / step).round();
                Point { position: [q.x as u16, q.y as u16, q.z as u16], flags }
            })
            .collect();
        self.done.chunks.push(Chunk {
            origin: bounds.min,
            step,
            points,
            sizes: std::mem::take(&mut self.sizes).into(),
            speeds: std::mem::take(&mut self.speeds).into(),
        });
        self.pending.push(end);
    }

    pub fn finish(mut self) -> Toolpath {
        self.seal();
        self.done.states.shrink_to_fit();
        self.done.known.shrink_to_fit();
        self.done
    }
}

/// Cross-section of a line: a rectangle with semicircular ends.
fn area(width: f32, height: f32) -> f32 {
    let h = height.min(width);
    (width - h) * h + std::f32::consts::PI * 0.25 * h * h
}

impl Toolpath {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn usage(&self, feature: Feature) -> Usage {
        self.usage[feature as usize]
    }

    /// Of moves and events other than extrusions.
    pub fn kind_seconds(&self, kind: Kind) -> f32 {
        self.kind_seconds[kind as usize]
    }

    pub fn has_kind(&self, kind: Kind) -> bool {
        self.kinds >> kind as u16 & 1 == 1
    }

    /// Replaces the estimated layer times with the engine's.
    pub fn set_layer_seconds(&mut self, seconds: &[f32]) {
        for (layer, &s) in self.layers.iter_mut().zip(seconds) {
            layer.seconds = s;
        }
    }

    pub fn layer_moves(&self, layer: usize) -> Range<usize> {
        let first = |i: usize| self.layers.get(i).map_or(self.count, |l| l.first as usize);
        first(layer)..first(layer + 1)
    }

    /// Where the nozzle is after move `index`.
    pub fn position(&self, index: usize) -> Option<Vec3> {
        let chunk = self.chunks.get(index / CHUNK)?;
        let p = chunk.points.get(index % CHUNK + 1)?.position;
        Some(chunk.origin + Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) * chunk.step)
    }

    /// Decodes move `index`, within the precision of the display data.
    pub fn get(&self, index: usize) -> Option<(Move, ToolState)> {
        let chunk = self.chunks.get(index / CHUNK)?;
        let at = index % CHUNK;
        let flags = chunk.points.get(at + 1)?.flags;
        let m = Move {
            to: self.position(index)?,
            width: chunk.sizes[at].width as f32 * SIZE_STEP,
            height: chunk.sizes[at].height as f32 * SIZE_STEP,
            speed: chunk.speeds[at] as f32 * SPEED_STEP,
            feature: Feature::ALL[(flags & 31) as usize],
            kind: Kind::ALL[(flags >> 5 & 15) as usize],
        };
        let change = self.states.partition_point(|s| s.0 as usize <= index) - 1;
        Some((m, self.state(change)))
    }

    /// What a color mode shows of move `index`: a number of its [`ColorMode::label`], or of the feature or filament.
    pub fn value(&self, index: usize, mode: ColorMode) -> Option<f32> {
        let (step, state) = self.get(index)?;
        let layer = || self.layers.partition_point(|layer| layer.first as usize <= index).checked_sub(1);
        let seconds = || Some(self.layers.get(layer()?)?.seconds);
        Some(match mode {
            ColorMode::Feature => step.feature as u8 as f32,
            ColorMode::Filament => state.tool.into(),
            ColorMode::Speed => step.speed,
            ColorMode::Flow => step.speed * area(step.width, step.height),
            ColorMode::Height => step.height,
            ColorMode::Width => step.width,
            ColorMode::LayerTime => seconds()?,
            ColorMode::LayerTimeLog => seconds()?.max(0.01).ln(),
            ColorMode::Fan => state.fan,
            ColorMode::Temperature => state.temperature,
            ColorMode::Acceleration => state.acceleration,
            ColorMode::Jerk => state.jerk,
            ColorMode::PressureAdvance => state.pressure_advance,
        })
    }

    /// The state from a change on.
    fn state(&self, change: usize) -> ToolState {
        self.known[self.states[change].1 as usize]
    }

    /// Bytes held in memory.
    pub fn memory(&self) -> usize {
        self.chunks.iter().map(|c| c.points.len() * 8 + c.sizes.len() * 2 + c.speeds.len() * 2).sum::<usize>()
            + self.layers.capacity() * size_of::<Layer>()
            + self.states.capacity() * size_of::<(u32, u32)>()
            + self.known.capacity() * size_of::<ToolState>()
    }

    /// Calls `each(index in chunk, value)` for every move of a chunk.
    fn values(&self, chunk_index: usize, mode: ColorMode, mut each: impl FnMut(usize, f32)) {
        let chunk = &self.chunks[chunk_index];
        let base = chunk_index * CHUNK;
        let count = chunk.sizes.len();
        let mut runs =
            |starts: &dyn Fn(usize) -> Option<usize>, first: usize, value: &dyn Fn(usize) -> f32| {
                let mut run = first;
                let mut at = 0;
                while at < count {
                    let end = starts(run + 1).map_or(count, |s| (s - base).min(count));
                    let v = value(run);
                    (at..end).for_each(|i| each(i, v));
                    at = end.max(at);
                    run += 1;
                }
            };
        let by_state = |f: fn(&ToolState) -> f32,
                        runs: &mut dyn FnMut(
            &dyn Fn(usize) -> Option<usize>,
            usize,
            &dyn Fn(usize) -> f32,
        )| {
            let first = self.states.partition_point(|s| s.0 as usize <= base) - 1;
            runs(&|i| self.states.get(i).map(|s| s.0 as usize), first, &|i| f(&self.state(i)));
        };
        let layer = |i: usize| self.layers.get(i).map(|l| l.first as usize);
        let first_layer = self.layers.partition_point(|l| l.first as usize <= base) - 1;
        let size = |v: u8| v as f32 * SIZE_STEP;
        match mode {
            ColorMode::Feature => (0..count).for_each(|i| each(i, (chunk.points[i + 1].flags & 31) as f32)),
            ColorMode::Filament => {
                (0..count).for_each(|i| each(i, (chunk.points[i + 1].flags >> 9 & 63) as f32))
            }
            ColorMode::Speed => (0..count).for_each(|i| each(i, chunk.speeds[i] as f32 * SPEED_STEP)),
            ColorMode::Flow => (0..count).for_each(|i| {
                let s = chunk.sizes[i];
                each(i, chunk.speeds[i] as f32 * SPEED_STEP * area(size(s.width), size(s.height)));
            }),
            ColorMode::Height => (0..count).for_each(|i| each(i, size(chunk.sizes[i].height))),
            ColorMode::Width => (0..count).for_each(|i| each(i, size(chunk.sizes[i].width))),
            ColorMode::LayerTime => runs(&layer, first_layer, &|i| self.layers[i].seconds),
            ColorMode::LayerTimeLog => runs(&layer, first_layer, &|i| self.layers[i].seconds.max(0.01).ln()),
            ColorMode::Fan => by_state(|s| s.fan, &mut runs),
            ColorMode::Temperature => by_state(|s| s.temperature, &mut runs),
            ColorMode::Acceleration => by_state(|s| s.acceleration, &mut runs),
            ColorMode::Jerk => by_state(|s| s.jerk, &mut runs),
            ColorMode::PressureAdvance => by_state(|s| s.pressure_advance, &mut runs),
        }
    }

    /// The span of `mode` over all extrusions. For [`ColorMode::LayerTimeLog`] these are logarithms.
    pub fn range(&self, mode: ColorMode) -> ValueRange {
        let empty = ValueRange { min: f32::INFINITY, max: f32::NEG_INFINITY };
        let join = |a: ValueRange, b: ValueRange| ValueRange { min: a.min.min(b.min), max: a.max.max(b.max) };
        let range = (0..self.chunks.len())
            .into_par_iter()
            .map(|c| {
                let points = &self.chunks[c].points;
                let mut range = empty;
                self.values(c, mode, |i, v| {
                    if points[i + 1].flags >> 5 & 15 == Kind::Extrude as u16 {
                        range = join(range, ValueRange { min: v, max: v });
                    }
                });
                range
            })
            .reduce(|| empty, join);
        if range.min > range.max { ValueRange { min: 0.0, max: 0.0 } } else { range }
    }

    /// Writes width, height and the 16-bit color value of each move.
    fn write_attributes(&self, chunk: usize, mode: ColorMode, range: ValueRange, out: &mut [[u8; 4]]) {
        let sizes = &self.chunks[chunk].sizes;
        let scale = if range.max > range.min { 65535.0 / (range.max - range.min) } else { 0.0 };
        self.values(chunk, mode, |i, v| {
            let value = if mode.is_categorical() { v as u16 } else { ((v - range.min) * scale) as u16 };
            let [low, high] = value.to_le_bytes();
            out[i] = [sizes[i].width, sizes[i].height, low, high];
        });
    }
}

pub(crate) struct GpuChunk {
    pub origin: Vec3,
    pub step: f32,
    pub first: usize,
    pub count: usize,
    pub points: wgpu::Buffer,
    pub attributes: wgpu::Buffer,
}

/// A [`Toolpath`] uploaded with the values of one color mode.
pub struct GpuToolpath {
    pub(crate) chunks: Vec<GpuChunk>,
    pub(crate) mode: ColorMode,
    pub(crate) range: ValueRange,
    source: Arc<Toolpath>,
}

impl GpuToolpath {
    /// Safe to call from a worker thread, and worth it: this copies the whole path.
    pub fn new(device: &wgpu::Device, source: Arc<Toolpath>, mode: ColorMode) -> Result<Self, UploadError> {
        let range = source.range(mode);
        let chunks = (0..source.chunks.len())
            .into_par_iter()
            .map(|i| {
                let chunk = &source.chunks[i];
                let points = filled(device, "toolpath points", bytemuck::cast_slice(&chunk.points))?;
                Ok(GpuChunk {
                    origin: chunk.origin,
                    step: chunk.step,
                    first: i * CHUNK,
                    count: chunk.sizes.len(),
                    points,
                    attributes: attributes(device, &source, i, mode, range)?,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { chunks, mode, range, source })
    }

    /// The same path colored by another mode. Shares the position buffers.
    pub fn recolored(&self, device: &wgpu::Device, mode: ColorMode) -> Result<Self, UploadError> {
        let range = self.source.range(mode);
        let chunks = self
            .chunks
            .par_iter()
            .enumerate()
            .map(|(i, c)| {
                let attributes = attributes(device, &self.source, i, mode, range)?;
                Ok(GpuChunk { points: c.points.clone(), attributes, ..*c })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { chunks, mode, range, source: self.source.clone() })
    }

    pub fn source(&self) -> &Arc<Toolpath> {
        &self.source
    }

    pub fn mode(&self) -> ColorMode {
        self.mode
    }

    pub fn range(&self) -> ValueRange {
        self.range
    }

    /// Bytes on the GPU.
    pub fn memory(&self) -> u64 {
        self.chunks.iter().map(|c| c.points.size() + c.attributes.size()).sum()
    }
}

fn attributes(
    d: &wgpu::Device,
    source: &Toolpath,
    chunk: usize,
    mode: ColorMode,
    range: ValueRange,
) -> Result<wgpu::Buffer, UploadError> {
    let mut data = vec![[0u8; 4]; source.chunks[chunk].sizes.len()];
    source.write_attributes(chunk, mode, range, &mut data);
    filled(d, "toolpath attributes", bytemuck::cast_slice(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(count: usize) -> Toolpath {
        let mut builder = ToolpathBuilder::new(Vec3::ZERO);
        for i in 0..count {
            if i % 1000 == 0 {
                let layer = i / 1000;
                builder.begin_layer(0.2 * (layer + 1) as f32, 0.2);
                builder.set_state(ToolState {
                    fan: (layer % 5) as f32 * 25.0,
                    tool: (layer % 3) as u8,
                    ..Default::default()
                });
            }
            let t = i as f32 * 0.01;
            builder.push(Move {
                to: Vec3::new(100.0 + 50.0 * t.cos(), 100.0 + 50.0 * t.sin(), 0.2 * (i / 1000 + 1) as f32),
                width: 0.42,
                height: 0.2,
                speed: 20.0 + (i % 300) as f32,
                feature: Feature::ALL[i % 12],
                kind: if i % 50 == 0 { Kind::Travel } else { Kind::Extrude },
            });
        }
        builder.finish()
    }

    #[test]
    fn round_trips_across_chunks() {
        let count = CHUNK * 2 + 1234;
        let path = sample(count);
        assert_eq!((path.len(), path.chunks.len(), path.layers().len()), (count, 3, count.div_ceil(1000)));
        for i in [0, 1, 999, 1000, CHUNK - 1, CHUNK, CHUNK + 1, count - 1] {
            let (m, state) = path.get(i).unwrap();
            let t = i as f32 * 0.01;
            let expected =
                Vec3::new(100.0 + 50.0 * t.cos(), 100.0 + 50.0 * t.sin(), 0.2 * (i / 1000 + 1) as f32);
            assert!(m.to.distance(expected) < 0.02, "move {i}: {} vs {expected}", m.to);
            assert_eq!(m.feature, Feature::ALL[i % 12]);
            assert_eq!(state.tool as usize, i / 1000 % 3);
            assert!((m.speed - (20.0 + (i % 300) as f32)).abs() < 0.06);
        }
        assert!(path.get(count).is_none());
        assert_eq!(path.layer_moves(1), 1000..2000);
    }

    #[test]
    fn values_agree_with_decoded_moves() {
        let path = sample(CHUNK + 5000);
        for mode in ColorMode::ALL {
            let mut seen = 0;
            for chunk in 0..path.chunks.len() {
                path.values(chunk, mode, |i, v| {
                    let index = chunk * CHUNK + i;
                    seen += 1;
                    if !index.is_multiple_of(997) {
                        return;
                    }
                    let (m, state) = path.get(index).unwrap();
                    let layer = &path.layers()[index / 1000];
                    let expected = match mode {
                        ColorMode::Feature => m.feature as u8 as f32,
                        ColorMode::Filament => state.tool as f32,
                        ColorMode::Speed => m.speed,
                        ColorMode::Flow => m.speed * area(m.width, m.height),
                        ColorMode::LayerTime => layer.seconds,
                        ColorMode::LayerTimeLog => layer.seconds.ln(),
                        ColorMode::Height => m.height,
                        ColorMode::Width => m.width,
                        ColorMode::Fan => state.fan,
                        _ => 0.0,
                    };
                    assert!((v - expected).abs() < 1e-3, "{mode:?} at {index}: {v} vs {expected}");
                });
            }
            assert_eq!(seen, path.len(), "{mode:?}");
        }
        let speed = path.range(ColorMode::Speed);
        assert!((speed.min - 21.0).abs() < 0.1 && (speed.max - 319.0).abs() < 0.1, "{speed:?}");
    }

    #[test]
    fn stays_compact() {
        let path = sample(CHUNK * 4);
        assert!(path.memory() as f32 / (path.len() as f32) < 12.1);
    }

    #[test]
    fn states_are_shared() {
        let path = |state: &dyn Fn(usize) -> f32| {
            let mut builder = ToolpathBuilder::default();
            for i in 0..300_000 {
                builder.set_state(ToolState { fan: state(i), ..ToolState::default() });
                let to = Vec3::X * (i % 200) as f32;
                let kind = if i == 7 { Kind::Wipe } else { Kind::Extrude };
                builder.push(Move { to, width: 0.4, height: 0.2, speed: 50.0, feature: Feature::Brim, kind });
            }
            builder.finish()
        };
        let back_and_forth = |i: usize| (i % 3) as f32 * 30.0;
        let few = path(&back_and_forth);
        // 12 bytes for the move and 8 for the change.
        assert!(few.memory() < 21 * few.len(), "{}", few.memory());
        assert!([3, 1000, 299_999].iter().all(|i| few.get(*i).unwrap().1.fan == back_and_forth(*i)));
        let many = path(&|i| i as f32);
        assert!([3, 70_000, 299_999].iter().all(|i| many.get(*i).unwrap().1.fan == *i as f32));
        assert!(few.has_kind(Kind::Wipe) && few.has_kind(Kind::Extrude) && !few.has_kind(Kind::Travel));
    }

    #[test]
    fn visibility_masks() {
        let mut v = Visibility::default();
        assert!(v.feature(Feature::Support) && !v.kind(Kind::Travel));
        v.set_feature(Feature::Support, false);
        v.set_kind(Kind::Travel, true);
        assert!(!v.feature(Feature::Support) && v.feature(Feature::Brim) && v.kind(Kind::Travel));
        assert!(Visibility::only(Feature::Bridge).feature(Feature::Bridge));
    }
}
