//! Printers and presets to choose from.

use serde::{Deserialize, Serialize};

use super::settings::Values;

#[derive(Clone, Debug, Default)]
pub struct Library {
    pub vendors: Vec<Vendor>,
    pub qualities: Vec<Preset>,
    pub filaments: Vec<Preset>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Vendor {
    pub name: String,
    pub models: Vec<PrinterModel>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrinterModel {
    pub name: String,
    /// Width, depth and height, mm.
    pub bed: [f32; 3],
    #[serde(default)]
    pub round: bool,
    pub nozzles: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub about: String,
    pub values: Values,
    /// Made by the user, so it can be changed and deleted.
    #[serde(default)]
    pub own: bool,
}

#[derive(Deserialize)]
struct File {
    vendors: Vec<Vendor>,
    qualities: Vec<Preset>,
}

impl Library {
    /// The machines and process presets extracted from OrcaSlicer, and generic filaments.
    pub fn reference() -> Result<Self, serde_json::Error> {
        let File { vendors, mut qualities } =
            serde_json::from_str(include_str!("../../assets/machines.json"))?;
        for quality in &mut qualities {
            quality.about = summary(&quality.values);
        }
        Ok(Self { vendors, qualities, filaments: generic_filaments() })
    }

    pub fn printer(&self, name: &str) -> Option<&PrinterModel> {
        self.vendors.iter().flat_map(|v| &v.models).find(|m| m.name == name)
    }

    pub fn quality(&self, name: &str) -> Option<&Preset> {
        self.qualities.iter().find(|p| p.name == name)
    }

    pub fn filament(&self, name: &str) -> Option<&Preset> {
        self.filaments.iter().find(|p| p.name == name)
    }
}

/// What a quality preset means in numbers, instead of prose comparing it to another one.
fn summary(values: &Values) -> String {
    let get = |key| values.get(key).unwrap_or("?");
    format!(
        "{} infill, {} mm/s walls",
        get("sparse_infill_density"),
        super::settings::number(get("outer_wall_speed")).unwrap_or(0.0)
    )
}

fn generic_filaments() -> Vec<Preset> {
    // name, material, nozzle, bed, fan min, fan max, density, price, flow ratio, max flow
    const TABLE: &[(&str, &str, u32, u32, u32, u32, f32, f32, f32, f32)] = &[
        ("Generic PLA", "PLA", 220, 55, 100, 100, 1.24, 20.0, 0.98, 12.0),
        ("Generic PLA Matte", "PLA", 220, 55, 100, 100, 1.31, 22.0, 0.98, 18.0),
        ("Generic PLA Silk", "PLA", 230, 55, 100, 100, 1.24, 25.0, 0.98, 7.5),
        ("Generic PLA-CF", "PLA-CF", 220, 55, 100, 100, 1.29, 35.0, 0.95, 12.0),
        ("Generic PETG", "PETG", 255, 70, 40, 90, 1.27, 22.0, 0.95, 10.0),
        ("Generic PETG-CF", "PETG-CF", 255, 70, 5, 30, 1.25, 38.0, 0.95, 11.5),
        ("Generic ABS", "ABS", 260, 90, 10, 80, 1.04, 22.0, 0.926, 16.0),
        ("Generic ASA", "ASA", 260, 90, 10, 80, 1.07, 28.0, 0.926, 12.0),
        ("Generic TPU 95A", "TPU", 230, 35, 100, 100, 1.21, 32.0, 1.0, 3.2),
        ("Generic PC", "PC", 280, 110, 10, 60, 1.2, 40.0, 0.94, 12.0),
        ("Generic PA-CF", "PA-CF", 290, 100, 0, 30, 1.09, 60.0, 0.96, 8.0),
        ("Generic PVA", "PVA", 220, 45, 100, 100, 1.27, 70.0, 0.95, 8.0),
    ];
    TABLE
        .iter()
        .map(|&(name, material, nozzle, bed, fan_min, fan_max, density, price, ratio, flow)| Preset {
            name: name.into(),
            about: format!("{nozzle} °C nozzle, {bed} °C bed"),
            values: [
                ("filament_type", material.to_owned()),
                ("nozzle_temperature", nozzle.to_string()),
                ("nozzle_temperature_initial_layer", nozzle.to_string()),
                ("hot_plate_temp", bed.to_string()),
                ("hot_plate_temp_initial_layer", bed.to_string()),
                ("textured_plate_temp", bed.to_string()),
                ("textured_plate_temp_initial_layer", bed.to_string()),
                ("fan_min_speed", fan_min.to_string()),
                ("fan_max_speed", fan_max.to_string()),
                ("filament_density", density.to_string()),
                ("filament_cost", price.to_string()),
                ("filament_flow_ratio", ratio.to_string()),
                ("filament_max_volumetric_speed", flow.to_string()),
            ]
            .into_iter()
            .collect(),
            own: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::settings::Catalogue;

    #[test]
    fn presets_only_name_known_settings() {
        let library = Library::reference().unwrap();
        let catalogue = Catalogue::reference().unwrap();
        for preset in &library.filaments {
            for (key, _) in preset.values.iter() {
                assert!(catalogue.get(key).is_some(), "{key}");
            }
        }
        assert!(library.printer("Bambu Lab X1 Carbon").is_some());
        assert!(library.quality("0.20mm Standard").is_some());
    }
}
