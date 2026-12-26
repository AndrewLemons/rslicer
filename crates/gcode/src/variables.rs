//! What G-code templates can refer to besides the settings.
//!
//! Every template sees the settings, [`PrintVariables`], the [`FilamentVariables`] of the loaded filament and
//! [`MachineVariables`]. Those that run on an occasion get one more struct about it, an [`Event`]. [`Templates`] puts
//! all of them together. Fields have the names of the variables, unless they say otherwise.

use rslicer_config::{
    Env, OptionId, PrintConfig, Session, Template, TemplateCache, TemplateError, Value, Variables, Vars, keys,
};
use rslicer_geometry::glam::DVec2;

use crate::emit::short_duration;
use crate::{Estimate, FilamentUse, Statistics};

/// A value that becomes one or more variables.
trait Assign {
    fn assign(&self, names: &[&str], to: &mut Variables);
}

macro_rules! assign_all {
    ($($type:ty)*) => {$(
        impl Assign for $type {
            fn assign(&self, names: &[&str], to: &mut Variables) {
                for name in names {
                    to.set(name, self.clone());
                }
            }
        }
    )*};
}

assign_all!(bool i32 f64 Vec<bool> Vec<i32> Vec<f64> Vec<String>);

impl Assign for String {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        for name in names {
            to.set(name, self.as_str());
        }
    }
}

/// Not set at all if there is no value.
impl<T: Assign> Assign for Option<T> {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        if let Some(value) = self {
            value.assign(names, to);
        }
    }
}

/// One variable for each item.
impl<const N: usize> Assign for [f64; N] {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        for (name, value) in names.iter().zip(self) {
            to.set(name, *value);
        }
    }
}

/// `{name[0]}` and `{name[1]}`.
impl Assign for DVec2 {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        self.to_array().to_vec().assign(names, to);
    }
}

impl Assign for Vec<DVec2> {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        for name in names {
            to.set(name, self.clone());
        }
    }
}

/// A position that there may not be. Takes the names of a flag and of both coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place(pub Option<DVec2>);

impl Assign for Place {
    fn assign(&self, names: &[&str], to: &mut Variables) {
        let at = self.0.unwrap_or_default();
        for &[valid, x, y] in names.as_chunks().0 {
            to.set(valid, self.0.is_some());
            to.set(x, at.x);
            to.set(y, at.y);
        }
    }
}

/// Variables that a template gets on one occasion.
pub trait Event {
    /// Options with the templates that run on this occasion.
    const TEMPLATES: &'static [OptionId];
    /// Names of the variables, by field.
    const NAMES: &'static [&'static [&'static str]];

    fn set(&self, to: &mut Variables);
}

macro_rules! names {
    ($field:ident) => { &[stringify!($field)] };
    ($field:ident $($name:literal)+) => { &[$($name),+] };
}

macro_rules! variables {
    ($(
        $(#[$meta:meta])*
        $name:ident for [$($template:ident),*] {
            $($(#[$field_meta:meta])* $field:ident: $type:ty $(as $($var:literal),+)?,)*
        }
    )*) => {$(
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct $name {
            $($(#[$field_meta])* pub $field: $type,)*
        }

        impl Event for $name {
            const TEMPLATES: &'static [OptionId] = &[$(keys::$template.id),*];
            const NAMES: &'static [&'static [&'static str]] = &[$(names!($field $($($var)+)?)),*];

            fn set(&self, to: &mut Variables) {
                $(self.$field.assign(names!($field $($($var)+)?), to);)*
            }
        }
    )*};
}

variables! {
    /// Facts about the whole print, known before its first line of G-code.
    // Orca: GCode.cpp::GCode::_do_export
    PrintVariables for [] {
        /// Version of the slicer.
        version: String,
        user: String,
        year: i32,
        month: i32,
        day: i32,
        hour: i32,
        minute: i32,
        second: i32,
        /// `20261224-083000`
        timestamp: String,
        print_preset: String,
        filament_preset: String,
        printer_preset: String,
        physical_printer_preset: String,
        plate_name: String,
        /// Counts from one, padded to two digits.
        plate_number: String,
        model_name: String,
        first_object_name: String,
        /// With the extension of the G-code file.
        input_filename: String,
        input_filename_base: String,
        num_objects: i32,
        num_instances: i32,
        /// `x:100% y:100% z:100%` for each object.
        scale: Vec<String>,
        num_extruders: i32,
        num_filaments: i32,
        /// Name of the filament for calibration prints.
        filament_name: String,
        total_layer_count: i32,
        total_toolchanges: i32,
        has_wipe_tower: bool,
        /// `wipe_tower_center_pos` and `wipe_tower_wait_pos`.
        wipe_tower_center: Place as
            "wipe_tower_center_pos_valid", "wipe_tower_center_pos_x", "wipe_tower_center_pos_y",
            "wipe_tower_wait_pos_valid", "wipe_tower_wait_pos_x", "wipe_tower_wait_pos_y",
        has_single_extruder_multi_material_priming: bool,
        is_extruder_used: Vec<bool>,

        /// Filament that prints first. Also `initial_extruder` and `initial_filament_id`.
        initial_tool: i32 as "initial_tool", "initial_extruder", "initial_filament_id",
        /// The first that is not for support only. Also `initial_no_support_extruder` and
        /// `initial_no_support_filament_id`.
        initial_no_support_tool: i32 as
            "initial_no_support_tool", "initial_no_support_extruder", "initial_no_support_filament_id",
        initial_no_support_hotend: i32,
        initial_nozzle_id: i32,
        /// First filament of each extruder, or -1. Also `first_filaments`.
        first_tools: Vec<i32> as "first_tools", "first_filaments",
        /// Also `first_non_support_filaments`.
        first_non_support_tools: Vec<i32> as "first_non_support_tools", "first_non_support_filaments",
        first_non_support_hotend: Vec<i32>,
        nozzle_diameter_at_nozzle_id: Vec<f64>,
        nozzle_volume_types: Vec<String>,

        curr_bed_type: String,
        /// For the chosen bed type, by filament.
        bed_temperature: Vec<i32>,
        /// Also `first_layer_bed_temperature`.
        bed_temperature_initial_layer: Vec<i32> as
            "bed_temperature_initial_layer", "first_layer_bed_temperature",
        /// The one that the bed gets.
        bed_temperature_initial_layer_single: i32,
        /// Always empty. Old profiles ask for it.
        bed_temperature_initial_layer_vector: String,
        /// Always off, for old profiles.
        bbl_bed_temperature_gcode: bool,
        /// Nozzle temperatures of the first layer, by filament.
        first_layer_temperature: Vec<i32>,
        /// Nozzle temperatures of other layers, by filament.
        temperature: Vec<i32>,
        chamber_temperature: Vec<i32>,
        chamber_minimal_temperature: Vec<i32>,
        /// Highest of all filaments in use.
        overall_chamber_temperature: i32,
        /// Lowest temperature at which a filament in use softens.
        min_vitrification_temperature: i32,
        /// Filaments for very different temperatures may be combined.
        enable_high_low_temp_mix: bool,
        hold_chamber_temp_for_flat_print: bool,
        is_all_bbl_filament: bool,
        has_tpu_in_first_layer: bool,
        /// Highest `additional_cooling_fan_speed` of the filaments in use.
        max_additional_fan: i32,
        /// By filament, from 0 to 255.
        during_print_exhaust_fan_speed_num: Vec<i32>,
        /// Retraction length by extruder.
        retract_length: Vec<f64>,
        outer_wall_volumetric_speed: f64,
        /// mm³/s and °C for purging, by filament.
        flush_volumetric_speeds: Vec<f64>,
        flush_temperatures: Vec<i32>,
        /// By filament, whose own settings go before those of the printer.
        long_retractions_when_cut: Vec<bool>,
        retraction_distances_when_cut: Vec<f64>,
        long_retractions_when_ec: Vec<bool>,
        retraction_distances_when_ec: Vec<f64>,

        first_layer_height: f64,
        /// Printable height.
        max_print_height: i32,
        /// Height of the tallest object, rounded up.
        max_print_z: i32,
        print_bed_min: DVec2,
        print_bed_max: DVec2,
        print_bed_size: DVec2,
        first_layer_print_convex_hull: Vec<DVec2>,
        first_layer_print_min: DVec2,
        first_layer_print_max: DVec2,
        first_layer_print_size: DVec2,
        first_layer_center_no_wipe_tower: DVec2,
        in_head_wrap_detect_zone: bool,
        adaptive_bed_mesh_min: DVec2,
        adaptive_bed_mesh_max: DVec2,
        /// Along X and Y.
        bed_mesh_probe_count: Vec<i32>,
        /// `bicubic` or `lagrange`.
        bed_mesh_algo: String,

        imex_mode: String,
        imex_mode_index: i32,
        imex_mode_gcode: String,

        /// Changes with each object that is printed on its own.
        current_object_idx: i32,
    }

    /// The filament in use. Set anew at each change, after the templates of the change have run.
    FilamentVariables for [] {
        /// Also `current_extruder`.
        current_filament_id: i32 as "current_extruder", "current_filament_id",
        /// Physical extruder.
        current_extruder_id: i32,
        current_nozzle_id: i32,
        current_hotend: i32,
        retraction_distance_when_cut: f64,
        long_retraction_when_cut: bool,
        retraction_distance_when_ec: f64,
        long_retraction_when_ec: bool,
    }

    /// What the printer has done so far.
    MachineVariables for [] {
        /// Height in mm by which the nozzle is lifted.
        zhop: f64,
        /// mm³ by filament.
        extruded_volume: Vec<f64>,
        /// g by filament.
        extruded_weight: Vec<f64>,
        extruded_volume_total: f64,
        extruded_weight_total: f64,
    }

    /// Before the nozzle rises to a new layer.
    BeforeLayerChange for [GCODE_BEFORE_LAYER_CHANGE] {
        /// Counts from zero.
        layer_num: i32,
        /// Print height in mm.
        layer_z: f64,
        /// Highest `layer_z` so far.
        max_layer_z: f64,
    }

    /// After the nozzle has risen to a new layer.
    LayerChange for [GCODE_LAYER_CHANGE] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        most_used_physical_extruder_id: i32,
        /// Limit for a bed that carries this much, in mm/s², or -1.
        curr_y_acceleration_limit: f64,
        /// g, or -1.
        curr_accumulated_mass: f64,
        /// g. Also `curr_layer_mass`.
        previous_layer_mass: f64 as "previous_layer_mass", "curr_layer_mass",
    }

    /// When the camera takes a picture.
    TimeLapse for [GCODE_TIMELAPSE] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        most_used_physical_extruder_id: i32,
        curr_physical_extruder_id: i32,
        /// Where the nozzle may wait, in mm.
        timelapse_pos_x: i32,
        timelapse_pos_y: i32,
        has_timelapse_safe_pos: bool,
        /// The way to X = 0 is free.
        clear_to_x0: bool,
        farthest_point_timelapse_enabled: bool,
        /// Taken in the middle of a line.
        timelapse_inline_photo: bool,
    }

    /// When the printer checks whether filament has wrapped around the nozzle.
    WrappingDetection for [GCODE_CLUMPING_DETECTION] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        most_used_physical_extruder_id: i32,
        curr_physical_extruder_id: i32,
    }

    /// Before a filament is first used and after its last use.
    FilamentSwitch for [GCODE_FILAMENT_START, GCODE_FILAMENT_END] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        /// The filament, despite the name.
        filament_extruder_id: i32,
        /// Only set where they differ from [`FilamentVariables`].
        current_filament_id: Option<i32>,
        current_extruder_id: Option<i32>,
        current_nozzle_id: Option<i32>,
        retraction_distance_when_cut: Option<f64>,
        long_retraction_when_cut: Option<bool>,
    }

    /// At the end of the print.
    MachineEnd for [GCODE_END] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        filament_extruder_id: i32,
    }

    /// Between lines for different purposes.
    RoleChange for [
        GCODE_ROLE_CHANGE, GCODE_FILAMENT_ROLE_CHANGE,
        GCODE_PROCESS_ROLE_CHANGE
    ] {
        /// Counts from one here.
        layer_num: i32,
        layer_z: f64,
        /// Name of the line type, as in `;TYPE:` comments.
        extrusion_role: String,
        last_extrusion_role: String,
    }

    /// Where a color changes on a printer with several extruders.
    ColorChange for [GCODE_PAUSE] {
        /// Set if the filament to change is not the one in use.
        color_change_extruder: Option<i32>,
    }

    /// Between two filaments.
    // Orca: GCode.cpp::GCode::set_extruder, WipeTowerIntegration::append_tcr
    ChangeFilament for [GCODE_FILAMENT_CHANGE] {
        layer_num: i32,
        layer_z: f64,
        max_layer_z: f64,
        /// Counts the changes, starting from one.
        toolchange_count: i32,
        /// Height at which the change happens.
        toolchange_z: f64,
        /// Filament in use, or -1 at the start.
        previous_extruder: i32,
        /// Also `next_filament_id`.
        next_extruder: i32 as "next_extruder", "next_filament_id",
        next_nozzle_id: i32,
        next_hotend: i32,
        old_extruder_variant: String,
        new_extruder_variant: String,
        old_retract_length: f64,
        new_retract_length: f64,
        old_retract_length_toolchange: f64,
        new_retract_length_toolchange: f64,
        /// mm that the next extruder's filament is still pulled back.
        new_extruder_retracted_length: f64,
        old_filament_temp: i32,
        new_filament_temp: i32,
        /// Extruder speeds for flushing, in mm/min.
        old_filament_e_feedrate: i32,
        new_filament_e_feedrate: i32,
        relative_e_axis: bool,
        /// Where the nozzle goes afterwards.
        after_toolchange: [f64; 3] as "x_after_toolchange", "y_after_toolchange", "z_after_toolchange",
        /// Way around the objects: X and Y of three points.
        travel_points: [f64; 6] as
            "travel_point_1_x", "travel_point_1_y", "travel_point_2_x", "travel_point_2_y",
            "travel_point_3_x", "travel_point_3_y",
        wipe_avoid_perimeter: bool,
        wipe_avoid_pos_x: f64,
        /// mm of filament, despite the name.
        first_flush_volume: f64,
        second_flush_volume: f64,
        /// mm in total, and in each of four rounds.
        flush_length: f64,
        flush_lengths: [f64; 4] as "flush_length_1", "flush_length_2", "flush_length_3", "flush_length_4",
        /// Part cooling fan in percent, at the time of the change.
        fan_speed: f64,
        is_prime_tower_interface: bool,
        filament_tower_interface_purge_volume: f64,
        filament_tower_interface_print_temp: i32,
        filament_retract_length_nc: f64,
        /// °C by filament.
        filament_cooling_before_tower: Vec<f64>,
        /// G-code of the prime tower that undoes a retraction, for templates that take care of it.
        deretraction_from_wipe_tower_generator: Option<String>,
        /// G-code that goes back to the height of the layer.
        restore_layer_z_before_toolchange: Option<String>,
        /// Beside the prime tower, next to where the nozzle goes afterwards.
        wipe_tower_wait: Option<Place> as
            "wipe_tower_center_pos_valid", "wipe_tower_center_pos_x", "wipe_tower_center_pos_y",
            "wipe_tower_wait_pos_valid", "wipe_tower_wait_pos_x", "wipe_tower_wait_pos_y",
    }
}

/// For templates that run without variables of their own, such as `machine_start_gcode`.
impl Event for () {
    const TEMPLATES: &'static [OptionId] = &[
        keys::GCODE_FILE_HEADER.id,
        keys::INDEPENDENT_EXTRUDERS_MODE_GCODE.id,
        keys::GCODE_START.id,
        keys::GCODE_BETWEEN_OBJECTS.id,
        keys::GCODE_CUSTOM.id,
        keys::GCODE_PAUSE.id,
    ];
    const NAMES: &'static [&'static [&'static str]] = &[];

    fn set(&self, _: &mut Variables) {}
}

/// State of the printer that templates may read, and have to change if their G-code moves the nozzle or filament.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracked {
    /// mm
    pub position: [f64; 3],
    /// Absolute position of each filament, for absolute extrusion only.
    pub e_position: Option<Vec<f64>>,
    /// mm by filament.
    pub e_retracted: Vec<f64>,
    pub e_restart_extra: Vec<f64>,
}

impl Tracked {
    fn write(&self) -> Variables {
        let mut variables = Variables::new();
        variables.set("position", self.position.to_vec());
        self.e_position.assign(&["e_position"], &mut variables);
        variables.set("e_retracted", self.e_retracted.clone());
        variables.set("e_restart_extra", self.e_restart_extra.clone());
        variables
    }

    fn read(&mut self, variables: &Variables) {
        let read = |name: &str, to: &mut [f64]| {
            if let Some(Value::Floats(list)) = variables.get(name) {
                for (to, value) in to.iter_mut().zip(list.as_slice()) {
                    *to = value.unwrap_or(*to);
                }
            }
        };
        read("position", &mut self.position);
        if let Some(e) = &mut self.e_position {
            read("e_position", e);
        }
        read("e_retracted", &mut self.e_retracted);
        read("e_restart_extra", &mut self.e_restart_extra);
    }
}

/// A template that could not be filled in.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{template}: {source}")]
pub struct FailedTemplate {
    /// Option that holds the template.
    pub template: OptionId,
    pub source: TemplateError,
}

/// Fills in the templates of a print. They run in the order of the file, as they can share variables of their own.
pub struct Templates<'a> {
    /// The settings.
    config: &'a dyn Vars,
    cache: &'a TemplateCache,
    session: Session,
    print: Variables,
    filament: Variables,
}

impl<'a> Templates<'a> {
    /// `seed` is for the random numbers of templates.
    pub fn new(config: &'a dyn Vars, cache: &'a TemplateCache, print: &PrintVariables, seed: u64) -> Self {
        let mut variables = Variables::new();
        print.set(&mut variables);
        set_deferred(&mut variables);
        Self { config, cache, session: Session::new(seed), print: variables, filament: Variables::new() }
    }

    pub fn set_filament(&mut self, filament: &FilamentVariables) {
        filament.set(&mut self.filament);
    }

    /// Begins with the next object of a print that finishes objects one by one.
    pub fn set_object(&mut self, index: i32) {
        self.print.set("current_object_idx", index);
    }

    /// Fills in the template `source` of the option `template` for filament `filament`. The result is meant for
    /// [`crate::Interpreter::custom`].
    // Orca: GCode.cpp::GCode::placeholder_parser_process
    pub fn render<E: Event>(
        &mut self,
        template: OptionId,
        source: &str,
        event: &E,
        machine: &MachineVariables,
        tracked: &mut Tracked,
        filament: usize,
    ) -> Result<String, FailedTemplate> {
        debug_assert!(E::TEMPLATES.contains(&template), "{template} runs on another occasion");
        if source.is_empty() {
            return Ok(String::new());
        }
        let fail = |source| FailedTemplate { template, source };
        let compiled = self.cache.get(source).map_err(fail)?;
        let mut own = Variables::new();
        machine.set(&mut own);
        event.set(&mut own);
        let mut outputs = tracked.write();
        let env = Env {
            vars: &[&own, &self.filament, &self.print, self.config],
            outputs: Some(&mut outputs),
            session: Some(&mut self.session),
            filament,
            check_all_branches: false,
        };
        let text = compiled.render(env).map_err(fail)?;
        tracked.read(&outputs);
        Ok(text)
    }
}

/// Statistics that are only known once the G-code is complete, with the tags that stand for them until then.
pub(crate) const DEFERRED: [(&str, &str); 14] = [
    ("print_time_total_sec", "@PRINT_TIME_TOTAL_SEC@"),
    ("print_time_day", "@PRINT_TIME_DAY@"),
    ("print_time_hour", "@PRINT_TIME_HOUR@"),
    ("print_time_minute", "@PRINT_TIME_MINUTE@"),
    ("print_time_sec", "@PRINT_TIME_SEC@"),
    ("used_filament_length", "@USED_FILAMENT_LENGTH@"),
    ("used_filament", "@USED_FILAMENT_LENGTH@"),
    ("print_time", "@NORMAL_PRINT_TIME@"),
    ("normal_print_time", "@NORMAL_PRINT_TIME@"),
    ("silent_print_time", "@SILENT_PRINT_TIME@"),
    ("total_weight", "@TOTAL_WEIGHT@"),
    ("total_cost", "@TOTAL_COST@"),
    ("total_wipe_tower_cost", "@TOTAL_WIPE_TOWER_COST@"),
    ("total_wipe_tower_filament", "@TOTAL_WIPE_TOWER_FILAMENT@"),
];

fn set_deferred(variables: &mut Variables) {
    for (name, tag) in DEFERRED {
        variables.set_deferred(name, tag);
    }
}

/// Fills in `filename_format`, for which all statistics are known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileStatistics {
    pub seconds: f64,
    pub print_time: String,
    pub silent_print_time: String,
    /// m
    pub used_filament: f64,
    /// mm³
    pub extruded_volume: f64,
    /// g
    pub total_weight: f64,
    pub total_cost: f64,
    pub total_wipe_tower_cost: f64,
    pub total_wipe_tower_filament: f64,
}

impl FileStatistics {
    // Orca: Print.hpp::PrintStatistics, GCode.cpp::DoExport::update_print_estimated_stats
    pub fn new(estimate: &Estimate, statistics: &Statistics, config: &PrintConfig) -> Self {
        let sum = |f: &dyn Fn(&FilamentUse) -> f64| statistics.filaments.iter().map(f).sum::<f64>();
        let (weight, cost) = statistics.weight_and_cost();
        Self {
            seconds: estimate.normal.time,
            print_time: short_duration(estimate.normal.time),
            silent_print_time: estimate.silent.map_or_else(|| "N/A".into(), |t| short_duration(t.time)),
            used_filament: sum(&|f| f.length(f.total())) * 1e-3,
            extruded_volume: sum(&|f| f.total()),
            total_weight: weight,
            total_cost: cost + config.time_estimate.hourly_cost * estimate.normal.time / 3600.0,
            total_wipe_tower_cost: sum(&|f| f.cost(f.tower)),
            total_wipe_tower_filament: sum(&|f| f.weight(f.tower)),
        }
    }

    /// What the tags of [`DEFERRED`] stand for.
    // Orca: GCodeProcessor.cpp::GCodeProcessor::run_post_process
    pub(crate) fn tags(&self) -> Vec<(&'static str, String)> {
        let whole = self.seconds as u64;
        let number = |v: f64| rslicer_compat::fixed(v, 2).to_string();
        vec![
            ("@PRINT_TIME_TOTAL_SEC@", number(self.seconds)),
            ("@PRINT_TIME_DAY@", (whole / 86400).to_string()),
            ("@PRINT_TIME_HOUR@", (whole / 3600 % 24).to_string()),
            ("@PRINT_TIME_MINUTE@", (whole / 60 % 60).to_string()),
            ("@PRINT_TIME_SEC@", (whole % 60).to_string()),
            ("@USED_FILAMENT_LENGTH@", number(self.used_filament)),
            ("@NORMAL_PRINT_TIME@", self.print_time.clone()),
            ("@SILENT_PRINT_TIME@", self.silent_print_time.clone()),
            ("@TOTAL_WEIGHT@", number(self.total_weight)),
            ("@TOTAL_COST@", number(self.total_cost)),
            ("@TOTAL_WIPE_TOWER_COST@", number(self.total_wipe_tower_cost)),
            ("@TOTAL_WIPE_TOWER_FILAMENT@", number(self.total_wipe_tower_filament)),
        ]
    }

    // Orca: Print.cpp::PrintStatistics::config
    fn set(&self, to: &mut Variables) {
        self.print_time.assign(&["print_time", "normal_print_time"], to);
        self.silent_print_time.assign(&["silent_print_time"], to);
        self.used_filament.assign(&["used_filament"], to);
        self.extruded_volume.assign(&["extruded_volume", "extruded_volume_total"], to);
        self.total_weight.assign(&["total_weight", "extruded_weight_total"], to);
        self.total_cost.assign(&["total_cost"], to);
        self.total_wipe_tower_cost.assign(&["total_wipe_tower_cost"], to);
        self.total_wipe_tower_filament.assign(&["total_wipe_tower_filament"], to);
    }
}

/// Endings that G-code files have.
const EXTENSIONS: [&str; 7] = ["gcode", "gco", "g", "gc", "nc", "ngc", "bgcode"];

/// Name for a G-code file, by the option `filename_format`. Without a format it is the name of the input.
///
/// The template may come from a stranger, so the result is always the name of a G-code file: never a path into
/// another folder, and never something that a system would run.
// Orca: PrintBase.cpp::PrintBase::output_filename
pub fn file_name(
    format: &str,
    config: &dyn Vars,
    print: &PrintVariables,
    statistics: &FileStatistics,
) -> Result<String, FailedTemplate> {
    let extension = ".gcode";
    if format.is_empty() {
        return Ok(without_folders(&print.input_filename_base) + extension);
    }
    let mut variables = Variables::new();
    print.set(&mut variables);
    statistics.set(&mut variables);
    let env = Env {
        vars: &[&variables, config],
        outputs: None,
        session: None,
        filament: usize::try_from(print.initial_tool).unwrap_or(0),
        check_all_branches: false,
    };
    let fail = |source| FailedTemplate { template: keys::OUTPUT_FILENAME_FORMAT.id, source };
    let template = Template::parse(format).map_err(fail)?;
    let mut name = without_folders(&template.render(env).map_err(fail)?);
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    if !ending.is_some_and(|ending| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(ending))) {
        name.push_str(extension);
    }
    Ok(name)
}

/// Replaces what separates folders or cannot be in a name on every system.
fn without_folders(name: &str) -> String {
    name.trim().replace(|c: char| c.is_control() || "<>:\"/\\|?*".contains(c), "_")
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use rslicer_config::DynamicConfig;
    use rslicer_config::template::{Placeholder, PlaceholderGroup};

    use super::*;

    #[derive(Default)]
    struct Known {
        by_template: BTreeMap<&'static str, BTreeSet<&'static str>>,
        everywhere: BTreeSet<&'static str>,
        values: Variables,
    }

    impl Known {
        fn add<E: Event + Default>(&mut self) {
            let names = || E::NAMES.iter().copied().flatten().copied();
            if E::TEMPLATES.is_empty() {
                self.everywhere.extend(names());
            }
            for template in E::TEMPLATES {
                self.by_template.entry(template.path()).or_default().extend(names());
            }
            E::default().set(&mut self.values);
        }
    }

    #[test]
    fn every_documented_variable_is_set() {
        let mut known = Known::default();
        known.add::<PrintVariables>();
        known.add::<FilamentVariables>();
        known.add::<MachineVariables>();
        known.add::<BeforeLayerChange>();
        known.add::<LayerChange>();
        known.add::<TimeLapse>();
        known.add::<WrappingDetection>();
        known.add::<FilamentSwitch>();
        known.add::<MachineEnd>();
        known.add::<RoleChange>();
        known.add::<ColorChange>();
        known.add::<ChangeFilament>();
        known.everywhere.extend(DEFERRED.iter().map(|(name, _)| name));
        known.everywhere.extend(["position", "e_position", "e_retracted", "e_restart_extra"]);
        let mut problems = vec![];
        for p in Placeholder::all() {
            if known.everywhere.contains(p.name) || OptionId::from_orca_name(p.name).is_some() {
                // fine for all templates
            } else if p.group == PlaceholderGroup::Event {
                for t in p.templates {
                    if !known.by_template.get(t).is_some_and(|names| names.contains(p.name)) {
                        problems.push(format!("{} is missing in {t}", p.name));
                    }
                }
            } else if !known.by_template.values().any(|names| names.contains(p.name)) {
                problems.push(format!("{} is missing", p.name));
            }
            let deferred = DEFERRED.iter().any(|(name, _)| *name == p.name);
            if let Some(value) = known.values.get(p.name)
                && !deferred
            {
                let same = match p.kind {
                    rslicer_config::Kind::Bool => matches!(value, Value::Bool(_) | Value::Bools(_)),
                    rslicer_config::Kind::Int => matches!(value, Value::Int(_) | Value::Ints(_)),
                    rslicer_config::Kind::Float => matches!(value, Value::Float(_) | Value::Floats(_)),
                    rslicer_config::Kind::String => matches!(value, Value::Str(_) | Value::Strs(_)),
                    _ => true,
                };
                if !same || value.is_list() != p.is_list {
                    problems.push(format!("{} is {value:?}, not {:?}, list: {}", p.name, p.kind, p.is_list));
                }
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn templates_report_what_they_did() {
        let config = DynamicConfig::defaults();
        let cache = TemplateCache::default();
        let print = PrintVariables { total_layer_count: 40, ..Default::default() };
        let mut templates = Templates::new(&config, &cache, &print, 1);
        let mut tracked = Tracked { e_retracted: vec![0.0, 0.8], ..Default::default() };
        let event = LayerChange { layer_num: 3, layer_z: 0.8, ..Default::default() };
        let mut render = |source: &str| {
            templates
                .render(
                    keys::GCODE_LAYER_CHANGE.id,
                    source,
                    &event,
                    &MachineVariables::default(),
                    &mut tracked,
                    1,
                )
                .expect("valid")
        };
        assert_eq!(render("G1 Z{layer_z + 1} ; {layer_num + 1}/[total_layer_count]"), "G1 Z1.8 ; 4/40");
        assert_eq!(render(";{print_time}"), ";@NORMAL_PRINT_TIME@");
        render("{position[2] = 5.5}{e_retracted[1] = 2.0}");
        assert_eq!((tracked.position, tracked.e_retracted), ([0.0, 0.0, 5.5], vec![0.0, 2.0]));
        let failed = templates.render(
            keys::GCODE_LAYER_CHANGE.id,
            "{nonsense}",
            &event,
            &MachineVariables::default(),
            &mut Tracked::default(),
            0,
        );
        assert!(failed.unwrap_err().to_string().starts_with("gcode.layer_change: "));
    }

    #[test]
    fn files_are_named_by_a_template() {
        let config = DynamicConfig::defaults();
        let print = PrintVariables {
            input_filename_base: "part".into(),
            total_layer_count: 12,
            ..Default::default()
        };
        let statistics = FileStatistics { print_time: "1h2m".into(), ..Default::default() };
        let name = |format| file_name(format, &config, &print, &statistics);
        assert_eq!(name("{input_filename_base}_{print_time}").unwrap(), "part_1h2m.gcode");
        assert_eq!(name("a.g").unwrap(), "a.g");
        assert_eq!(name("").unwrap(), "part.gcode");
        assert_eq!(name("part 0.2mm").unwrap(), "part 0.2mm.gcode");
        assert_eq!(name("../../bin/run.command").unwrap(), ".._.._bin_run.command.gcode");
        assert_eq!(name("C:\\a.GCODE").unwrap(), "C__a.GCODE");
        assert!(name("{").is_err());
    }
}
