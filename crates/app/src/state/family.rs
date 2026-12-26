//! Materials that are printed alike, as people ask for them.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Pla,
    Petg,
    Tpu,
    Abs,
    Other,
}

impl Family {
    pub const ALL: [Self; 5] = [Self::Pla, Self::Petg, Self::Tpu, Self::Abs, Self::Other];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pla => "PLA",
            Self::Petg => "PETG",
            Self::Tpu => "TPU",
            Self::Abs => "ABS, ASA",
            Self::Other => "Other",
        }
    }

    /// Of a material as presets name it, such as `PLA-CF`.
    pub fn of(material: &str) -> Self {
        let base = material.split(['-', ' ', '+']).next().unwrap_or_default().to_uppercase();
        match base.as_str() {
            "PLA" => Self::Pla,
            "PETG" | "PCTG" | "PET" => Self::Petg,
            "TPU" | "TPE" | "TPC" | "TPV" => Self::Tpu,
            "ABS" | "ASA" => Self::Abs,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materials_go_into_families() {
        for (material, family) in [
            ("PLA-CF", Family::Pla),
            ("pla+", Family::Pla),
            ("PLA Silk", Family::Pla),
            ("petg", Family::Petg),
            ("PCTG", Family::Petg),
            ("PETROL", Family::Other),
            ("TPU", Family::Tpu),
            ("ASA", Family::Abs),
            ("PA6-GF", Family::Other),
            ("", Family::Other),
        ] {
            assert_eq!(Family::of(material), family, "{material}");
        }
    }
}
