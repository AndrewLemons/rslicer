//! The direction of infill for each layer, from the templates that users can write.

use rslicer_config::region::Shells;
use rslicer_print::{LayerPlan, ObjectContext};

use crate::random::Random;

/// Angles for the layers of an object, in radians.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Angles {
    /// The same everywhere, before patterns turn it.
    Constant(f64),
    /// From a template, which says all there is to say about the direction.
    PerLayer(Vec<f64>),
}

impl Angles {
    pub fn at(&self, layer: usize) -> f64 {
        match self {
            Self::Constant(angle) => *angle,
            Self::PerLayer(angles) => angles[layer],
        }
    }

    pub fn is_fixed(&self) -> bool {
        matches!(self, Self::PerLayer(_))
    }

    /// `angle` in degrees applies without a template.
    // Orca: Fill.cpp::calculate_infill_rotation_angle
    pub fn new(object: &ObjectContext, shells: &Shells, angle: f64, template: &str) -> Self {
        if template.is_empty() {
            return Self::Constant(angle.to_radians());
        }
        let count = object.plan.len();
        let degrees = if template.contains(|c| "+-%*@'\"cm/NnZz$LlUuQq~^|#".contains(c)) {
            let instructions: Vec<_> = template
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|token| !token.is_empty())
                .map(|token| Instruction::parse(token, shells))
                .collect();
            run(&instructions, &object.plan, object.config.slicing.layer_height)
        } else {
            let list: Vec<f64> =
                template.split(',').map(|item| take_number(&mut item.trim_start())).collect();
            list.iter().copied().cycle().take(count).collect()
        };
        Self::PerLayer(degrees.into_iter().map(f64::to_radians).collect())
    }
}

/// How far a turn lasts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Extent {
    /// Just the layer it starts on.
    One,
    Layers(f64),
    Height(f64),
    /// Times the height of the object.
    Share(f64),
    /// In standard layer heights.
    StandardLayers(f64),
}

/// `[±]angle[%][*repeats][joint][-][extent][!]`
#[derive(Clone, Copy, Debug, PartialEq)]
struct Instruction {
    angle: f64,
    /// Whether the angle is added to that before.
    relative: bool,
    /// How often to do this. Zero only sets the angle.
    repeats: i64,
    /// How the angle changes along the way. Without one, it changes at once.
    joint: Option<char>,
    backwards: bool,
    extent: Extent,
    once: bool,
}

const JOINTS: &str = "/NnZz$LlUuQq~^|#";

impl Instruction {
    fn parse(token: &str, shells: &Shells) -> Self {
        let mut rest = token;
        let relative = !token.starts_with(|c: char| c.is_ascii_digit());
        let mut angle = take_number(&mut rest);
        if take(&mut rest, '%') {
            angle *= 3.6;
        }
        let mut repeats = 1;
        if let Some((_, after)) = token.split_once('*') {
            rest = after;
            let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            repeats = after[..digits].parse().unwrap_or(0);
            rest = &rest[digits..];
        }
        let mut out = Self {
            angle,
            relative,
            repeats,
            joint: None,
            backwards: false,
            extent: Extent::One,
            once: token.contains('!'),
        };
        match rest.chars().next() {
            Some('B') => out.extent = Extent::Layers(f64::from(shells.bottom_shell_layers)),
            Some('T') => out.extent = Extent::Layers(f64::from(shells.top_shell_layers)),
            first => {
                out.joint = first.filter(|&c| JOINTS.contains(c));
                if out.joint.is_some() {
                    rest = &rest[1..];
                }
                out.backwards = rest.starts_with('-');
                let amount = take_number(&mut rest).abs();
                out.extent = match rest.as_bytes() {
                    _ if amount == 0.0 => Extent::One,
                    [b'%', ..] => Extent::Share(amount / 100.0),
                    [b'#', ..] => Extent::StandardLayers(amount),
                    [b'\'', ..] => Extent::Height(amount * 12.0 * 25.4),
                    [b'"', ..] => Extent::Height(amount * 25.4),
                    [b'c', ..] => Extent::Height(amount * 10.0),
                    [b'm', b'm', ..] => Extent::Height(amount),
                    [b'm', ..] => Extent::Height(amount * 1000.0),
                    [] | [b'!', ..] => Extent::Layers(amount),
                    // An unknown unit ends the turn right away.
                    _ => Extent::Height(0.0),
                };
            }
        }
        if let (Extent::Layers(n), None, true) = (out.extent, out.joint, relative) {
            out.angle *= n.trunc();
        }
        out
    }

    /// How much of the angle is reached after part `t` of the way.
    fn progress(&self, t: f64, random: &mut Random) -> f64 {
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        let wave = |amount: f64| amount * (t * TAU).sin() / TAU;
        match self.joint {
            None | Some('/') => t,
            Some('N') => t - wave(1.0),
            Some('n') => t - wave(0.5),
            Some('Z') => t + wave(1.0),
            Some('z') => t + wave(0.5),
            Some('$') => (2.0 * t - 1.0).clamp(-1.0, 1.0).asin() / PI + 0.5,
            Some('L') => (t * FRAC_PI_2).sin(),
            Some('l') => 1.0 - (t * FRAC_PI_2).cos(),
            Some('U') => 1.0 - (1.0 - t).powi(2),
            Some('u') => (1.0 - t).powi(2),
            Some('Q') => 1.0 - (1.0 - t).powi(3),
            Some('q') => (1.0 - t).powi(3),
            Some('~') => f64::from(random.unit()),
            Some('^') => t + f64::from(random.unit()) - 0.5,
            Some('|') => 0.5,
            Some(_) => f64::from(u8::from(!self.backwards)),
        }
    }
}

/// Goes through the instructions again and again until all layers have an angle.
fn run(instructions: &[Instruction], plan: &LayerPlan, layer_height: f64) -> Vec<f64> {
    let count = plan.len();
    let mut random = Random::new(0);
    let mut spent = vec![false; instructions.len()];
    let (mut next, mut repeats) = (0, 0);
    let (mut from, mut to) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    // The angle at `from`, and how much it changes until `to`.
    let (mut base, mut change) = (0.0, 0.0);
    let mut current: Option<Instruction> = None;
    let mut out = Vec::with_capacity(count);
    let layers: Vec<_> = plan.iter().map(|(_, layer)| *layer).collect();
    let height =
        layers.last().map_or(0.0, |l| l.print_z) - layers.first().map_or(0.0, |l| l.print_z - l.height);
    for (i, layer) in layers.iter().enumerate() {
        let bottom = layer.print_z - layer.height;
        if to < layer.print_z - 0.5 * layer.height {
            if repeats > 0 {
                repeats -= 1;
                to += to - from;
            } else if !instructions.is_empty() && !spent.iter().all(|&s| s) {
                to = layer.print_z;
                current = None;
                loop {
                    let mut only_sets = false;
                    if !spent[next] {
                        let instruction = instructions[next];
                        spent[next] = instruction.once;
                        base += change;
                        change = instruction.angle;
                        repeats = (instruction.repeats - 1).max(0);
                        if instruction.repeats > 0 {
                            current = Some(instruction);
                            to = match instruction.extent {
                                Extent::One => layer.print_z,
                                Extent::Layers(n) => {
                                    let last = i + (n - 1.0).max(0.0) as usize;
                                    let above = last.saturating_sub(count) as f64;
                                    layers[last.min(count - 1)].print_z + above * layer_height
                                }
                                Extent::Height(height) => bottom + height,
                                Extent::Share(share) => bottom + share * height,
                                Extent::StandardLayers(n) => bottom + n * layer_height,
                            };
                        } else {
                            only_sets = true;
                        }
                        if !instruction.relative {
                            base = change;
                            change = 0.0;
                        }
                    }
                    next = (next + 1) % instructions.len();
                    let all_spent = spent.iter().all(|&s| s);
                    if all_spent || !((next > 0 && only_sets) || spent[next]) {
                        break;
                    }
                }
            } else {
                to = layer.print_z;
            }
            from = bottom;
        }
        let backwards = current.is_some_and(|c| c.backwards);
        let passed = if backwards { to - layer.print_z } else { layer.print_z - from };
        let t = if to > from { passed / (to - from) } else { 1.0 };
        out.push(base + change * current.map_or(t, |c| c.progress(t, &mut random)));
    }
    out
}

fn take(rest: &mut &str, c: char) -> bool {
    rest.strip_prefix(c).map(|after| *rest = after).is_some()
}

/// Reads a number from the start of a text, or zero if there is none.
fn take_number(rest: &mut &str) -> f64 {
    let bytes = rest.as_bytes();
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut seen_point = false;
    while let Some(c) = bytes.get(end) {
        match c {
            b'.' if !seen_point => seen_point = true,
            b'0'..=b'9' => {}
            _ => break,
        }
        end += 1;
    }
    let number = rest[..end].parse();
    if number.is_ok() {
        *rest = &rest[end..];
    }
    number.unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use rslicer_config::{List, ObjectConfig, PrintConfig};
    use rslicer_print::{HeightProfile, PlanOptions, SlicingParams, Tools};

    use super::*;

    /// The angles of 20 layers of 0.2 mm.
    fn angles(template: &str) -> Vec<f64> {
        let mut print = PrintConfig::default();
        let mut config = ObjectConfig::default();
        print.extruders.nozzle_diameter = List::from(vec![0.4]);
        print.first_layer.initial_layer_print_height = 0.2;
        config.slicing.layer_height = 0.2;
        let tools = Tools::new(&print, false);
        let slicing = SlicingParams::new(&print, &config, &tools, &[], 4.0, 1.0).unwrap();
        let plan =
            LayerPlan::new(&slicing, &HeightProfile::from_ranges(&slicing, &[]), PlanOptions::default())
                .unwrap();
        let shells = Shells { bottom_shell_layers: 3, top_shell_layers: 2, ..Shells::default() };
        let instructions: Vec<_> =
            template.split([',', ' ']).map(|t| Instruction::parse(t, &shells)).collect();
        run(&instructions, &plan, 0.2).into_iter().map(|a| (a * 1e6).round() / 1e6).collect()
    }

    #[test]
    fn steps_every_layer() {
        assert_eq!(angles("+30")[..4], [30.0, 60.0, 90.0, 120.0]);
        assert_eq!(angles("0 45")[..4], [0.0, 45.0, 0.0, 45.0]);
        assert_eq!(angles("+10%")[..2], [36.0, 72.0]);
    }

    #[test]
    fn turns_over_a_range() {
        assert_eq!(angles("+40/4")[..5], [10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(angles("+40/0.8mm")[..5], [10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(angles("+40/20%")[..5], [10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(angles("+40/4#")[..5], [10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(angles("+40#3")[..4], [40.0, 40.0, 40.0, 80.0]);
        assert_eq!(angles("+40/T")[..2], angles("+40/")[..2], "a joint takes no letters");
    }

    #[test]
    fn repeats_and_stops() {
        assert_eq!(angles("+15* +30")[..3], [45.0, 90.0, 135.0], "adds both every time");
        assert_eq!(angles("20! +5")[..4], [20.0, 25.0, 30.0, 35.0]);
        assert_eq!(angles("0B 90")[..5], [0.0, 0.0, 0.0, 90.0, 0.0]);
    }

    #[test]
    fn reads_numbers() {
        for (text, number, left) in
            [("12.5mm", 12.5, "mm"), ("-3", -3.0, ""), ("+x", 0.0, "+x"), ("", 0.0, "")]
        {
            let mut rest = text;
            assert_eq!((take_number(&mut rest), rest), (number, left));
        }
    }
}
