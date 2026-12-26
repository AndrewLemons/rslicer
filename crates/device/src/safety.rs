//! Which commands a printer gets in which state. Every host asks here, so no interface can order something that drives the
//! nozzle into a print or tears filament out of it.
//!
//! | Command | Preparing | Printing | Paused | Unknown | Otherwise |
//! |---|---|---|---|---|---|
//! | Pause, stop, retry filament, dismiss an error, emergency stop | yes | yes | yes | yes | yes |
//! | Resume | no | no | yes | no | no |
//! | Skip objects | yes | yes | yes | no | no |
//! | Fans, light, speed, bed, chamber, describe a slot, stop drying | yes | yes | yes | yes | yes |
//! | Nozzle temperature | yes | from [`COLDEST_PRINT`] °C | yes | yes | yes |
//! | Home, move an axis | no | no | **no** | no | yes |
//! | Extrude, load, unload | no | no | yes | no | yes |
//! | Read a spool's tag, dry with turning spools | no | no | no | no | yes |
//! | Motors off, calibrate, restart the firmware | no | no | no | no | yes |
//! | G-code | [`HARMLESS`] | [`HARMLESS`] | [`HARMLESS`] | [`HARMLESS`] | yes |
//! | Start a file | no | no | no | no | yes |
//!
//! Otherwise means idle, finished or failed. Unknown is a printer that does not say what it is doing, or says something we
//! do not know.
//!
//! - Homing probes the bed where the paused print stands, and moving an axis drags the nozzle through it. Changing filament
//!   during a pause needs neither.
//! - Heat may always be switched off, except under a nozzle that is printing: it would scrape through solid plastic.
//! - A finished print may still stand on the bed. No printer can tell, so homing and calibrating then are up to the user.
//! - MKS and ESP3D do not say whether they are printing, so they only take harmless G-code. MKS reveals a print from the
//!   memory card, which is enough to refuse another start.
//! - Bambu, Klipper, Duet, MKS, Flashforge and Elegoo are asked before a start. For the other hosts a second start is up to
//!   their own software: OctoPrint, Prusa, Repetier, UltiMaker and the clouds decide themselves, while Creality and ESP3D
//!   are known to accept a start but not what they do with it during a print.

use crate::error::{Error, Result};
use crate::printer::Command;
use crate::status::{Activity, PrintId, PrinterStatus};

/// Below this, no common filament flows. In °C.
const COLDEST_PRINT: u16 = 150;

/// G-code that neither moves anything nor changes what is being printed: temperatures, fans, speed and flow, messages,
/// reports, and the emergency stop. Names of macros are not in it, as anything can be behind them.
const HARMLESS: [&str; 19] = [
    "M73", "M104", "M105", "M106", "M107", "M112", "M114", "M115", "M117", "M118", "M119", "M140", "M141",
    "M220", "M221", "M27", "M300", "M31", "M355",
];

/// The command at the start of a line, without its parameters.
fn word(line: &str) -> String {
    let line = line.trim_start();
    let digits = line.bytes().skip(1).take_while(u8::is_ascii_digit).count();
    line.get(..1 + digits).unwrap_or_default().to_ascii_uppercase()
}

fn is_harmless(gcode: &str) -> bool {
    let code = |line: &str| line.split(';').next().unwrap_or_default().trim().to_owned();
    gcode
        .split(['\n', '\r'])
        .map(code)
        .filter(|line| !line.is_empty())
        .all(|line| HARMLESS.contains(&&*word(&line)))
}

impl Command {
    /// Whether a printer that is doing this may get the command. Connections check it themselves with the latest state;
    /// an interface can use it to offer only what works.
    pub fn check(&self, activity: Activity) -> Result<()> {
        use Activity::{Paused, Printing, Unknown};
        let is_free = !activity.is_busy() && activity != Unknown;
        let (what, is_safe) = match self {
            Self::Resume => ("resuming", activity == Paused),
            Self::SkipObjects(_) => ("skipping objects", activity.is_busy()),
            Self::Nozzle { celsius, .. } => {
                ("cooling the nozzle down", activity != Printing || *celsius >= COLDEST_PRINT)
            }
            Self::Home => ("homing", is_free),
            Self::Jog { .. } => ("moving an axis", is_free),
            Self::Extrude { .. } => ("pushing filament", is_free || activity == Paused),
            Self::LoadFilament { .. } | Self::UnloadFilament => {
                ("changing filament", is_free || activity == Paused)
            }
            Self::ReadSlot(_) => ("reading a spool's tag", is_free),
            Self::MotorsOff => ("switching the motors off", is_free),
            Self::Calibrate { .. } => ("calibrating", is_free),
            Self::RestartFirmware => ("restarting the firmware", is_free),
            Self::StartDrying { rotate: true, .. } => ("turning spools", is_free),
            Self::Gcode(text) => ("this G-code", is_free || is_harmless(text)),
            Self::Pause
            | Self::Stop
            | Self::Bed { .. }
            | Self::Chamber { .. }
            | Self::Fan { .. }
            | Self::ChamberLight(_)
            | Self::SpeedPercent(_)
            | Self::SpeedLevel(_)
            | Self::RetryFilament
            | Self::EditSlot { .. }
            | Self::StartDrying { rotate: false, .. }
            | Self::StopDrying { .. }
            | Self::DismissError
            | Self::EmergencyStop => return Ok(()),
        };
        if is_safe { Ok(()) } else { Err(Error::NotNow { what, activity }) }
    }

    /// Whether the state of the printer has to be known before it gets this.
    pub(crate) fn depends_on_state(&self) -> bool {
        use Activity::{Idle, Paused, Preparing, Printing, Unknown};
        [Unknown, Idle, Preparing, Printing, Paused].into_iter().any(|activity| self.check(activity).is_err())
    }
}

/// Whether a print may be started now.
pub(crate) fn check_start(activity: Activity) -> Result<()> {
    match activity {
        Activity::Unknown => Err(Error::NotNow { what: "starting a print", activity }),
        activity if activity.is_busy() => Err(Error::Busy("it is already printing".into())),
        _ => Ok(()),
    }
}

/// Whether the print that a command was meant for is still the one that is running.
pub(crate) fn check_print(expected: &PrintId, status: &PrinterStatus) -> Result<()> {
    let running = status.job.as_ref().filter(|_| status.activity.is_busy());
    match running {
        Some(job) if job.id.as_ref() == Some(expected) => Ok(()),
        running => Err(Error::OtherPrint { running: running.map(|job| job.name.clone()) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer::{Axis, SlotFilament, SpeedLevel};
    use crate::status::{Fan, Job, SlotId};

    const ALL: [Activity; 7] = [
        Activity::Preparing,
        Activity::Printing,
        Activity::Paused,
        Activity::Unknown,
        Activity::Idle,
        Activity::Finished,
        Activity::Failed,
    ];

    /// In the order of `ALL`.
    fn row(command: Command) -> [bool; 7] {
        ALL.map(|activity| command.check(activity).is_ok())
    }

    #[test]
    fn the_table_holds() {
        let slot = SlotId { unit: 0, slot: 0 };
        let filament = SlotFilament {
            material: String::new(),
            color: [0; 4],
            preset_id: String::new(),
            setting_id: String::new(),
            nozzle_range: (0, 0),
        };
        let (yes, free) = ([true; 7], [false, false, false, false, true, true, true]);
        let paused = [false, false, true, false, true, true, true];
        for (command, expected) in [
            (Command::Pause, yes),
            (Command::Stop, yes),
            (Command::RetryFilament, yes),
            (Command::DismissError, yes),
            (Command::Resume, [false, false, true, false, false, false, false]),
            (Command::SkipObjects(vec![1]), [true, true, true, false, false, false, false]),
            (Command::Nozzle { extruder: 0, celsius: 0 }, [true, false, true, true, true, true, true]),
            (Command::Nozzle { extruder: 0, celsius: 210 }, yes),
            (Command::Bed { celsius: 0 }, yes),
            (Command::Chamber { celsius: 40 }, yes),
            (Command::Fan { fan: Fan::Part, percent: 0 }, yes),
            (Command::ChamberLight(true), yes),
            (Command::SpeedPercent(100), yes),
            (Command::SpeedLevel(SpeedLevel::Sport), yes),
            (Command::EditSlot { slot, filament }, yes),
            (Command::Home, free),
            (Command::Jog { axis: Axis::Z, mm: 10.0, mm_per_min: 600 }, free),
            (Command::Extrude { extruder: 0, mm: 5.0, mm_per_min: 300 }, paused),
            (Command::LoadFilament { slot, celsius: 220 }, paused),
            (Command::UnloadFilament, paused),
            (Command::ReadSlot(slot), free),
            (Command::StartDrying { unit: 0, celsius: 50, hours: 8, rotate: true }, free),
            (Command::StartDrying { unit: 0, celsius: 50, hours: 8, rotate: false }, yes),
            (Command::StopDrying { unit: 0 }, yes),
            (Command::MotorsOff, free),
            (Command::Calibrate { bed: true, vibration: false }, free),
            (Command::RestartFirmware, free),
            (Command::EmergencyStop, yes),
            (Command::Gcode("G28".into()), free),
            (Command::Gcode("M104 S200 ; hot\n\nm106S255".into()), yes),
        ] {
            assert_eq!(row(command.clone()), expected, "{command:?}");
            assert_eq!(command.depends_on_state(), expected != yes, "{command:?}");
        }
        assert_eq!(ALL.map(|activity| check_start(activity).is_ok()), free);
    }

    #[test]
    fn movements_do_not_hide_in_gcode() {
        for text in [
            "M104 S200\nG28",
            "M104 S200\rG1 X5",
            " g28 Z",
            "N5 G28*20",
            "PRINT_START",
            "M1060",
            "M600",
            "G",
            "ü",
        ] {
            assert!(Command::Gcode(text.into()).check(Activity::Paused).is_err(), "{text}");
        }
        assert!(Command::Gcode("; G28\n".into()).check(Activity::Paused).is_ok());
    }

    #[test]
    fn a_command_for_another_print_is_told_apart() {
        let id = |text: &str| PrintId { text: text.into(), is_unique: true };
        let job = |text| Some(Job { name: "cube".into(), id: Some(id(text)), ..Job::default() });
        let mut status =
            PrinterStatus { activity: Activity::Paused, job: job("1"), ..PrinterStatus::default() };
        assert!(check_print(&id("1"), &status).is_ok());
        let error = check_print(&id("2"), &status).unwrap_err();
        assert_eq!(error.to_string(), "the printer is no longer working on that print, but on cube");
        status.activity = Activity::Finished;
        let error = check_print(&id("1"), &status).unwrap_err();
        assert_eq!(error.to_string(), "the printer is no longer working on that print");
    }
}
