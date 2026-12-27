//! Finds what is wrong with settings and arrangement before anything is sliced.
//!
//! Collisions with the prime tower are only guessed here. They are checked where the tower is planned, since its size is
//! not known before.
// Orca: Print.cpp::Print::validate. There, checking stops at the first error.

use rslicer_config::enums::{
    BedType, GcodeFlavor, PrimeVolumeMode, PrintSequence, SkirtType, SupportPattern, SupportStyle,
    SupportType, TimelapseMode, WallSequence,
};
use rslicer_config::mixed::MixedFilaments;
use rslicer_config::{
    DynamicConfig, FloatOrPercent, Key, List, Lookup, OptionId, Settings, Value, keys, queries,
    validate as config,
};
use rslicer_gcode::emit::reserved_tags;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, EPSILON_MM, Point, PointsExt, Polygon, ROUND, UNITS_PER_MM};
use rslicer_model::{BuildVolume, Clash, CopyOutline, Reach, SequentialClearance, clashes};
use rslicer_print::{FilamentId, Flow, FlowRole, Severity, region_filaments};

use crate::plate::{Plate, PrintObject, has_brim, has_support};
use crate::problem::{Problem, Reason};
use crate::snapshot::{ENFORCED, Snapshot};
use rslicer_model::PartKind;

/// Settles a plate and checks it, which takes milliseconds. It can be sliced unless one of the problems is an error.
pub fn check(snapshot: &Snapshot) -> Result<(Plate, Vec<Problem>), Vec<Problem>> {
    let plate = Plate::new(snapshot)?;
    let problems = validate(&plate);
    Ok((plate, problems))
}

fn validate(plate: &Plate) -> Vec<Problem> {
    let mut check = Check { plate, config: &plate.config, problems: plate.notes.clone() };
    check.settings();
    check.filaments();
    check.printer();
    check.sequence();
    check.placement();
    for object in &plate.objects {
        check.object(object);
    }
    check.tower();
    check.limits();
    // Copies turned differently are objects of their own but share most problems.
    let mut problems: Vec<Problem> = Vec::with_capacity(check.problems.len());
    for problem in check.problems {
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }
    problems.sort_by_key(|p| !p.is_error());
    problems
}

struct Check<'a> {
    plate: &'a Plate,
    config: &'a DynamicConfig,
    problems: Vec<Problem>,
}

impl Check<'_> {
    fn error(&mut self, setting: impl Into<OptionId>, reason: Reason) {
        self.problems.push(Problem::error(reason).with_setting(setting));
    }

    fn warn(&mut self, setting: impl Into<OptionId>, reason: Reason) {
        self.problems.push(Problem::warning(reason).with_setting(setting));
    }

    /// A warning about what can break something.
    fn alarm(&mut self, setting: impl Into<OptionId>, reason: Reason) {
        let problem = Problem { warning: Some(Severity::Critical), ..Problem::error(reason) };
        self.problems.push(problem.with_setting(setting));
    }

    fn is(&self, key: Key<bool>) -> bool {
        self.config.get_or_default(key)
    }

    fn copies(&self) -> usize {
        self.plate.objects.iter().map(|o| o.copies.len()).sum()
    }

    fn by_object(&self) -> bool {
        self.config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject && self.copies() > 1
    }

    fn settings(&mut self) {
        for invalid in config::validate(self.config, true) {
            self.error(invalid.id, Reason::Setting(invalid.reason));
        }
        let mixed = MixedFilaments::of(self.config);
        if !self.is(keys::LAYER_MIXED_COLOR_SUBLAYERS)
            && self.plate.filaments.iter().any(|f| mixed.gradient(f.index()).is_some())
        {
            self.warn(keys::LAYER_MIXED_COLOR_SUBLAYERS, Reason::GradientNeedsSublayers);
        }
        if self.is(keys::WALL_PRECISE_OUTER)
            && self.config.get_or_default(keys::WALL_ORDER) != WallSequence::InnerOuter
        {
            self.warn(keys::WALL_PRECISE_OUTER, Reason::PreciseWallNeedsInnerFirst);
        }
        self.extruder_reset();
        self.reserved_comments();
    }

    /// Finds comments in custom G-code that previews and printers would misread.
    // Orca: Tab.cpp::Tab::validate_custom_gcode
    fn reserved_comments(&mut self) {
        for id in OptionId::all().filter(|id| id.def().is_gcode) {
            let texts: &[_] = match self.config.value(id) {
                Some(Value::Str(text)) => std::slice::from_ref(text),
                Some(Value::Strs(texts)) => texts,
                _ => continue,
            };
            let mut found = texts.iter().flat_map(|text| reserved_tags(&self.plate.print, text));
            if let Some(comment) = found.next() {
                self.warn(id, Reason::ReservedComment(comment.trim_end().to_owned()));
            }
        }
    }

    /// Firmware may not know commands in lowercase, while the slicer counts from zero after them.
    fn extruder_reset(&mut self) {
        let before = Resets::find(&self.config.get_or_default(keys::GCODE_BEFORE_LAYER_CHANGE));
        let layer = Resets::find(&self.config.get_or_default(keys::GCODE_LAYER_CHANGE));
        for (key, resets) in [(keys::GCODE_BEFORE_LAYER_CHANGE, &before), (keys::GCODE_LAYER_CHANGE, &layer)]
        {
            if resets.any && !resets.exact {
                self.error(key, Reason::ResetInLowercase);
            }
        }
    }

    fn filaments(&mut self) {
        let list = |key| self.config.get_or_default(key);
        let ratios = list(keys::FLOW_RATIO);
        let used: Vec<usize> = self.plate.filaments.iter().map(|f| f.index()).collect();
        if let Some(filament) = used.iter().find(|f| ratios.get(**f).is_some_and(|r| r.is_nan() || *r <= 0.0))
        {
            self.error(keys::FLOW_RATIO, Reason::NoFlow { filament: filament + 1 });
        }
        if self.plate.tools.nozzles().len() < 2 && used.len() > 1 {
            self.temperatures(&used);
        }
        self.heat(&used);
        self.pulls(&used);
        self.flushes(&used);
        self.bed(&used);
        self.pressure_advance(&used);
    }

    // Orca: Print.cpp::Print::check_multi_filament_valid
    fn temperatures(&mut self, used: &[usize]) {
        let config = self.config;
        let at = |key: Key<List<i32>>, filament| config.get_or_default(key).at(filament);
        let together: Vec<Vec<usize>> =
            if config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject {
                self.plate.objects.iter().map(|o| o.filaments.iter().map(|f| f.index()).collect()).collect()
            } else {
                vec![used.to_vec()]
            };
        for filaments in together.iter().filter(|f| f.len() > 1) {
            // Unknown ranges fit everything.
            let ranges: Vec<_> = filaments
                .iter()
                .map(|f| {
                    let low = at(keys::TEMPERATURE_MIN_NOZZLE, *f);
                    let high = at(keys::TEMPERATURE_MAX_NOZZLE, *f);
                    (at(keys::TEMPERATURE_NOZZLE, *f), low, if high == 0 { i32::MAX } else { high })
                })
                .collect();
            if ranges.iter().any(|(_, low, high)| low >= high) {
                return self.error(keys::TEMPERATURE_MIN_NOZZLE, Reason::TemperatureRange);
            }
            let fits =
                |(t, _, _): &(i32, i32, i32), (_, low, high): &(i32, i32, i32)| (low..=high).contains(&t);
            // Two colors of one filament go together, even if its own G-code heats the nozzle and the setting says 0.
            if ranges.iter().any(|a| ranges.iter().any(|b| a != b && !fits(a, b))) {
                return self.error(keys::TEMPERATURE_NOZZLE, Reason::TemperaturesApart);
            }
        }
    }

    /// Files of strangers and slips of the finger can ask for anything, and firmwares do not always stop it.
    // Orca: ConfigManipulation.cpp::check_nozzle_temperature_range. That only looks while a setting is edited, and nothing
    // there looks at beds.
    fn heat(&mut self, used: &[usize]) {
        /// °C. The hottest nozzles on the market reach this.
        const HOTTEST_NOZZLE: i32 = 500;
        /// What desktop printers reach, and what no plastic for printing needs.
        const HOT_BED: i32 = 120;
        const HOTTEST_BED: i32 = 200;
        /// How much hotter than for printing filaments may be flushed. Vendors go up to 100 °C.
        const FLUSH_ROOM: i32 = 110;
        /// How much hotter a nozzle may be when a filament comes back. Vendors use 20 °C.
        const PREHEAT_ROOM: i32 = 20;
        let config = self.config;
        let at = |key: Key<List<i32>>, filament| config.get_or_default(key).at(filament);
        let printing = [keys::TEMPERATURE_FIRST_LAYER_NOZZLE, keys::TEMPERATURE_NOZZLE];
        let others = [
            keys::FLUSH_TEMPERATURE,
            keys::FLUSH_FAST_TEMPERATURE,
            keys::PRIME_TOWER_INTERFACE_TEMPERATURE,
            keys::TEMPERATURE_IDLE_NOZZLE,
            keys::RAMMING_EXTRUDER_CHANGE_PRE_COOLING_TEMPERATURE,
            keys::RAMMING_HOTEND_CHANGE_PRE_COOLING_TEMPERATURE,
            // For flushing, unless there is a temperature for it.
            keys::TEMPERATURE_MAX_NOZZLE,
        ];
        let beds = bed_temperatures(config.get_or_default(keys::BED_TYPE));
        let (first, usual) = beds.unwrap_or((
            keys::TEMPERATURE_FIRST_LAYER_BED_HIGH_TEMPERATURE,
            keys::TEMPERATURE_BED_HIGH_TEMPERATURE,
        ));
        for &f in used {
            let filament = f + 1;
            for key in printing.into_iter().chain(others) {
                let celsius = at(key, f);
                if celsius > HOTTEST_NOZZLE {
                    self.error(key, Reason::NozzleTooHot { filament, celsius });
                }
            }
            let (lowest, highest) =
                (at(keys::TEMPERATURE_MIN_NOZZLE, f), at(keys::TEMPERATURE_MAX_NOZZLE, f));
            let is_too_hot = |celsius| highest > 0 && (highest + 1..=HOTTEST_NOZZLE).contains(&celsius);
            for key in others.into_iter().filter(|key| is_too_hot(at(*key, f))) {
                let celsius = at(key, f);
                self.alarm(key, Reason::HotterThanFilament { filament, celsius, highest });
            }
            let printed = at(keys::TEMPERATURE_NOZZLE, f).max(at(keys::TEMPERATURE_FIRST_LAYER_NOZZLE, f));
            if printed > 0 && highest <= HOTTEST_NOZZLE && highest > printed + FLUSH_ROOM {
                let reason = Reason::FlushedTooHot { filament, celsius: highest, usual: printed };
                self.alarm(keys::TEMPERATURE_MAX_NOZZLE, reason);
            }
            // What is added to the temperature between two uses of a filament.
            let preheat = config.get_or_default(keys::TEMPERATURE_PREHEAT_CHANGE).at(f);
            let standby = config.get_or_default(keys::OOZE_PREVENTION_TEMPERATURE_CHANGE);
            // Below zero it heats.
            let cooling = config.get_or_default(keys::PRIME_TOWER_TEMPERATURE_DROP).at(f);
            for (key, more, room) in [
                (keys::TEMPERATURE_PREHEAT_CHANGE.id, preheat.ceil() as i32, PREHEAT_ROOM),
                (keys::OOZE_PREVENTION_TEMPERATURE_CHANGE.id, standby, 0),
                (keys::PRIME_TOWER_TEMPERATURE_DROP.id, (-cooling).ceil() as i32, 0),
            ] {
                let celsius = printed.saturating_add(more);
                if more > 0 && celsius > HOTTEST_NOZZLE {
                    self.error(key, Reason::NozzleTooHot { filament, celsius });
                } else if more > 0 && is_too_hot(celsius.saturating_sub(room)) {
                    self.alarm(key, Reason::HotterThanFilament { filament, celsius, highest });
                }
            }
            for key in printing {
                let celsius = at(key, f);
                if is_too_hot(celsius) {
                    self.alarm(key, Reason::HotterThanFilament { filament, celsius, highest });
                } else if (1..lowest).contains(&celsius) {
                    self.warn(key, Reason::ColderThanFilament { filament, celsius, lowest });
                }
            }
            for key in [first, usual] {
                let celsius = at(key, f);
                let reason = Reason::BedTooHot { filament, celsius };
                if celsius > HOTTEST_BED {
                    self.error(key, reason);
                } else if celsius > HOT_BED {
                    self.alarm(key, reason);
                }
            }
        }
    }

    /// Whether filaments are pulled back so far that they leave the extruder, which then only grinds them.
    fn pulls(&mut self, used: &[usize]) {
        /// mm. Vendors go up to 70, for printers that change filaments through a tube.
        const LONG: f64 = 100.0;
        const LONGEST: f64 = 500.0;
        for key in [
            keys::RETRACTION_LENGTH,
            keys::RETRACTION_TOOL_CHANGE_LENGTH,
            keys::RETRACTION_EXTRA_RESTART_LENGTH,
            keys::RETRACTION_TOOL_CHANGE_EXTRA_RESTART_LENGTH,
        ] {
            let lengths = self.config.get_or_default(key);
            let longest =
                used.iter().map(|f| (lengths.at(*f), f + 1)).max_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
            let Some((length, filament)) = longest else { continue };
            let reason = Reason::PulledTooFar { filament, length };
            if length.abs() > LONGEST {
                self.error(key, reason);
            } else if length.abs() > LONG {
                self.alarm(key, reason);
            }
        }
    }

    /// Whether changes of filament push out absurd amounts.
    fn flushes(&mut self, used: &[usize]) {
        /// mm³. From black to white, printers need some 800, and careful people double that.
        const MUCH: f64 = 3000.0;
        const MOST: f64 = 10_000.0;
        let nozzles = self.plate.tools.nozzles().len().max(1);
        let matrix = self.config.get_or_default(keys::PROJECT_FLUSH_VOLUMES);
        let is_fast = self.config.get_or_default(keys::PROJECT_PRIME_VOLUME_MODE) == PrimeVolumeMode::Fast;
        let key = if is_fast { keys::PROJECT_FLUSH_FAST_MULTIPLIER } else { keys::PROJECT_FLUSH_MULTIPLIER };
        let factors = self.config.get_or_default(key);
        let mut volume = 0.0f64;
        for nozzle in 0..nozzles {
            let volumes = queries::flush_volumes(&matrix, nozzle, nozzles);
            let size = volumes.len().isqrt();
            let pairs = used.iter().flat_map(|a| used.iter().map(move |b| (*a, *b)));
            let pairs = pairs.filter(|(a, b)| a != b && *a < size && *b < size);
            volume = pairs.fold(volume, |most, (a, b)| most.max(volumes[a * size + b] * factors.at(nozzle)));
        }
        if volume > MOST {
            self.error(key, Reason::FlushedTooMuch { volume });
        } else if volume > MUCH {
            self.alarm(key, Reason::FlushedTooMuch { volume });
        }
    }

    fn first_layer(&mut self) {
        self.problems.extend(low_first_layer(self.config, 0.0));
    }

    fn bed(&mut self, used: &[usize]) {
        let is_bambu = self.plate.is_bambu;
        if !is_bambu && !self.is(keys::CAPABILITIES_MULTIPLE_BED_TYPES) {
            return;
        }
        let Some((_, key)) = bed_temperatures(self.config.get_or_default(keys::BED_TYPE)) else {
            return;
        };
        let temperatures = self.config.get_or_default(key);
        for filament in used.iter().filter(|f| temperatures.at(**f) == 0) {
            let reason = Reason::BedType { filament: filament + 1 };
            // Others may well mean to leave the bed cold.
            if is_bambu { self.error(key, reason) } else { self.warn(key, reason) }
        }
    }

    fn pressure_advance(&mut self, used: &[usize]) {
        let models = self.config.get_or_default(keys::PRESSURE_ADVANCE_ADAPTIVE_MODEL);
        let enabled = [keys::PRESSURE_ADVANCE_ENABLED, keys::PRESSURE_ADVANCE_ADAPTIVE_ENABLED]
            .map(|k| self.config.get_or_default(k));
        let mut on = used.iter().filter(|f| enabled.iter().all(|e| e.at(**f)));
        if on.any(|f| models.at(*f).trim().is_empty()) {
            self.warn(keys::PRESSURE_ADVANCE_ADAPTIVE_MODEL, Reason::NoPressureModel);
        }
    }

    /// Kinds of printers that rslicer cannot drive.
    fn printer(&mut self) {
        self.first_layer();
        if self.is(keys::BELT_ENABLED) {
            self.error(keys::BELT_ENABLED, Reason::BeltPrinter);
        }
        let mode = self.config.get_or_default(keys::INDEPENDENT_EXTRUDERS_MODE);
        if self.is(keys::INDEPENDENT_EXTRUDERS_ENABLED)
            && !mode.is_empty()
            && !mode.eq_ignore_ascii_case("primary")
        {
            self.error(keys::INDEPENDENT_EXTRUDERS_MODE, Reason::ParallelMode);
        }
    }

    fn sequence(&mut self) {
        let by_object = self.by_object();
        if by_object {
            if self.config.get_or_default(keys::TIMELAPSE_TYPE) == TimelapseMode::Smooth {
                self.error(keys::TIMELAPSE_TYPE, Reason::NotByObject("Smooth timelapse"));
            }
            if self.is(keys::CLUMPING_DETECTION_ENABLED) {
                self.error(keys::CLUMPING_DETECTION_ENABLED, Reason::NotByObject("Clumping detection"));
            }
        } else if self.is(keys::CLUMPING_DETECTION_ENABLED) && !self.is(keys::PRIME_TOWER_ENABLED) {
            self.warn(keys::PRIME_TOWER_ENABLED, Reason::ClumpingNeedsTower);
        }
        if self.is(keys::SPIRAL_VASE_ENABLED) {
            if self.copies() > 1 && !by_object {
                self.error(keys::SEQUENCE_MODE, Reason::SpiralNeedsByObject);
            }
            let mixed = MixedFilaments::of(self.config);
            for object in &self.plate.objects {
                if object.filaments.len() > 1 || object.filaments.iter().any(|f| mixed.is_mixed(f.index())) {
                    self.problems.push(
                        Problem::error(Reason::SpiralWithFilaments)
                            .of_object(object.source)
                            .with_setting(keys::SPIRAL_VASE_ENABLED),
                    );
                }
            }
        }
    }

    /// Whether everything is on the bed and out of each other's way.
    // Orca: Print.cpp::Print::sequential_print_clearance_valid, layered_print_cleareance_valid
    fn placement(&mut self) {
        /// Lines are printed within the outline, and most objects only touch the edge with their corners. The finished
        /// moves are checked exactly.
        const ROOM: f64 = 1.0;
        /// How far an object is printed beyond its outline for certain, in mm. It takes much memory to slice something far
        /// larger than any bed.
        fn certain_growth(object: &PrintObject) -> Option<(OptionId, f64)> {
            let walls = object.config.xy_compensation.contour.max(0.0);
            let raft = if object.config.raft.layers > 0 {
                object.config.raft.first_layer_expansion.max(0.0)
            } else {
                0.0
            };
            let setting = if raft > walls {
                keys::RAFT_FIRST_LAYER_EXPANSION.id
            } else {
                keys::XY_COMPENSATION_CONTOUR.id
            };
            (walls + raft > ROOM).then_some((setting, walls + raft))
        }
        let volume = BuildVolume::of(self.config);
        let polygon = |points: &[DVec2]| -> Polygon { points.iter().map(|p| Point::from_mm(*p)).collect() };
        let bed = polygon(&volume.outline.points()).offset(10.0);
        let mut outlines: Vec<CopyOutline<usize>> = Vec::new();
        // The carriage goes to the other side of where a nozzle prints.
        let nozzles = self.config.get_or_default(keys::EXTRUDER_OFFSET);
        let nozzles = self.plate.filaments.iter().map(|f| nozzles.at(self.plate.tools.tool(*f).0.into()));
        let mut offsets: Vec<DVec2> = nozzles.filter(|offset| *offset != DVec2::ZERO).collect();
        offsets.dedup();
        for object in &self.plate.objects {
            let (hull, bounds) = object.hull_from_above();
            let grown = certain_growth(object)
                .map(|(setting, by)| (setting, hull.offset_with((by - ROOM) * UNITS_PER_MM, ROUND)));
            let (mut is_carriage_outside, mut is_grown_outside) = (false, false);
            for copy in &object.copies {
                let mut hull = hull.clone();
                hull.translate(copy.to_vector());
                if !hull.difference(&bed).is_empty() {
                    self.problems.push(Problem::error(Reason::OutsideBed).of_object(object.source));
                }
                is_carriage_outside |= offsets.iter().any(|offset| {
                    let mut hull = hull.clone();
                    hull.translate(Point::from_mm(-*offset).to_vector());
                    !hull.difference(&bed).is_empty()
                });
                is_grown_outside |= grown.as_ref().is_some_and(|(_, hull)| {
                    let mut hull = hull.clone();
                    hull.translate(copy.to_vector());
                    !hull.difference(&bed).is_empty()
                });
                let is_blocked = |v: &rslicer_config::exclusions::ExcludedVolume| {
                    bounds.min.z < v.z_max && bounds.max.z > v.z_min && polygon(&v.outline).overlaps(&hull)
                };
                if volume.excluded.iter().any(is_blocked) {
                    self.problems.push(Problem::error(Reason::InExcludedArea).of_object(object.source));
                }
                let reach = Reach::certain(&object.config.to_dynamic());
                outlines.push(CopyOutline::new(object.source, hull, bounds.max.z, reach));
            }
            if let Some((setting, _)) = grown.filter(|_| is_grown_outside) {
                let problem = Problem::error(Reason::GrownOffBed).of_object(object.source);
                self.problems.push(problem.with_setting(setting));
            }
            if is_carriage_outside {
                let problem = Problem::error(Reason::CarriageOutsideBed).of_object(object.source);
                let problem = Problem { warning: Some(Severity::Critical), ..problem };
                self.problems.push(problem.with_setting(keys::EXTRUDER_OFFSET));
            }
        }
        if self.by_object() {
            self.problems.extend(in_turn(outlines, self.config, queries::skirt_reach(self.config)));
        } else {
            for (i, b) in outlines.iter().enumerate() {
                if outlines[..i]
                    .iter()
                    .any(|a| a.hull.bounds().intersects(b.hull.bounds()) && a.hull.overlaps(&b.hull))
                {
                    self.problems.push(Problem::warning(Reason::TooClose).of_object(b.id));
                }
            }
        }
    }

    fn object(&mut self, object: &PrintObject) {
        let config = object.config.to_dynamic();
        let mut found: Vec<Problem> = Vec::new();
        // Objects and their parts have settings of their own. Spirals are checked for the plate.
        let regions = object.region_configs().iter().map(|region| region.to_dynamic());
        for config in std::iter::once(config.clone()).chain(regions) {
            for invalid in config::validate(&config, false) {
                let problem = Problem::error(Reason::Setting(invalid.reason)).with_setting(invalid.id);
                // What the plate has too is said already.
                if !self.problems.contains(&problem) && !found.contains(&problem) {
                    found.push(problem);
                }
            }
        }
        let error = |key: OptionId, reason| Problem::error(reason).with_setting(key);
        let diameters: Vec<f64> =
            self.plate.filaments.iter().map(|f| self.plate.tools.nozzle(*f).diameter).collect();
        let smallest = diameters.iter().copied().fold(f64::INFINITY, f64::min);

        // The height of the build volume.
        let limit = self.config.get_or_default(keys::BED_PRINTABLE_HEIGHT) + EPSILON_MM;
        if let Some(top) = object.plan.layers().last()
            && limit > EPSILON_MM
            && top.print_z > limit
        {
            let fits = object.slicing.object_bottom() + object.slicing.object_height <= limit
                && object.slicing.z_scale > 1.0;
            found.push(Problem::error(if fits { Reason::GrownTooHigh } else { Reason::TooHigh }));
        }

        let supported = has_support(&object.config);
        if supported {
            self.supports(object, &config, &mut found);
        } else if object.object.parts.iter().any(|p| {
            p.kind == PartKind::SupportEnforcer
                || p.kind == PartKind::Solid && p.supports.states().any(|s| s == ENFORCED)
        }) {
            found.push(Problem::warning(Reason::EnforcersWithoutSupport).with_setting(keys::SUPPORT_ENABLED));
        }

        // Layer heights.
        let raft = config.get_or_default(keys::RAFT_LAYERS);
        let first_nozzle = if raft > 0 {
            let filament =
                if raft == 1 { keys::FILAMENT_FOR_SUPPORT_INTERFACE } else { keys::FILAMENT_FOR_SUPPORT };
            FilamentId::from_config(config.get_or_default(filament))
                .map_or(smallest, |f| self.plate.tools.nozzle(f).diameter)
        } else {
            smallest
        };
        if self.config.get_or_default(keys::LAYER_FIRST_LAYER_HEIGHT) > first_nozzle {
            found.push(error(keys::LAYER_FIRST_LAYER_HEIGHT.into(), Reason::LayerOverNozzle));
        }
        let height = config.get_or_default(keys::LAYER_HEIGHT);
        if height > smallest {
            found.push(error(keys::LAYER_HEIGHT.into(), Reason::LayerOverNozzle));
        }

        // Line widths.
        // Round lines, as wide as they are high, stick badly but can be printed.
        let thin = |key: OptionId, width: Option<FloatOrPercent>| -> Option<Problem> {
            let width = width.map_or(0.0, |w| w.over(smallest));
            match width {
                w if w == 0.0 || w > height + EPSILON_MM => None,
                w if w < height - EPSILON_MM => Some(error(key, Reason::ThinLines)),
                _ => Some(Problem::warning(Reason::RoundLines).with_setting(key)),
            }
        };
        let widths =
            [keys::LINE_WIDTH_DEFAULT].into_iter().chain(supported.then_some(keys::LINE_WIDTH_SUPPORT));
        found.extend(widths.filter_map(|key| thin(key.into(), config.get(key))));
        let thin_bridges =
            config.get_or_default(keys::BRIDGE_THICK) && config.get_or_default(keys::INTERNAL_BRIDGE_THICK);
        for region in object.region_configs() {
            let region_config = region.to_dynamic();
            let walls = [
                keys::LINE_WIDTH_INNER_WALL,
                keys::LINE_WIDTH_OUTER_WALL,
                keys::LINE_WIDTH_SPARSE_INFILL,
                keys::LINE_WIDTH_INTERNAL_SOLID_INFILL,
                keys::LINE_WIDTH_TOP_SURFACE,
            ];
            found.extend(walls.into_iter().filter_map(|key| thin(key.into(), region_config.get(key))));
            let width = region_config.get_or_default(keys::LINE_WIDTH_BRIDGE);
            let mut filaments = Vec::new();
            region_filaments(region, &self.plate.tools, has_brim(&object.config), &mut filaments);
            for filament in filaments {
                let nozzle = self.plate.tools.nozzle(filament).diameter;
                let width = width.over(nozzle);
                if width > nozzle {
                    found.push(error(keys::LINE_WIDTH_BRIDGE.into(), Reason::WideBridges));
                } else if width > 0.0 && !thin_bridges && width < height {
                    found.push(error(keys::LINE_WIDTH_BRIDGE.into(), Reason::ThinLines));
                }
            }
        }
        self.problems.extend(found.into_iter().map(|p| p.of_object(object.source)));
    }

    fn supports(&self, object: &PrintObject, config: &DynamicConfig, found: &mut Vec<Problem>) {
        let pattern = config.get_or_default(keys::SUPPORT_PATTERN);
        let warn = |reason| Problem::warning(reason).with_setting(keys::SUPPORT_PATTERN);
        let is_tree = matches!(
            config.get_or_default(keys::SUPPORT_TYPE),
            SupportType::TreeAuto | SupportType::TreeManual
        );
        if !is_tree {
            if matches!(pattern, SupportPattern::Lightning | SupportPattern::Hollow) {
                found.push(warn(Reason::SupportPattern));
            }
            return;
        }
        let style = config.get_or_default(keys::SUPPORT_STYLE);
        if !matches!(style, SupportStyle::Organic | SupportStyle::Default) {
            return;
        }
        if config.get_or_default(keys::SUPPORT_WALL_COUNT) > 1
            && !matches!(pattern, SupportPattern::Hollow | SupportPattern::Default)
        {
            found.push(warn(Reason::OrganicWalls));
        }
        if pattern == SupportPattern::Lightning {
            found.push(warn(Reason::SupportPattern));
        }
        if !object.object.heights.is_empty() {
            let has_steps = object
                .plan
                .layers()
                .windows(2)
                .skip(1)
                .any(|w| (w[0].height - w[1].height).abs() > EPSILON_MM);
            if has_steps {
                found.push(Problem::error(Reason::OrganicHeights).with_setting(keys::SUPPORT_STYLE));
            }
        }
        let filament_for = &object.config.filament_for;
        let width = |filament| -> f64 {
            let nozzle = self.plate.tools.nozzle(self.plate.tools.filament(filament)).diameter;
            let width = FlowRole::Support.resolve_width(
                object.config.line_width.support,
                object.config.line_width.default,
                nozzle,
            );
            Flow::new(width, object.config.layer.height, nozzle).map_or(width, |f| f.width())
        };
        let width = width(filament_for.support).min(width(filament_for.support_interface)) - EPSILON_MM;
        let tip = config.get_or_default(keys::SUPPORT_ORGANIC_TIP_DIAMETER);
        let branch = config.get_or_default(keys::SUPPORT_ORGANIC_BRANCH_DIAMETER);
        if tip < width {
            found.push(Problem::error(Reason::ThinTips).with_setting(keys::SUPPORT_ORGANIC_TIP_DIAMETER));
        }
        if branch < 2.0 * width || branch < tip {
            found.push(
                Problem::error(Reason::ThinBranches).with_setting(keys::SUPPORT_ORGANIC_BRANCH_DIAMETER),
            );
        }
    }

    fn tower(&mut self) {
        if self.is(keys::PRIME_TOWER_ENABLED) && self.plate.objects.iter().any(|o| o.config.layer.precise_z) {
            self.warn(keys::LAYER_PRECISE_Z, Reason::PreciseHeightWithTower);
        }
        // It is off by now if it has no use.
        if !self.is(keys::PRIME_TOWER_ENABLED) {
            return;
        }
        let filament = self.config.get_or_default(keys::FILAMENT_FOR_PRIME_TOWER);
        if filament > 0 && MixedFilaments::of(self.config).is_mixed(filament as usize - 1) {
            self.error(keys::FILAMENT_FOR_PRIME_TOWER, Reason::MixedTowerFilament);
        }
        let diameters = self.config.get_or_default(keys::MATERIAL_DIAMETER);
        let size = |f: &FilamentId| (self.plate.tools.nozzle(*f).diameter, diameters.at(f.index()));
        let first = size(&self.plate.filaments[0]);
        let differs = |(nozzle, filament): (f64, f64)| {
            (nozzle - first.0).abs() > EPSILON_MM || ((filament - first.1) / first.1).abs() > 0.1
        };
        if self.plate.filaments.iter().map(size).any(differs) {
            self.warn(keys::PRIME_TOWER_ENABLED, Reason::TowerWithSizes);
        }
        self.problems.extend(self.plate.guess_tower_problems());
        // Objects of one filament need the tower only if their support has another one, which slicing finds out.
        let colors: std::collections::BTreeSet<_> =
            self.plate.objects.iter().flat_map(|o| &o.filaments).collect();
        if colors.len() > 1 {
            self.shared_layers();
        }
    }

    /// The tower grows with the objects, so all of them need the same layers up to the height of the lower one.
    // Orca: Print.cpp::Print::validate_wipe_tower_layering
    fn shared_layers(&mut self) {
        let Some(tallest) = self.plate.objects.iter().max_by_key(|o| o.plan.len()) else { return };
        let reference = tallest.plan.layers();
        for object in &self.plate.objects {
            let raft = object.slicing.raft_layers() != tallest.slicing.raft_layers();
            // The last layers may differ if they are fitted to the object's height.
            let own = object.plan.layers();
            let own =
                &own[..if object.config.layer.precise_z { own.len().saturating_sub(5) } else { own.len() }];
            let apart = own.iter().zip(reference).any(|(a, b)| (a.print_z - b.print_z).abs() > EPSILON_MM);
            if raft || apart {
                let setting = if raft { keys::RAFT_LAYERS.id } else { keys::LAYER_HEIGHT.id };
                let reason = if raft { Reason::TowerNeedsRafts } else { Reason::TowerNeedsLayers };
                self.problems.push(Problem::error(reason).of_object(object.source).with_setting(setting));
            }
        }
    }

    /// Settings beyond what the printer can do. They are capped.
    fn limits(&mut self) {
        let config = self.config;
        let first = |key: Key<List<f64>>| config.get_or_default(key).at(0);
        let flavor = config.get_or_default(keys::GCODE_FLAVOR);
        let is_marlin = flavor == GcodeFlavor::Marlin2;
        let deviation = first(keys::LIMITS_MAX_JUNCTION_DEVIATION);
        if !(is_marlin && deviation > 0.0) {
            let slowest = [keys::JERK_OUTER_WALL, keys::JERK_INNER_WALL, keys::JERK_DEFAULT];
            let limit = first(keys::LIMITS_MAX_JERK_X).min(first(keys::LIMITS_MAX_JERK_Y));
            let all = [
                keys::JERK_DEFAULT,
                keys::JERK_OUTER_WALL,
                keys::JERK_INNER_WALL,
                keys::JERK_INFILL,
                keys::JERK_TOP_SURFACE,
                keys::JERK_FIRST_LAYER,
                keys::JERK_TRAVEL,
            ];
            if let Some(key) = slowest.into_iter().find(|k| first(*k) == 1.0) {
                return self.warn(key, Reason::LowJerk);
            }
            if first(keys::JERK_DEFAULT) > 0.0
                && let Some(key) = all.into_iter().find(|k| first(*k) > limit)
            {
                return self.warn(key, Reason::OverLimit { limit });
            }
        }
        if is_marlin && first(keys::JERK_JUNCTION_DEVIATION) > deviation {
            return self.warn(keys::JERK_JUNCTION_DEVIATION, Reason::OverLimit { limit: deviation });
        }
        let base = first(keys::ACCELERATION_DEFAULT);
        let limit = first(keys::LIMITS_MAX_ACCELERATION_EXTRUDING);
        if base <= 0.0 || limit <= 0.0 {
            return;
        }
        let has_travel_limit =
            matches!(flavor, GcodeFlavor::Repetier | GcodeFlavor::Marlin2 | GcodeFlavor::RepRapFirmware);
        let absolute = |key: Key<List<f64>>| (key.id, first(key));
        let relative =
            |key: Key<List<FloatOrPercent>>, over: f64| (key.id, config.get_or_default(key).at(0).over(over));
        let printing = [
            absolute(keys::ACCELERATION_DEFAULT),
            absolute(keys::ACCELERATION_INNER_WALL),
            absolute(keys::ACCELERATION_OUTER_WALL),
            relative(keys::ACCELERATION_BRIDGE, first(keys::ACCELERATION_OUTER_WALL)),
            absolute(keys::ACCELERATION_FIRST_LAYER),
            relative(keys::ACCELERATION_SPARSE_INFILL, base),
            relative(keys::ACCELERATION_INTERNAL_SOLID_INFILL, base),
            absolute(keys::ACCELERATION_TOP_SURFACE),
        ];
        let travel = absolute(keys::ACCELERATION_TRAVEL);
        let limits = printing.into_iter().map(|p| (p, limit)).chain([(
            travel,
            if has_travel_limit { first(keys::LIMITS_MAX_ACCELERATION_TRAVEL) } else { limit },
        )]);
        for ((key, value), limit) in limits {
            if limit > 0.0 && value > limit {
                return self.warn(key, Reason::OverLimit { limit });
            }
        }
    }
}

/// The settings for the temperature of a type of bed, on the first and on other layers.
pub fn bed_temperatures(bed: BedType) -> Option<(Key<List<i32>>, Key<List<i32>>)> {
    Some(match bed {
        BedType::Default => return None,
        BedType::Cool => (keys::TEMPERATURE_FIRST_LAYER_BED_COOL, keys::TEMPERATURE_BED_COOL),
        BedType::Engineering => {
            (keys::TEMPERATURE_FIRST_LAYER_BED_ENGINEERING, keys::TEMPERATURE_BED_ENGINEERING)
        }
        BedType::HighTemp => {
            (keys::TEMPERATURE_FIRST_LAYER_BED_HIGH_TEMPERATURE, keys::TEMPERATURE_BED_HIGH_TEMPERATURE)
        }
        BedType::TexturedPei => {
            (keys::TEMPERATURE_FIRST_LAYER_BED_TEXTURED_PEI, keys::TEMPERATURE_BED_TEXTURED_PEI)
        }
        BedType::TexturedCool => {
            (keys::TEMPERATURE_FIRST_LAYER_BED_TEXTURED_COOL, keys::TEMPERATURE_BED_TEXTURED_COOL)
        }
        BedType::Supertack => (keys::TEMPERATURE_FIRST_LAYER_BED_SUPERTACK, keys::TEMPERATURE_BED_SUPERTACK),
    })
}

/// Whether custom G-code sets the position of the filament to zero.
struct Resets {
    any: bool,
    /// In a way that firmwares and Orca's own reader understand.
    exact: bool,
}

impl Resets {
    fn find(gcode: &str) -> Self {
        let mut out = Self { any: false, exact: false };
        for line in gcode.lines() {
            let blank = [' ', '\t'];
            let command = line.split(';').next().unwrap_or_default().trim_matches(blank);
            let Some((letter, rest)) = command.split_at_checked(1) else { continue };
            let Some(rest) = rest.strip_prefix("92") else { continue };
            let Some((axis, value)) = rest.trim_start_matches(blank).split_at_checked(1) else { continue };
            let is_zero = value.starts_with(['0', '.']) && value.bytes().all(|b| b"0.".contains(&b));
            let is_zero = is_zero && value.parse::<f64>() == Ok(0.0);
            if is_zero && letter.eq_ignore_ascii_case("g") && axis.eq_ignore_ascii_case("e") {
                out.any = true;
                out.exact |= (letter, axis) == ("G", "E");
            }
        }
        out
    }
}

/// Whether the first layer is below the bed, as far as the printer knows where that is. `shift` is what the G-code before it
/// adds to all heights, in mm.
pub(crate) fn low_first_layer(config: &DynamicConfig, shift: f64) -> Option<Problem> {
    /// mm. Thinner layers scratch the bed, or let nothing out of the nozzle.
    const LEAST: f64 = 0.05;
    /// mm. Some endstops are above the bed, for which the offset is meant. None is that far off.
    const MOST: f64 = 1.0;
    let height = config.get_or_default(keys::LAYER_FIRST_LAYER_HEIGHT);
    let offset = config.get_or_default(keys::BED_Z_OFFSET) + shift;
    // Sums of decimal numbers are not exact.
    let sum = |a: f64, b: f64| ((a + b) * 1e6).round() / 1e6;
    let z = sum(height, offset);
    let problem = Problem::error(Reason::BelowBed { z, offset });
    let warning = if sum(height, shift) <= 0.0 || z < -MOST {
        None
    } else if z < LEAST || z < height / 4.0 {
        Some(Severity::Critical)
    } else {
        return None;
    };
    Some(Problem { warning, ..problem.with_setting(keys::BED_Z_OFFSET) })
}

/// What the toolhead would hit when objects are printed one after another.
// Orca: Print.cpp::Print::sequential_print_clearance_valid
pub(crate) fn in_turn(
    mut outlines: Vec<CopyOutline<usize>>,
    config: &DynamicConfig,
    skirt: f64,
) -> Vec<Problem> {
    // The list of objects gives the order.
    outlines.sort_by_key(|o| o.id);
    let clearance = SequentialClearance::of(config, skirt);
    let problem = |clash| {
        let (object, reason) = match clash {
            Clash::TooClose(earlier, object, missing) => {
                (object, Reason::TooCloseInTurn { earlier, missing })
            }
            Clash::TooTall(object, limit) => (object, Reason::TooTall { limit }),
        };
        Problem::error(reason).of_object(object)
    };
    let mut problems: Vec<_> = clashes(&outlines, &clearance).into_iter().map(problem).collect();
    // It is finished with the first object, and stands around all others.
    if clearance.shield && config.get_or_default(keys::SKIRT_TYPE) == SkirtType::Combined {
        let reason = Reason::NotByObject("A draft shield or high skirt around all objects");
        problems.push(Problem::error(reason).with_setting(keys::SKIRT_TYPE));
    }
    problems
}

#[cfg(test)]
mod tests {
    use rslicer_config::enums::BrimType;
    use rslicer_geometry::glam::{DAffine3, DVec3};

    use super::*;
    use crate::snapshot::{Object, Part};
    use crate::testing::{cuboid, settings};

    fn snapshot(boxes: &[(DVec2, DVec3)]) -> Snapshot {
        let object = |(at, size): &(DVec2, DVec3)| Object {
            parts: [Part::new(cuboid(DVec3::ZERO, *size))].into(),
            instances: vec![DAffine3::from_translation(at.extend(0.0))],
            ..Object::default()
        };
        Snapshot {
            config: settings().into(),
            objects: boxes.iter().map(object).collect(),
            ..Snapshot::default()
        }
    }

    fn problems(snapshot: &Snapshot) -> Vec<Problem> {
        check(snapshot).unwrap().1
    }

    fn with<T: rslicer_config::Setting>(snapshot: &Snapshot, key: Key<T>, value: T) -> Snapshot {
        let mut snapshot = snapshot.clone();
        std::sync::Arc::make_mut(&mut snapshot.config).set(key, value);
        snapshot
    }

    fn reasons(snapshot: &Snapshot) -> Vec<Reason> {
        problems(snapshot).into_iter().filter(Problem::is_error).map(|p| p.reason).collect()
    }

    #[test]
    fn finds_resets_of_the_extruder() {
        let find = |text| (Resets::find(text).any, Resets::find(text).exact);
        assert_eq!(find("; hi\n G92 E0.0 ; reset"), (true, true));
        assert_eq!(find("G92E0"), (true, true));
        assert_eq!(find("g92 e0"), (true, false));
        assert_eq!(find("G92 E1\nG92 X0\nG92 E0 X0\n;G92 E0"), (false, false));
    }

    #[test]
    fn nothing_gets_too_hot() {
        let cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let one = |v: i32| -> List<i32> { [v].into_iter().collect() };
        let ranged = with(&cube, keys::TEMPERATURE_MIN_NOZZLE, one(190));
        let ranged = with(&ranged, keys::TEMPERATURE_MAX_NOZZLE, one(240));
        let found = |key: Key<List<i32>>, value: i32| -> Vec<_> {
            let about = |p: &Problem| p.setting == Some(key.id);
            let found = problems(&with(&ranged, key, one(value))).into_iter().filter(about);
            found.map(|p| (p.warning, p.reason)).collect()
        };
        let filament = 1;
        for key in [keys::TEMPERATURE_NOZZLE, keys::TEMPERATURE_FIRST_LAYER_NOZZLE] {
            assert_eq!(found(key, 240), []);
            let hot = Reason::HotterThanFilament { filament, celsius: 300, highest: 240 };
            assert_eq!(found(key, 300), [(Some(Severity::Critical), hot)]);
            let cold = Reason::ColderThanFilament { filament, celsius: 150, lowest: 190 };
            assert_eq!(found(key, 150), [(Some(Severity::Notice), cold)]);
            assert_eq!(found(key, 900), [(None, Reason::NozzleTooHot { filament, celsius: 900 })]);
        }
        let flush = keys::FLUSH_TEMPERATURE;
        assert_eq!(found(flush, 900), [(None, Reason::NozzleTooHot { filament, celsius: 900 })]);
        for key in
            [keys::TEMPERATURE_BED_HIGH_TEMPERATURE, keys::TEMPERATURE_FIRST_LAYER_BED_HIGH_TEMPERATURE]
        {
            let ranged = with(&ranged, keys::BED_TYPE, BedType::HighTemp);
            for (celsius, warning) in [(140, Some(Severity::Critical)), (250, None)] {
                let problems = problems(&with(&ranged, key, one(celsius)));
                let problem = problems.iter().find(|p| p.setting == Some(key.id)).unwrap();
                assert_eq!(
                    (problem.warning, &problem.reason),
                    (warning, &Reason::BedTooHot { filament, celsius })
                );
            }
        }
    }

    #[test]
    fn filaments_of_one_nozzle_need_similar_heat() {
        let mut pair =
            snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0)), (DVec2::splat(90.0), DVec3::splat(20.0))]);
        let mut second = DynamicConfig::new();
        second.set(keys::FILAMENT_FOR_OBJECT, 2);
        pair.objects[1].config = second.into();
        let pair = with(&pair, keys::MATERIAL_DIAMETER, vec![1.75; 2].into());
        let pair = with(&pair, keys::TEMPERATURE_MIN_NOZZLE, vec![220; 2].into());
        let pair = with(&pair, keys::TEMPERATURE_MAX_NOZZLE, vec![260; 2].into());
        let is_refused = |heat: [i32; 2]| {
            reasons(&with(&pair, keys::TEMPERATURE_NOZZLE, heat.to_vec().into()))
                .contains(&Reason::TemperaturesApart)
        };
        assert!(!is_refused([230, 250]));
        assert!(is_refused([190, 250]));
        // Pellet printers of re3D set the heat in the G-code of the filament.
        assert!(!is_refused([0, 0]));
    }

    #[test]
    fn flushing_and_waiting_are_not_too_hot_either() {
        let cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let one = |v: i32| -> List<i32> { [v].into_iter().collect() };
        let cube = with(&cube, keys::TEMPERATURE_NOZZLE, one(220));
        let cube = with(&cube, keys::TEMPERATURE_FIRST_LAYER_NOZZLE, one(220));
        let cube = with(&cube, keys::TEMPERATURE_MAX_NOZZLE, one(240));
        let of = |snapshot: &Snapshot, id: OptionId| {
            problems(snapshot).into_iter().find(|p| p.setting == Some(id)).map(|p| (p.warning, p.reason))
        };
        let (filament, highest, critical) = (1, 240, Some(Severity::Critical));
        let hot = |celsius| Some((critical, Reason::HotterThanFilament { filament, celsius, highest }));
        let far = |celsius| Some((None, Reason::NozzleTooHot { filament, celsius }));

        let range = keys::TEMPERATURE_MAX_NOZZLE;
        assert_eq!(of(&with(&cube, range, one(320)), range.id), None);
        let reason = Reason::FlushedTooHot { filament, celsius: 480, usual: 220 };
        assert_eq!(of(&with(&cube, range, one(480)), range.id), Some((critical, reason)));
        for key in [keys::FLUSH_TEMPERATURE, keys::FLUSH_FAST_TEMPERATURE, keys::TEMPERATURE_IDLE_NOZZLE] {
            assert_eq!(of(&with(&cube, key, one(240)), key.id), None);
            assert_eq!(of(&with(&cube, key, one(300)), key.id), hot(300));
        }
        let standby = keys::OOZE_PREVENTION_TEMPERATURE_CHANGE;
        assert_eq!([-50, 20].map(|v| of(&with(&cube, standby, v), standby.id)), [None, None]);
        assert_eq!(of(&with(&cube, standby, 250), standby.id), hot(470));
        assert_eq!(of(&with(&cube, standby, 1400), standby.id), far(1620));
        let preheat = keys::TEMPERATURE_PREHEAT_CHANGE;
        let preheated = |v: f64| of(&with(&cube, preheat, [v].into_iter().collect()), preheat.id);
        assert_eq!([preheated(40.0), preheated(60.0), preheated(300.0)], [None, hot(280), far(520)]);
    }

    #[test]
    fn filament_and_carriage_stay_where_they_belong() {
        let cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        for key in [
            keys::RETRACTION_LENGTH,
            keys::RETRACTION_TOOL_CHANGE_LENGTH,
            keys::RETRACTION_EXTRA_RESTART_LENGTH,
        ] {
            let found = |length: f64| {
                let problems = problems(&with(&cube, key, [length].into_iter().collect()));
                problems.into_iter().find(|p| p.setting == Some(key.id)).map(|p| (p.warning, p.reason))
            };
            let reason = |length| Reason::PulledTooFar { filament: 1, length };
            assert_eq!([0.8, 70.0].map(found), [None, None]);
            assert_eq!(found(200.0), Some((Some(Severity::Critical), reason(200.0))));
            assert_eq!([900.0, -900.0].map(found), [900.0, -900.0].map(|v| Some((None, reason(v)))));
        }
        let outside = |x: f64| {
            let offsets: List<DVec2> = [DVec2::new(x, 0.0)].into_iter().collect();
            let problems = problems(&with(&cube, keys::EXTRUDER_OFFSET, offsets));
            problems.iter().any(|p| p.reason == Reason::CarriageOutsideBed)
        };
        assert_eq!([0.0, 22.0, -22.0, 140.0, -140.0].map(outside), [false, false, false, true, true]);
    }

    #[test]
    fn the_first_layer_is_above_the_bed() {
        let cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let cube = with(&cube, keys::LAYER_FIRST_LAYER_HEIGHT, 0.2);
        let at = |height: f64, offset: f64| {
            let cube = with(&cube, keys::LAYER_FIRST_LAYER_HEIGHT, height);
            let problems = problems(&with(&cube, keys::BED_Z_OFFSET, offset));
            problems.into_iter().find(|p| p.setting == Some(keys::BED_Z_OFFSET.id)).map(|p| p.warning)
        };
        let found = |offset: f64| at(0.2, offset);
        // Each of the two looks fine.
        assert_eq!(at(0.16, -0.15), Some(Some(Severity::Critical)));
        assert_eq!(at(0.16, -0.05), None);
        assert_eq!([0.3, 0.0, -0.1].map(found), [None; 3]);
        // Owners correct wrong endstops like this.
        assert_eq!([-0.2, -0.3, -1.2].map(found), [Some(Some(Severity::Critical)); 3]);
        assert_eq!([-1.21, -2.0].map(found), [Some(None); 2]);
        // No offset makes up for a layer without a height.
        for (height, offset) in [(0.0, 0.0), (-0.1, 0.0), (-0.1, 0.3)] {
            let cube = with(&cube, keys::LAYER_FIRST_LAYER_HEIGHT, height);
            let found = check(&with(&cube, keys::BED_Z_OFFSET, offset))
                .map_or_else(|found| found, |(_, found)| found);
            assert!(found.iter().any(Problem::is_error), "{height} {offset}");
        }
    }

    #[test]
    fn cooling_can_heat() {
        let cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let cube = with(&cube, keys::TEMPERATURE_NOZZLE, [220].into_iter().collect());
        let cube = with(&cube, keys::TEMPERATURE_MAX_NOZZLE, [240].into_iter().collect());
        let key = keys::PRIME_TOWER_TEMPERATURE_DROP;
        let found = |by: f64| {
            let problems = problems(&with(&cube, key, [by].into_iter().collect()));
            problems.into_iter().find(|p| p.setting == Some(key.id)).map(|p| p.reason)
        };
        assert_eq!([0.0, 10.0, -10.0].map(found), [None, None, None]);
        assert_eq!(
            found(-180.0),
            Some(Reason::HotterThanFilament { filament: 1, celsius: 400, highest: 240 })
        );
    }

    #[test]
    fn changes_do_not_flush_whole_spools() {
        let mut pair =
            snapshot(&[(DVec2::splat(50.0), DVec3::splat(9.0)), (DVec2::splat(80.0), DVec3::splat(9.0))]);
        let mut second = DynamicConfig::default();
        second.set(keys::FILAMENT_FOR_OBJECT, 2);
        pair.objects[1].config = second.into();
        let pair = with(&pair, keys::MATERIAL_DIAMETER, vec![1.75; 2].into());
        let pair = with(&pair, keys::PROJECT_FLUSH_VOLUMES, vec![0.0, 280.0, 140.0, 0.0].into());
        let found = |factor: f64| {
            let problems =
                problems(&with(&pair, keys::PROJECT_FLUSH_MULTIPLIER, [factor].into_iter().collect()));
            let about = |p: &Problem| matches!(p.reason, Reason::FlushedTooMuch { .. });
            problems.into_iter().find(about).map(|p| p.warning)
        };
        assert_eq!([0.3, 1.0, 3.0].map(found), [None; 3]);
        assert_eq!(found(15.0), Some(Some(Severity::Critical)));
        assert_eq!(found(1000.0), Some(None));
    }

    #[test]
    fn settings_of_objects_have_limits_too() {
        let mut cube = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let mut own = DynamicConfig::default();
        own.set(keys::WALL_LOOPS, 3);
        cube.objects[0].config = own.clone().into();
        assert_eq!(reasons(&cube), []);
        own.set(keys::WALL_LOOPS, 100_000);
        for is_part in [false, true] {
            let mut cube = cube.clone();
            if is_part {
                let mut parts = cube.objects[0].parts.to_vec();
                parts[0].config = own.clone().into();
                cube.objects[0].parts = parts.into();
            } else {
                cube.objects[0].config = own.clone().into();
            }
            let found = check(&cube).map_or_else(|problems| problems, |(_, problems)| problems);
            let problem = found.iter().find(|p| p.is_error() && p.setting == Some(keys::WALL_LOOPS.id));
            assert!(matches!(problem.map(|p| &p.reason), Some(Reason::Setting(_))), "{found:?}");
        }
    }

    #[test]
    fn objects_have_to_be_on_the_bed() {
        let cube = DVec3::splat(20.0);
        let at = |x| snapshot(&[(DVec2::new(x, 50.0), cube)]);
        assert_eq!(reasons(&at(50.0)), []);
        assert_eq!(reasons(&at(-5.0)), [Reason::OutsideBed]);
        let high = snapshot(&[(DVec2::splat(50.0), DVec3::new(10.0, 10.0, 150.0))]);
        assert_eq!(reasons(&high), [Reason::TooHigh]);
    }

    #[test]
    fn brims_and_rafts_need_room_when_printed_one_by_one() {
        let cube = DVec3::splat(20.0);
        let far = snapshot(&[(DVec2::new(20.0, 50.0), cube), (DVec2::new(75.0, 50.0), cube)]);
        let far = with(&far, keys::SEQUENCE_MODE, PrintSequence::ByObject);
        let far = with(&far, keys::CLEARANCE_RADIUS, 34.0);
        let far = with(&far, keys::BRIM_TYPE, BrimType::None);
        let far = with(&far, keys::SKIRT_LOOPS, 0);
        let missing = |snapshot: &Snapshot| {
            let of = |r: Reason| match r {
                Reason::TooCloseInTurn { earlier: 0, missing } => Some(missing.round()),
                _ => None,
            };
            reasons(snapshot).into_iter().find_map(of)
        };
        assert_eq!(missing(&far), None);
        let brim = with(&far, keys::BRIM_TYPE, BrimType::Outer);
        assert_eq!(missing(&with(&brim, keys::BRIM_WIDTH, 4.0)), Some(3.0));
        let raft = with(&far, keys::RAFT_LAYERS, 2);
        assert_eq!(missing(&with(&raft, keys::RAFT_FIRST_LAYER_EXPANSION, 6.0)), Some(5.0));
    }

    #[test]
    fn high_skirts_around_all_are_in_the_way_when_printed_one_by_one() {
        let cube = DVec3::splat(20.0);
        let far = snapshot(&[(DVec2::new(20.0, 50.0), cube), (DVec2::new(160.0, 50.0), cube)]);
        let far = with(&far, keys::SEQUENCE_MODE, PrintSequence::ByObject);
        let far = with(&far, keys::SKIRT_LOOPS, 1);
        let is_refused = |snapshot: &Snapshot| {
            let is_skirt = |p: &Problem| p.setting == Some(keys::SKIRT_TYPE.id) && p.is_error();
            problems(snapshot).iter().any(is_skirt)
        };
        assert!(!is_refused(&far));
        let high = with(&far, keys::SKIRT_LAYERS, 80);
        let shield = with(&far, keys::SKIRT_DRAFT_SHIELD, rslicer_config::enums::DraftShield::Enabled);
        for snapshot in [high, shield] {
            assert!(is_refused(&snapshot));
            assert!(!is_refused(&with(&snapshot, keys::SKIRT_TYPE, SkirtType::PerObject)));
            assert!(!is_refused(&with(&snapshot, keys::SEQUENCE_MODE, PrintSequence::ByLayer)));
        }
    }

    #[test]
    fn neighbours_matter_more_when_printed_one_by_one() {
        let cube = DVec3::splat(20.0);
        let near = snapshot(&[(DVec2::new(50.0, 50.0), cube), (DVec2::new(75.0, 50.0), cube)]);
        assert_eq!(reasons(&near), []);
        let near = with(&near, keys::SEQUENCE_MODE, PrintSequence::ByObject);
        assert!(reasons(&near).iter().any(|r| matches!(r, Reason::TooCloseInTurn { earlier: 0, .. })));
        let over = snapshot(&[(DVec2::new(50.0, 50.0), cube), (DVec2::new(65.0, 50.0), cube)]);
        let found = problems(&over);
        assert!(found.iter().any(|p| p.reason == Reason::TooClose && !p.is_error() && p.object == Some(1)));
    }

    #[test]
    fn layers_fit_through_the_nozzle() {
        let one = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let high = with(&one, keys::LAYER_HEIGHT, 0.5);
        assert!(reasons(&high).contains(&Reason::LayerOverNozzle));
        let thin = with(&one, keys::LINE_WIDTH_OUTER_WALL, FloatOrPercent::Value(0.1));
        let found = problems(&thin);
        let problem = found.iter().find(|p| p.reason == Reason::ThinLines).unwrap();
        assert_eq!((problem.object, problem.setting), (Some(0), Some(keys::LINE_WIDTH_OUTER_WALL.id)));
    }

    /// Some presets make lines as wide as the layers are high.
    #[test]
    fn round_lines_are_only_a_warning() {
        let one = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let one = with(&one, keys::LAYER_HEIGHT, 0.2);
        let found = |width: f64| {
            let found = problems(&with(&one, keys::LINE_WIDTH_OUTER_WALL, FloatOrPercent::Value(width)));
            let is_about = |p: &Problem| p.setting == Some(keys::LINE_WIDTH_OUTER_WALL.id);
            found.into_iter().find(is_about).map(|p| (p.is_error(), p.reason))
        };
        assert_eq!(found(0.19), Some((true, Reason::ThinLines)));
        assert_eq!(found(0.2), Some((false, Reason::RoundLines)));
        assert_eq!(found(0.21), None);
    }

    #[test]
    fn misprints_of_presets_are_corrected_with_a_note() {
        let one = snapshot(&[(DVec2::splat(50.0), DVec3::splat(20.0))]);
        let key = keys::MATERIAL_SHRINKAGE_Z;
        let one = with(&one, key, [rslicer_config::Percent(0.22)].into_iter().collect());
        let (plate, found) = check(&one).unwrap();
        assert_eq!(plate.config.get_or_default(key).at(0).0, 99.78);
        let reason = Reason::Misprint { written: "0.22%".into(), meant: "99.78%".into() };
        let note = found.iter().find(|p| p.reason == reason).unwrap();
        assert_eq!((note.is_error(), note.setting), (false, Some(key.id)));
    }

    /// Changes between filaments of one nozzle leave it no time to ooze.
    #[test]
    fn ooze_prevention_gives_way_to_a_tower() {
        let mut pair =
            snapshot(&[(DVec2::splat(50.0), DVec3::splat(9.0)), (DVec2::splat(80.0), DVec3::splat(9.0))]);
        let mut second = DynamicConfig::default();
        second.set(keys::FILAMENT_FOR_OBJECT, 2);
        pair.objects[1].config = second.into();
        let pair = with(&pair, keys::MATERIAL_DIAMETER, vec![1.75; 2].into());
        let pair = with(&pair, keys::OOZE_PREVENTION_ENABLED, true);
        let pair = with(&pair, keys::PRIME_TOWER_ENABLED, true);
        for shared in [true, false] {
            let (plate, found) = check(&with(&pair, keys::MULTI_MATERIAL_SINGLE_EXTRUDER, shared)).unwrap();
            assert_eq!(plate.print.ooze_prevention.enabled, !shared);
            assert_eq!(found.iter().any(|p| p.reason == Reason::OozePreventionWithTower), shared);
        }
    }

    #[test]
    fn comments_of_the_slicer_are_not_for_custom_gcode() {
        let snapshot = snapshot(&[(DVec2::splat(100.0), DVec3::splat(10.0))]);
        assert!(reasons_of_comments(&snapshot).is_empty());
        let code = "M104 S0\n;LAYER_CHANGE\n; fine".to_owned();
        let found = reasons_of_comments(&with(&snapshot, keys::GCODE_END, code.into()));
        assert_eq!(found, [(Some(keys::GCODE_END.id), "LAYER_CHANGE".to_owned())]);
    }

    fn reasons_of_comments(snapshot: &Snapshot) -> Vec<(Option<OptionId>, String)> {
        let comment = |problem: Problem| match problem.reason {
            Reason::ReservedComment(comment) => Some((problem.setting, comment)),
            _ => None,
        };
        problems(snapshot).into_iter().filter_map(comment).collect()
    }
}
