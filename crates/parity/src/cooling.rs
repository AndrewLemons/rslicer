//! Judges how long layers take to print, as plastic needs time to set.
//!
//! The reference believes that its layers take longer than they do (see "Cooling" in `docs/PARITY.md`). The speeds of
//! the layers that it leaves too short say nothing about ours. What counts there is that ours are not too short.

use crate::gcode::{Extrusion, Layer, PURGE, Print};
use crate::holding::is_support;
use crate::score::{Row, check, row, worst};

/// How far a layer may be from the time it needs, relative to that.
const TOLERANCE: f64 = 0.02;
/// Rounded coordinates and speeds change the time of a layer by less than this.
const ROUNDING: f64 = 0.005;

/// A layer, together with those of support alone right below it, which cool along with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cooling {
    /// Seconds from the first line on.
    time: f64,
    /// Seconds that the filaments in the layer need.
    needed: f64,
    /// Seconds that slower lines could still add.
    spare: f64,
}

impl Cooling {
    /// Another slicer has given this layer less time than it needs, and `ours` has just enough.
    pub fn is_shorter_than(&self, ours: &Cooling) -> bool {
        let needed = ours.needed;
        needed > 0.0
            && (self.needed - needed).abs() < 1e-6
            && (ours.time - needed).abs() <= TOLERANCE * needed
            && self.time < (1.0 - ROUNDING) * needed
    }

    fn is_too_short(&self) -> bool {
        self.time < (1.0 - TOLERANCE) * self.needed && self.spare > ROUNDING * self.needed
    }
}

/// Reads one setting of each filament.
fn setting(print: &Print, key: &str, tool: u16) -> f64 {
    let values = print.config.get(key).map_or("", String::as_str);
    let mut values = values.split(',').map(|v| v.trim().parse().unwrap_or(0.0));
    let first = values.clone().next().unwrap_or(0.0);
    values.nth(usize::from(tool)).unwrap_or(first)
}

fn of_layer(print: &Print, layer: &Layer) -> Cooling {
    let mut out = Cooling { time: layer.time, ..Cooling::default() };
    let slows = |e: &&Extrusion| {
        let feature = print.feature(e.feature);
        !matches!(feature, "Prime tower" | "Custom" | PURGE)
            && setting(print, "slow_down_for_layer_cooling", e.tool) != 0.0
            && !(feature == "Outer wall" && setting(print, "dont_slow_down_outer_wall", e.tool) != 0.0)
    };
    for e in layer.extrusions.iter().filter(slows) {
        out.needed = out.needed.max(setting(print, "slow_down_layer_time", e.tool));
        let slowest = setting(print, "slow_down_min_speed", e.tool).max(0.1);
        out.spare += (e.length() / slowest - e.length() / e.state.speed.max(0.1)).max(0.0);
    }
    out
}

/// One for each layer.
// Orca: GCode.cpp::GCode::process_layers (cooling waits for a layer of the object)
pub fn measure(print: &Print) -> Vec<Cooling> {
    let is_support_only = |l: &Layer| {
        !l.extrusions.is_empty() && l.extrusions.iter().all(|e| is_support(print.feature(e.feature)))
    };
    let mut out = Vec::with_capacity(print.layers.len());
    let mut sum = Cooling::default();
    let mut waits = false;
    for (i, layer) in print.layers.iter().enumerate() {
        let one = of_layer(print, layer);
        sum = Cooling {
            // The layer before cools during the way to this one.
            time: sum.time + if waits { layer.lead_time } else { 0.0 } + one.time,
            needed: sum.needed.max(one.needed),
            spare: sum.spare + one.spare,
        };
        waits = is_support_only(layer) && i + 1 < print.layers.len();
        if !waits {
            out.resize(i + 1, sum);
            sum = Cooling::default();
        }
    }
    out
}

/// Fails if one of our layers cools for too short a time.
pub fn time_row(layers: &[Cooling]) -> Row {
    let short: Vec<_> = (0..)
        .zip(layers)
        .filter(|(_, c)| c.is_too_short())
        .map(|(i, c): (usize, _)| {
            let place =
                format!("layer {i}: {:.2} s of {} s, {:.2} s could be added", c.time, c.needed, c.spare);
            (1.0 - c.time / c.needed, place)
        })
        .collect();
    row(
        "Layer time",
        format!("{} of {} layers cool for too short a time", short.len(), layers.len()),
        "0 of ours, if slower lines could help",
        check(short.is_empty()),
        worst(short),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::{Status, compare};

    /// Three layers with 100 mm of wall, at these speeds in mm/s.
    fn print(speeds: [f64; 3], settings: &[(&str, &str)]) -> Print {
        let mut text = String::from("M83\n");
        for (i, speed) in (1..).zip(speeds) {
            text += &format!(
                ";LAYER_CHANGE\n;Z:{0:.1}\n;HEIGHT:0.2\nG1 X0 Y0 F600\n;TYPE:Outer wall\nG1 X100 E3.4 F{1}\n",
                0.2 * f64::from(i),
                speed * 60.0
            );
        }
        let mut print = Print::parse(&text);
        let common = [
            ("slow_down_for_layer_cooling", "1"),
            ("slow_down_layer_time", "4"),
            ("slow_down_min_speed", "10"),
        ];
        for (key, value) in common.iter().chain(settings) {
            print.config.insert((*key).into(), (*value).into());
        }
        print
    }

    fn statuses(theirs: [f64; 3], ours: [f64; 3], settings: &[(&str, &str)]) -> [Status; 2] {
        let report = compare(&print(theirs, settings), &print(ours, settings));
        ["Speed", "Layer time"].map(|name| report.row(name).unwrap().status)
    }

    #[test]
    fn speeds_may_differ_only_where_the_reference_is_too_quick() {
        let (pass, fail) = (Status::Pass, Status::Fail);
        // 100 mm take the 4 s that they need at 25 mm/s.
        assert_eq!(statuses([26.5; 3], [25.0; 3], &[]), [pass, pass]);
        // Ours is too slow, or they are not too quick.
        assert_eq!(statuses([26.5; 3], [24.0; 3], &[]), [fail, pass]);
        assert_eq!(statuses([25.0; 3], [24.0; 3], &[]), [fail, pass]);
        // Layers that need no cooling, or whose filament does not ask for it.
        assert_eq!(statuses([20.0; 3], [18.0; 3], &[]), [fail, pass]);
        assert_eq!(statuses([26.5; 3], [25.0; 3], &[("slow_down_for_layer_cooling", "0")]), [fail, pass]);
        // One layer more does not excuse the others.
        assert_eq!(statuses([26.5, 20.0, 20.0], [25.0, 18.0, 18.0], &[]), [fail, pass]);
    }

    #[test]
    fn our_layers_must_not_cool_too_briefly() {
        let (pass, fail) = (Status::Pass, Status::Fail);
        // Even if the reference does the same.
        assert_eq!(statuses([26.5; 3], [26.5; 3], &[]), [pass, fail]);
        assert_eq!(statuses([25.0; 3], [25.0, 25.0, 26.5], &[]), [pass, fail]);
        assert_eq!(statuses([25.3; 3], [25.3; 3], &[]), [pass, pass]);
        // Nothing can be slower.
        assert_eq!(statuses([26.5; 3], [26.5; 3], &[("slow_down_min_speed", "26.5")]), [pass, pass]);
        assert_eq!(statuses([26.5; 3], [26.5; 3], &[("dont_slow_down_outer_wall", "1")]), [pass, pass]);
        assert_eq!(statuses([26.5; 3], [26.5; 3], &[("slow_down_for_layer_cooling", "0")]), [pass, pass]);
    }

    #[test]
    fn support_cools_with_the_layer_above() {
        let mut text = String::from("M83\n");
        for (i, feature) in (1..).zip(["Support", "Outer wall"]) {
            text += &format!(
                ";LAYER_CHANGE\n;Z:0.{i}\n;HEIGHT:0.1\nG1 X0 Y0 F600\n;TYPE:{feature}\nG1 X50 E1 F1500\n"
            );
        }
        let mut both = Print::parse(&text);
        both.config = print([25.0; 3], &[]).config;
        let measured = measure(&both);
        assert_eq!(measured.len(), 2);
        assert!(measured.iter().all(|c| (c.time - 9.0).abs() < 0.02 && !c.is_too_short()), "{measured:?}");
    }
}
