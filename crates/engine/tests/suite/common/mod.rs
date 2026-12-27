//! Settings from the presets that come with the program.

use rslicer_config::DynamicConfig;
use rslicer_presets::{Libraries, PresetId, PresetKey, Setup};

fn official() -> Libraries {
    let mut libraries = Libraries::new();
    libraries.insert(rslicer_library::official());
    libraries
}

fn key(id: &str) -> PresetKey {
    PresetKey { library: rslicer_library::official().id().clone(), id: PresetId::new(id).unwrap() }
}

/// A printer with what it starts with, in so many slots.
#[allow(dead_code, reason = "not all tests need it")]
pub fn start(printer: &str, filaments: usize) -> DynamicConfig {
    let libraries = official();
    let mut setup = libraries.start(key(printer).into()).unwrap();
    setup.filaments = vec![setup.filaments[0].clone(); filaments];
    libraries.compose(&setup).unwrap().config
}

/// A P1S with a nozzle of 0.4 mm and PLA, with what programs of Orca's family and the printer want to know about it.
#[allow(dead_code, reason = "not all tests need it")]
pub fn p1s() -> DynamicConfig {
    let libraries = official();
    let setup = Setup::new(key("bambu/p1s"), key("bambu/standard-0.20"), [key("bambu/pla-basic")]);
    let composition = libraries.compose(&setup).unwrap();
    let described = rslicer_orca::describe::describe(&libraries, &setup, &composition).unwrap();
    let mut config = composition.config;
    config.apply(&described.options);
    config
}
