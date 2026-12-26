//! The legend of the toolpaths: what is listed, what folds away, and the scale for values.

use std::sync::Arc;

use rslicer_model::PlateId;
use rslicer_render::ColorMode;

use super::result::{LegendRow, Subject, Summary, duration};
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

#[derive(Clone, PartialEq, Debug)]
pub struct Legend {
    /// The lines that are printed.
    pub features: Block,
    /// What happens between them.
    pub moves: Block,
    pub is_stale: bool,
    pub summary: Arc<Summary>,
}

/// Marks beside a scale: how far up, from 0 to 1, and what is there.
pub type Tick = (f32, String);

/// What the colors of a scale mean.
#[derive(Clone, PartialEq, Debug)]
pub struct Scale {
    /// The last one has the unit.
    pub ticks: Vec<Tick>,
    /// For those who do not see it: "From 20 to 250 mm/s".
    pub spoken: String,
}

impl Scale {
    /// For values from `min` to `max`. Round numbers, and the two ends where nothing round is close to them.
    pub fn new(mode: ColorMode, min: f32, max: f32) -> Self {
        let unit = mode.label().1;
        let span = max - min;
        let is_even = !span.is_finite() || span <= min.abs().max(1.0) * 1e-4;
        if is_even {
            let text = number(min, (min.abs() / 10.0).max(0.001));
            let text = with_unit(&text, unit);
            return Self { ticks: vec![(0.5, text.clone())], spoken: text };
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
        let end = with_unit(&number(max, step / 10.0), unit);
        let spoken = format!("From {} to {end}", ticks[0].1);
        ticks.push((1.0, end));
        Self { ticks, spoken }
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
            parts.push(format!("{:.1} g", summary.grams));
        }
        Some(parts.join(" · "))
    }

    /// Of the plate, or of the file on show.
    pub fn legend(&mut self, plate: PlateId) -> Option<Legend> {
        let summary = self.summary(plate)?;
        let is_feature = |row: &&LegendRow| matches!(row.subject, Subject::Feature(_));
        Some(Legend {
            features: Block::of(summary.rows.iter().filter(is_feature)),
            moves: Block::of(summary.rows.iter().filter(|row| !is_feature(row))),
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
    use rslicer_render::Kind;

    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::{settle, workspace};

    #[test]
    fn travel_is_listed_apart_from_what_is_printed() {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Slice);
        settle(&mut w);
        let legend = w.legend(w.plate()).unwrap();
        let has = |block: &Block, wanted: Subject| {
            block.main.iter().chain(&block.small).any(|row| row.subject == wanted)
        };
        assert!(has(&legend.moves, Subject::Kind(Kind::Travel)));
        assert!(!has(&legend.features, Subject::Kind(Kind::Travel)));
        for block in [&legend.features, &legend.moves] {
            assert!(block.main.windows(2).all(|pair| pair[0].seconds >= pair[1].seconds));
            assert_ne!(block.small.len(), 1);
            assert_eq!(block.rest().is_some(), !block.small.is_empty());
        }
        let count = |block: &Block| block.main.len() + block.small.len();
        assert_eq!(count(&legend.features) + count(&legend.moves), legend.summary.rows.len());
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
        assert_eq!(texts(ColorMode::Speed, 18.0, 247.0), ["18", "100", "200", "247 mm/s"]);
        assert_eq!(texts(ColorMode::Height, 0.08, 0.28), ["0.08", "0.15", "0.2", "0.25", "0.28 mm"]);
        assert_eq!(texts(ColorMode::Fan, 0.0, 100.0), ["0", "50", "100%"]);
        assert_eq!(texts(ColorMode::Temperature, 220.0, 220.0), ["220 °C"]);
        assert_eq!(texts(ColorMode::LayerTimeLog, 3.0, 300.0), ["3", "10", "20", "50", "100", "300 s"]);
        assert_eq!(Scale::new(ColorMode::Speed, 20.0, 250.0).spoken, "From 20 to 250 mm/s");
    }
}
