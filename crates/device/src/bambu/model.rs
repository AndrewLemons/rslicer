//! What differs between Bambu Lab models. Orca: resources/printers/*.json, DevConfigUtil.cpp

#[derive(Debug)]
struct Traits {
    code: &'static str,
    /// How serial numbers begin, for printers that were not found by discovery.
    serial: &'static str,
    name: &'static str,
    /// The bed moves in Y, so jogging Y and Z is reversed.
    moves_bed: bool,
    /// Auxiliary and chamber fan.
    extra_fans: bool,
    chamber_sensor: bool,
    /// Highest chamber temperature that can be set, 0 without a heater.
    chamber_max: u16,
    /// JPEG pictures on port 6000 instead of RTSP.
    jpeg_camera: bool,
    /// Can calibrate the flow before a print.
    calibrates_flow: bool,
    /// Inspects the first layer.
    lidar: bool,
    /// The memory card is addressed by its path in the printer's file system.
    card_path: bool,
}

const ENCLOSED: Traits = Traits {
    code: "",
    serial: "",
    name: "Bambu Lab printer",
    moves_bed: false,
    extra_fans: true,
    chamber_sensor: true,
    chamber_max: 0,
    jpeg_camera: false,
    calibrates_flow: true,
    lidar: false,
    card_path: false,
};
const P1: Traits =
    Traits { chamber_sensor: false, jpeg_camera: true, card_path: true, calibrates_flow: false, ..ENCLOSED };
const A1: Traits = Traits { moves_bed: true, extra_fans: false, calibrates_flow: true, ..P1 };
const HEATED: Traits = Traits { chamber_max: 65, ..ENCLOSED };

const MODELS: [Traits; 15] = [
    Traits {
        code: "BL-P001",
        serial: "00M",
        name: "Bambu Lab X1 Carbon",
        lidar: true,
        card_path: true,
        ..ENCLOSED
    },
    Traits { code: "BL-P002", serial: "00W", name: "Bambu Lab X1", lidar: true, card_path: true, ..ENCLOSED },
    Traits {
        code: "C13",
        serial: "03W",
        name: "Bambu Lab X1E",
        chamber_max: 60,
        lidar: true,
        card_path: true,
        ..ENCLOSED
    },
    Traits { code: "C11", serial: "01S", name: "Bambu Lab P1P", ..P1 },
    Traits { code: "C12", serial: "01P", name: "Bambu Lab P1S", ..P1 },
    Traits { code: "N1", serial: "030", name: "Bambu Lab A1 mini", ..A1 },
    Traits { code: "N2S", serial: "039", name: "Bambu Lab A1", ..A1 },
    Traits { code: "N9", serial: "", name: "Bambu Lab A2L", ..A1 },
    Traits { code: "N6", serial: "", name: "Bambu Lab X2D", ..HEATED },
    Traits { code: "N7", serial: "22E", name: "Bambu Lab P2S", ..ENCLOSED },
    Traits { code: "O1D", serial: "094", name: "Bambu Lab H2D", ..HEATED },
    Traits { code: "O1E", serial: "", name: "Bambu Lab H2D Pro", ..HEATED },
    Traits { code: "O1S", serial: "", name: "Bambu Lab H2S", ..HEATED },
    Traits { code: "O1C", serial: "", name: "Bambu Lab H2C", ..HEATED },
    Traits { code: "O1C2", serial: "", name: "Bambu Lab H2C", ..HEATED },
];

/// A model, or the assumptions for one that is not known yet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Model(&'static Traits);

impl Model {
    /// By code or product name.
    pub fn new(model: &str) -> Self {
        let known = MODELS.iter().find(|known| model == known.code || model.eq_ignore_ascii_case(known.name));
        Self(known.unwrap_or(&ENCLOSED))
    }

    pub fn or_by_serial(self, serial: &str) -> Self {
        if self.is_known() {
            return self;
        }
        let known = MODELS.iter().find(|known| !known.serial.is_empty() && serial.starts_with(known.serial));
        known.map_or(self, Self)
    }

    pub fn is_known(self) -> bool {
        !self.0.code.is_empty()
    }

    pub fn name(self) -> &'static str {
        self.0.name
    }

    pub fn moves_bed(self) -> bool {
        self.0.moves_bed
    }

    pub fn extra_fans(self) -> bool {
        self.0.extra_fans
    }

    pub fn chamber_sensor(self) -> bool {
        self.0.chamber_sensor
    }

    pub fn chamber_max(self) -> u16 {
        self.0.chamber_max
    }

    pub fn jpeg_camera(self) -> bool {
        self.0.jpeg_camera
    }

    pub fn calibrates_flow(self) -> bool {
        self.0.calibrates_flow
    }

    pub fn lidar(self) -> bool {
        self.0.lidar
    }

    /// How the printer is told where an uploaded file is.
    pub fn file_url(self, path: &str) -> String {
        let path = path.trim_start_matches('/');
        if self.0.card_path { format!("file:///sdcard/{path}") } else { format!("ftp:///{path}") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_found_by_code_name_or_serial() {
        assert_eq!(Model::new("C12").name(), "Bambu Lab P1S");
        assert_eq!(Model::new("Bambu Lab H2D").chamber_max(), 65);
        assert!(Model::new("").or_by_serial("030xxx").moves_bed());
        assert_eq!(Model::new("C12").or_by_serial("030xxx").name(), "Bambu Lab P1S");
        assert_eq!(Model::new("?").or_by_serial("ZZZ").name(), "Bambu Lab printer");
        assert_eq!(Model::new("C12").file_url("/a.3mf"), "file:///sdcard/a.3mf");
        assert_eq!(Model::new("O1D").file_url("a.3mf"), "ftp:///a.3mf");
    }
}
