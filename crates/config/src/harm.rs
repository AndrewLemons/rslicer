//! Which settings of a stranger can harm a printer.

use crate::option::OptionId;

/// What a wrong value of an option can do, the worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Harm {
    /// Start a fire, or melt what holds the nozzle.
    Heat,
    /// Drive the nozzle into the bed, the print or the frame.
    Collision,
    /// Send commands.
    Gcode,
    /// Move faster or pull further than the printer can.
    Limit,
    /// Leave the print soft.
    Cooling,
    /// Change how much comes out of the nozzle, or what the printer is.
    Other,
}

/// What a temperature is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Heats {
    Nozzle,
    Bed,
    Chamber,
    /// Filament, in a dryer or on the bed of a closed printer.
    Drying,
}

impl OptionId {
    /// What a stranger's value of this option can do to a printer; `None` if nothing. The option table says it with `harm`,
    /// and cannot be built without. The speeds of a process do no harm, because the limits of the printer hold them back.
    pub fn harm(self) -> Option<Harm> {
        self.def().harm
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;

    #[test]
    fn harm_of_some_options() {
        assert_eq!(keys::CONNECTION_PASSWORD.id.harm(), Some(Harm::Other));
        assert_eq!(keys::TEMPERATURE_MAX_NOZZLE.id.harm(), Some(Harm::Heat));
        assert_eq!(keys::PROJECT_FILAMENT_COLORS.id.harm(), None);
        assert!(OptionId::all().filter(|id| id.def().is_gcode).all(|id| id.harm() == Some(Harm::Gcode)));
        // It heats nothing, but says when to open the door.
        let degrees =
            OptionId::all().filter(|id| id.def().unit.contains('℃') && id.harm() != Some(Harm::Heat));
        assert_eq!(degrees.map(|id| id.path()).collect::<Vec<_>>(), ["temperature.softening"]);
    }
}
