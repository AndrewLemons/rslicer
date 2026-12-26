//! The legend of the toolpaths: what is listed, what folds away, and the scale for values.

use std::sync::Arc;

use rslicer_model::PlateId;
use rslicer_render::{ColorMode, Feature, Kind};

use super::result::{LegendRow, Subject, Summary};
use super::units::{duration, grams};
use super::workspace::{Workspace, counted};

/// Rows of one sort, the longest first.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Block {
    pub main: Vec<LegendRow>,
    /// What takes less than 1% of the time.
    pub small: Vec<LegendRow>,
}

impl Block {
    fn of<'a>(rows: impl Iterator<Item = &'a LegendRow>) -> Self {
        let (main, mut small): (Vec<_>, Vec<_>) = rows.cloned().partition(|row| row.share >= SMALL);
        // Folding away a single row saves nothing.
        if small.len() == 1 {
            return Self { main: main.into_iter().chain(small.drain(..)).collect(), small };
        }
        Self { main, small }
    }

    /// The row that stands for those that are folded away.
    pub fn rest(&self) -> Option<[String; 3]> {
        if self.small.is_empty() {
            return None;
        }
        let sum = |of: fn(&LegendRow) -> f32| self.small.iter().map(of).sum::<f32>();
        let [time, share] = columns(sum(|row| row.seconds), sum(|row| row.share));
        Some([format!("{} more", self.small.len()), time, share])
    }
}

/// Less than this share of the time folds away.
const SMALL: f32 = 0.01;

/// Time and share, as the columns of the legend have them. Empty for what takes none.
pub fn columns(seconds: f32, share: f32) -> [String; 2] {
    if seconds < 0.5 {
        return Default::default();
    }
    let percent = share * 100.0;
    let share = if percent < 0.5 { "<1%".into() } else { format!("{percent:.0}%") };
    [duration(seconds), share]
}

/// Rows that belong together.
#[derive(Clone, PartialEq, Debug)]
pub struct Group {
    pub name: &'static str,
    pub seconds: f32,
    pub share: f32,
    pub rows: Block,
}

impl Group {
    fn of(name: &'static str, rows: Vec<&LegendRow>) -> Option<Self> {
        let sum = |of: fn(&LegendRow) -> f32| rows.iter().map(|row| of(row)).sum::<f32>();
        let (seconds, share) = (sum(|row| row.seconds), sum(|row| row.share));
        (!rows.is_empty()).then(|| Self { name, seconds, share, rows: Block::of(rows.into_iter()) })
    }
}

/// Where the time goes. All rows together make up the whole.
#[derive(Clone, PartialEq, Debug)]
pub struct Legend {
    /// Changing filaments comes first: there most can be saved. Then what is printed, and what happens in between.
    pub groups: Vec<Group>,
    pub is_stale: bool,
    pub summary: Arc<Summary>,
}

/// Marks beside a scale: how far up, from 0 to 1, and what is there.
pub type Tick = (f32, String);

/// What the colors of a scale mean.
#[derive(Clone, PartialEq, Debug)]
pub struct Scale {
    pub ticks: Vec<Tick>,
    /// "Speed in mm/s".
    pub title: String,
    /// For those who do not see it: "From 20 to 250 mm/s".
    pub spoken: String,
}

impl Scale {
    /// For values from `min` to `max`. Round numbers, and the two ends where nothing round is close to them.
    pub fn new(mode: ColorMode, min: f32, max: f32) -> Self {
        let (name, unit) = mode.label();
        let title = if unit.is_empty() { name.to_owned() } else { format!("{name} in {unit}") };
        let span = max - min;
        let is_even = !span.is_finite() || span <= min.abs().max(1.0) * 1e-4;
        if is_even {
            let text = number(min, (min.abs() / 10.0).max(0.001));
            return Self { spoken: with_unit(&text, unit), ticks: vec![(0.5, text)], title };
        }
        let step = step(span / 4.0);
        let is_log = mode == ColorMode::LayerTimeLog && min > 0.0;
        let place = |value: f32| {
            if is_log { (value / min).ln() / (max / min).ln() } else { (value - min) / span }
        };
        // So close to an end, two numbers would touch.
        const APART: f32 = 0.14;
        let mut round: Vec<f32> = if is_log {
            let tens = (min.log10().floor() as i32)..=(max.log10().ceil() as i32);
            tens.flat_map(|power| [1.0, 2.0, 5.0].map(|n| n * 10f32.powi(power))).collect()
        } else {
            (0..=8).map(|i| ((min / step).ceil() + i as f32) * step).collect()
        };
        round.retain(|value| (APART..=1.0 - APART).contains(&place(*value)));
        let mut ticks = vec![(0.0, number(min, step / 10.0))];
        for value in round {
            if place(value) - ticks.last().map_or(0.0, |(at, _)| *at) >= APART {
                ticks.push((place(value), number(value, if is_log { value } else { step })));
            }
        }
        let end = number(max, step / 10.0);
        let spoken = format!("From {} to {}", ticks[0].1, with_unit(&end, unit));
        ticks.push((1.0, end));
        Self { ticks, title, spoken }
    }
}

fn with_unit(text: &str, unit: &str) -> String {
    match unit {
        "" => text.to_owned(),
        "%" => format!("{text}%"),
        unit => format!("{text} {unit}"),
    }
}

/// The next larger one of 1, 2, 5, 10 and so on.
fn step(at_least: f32) -> f32 {
    let power = 10f32.powf(at_least.log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].map(|n| n * power);
    steps.into_iter().find(|step| *step >= at_least * 0.999).unwrap_or(steps[3])
}

/// As many decimals as a step of this size takes, and no zeros behind them that say nothing.
fn number(value: f32, step: f32) -> String {
    let decimals = (-(step.log10() + 1e-3).floor()).clamp(0.0, 3.0) as usize;
    let text = format!("{value:.decimals$}");
    if !text.contains('.') {
        return text;
    }
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl Workspace {
    /// The first thing to know about a file on show: "245 layers · 1 h 3 min · 12.4 g".
    pub fn viewed_in_short(&mut self) -> Option<String> {
        let summary = self.summary(self.plate())?;
        let layers = counted(summary.layers, "layer");
        let mut parts = vec![layers, duration(summary.seconds)];
        if summary.grams > 0.0 {
            parts.push(grams(summary.grams));
        }
        Some(parts.join(" · "))
    }

    /// Of the plate, or of the file on show.
    pub fn legend(&mut self, plate: PlateId) -> Option<Legend> {
        let summary = self.summary(plate)?;
        let is_change = |row: &&LegendRow| match row.subject {
            Subject::Kind(Kind::ToolChange) => true,
            // Without changes there is a tower only because someone wants one.
            Subject::Feature(Feature::PrimeTower) => summary.changes > 0,
            _ => false,
        };
        let is_line = |row: &&LegendRow| matches!(row.subject, Subject::Feature(_));
        let (changes, rest): (Vec<_>, Vec<_>) = summary.rows.iter().partition(is_change);
        let (lines, moves): (Vec<_>, Vec<_>) = rest.into_iter().partition(is_line);
        let groups = [("Filament changes", changes), ("Printing", lines), ("In between", moves)];
        Some(Legend {
            groups: groups.into_iter().filter_map(|(name, rows)| Group::of(name, rows)).collect(),
            is_stale: summary.is_stale,
            summary,
        })
    }

    /// The color of a feature, while colors tell features apart.
    pub fn legend_color(&self, subject: Subject) -> Option<[u8; 3]> {
        match subject {
            Subject::Feature(feature) if self.color_mode() == ColorMode::Feature => {
                Some(self.prefs.feature_palette().color(feature))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::{settle, workspace};

    #[test]
    fn the_rows_make_up_the_whole_and_changes_come_first() {
        let mut w = workspace();
        w.add_filament();
        w.run(Command::AddCube);
        w.run(Command::AddCylinder);
        w.set_filament(1);
        w.run(Command::Arrange);
        w.run(Command::Slice);
        settle(&mut w);
        let legend = w.legend(w.plate()).unwrap();
        let names: Vec<_> = legend.groups.iter().map(|group| group.name).collect();
        assert_eq!(names, ["Filament changes", "Printing", "In between"]);
        let has = |group: &Group, wanted: Subject| {
            group.rows.main.iter().chain(&group.rows.small).any(|row| row.subject == wanted)
        };
        let [changes, lines, moves] = &legend.groups[..] else { unreachable!() };
        assert!(has(changes, Subject::Kind(Kind::ToolChange)) && has(moves, Subject::Kind(Kind::Travel)));
        assert!(!has(lines, Subject::Kind(Kind::Travel)));
        let changing = w.result(w.plate()).unwrap().sliced.changing;
        assert!((changes.seconds - changing).abs() < 0.5, "{} is not {changing}", changes.seconds);
        let whole: f32 = legend.groups.iter().map(|group| group.seconds).sum();
        assert!((whole - legend.summary.seconds).abs() < 1.0, "{whole} of {}", legend.summary.seconds);
        for Group { rows, .. } in &legend.groups {
            assert!(rows.main.windows(2).all(|pair| pair[0].seconds >= pair[1].seconds));
            assert_ne!(rows.small.len(), 1);
            assert_eq!(rows.rest().is_some(), !rows.small.is_empty());
        }
    }

    #[test]
    fn without_changes_there_is_no_group_for_them() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Slice);
        settle(&mut w);
        let names: Vec<_> = w.legend(w.plate()).unwrap().groups.iter().map(|group| group.name).collect();
        assert_eq!(names, ["Printing", "In between"]);
    }

    #[test]
    fn columns_say_nothing_about_what_takes_no_time() {
        assert_eq!(columns(0.0, 0.0), [String::new(), String::new()]);
        assert_eq!(columns(3.0, 0.001), ["3 s".to_owned(), "<1%".into()]);
        assert_eq!(columns(150.0, 0.126), ["2 min".to_owned(), "13%".into()]);
    }

    #[test]
    fn scales_have_round_numbers_between_their_ends() {
        let texts = |mode, min, max| {
            let scale = Scale::new(mode, min, max);
            assert!(scale.ticks.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 0.139), "{scale:?}");
            scale.ticks.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(texts(ColorMode::Speed, 18.0, 247.0), ["18", "100", "200", "247"]);
        assert_eq!(texts(ColorMode::Height, 0.08, 0.28), ["0.08", "0.15", "0.2", "0.25", "0.28"]);
        assert_eq!(texts(ColorMode::Fan, 0.0, 100.0), ["0", "50", "100"]);
        assert_eq!(texts(ColorMode::Temperature, 220.0, 220.0), ["220"]);
        assert_eq!(texts(ColorMode::LayerTimeLog, 3.0, 300.0), ["3", "10", "20", "50", "100", "300"]);
        let speed = Scale::new(ColorMode::Speed, 20.0, 250.0);
        assert_eq!((speed.title.as_str(), speed.spoken.as_str()), ("Speed in mm/s", "From 20 to 250 mm/s"));
    }
}
