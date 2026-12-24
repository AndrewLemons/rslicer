//! Test prints for calibration, as far as a plate has to remember them.

/// What a test print finds out.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Calibration {
    Temperature,
    FlowRate,
    PressureAdvance,
    MaxFlow,
    Tolerance,
}

impl Calibration {
    pub const ALL: [Calibration; 5] =
        [Self::Temperature, Self::FlowRate, Self::PressureAdvance, Self::MaxFlow, Self::Tolerance];

    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::FlowRate => "Flow rate",
            Self::PressureAdvance => "Pressure advance",
            Self::MaxFlow => "Maximum flow",
            Self::Tolerance => "Tolerance",
        }
    }

    /// The name in project files. Never changes.
    pub fn key(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::FlowRate => "flow_rate",
            Self::PressureAdvance => "pressure_advance",
            Self::MaxFlow => "max_flow",
            Self::Tolerance => "tolerance",
        }
    }
}

/// How to read a test print. It belongs to its plate, because the print is read hours after it was set up.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    pub kind: Calibration,
    /// The slot of the filament that is tested.
    pub filament: usize,
    /// Its name at that time.
    pub material: String,
    /// Height of each value in mm, from the plate up. Zero if there is a piece for each value instead.
    pub step: f64,
    /// What is tried: what the setting becomes if the value turns out best.
    pub values: Vec<f64>,
}

impl Trial {
    /// Which value was printed at a height.
    pub fn index_at(&self, height: f64) -> Option<usize> {
        let index = (height / self.step).floor();
        // The top belongs to the last value.
        let is_top = height > 0.0 && index == self.values.len() as f64 && height <= self.height() + 1e-6;
        let index = if is_top { index - 1.0 } else { index };
        (index >= 0.0 && index < self.values.len() as f64).then_some(index as usize)
    }

    pub fn height(&self) -> f64 {
        self.step * self.values.len() as f64
    }

    /// One line for project files.
    pub fn to_text(&self) -> String {
        let values: Vec<_> = self.values.iter().map(f64::to_string).collect();
        let values = values.join(",");
        format!("{} {} {} {values} {}", self.kind.key(), self.filament + 1, self.step, self.material)
    }

    pub fn from_text(text: &str) -> Option<Self> {
        const MOST: usize = 1000;
        let number = |text: &str| text.parse::<f64>().ok().filter(|n| n.is_finite());
        let mut words = text.splitn(5, ' ');
        let kind = words.next()?;
        let kind = Calibration::ALL.into_iter().find(|k| k.key() == kind)?;
        let filament = words.next()?.parse::<u16>().ok()?.checked_sub(1)?.into();
        let step = number(words.next()?).filter(|step| *step >= 0.0)?;
        let values = words.next()?.split(',').take(MOST + 1).map(number).collect::<Option<Vec<_>>>()?;
        let material = words.next().unwrap_or_default().to_owned();
        (values.len() <= MOST).then_some(Self { kind, filament, material, step, values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial() -> Trial {
        Trial {
            kind: Calibration::PressureAdvance,
            filament: 2,
            material: "My PLA @X1".into(),
            step: 2.0,
            values: vec![0.0, 0.002, 0.004],
        }
    }

    #[test]
    fn heights_have_values() {
        let trial = trial();
        for (height, index) in [(0.0, Some(0)), (1.9, Some(0)), (2.0, Some(1)), (6.0, Some(2))] {
            assert_eq!(trial.index_at(height), index, "{height}");
        }
        for height in [-0.1, 6.1, f64::NAN, f64::INFINITY] {
            assert_eq!(trial.index_at(height), None, "{height}");
        }
        assert_eq!(Trial { step: 0.0, ..trial }.index_at(0.0), None);
    }

    #[test]
    fn text_comes_back() {
        for kind in Calibration::ALL {
            let trial = Trial { kind, ..trial() };
            assert_eq!(Trial::from_text(&trial.to_text()), Some(trial));
        }
        for bad in
            ["", "flow_rate", "flow_rate 0 1 1 a", "flow_rate 1 1 NaN a", "flow_rate 1 -1 1 a", "x 1 1 1 a"]
        {
            assert_eq!(Trial::from_text(bad), None, "{bad}");
        }
    }
}
