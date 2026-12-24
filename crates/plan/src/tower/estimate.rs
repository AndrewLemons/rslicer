//! The size of a tower before anything is sliced, to show it on the bed.

use rslicer_config::enums::{PrimeVolumeMode, WipeTowerType};
use rslicer_config::{PrintConfig, queries};
use rslicer_print::{FilamentId, Tools};

use super::draw::Painter;
use super::layout::{Need, Wanted, kind};
use super::settings::Settings;
use super::{Shape, TowerError, arrange, placement};

/// What is known about a print before slicing.
#[derive(Clone, Debug, PartialEq)]
pub struct Expected {
    pub filaments: Vec<FilamentId>,
    /// Of the highest object in mm.
    pub height: f64,
    /// The thinnest layers in mm: they take most room for a purge.
    pub layer_height: f64,
    /// See [`Request::maps_filaments`](crate::tools::Request::maps_filaments).
    pub maps_filaments: bool,
}

/// The size of a tower with changes between all filaments on every layer. That is as large as it gets, unless lines of
/// the print take up some purges, or supports have layers of their own that are thinner.
///
/// The tower is planned as for a print, so it has the same shape if all filaments print on some layer.
// Orca: WipeTowerEstimate.cpp::estimate_wipe_tower
pub fn estimate(config: &PrintConfig, expected: &Expected) -> Result<Option<Shape>, TowerError> {
    let filaments = &expected.filaments;
    if !config.tower.enable_prime_tower || filaments.is_empty() || expected.height <= 0.0 {
        return Ok(None);
    }
    let tools = Tools::new(config, expected.maps_filaments);
    let tower_type =
        if expected.maps_filaments { WipeTowerType::Type1 } else { config.tower.wipe_tower_type };
    let settings = Settings::new(config, tower_type, tools.tool(filaments[0]), [0.0; 2]);
    let volume = |from: FilamentId, to: FilamentId| {
        let flush = &config.flush;
        if !(config.tower.purge_in_prime_tower && config.filament_change.single_extruder_multi_material) {
            return config.tower.prime_volume;
        }
        let (tool, count) = (tools.tool(to).index(), config.extruders.nozzle_diameter.len().max(1));
        let matrix = queries::flush_volumes(&flush.flush_volumes_matrix, tool, count);
        let size = matrix.len().isqrt();
        let multiplier = match config.tower.prime_volume_mode {
            PrimeVolumeMode::Fast => flush.flush_multiplier_fast.at(tool),
            _ => flush.flush_multiplier.at(tool),
        };
        let volume = matrix.get(from.index() * size + to.index()).map_or(0.0, |v| v * multiplier);
        volume.max(config.filament_change.filament_minimal_purge_on_wipe_tower.at(to.index()))
    };
    let changes = |order: &[FilamentId]| -> Vec<Wanted> {
        let change = |pair: &[FilamentId]| {
            let (from, to) = (pair[0], pair[1]);
            let tools = [tools.tool(from), tools.tool(to)];
            let leaves_nozzle = tools[0] != tools[1];
            let mut wanted = Wanted { from, to, tools, leaves_nozzle, volume: 0.0 };
            let filament = &settings.filaments[to.index()];
            wanted.volume = if settings.primes_only {
                filament.prime[kind(&wanted)]
            } else {
                let extra = if settings.handles_interfaces { filament.interface.volume } else { 0.0 };
                volume(from, to) + extra
            };
            wanted
        };
        order.windows(2).map(change).collect()
    };
    let backwards: Vec<FilamentId> = filaments.iter().rev().copied().collect();
    let first = config.first_layer.initial_layer_print_height.max(0.01);
    let thin = expected.layer_height.max(0.01);
    let need = |z: f64, height: f64, order: &[FilamentId]| Need {
        z,
        height,
        filament: order[0],
        tool: tools.tool(order[0]),
        changes: changes(order),
    };
    let needs = [
        need(first, first, filaments),
        need(first + thin, thin, &backwards),
        need(first + 2.0 * thin, thin, filaments),
    ];
    let layout = arrange(&settings, &needs, expected.height)?;
    let placement = placement(&settings, &layout);
    Ok(Some(Painter { settings: &settings, layout: &layout, placement }.shape()))
}
