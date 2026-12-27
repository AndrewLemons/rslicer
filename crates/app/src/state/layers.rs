//! Which part of the toolpaths is on show, and what can be done between their layers.

use std::ops::Range;
use std::sync::Arc;

use glam::{Vec2, Vec3};
use rslicer_config::{CustomGcodeItem, CustomGcodeKind, Lookup, keys};
use rslicer_render::{ColorMode, Feature, Kind, Ray, ValueRange, Visibility};
use rslicer_ui::{Icon, bottom_of};

use super::result::Subject;
use super::settings_view::LONGEST_TEXT;
use super::units::{duration, layer_height, millimeters};
use super::workspace::Workspace;
use crate::engine::Sliced;

/// Every layer plays in about so many seconds, whatever its number of moves.
const PLAYING: f32 = 8.0;
/// How much faster or slower than that it can play.
pub const SPEEDS: [f32; 4] = [0.5, 1.0, 2.0, 4.0];
/// Into so many pieces a layer is divided to show what is printed when.
const PIECES: usize = 240;
/// The search for the line under the pointer gives up after so many moves, which keeps it within a frame.
const MOST_SEARCHED: usize = 1_500_000;

#[derive(Default)]
pub struct Layers {
    /// The toolpath that this applies to, by address.
    of: usize,
    range: [usize; 2],
    /// Moves of the top layer; all of them if `None`.
    moves: Option<usize>,
    is_playing: bool,
    /// Which of [`SPEEDS`]. `None` is the usual one.
    speed: Option<usize>,
    /// What is printed when, of a layer of a toolpath, as a color mode has it.
    ribbon: ((usize, usize, ColorMode), Arc<[Option<f32>]>),
    /// Layers below the top one are dimmed.
    pub(super) dims_below: bool,
    pub(super) color_mode: ColorMode,
    pub(super) visibility: Visibility,
    /// The commands of the top layer are beside them.
    pub(super) shows_gcode: bool,
    question: Option<LayerQuestion>,
}

/// The layers and moves on show, with what to say about them.
pub struct LayersOnShow {
    pub sliced: Arc<Sliced>,
    /// Height of every layer in mm.
    pub tops: Vec<f32>,
    /// First and last layer on show, counted from zero.
    pub range: [usize; 2],
    /// All moves of the top layer.
    pub moves: Range<usize>,
    /// So many of them are shown.
    pub at: usize,
    pub is_playing: bool,
    pub dims_below: bool,
    /// "Layer 12 of 160".
    pub title: String,
    /// How high the top layer is: "2.40 mm".
    pub height: String,
    /// The same, and when the printer is done with it: "2.40 mm · after 1 h 20 min".
    pub detail: String,
    /// What the last move on show does, if it is not the last one of the layer: "Outer wall · 120 mm/s".
    pub doing: Option<String>,
    /// Where it ends on the plate, if it is not the last one of the layer.
    pub nozzle: Option<Vec3>,
    pub events: Vec<LayerEvent>,
}

/// The line under the pointer, in words.
#[derive(Clone, PartialEq, Debug)]
pub struct LineFacts {
    pub title: &'static str,
    /// Names and values.
    pub rows: Vec<(&'static str, String)>,
    /// From where to where it goes on the plate, and how wide it is, in mm.
    pub ends: [Vec3; 2],
    pub width: f32,
}

/// Something that happens before a layer.
#[derive(Clone, PartialEq, Debug)]
pub struct LayerEvent {
    pub layer: usize,
    pub icon: Icon,
    pub name: &'static str,
}

/// What can be done at a layer.
pub struct LayerMenu {
    /// "Before layer 12, 2.40 mm".
    pub title: String,
    /// Why nothing can be inserted.
    pub obstacle: Option<&'static str>,
    /// What changes the print.
    pub changes: Vec<LayerItem>,
    /// Another filament can go on from here.
    pub has_filaments: bool,
    /// What only changes what is on show.
    pub views: Vec<LayerItem>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct LayerItem {
    pub action: LayerAction,
    pub icon: Icon,
    pub text: String,
    pub is_enabled: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerAction {
    Pause,
    /// To the filament in this slot.
    ChangeFilament(usize),
    Template,
    EditCode,
    Remove,
    ShowOnly,
    ShowAll,
    GoTo,
}

/// A question about a layer.
#[derive(Clone, PartialEq, Debug)]
pub enum LayerQuestion {
    /// The G-code to insert before the layer at this height.
    Code { z: f64, layer: usize, text: String },
    /// Which layer to show, counted from one.
    GoTo { layer: f64, count: usize },
}

impl LayerQuestion {
    pub fn title(&self) -> String {
        match self {
            Self::Code { layer, .. } => format!("G-code before layer {}", layer + 1),
            Self::GoTo { .. } => "Go to layer".into(),
        }
    }

    pub fn about(&self) -> String {
        match self {
            Self::Code { z, .. } => format!("Goes into the print at {z:.2} mm, exactly as you write it."),
            Self::GoTo { .. } => String::new(),
        }
    }

    pub fn action(&self) -> &'static str {
        if matches!(self, Self::Code { .. }) { "Insert" } else { "Go" }
    }

    pub fn is_complete(&self) -> bool {
        !matches!(self, Self::Code { text, .. } if text.trim().is_empty())
    }
}

/// From a point to a line between two others.
fn distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_squared().max(1e-9)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

fn look(kind: CustomGcodeKind) -> (Icon, &'static str) {
    match kind {
        CustomGcodeKind::Pause => (Icon::Pause, "Pause"),
        CustomGcodeKind::ToolChange => (Icon::Spool, "Change filament"),
        CustomGcodeKind::ColorChange => (Icon::Droplet, "Change color"),
        CustomGcodeKind::Template => (Icon::Code, "Template G-code of the printer"),
        _ => (Icon::Code, "Custom G-code"),
    }
}

impl Subject {
    /// What a click on it does, and what is part of it.
    pub fn about(self) -> &'static str {
        match self {
            Self::Feature(_) => "Click to show or hide. Alt-click shows only this.",
            Self::Kind(Kind::ToolChange) => {
                "With loading, unloading, flushing and the moves for it. Click to show or hide where it happens."
            }
            Self::Kind(_) => "Click to show or hide.",
            Self::Waiting => "Heating, probing, loading the first filament and other times without moves.",
        }
    }
}

impl Workspace {
    fn sliced_on_show(&self) -> Option<Arc<Sliced>> {
        self.result(self.plate()).map(|result| result.sliced.clone())
    }

    /// Shows a new result from its last layer. Slicing again keeps the place if there still is one.
    fn follow_layers(&mut self) -> Option<Arc<Sliced>> {
        let Some(sliced) = self.sliced_on_show() else {
            self.layers.of = 0;
            return None;
        };
        let of = Arc::as_ptr(&sliced.toolpath) as usize;
        let layers = &mut self.layers;
        if layers.of != of {
            let last = sliced.toolpath.layers().len().saturating_sub(1);
            let is_kept = layers.of != 0 && layers.range[1] < last && layers.range != [0, last];
            layers.range = if is_kept { layers.range } else { [0, last] };
            (layers.of, layers.moves, layers.is_playing) = (of, None, false);
        }
        Some(sliced)
    }

    /// `None` without toolpaths.
    pub fn layers_on_show(&mut self) -> Option<LayersOnShow> {
        let sliced = self.follow_layers()?;
        let path = &sliced.toolpath;
        let tops: Vec<f32> = path.layers().iter().map(|layer| layer.z).collect();
        let [first, top] = self.layers.range;
        let layer = path.layers().get(top)?;
        let moves = path.layer_moves(top);
        let at = self.layers.moves.unwrap_or(moves.len()).min(moves.len());
        let first = first.min(top);
        let (title, height) = if first == 0 {
            (format!("Layer {} of {}", top + 1, tops.len()), millimeters(layer.z.into()))
        } else {
            // Cut off below: where the visible part begins matters as much as where it ends.
            let which = if first == top {
                format!("Layer {}", top + 1)
            } else {
                format!("Layers {}–{}", first + 1, top + 1)
            };
            let height = format!("{:.2}–{:.2} mm", bottom_of(&tops, first), layer.z);
            (format!("{which} of {}", tops.len()), height)
        };
        let elapsed = path.layers()[..=top].iter().map(|layer| layer.seconds).sum();
        let detail = format!("{height} · after {}", duration(elapsed));
        let current = at.checked_sub(1).and_then(|index| path.get(moves.start + index));
        let doing = current.filter(|_| at < moves.len()).map(|(step, _)| {
            let what = if step.kind == Kind::Extrude { step.feature.label() } else { step.kind.label() };
            if step.kind == Kind::Extrude && step.speed > 0.0 {
                format!("{what} · {:.0} mm/s", step.speed)
            } else {
                what.to_owned()
            }
        });
        let nozzle = (at > 0 && at < moves.len()).then(|| path.position(moves.start + at - 1)).flatten();
        let layer_of = |z: f32| tops.partition_point(|top| *top < z - 1e-3).min(tops.len() - 1);
        let events = self.layer_events().iter().map(|event| {
            let (icon, name) = look(event.kind);
            LayerEvent { layer: layer_of(event.print_z as f32), icon, name }
        });
        let events = events.collect();
        let Layers { is_playing, dims_below, .. } = self.layers;
        let range = [first, top];
        Some(LayersOnShow {
            range,
            moves,
            at,
            is_playing,
            dims_below,
            title,
            height,
            detail,
            doing,
            nozzle,
            events,
            tops,
            sliced,
        })
    }

    /// None of it is in the G-code on show while nothing can be inserted.
    fn layer_events(&self) -> &[CustomGcodeItem] {
        let plate = self.document().plate(self.plate()).filter(|_| self.why_no_layer_events().is_none());
        plate.map(|plate| &*plate.custom_gcode.items).unwrap_or_default()
    }

    /// Shows the layers from the first to the last of these, completely.
    pub fn show_layers(&mut self, [first, last]: [usize; 2]) {
        let Some(sliced) = self.follow_layers() else { return };
        let end = sliced.toolpath.layers().len().saturating_sub(1);
        let last = last.min(end);
        self.layers.range = [first.min(last), last];
        self.layers.moves = None;
    }

    pub fn layer_range(&self) -> [usize; 2] {
        self.layers.range
    }

    /// Goes up or down with the last layer on show.
    pub fn step_layers(&mut self, by: i32) {
        let [first, top] = self.layers.range;
        self.show_layers([first, top.saturating_add_signed(by as isize).max(first)]);
    }

    /// Goes forth or back by moves of the top layer.
    pub fn step_moves(&mut self, by: i32) {
        let Some(count) = self.moves_on_top() else { return };
        let at = self.layers.moves.unwrap_or(count).saturating_add_signed(by as isize);
        self.set_moves(at.clamp(1, count.max(1)), count);
    }

    /// Shows the top layer up to this move and stops playing.
    pub fn show_moves(&mut self, at: usize) {
        let Some(count) = self.moves_on_top() else { return };
        self.layers.is_playing = false;
        self.set_moves(at, count);
    }

    fn moves_on_top(&mut self) -> Option<usize> {
        let sliced = self.follow_layers()?;
        Some(sliced.toolpath.layer_moves(self.layers.range[1]).len())
    }

    fn set_moves(&mut self, at: usize, count: usize) {
        self.layers.moves = (at < count).then_some(at);
    }

    /// Plays the top layer, from the beginning if it is complete, or stops.
    pub fn toggle_playing(&mut self) {
        self.layers.is_playing = !self.layers.is_playing;
        if self.layers.is_playing && self.layers.moves.is_none() {
            self.layers.moves = Some(0);
        }
    }

    pub fn stop_playing(&mut self) {
        self.layers.is_playing = false;
    }

    /// Goes on playing after so many seconds. Returns whether it is still playing.
    pub fn play(&mut self, seconds: f32) -> bool {
        if !self.layers.is_playing {
            return false;
        }
        let count = self.moves_on_top().unwrap_or(0);
        let step = (count as f32 * seconds * self.playing_speed() / PLAYING).ceil() as usize;
        let at = self.layers.moves.unwrap_or(count).saturating_add(step.max(1)).min(count);
        self.set_moves(at, count);
        self.layers.is_playing = at < count;
        self.layers.is_playing
    }

    /// How many times faster than usual it plays.
    pub fn playing_speed(&self) -> f32 {
        self.layers.speed.map_or(1.0, |index| SPEEDS[index])
    }

    pub fn play_at(&mut self, speed: f32) {
        self.layers.speed = SPEEDS.iter().position(|known| *known == speed);
    }

    /// The colors of what is printed in the course of the top layer, in equal steps, as the toolpaths have them. `None` where
    /// nothing is printed. `range` is that of the color mode.
    pub fn ribbon(&mut self, range: ValueRange) -> Vec<Option<[u8; 3]>> {
        let (mode, colors) = (self.layers.color_mode, self.path_colors());
        let span = (range.max - range.min).max(f32::EPSILON);
        let color = |value: f32| {
            let last = colors.len().saturating_sub(1);
            let share = ((value - range.min) / span).clamp(0.0, 1.0);
            let at =
                if mode.is_categorical() { value as usize } else { (share * last as f32).round() as usize };
            colors.get(at.min(last)).copied()
        };
        self.pieces().iter().map(|piece| piece.and_then(color)).collect()
    }

    fn pieces(&mut self) -> Arc<[Option<f32>]> {
        let Some(sliced) = self.follow_layers() else { return Arc::default() };
        let key = (self.layers.of, self.layers.range[1], self.layers.color_mode);
        if self.layers.ribbon.0 != key || self.layers.ribbon.1.is_empty() {
            let moves = sliced.toolpath.layer_moves(key.1);
            let pieces = PIECES.min(moves.len());
            let of = |piece: usize| {
                let index = moves.start + piece * moves.len() / pieces;
                let (step, _) = sliced.toolpath.get(index)?;
                (step.kind == Kind::Extrude).then(|| sliced.toolpath.value(index, key.2)).flatten()
            };
            self.layers.ribbon = (key, (0..pieces).map(of).collect());
        }
        self.layers.ribbon.1.clone()
    }

    /// The first line on show that a ray in the coordinates of the plate meets.
    pub fn line_under(&mut self, ray: &Ray) -> Option<LineFacts> {
        let shown = self.layers_on_show()?;
        let path = &shown.sliced.toolpath;
        let [first, top] = shown.range;
        let from_above = ray.direction.z < 0.0;
        let mut searched = 0;
        for step in 0..=top - first {
            let layer = if from_above { top - step } else { first + step };
            let (z, seconds) = (path.layers()[layer].z, path.layers()[layer].seconds);
            let Some(at) = ray.plane(Vec3::Z * z, Vec3::Z).map(|at| at.truncate()) else { continue };
            let moves = if layer == top {
                shown.moves.start..shown.moves.start + shown.at
            } else {
                path.layer_moves(layer)
            };
            searched += moves.len();
            if searched > MOST_SEARCHED {
                return None;
            }
            let mut from = moves.start.checked_sub(1).and_then(|before| path.position(before));
            for index in moves {
                let to = path.position(index)?;
                // The thickest line there is, before anything else is looked up.
                if from.is_some_and(|from| distance(at, from.truncate(), to.truncate()) < 1.0)
                    && let Some((step, _)) = path.get(index)
                    && step.kind == Kind::Extrude
                    && self.layers.visibility.feature(step.feature)
                    && from
                        .is_some_and(|from| distance(at, from.truncate(), to.truncate()) <= step.width / 2.0)
                {
                    let flow = step.speed * step.width * step.height;
                    let rows = vec![
                        ("Speed", format!("{:.0} mm/s", step.speed)),
                        ("Flow", format!("{flow:.1} mm³/s")),
                        ("Width", millimeters(step.width.into())),
                        ("Height", layer_height(step.height.into())),
                        ("Layer", format!("{} · {z:.2} mm", layer + 1)),
                        ("Layer time", duration(seconds)),
                    ];
                    let ends = [from.unwrap_or(to), to];
                    return Some(LineFacts { title: step.feature.label(), rows, ends, width: step.width });
                }
                from = Some(to);
            }
        }
        None
    }

    pub fn toggle_dimming(&mut self) {
        self.layers.dims_below = !self.layers.dims_below;
    }

    // ---- Colors and lines ----

    pub fn color_mode(&self) -> ColorMode {
        self.layers.color_mode
    }

    pub fn color_by(&mut self, mode: ColorMode) {
        self.layers.color_mode = mode;
    }

    /// The color of each feature, filament or step of the scale, for the color mode.
    pub fn path_colors(&self) -> Vec<[u8; 3]> {
        match self.layers.color_mode {
            ColorMode::Feature => {
                Feature::ALL.iter().map(|f| self.prefs.feature_palette().color(*f)).collect()
            }
            ColorMode::Filament => self.filament_colors(),
            _ => (0..32).map(|i| self.prefs.ramp().color(i as f32 / 31.0)).collect(),
        }
    }

    pub fn visibility(&self) -> Visibility {
        self.layers.visibility
    }

    /// `None` for what is not drawn.
    pub fn is_visible(&self, subject: Subject) -> Option<bool> {
        match subject {
            Subject::Feature(feature) => Some(self.layers.visibility.feature(feature)),
            // Changes are marks beside the layers, not lines.
            Subject::Kind(Kind::ToolChange) | Subject::Waiting => None,
            Subject::Kind(kind) => Some(self.layers.visibility.kind(kind)),
        }
    }

    /// Shows or hides the lines of a row of the legend. With `is_only`, a feature hides all others.
    pub fn toggle_lines(&mut self, subject: Subject, is_only: bool) {
        let Some(is_on) = self.is_visible(subject) else { return };
        let visibility = &mut self.layers.visibility;
        match subject {
            Subject::Feature(feature) if is_only => *visibility = Visibility::only(feature),
            Subject::Feature(feature) => visibility.set_feature(feature, !is_on),
            Subject::Kind(kind) => visibility.set_kind(kind, !is_on),
            Subject::Waiting => {}
        }
    }

    pub fn shows_usual_lines(&self) -> bool {
        self.layers.visibility == Visibility::default()
    }

    pub fn show_usual_lines(&mut self) {
        self.layers.visibility = Visibility::default();
    }

    // ---- What happens between layers ----

    // Orca: IMSlider.cpp::IMSlider::render_add_menu
    pub fn layer_menu(&self, layer: usize) -> Option<LayerMenu> {
        let z = self.sliced_on_show()?.toolpath.layers().get(layer)?.z;
        let obstacle = self.why_no_layer_events();
        let can = obstacle.is_none();
        let item = |action, icon, text: String, is_enabled| LayerItem { action, icon, text, is_enabled };
        let mut changes = vec![item(LayerAction::Pause, Icon::Pause, "Pause here".into(), can)];
        if can && !self.config().get_or_default(keys::GCODE_CUSTOM).trim().is_empty() {
            let text = "Insert the printer’s template".into();
            changes.push(item(LayerAction::Template, Icon::Code, text, true));
        }
        let here = self.event_at(z.into());
        let code = here.filter(|event| event.kind == CustomGcodeKind::Custom).map(|event| &event.extra);
        let text = if code.is_some() { "Edit G-code…" } else { "Insert G-code…" };
        let is_short = code.is_none_or(|code| code.len() <= LONGEST_TEXT);
        changes.push(item(LayerAction::EditCode, Icon::Code, text.into(), can && is_short));
        if let Some(here) = here {
            let text = format!("Remove “{}”", look(here.kind).1);
            changes.push(item(LayerAction::Remove, Icon::Trash2, text, true));
        }
        let views = vec![
            item(LayerAction::ShowOnly, Icon::Layers, "Show only this layer".into(), true),
            item(LayerAction::ShowAll, Icon::Layers2, "Show all layers".into(), true),
            item(LayerAction::GoTo, Icon::Search, "Go to layer…".into(), true),
        ];
        let has_filaments = can && self.document().filament_count() > 1;
        Some(LayerMenu {
            has_filaments,
            title: format!("Before layer {}, {z:.2} mm", layer + 1),
            obstacle,
            changes,
            views,
        })
    }

    fn event_at(&self, z: f64) -> Option<&CustomGcodeItem> {
        self.layer_events().iter().find(|event| (event.print_z - z).abs() < 1e-3)
    }

    pub fn do_at_layer(&mut self, layer: usize, action: LayerAction) {
        let Some(sliced) = self.follow_layers() else { return };
        let layers = sliced.toolpath.layers();
        let Some(z) = layers.get(layer).map(|layer| f64::from(layer.z)) else { return };
        let count = layers.len();
        let event = |kind, slot: usize| CustomGcodeItem {
            print_z: z,
            kind,
            extruder: slot as i32 + 1,
            ..CustomGcodeItem::default()
        };
        match action {
            LayerAction::Pause => self.add_layer_event(event(CustomGcodeKind::Pause, 0)),
            LayerAction::ChangeFilament(slot) => {
                self.add_layer_event(event(CustomGcodeKind::ToolChange, slot));
            }
            LayerAction::Template => self.add_layer_event(event(CustomGcodeKind::Template, 0)),
            LayerAction::EditCode => {
                let code = self.event_at(z).filter(|event| event.kind == CustomGcodeKind::Custom);
                let text = code.map(|event| event.extra.clone()).unwrap_or_default();
                self.layers.question = Some(LayerQuestion::Code { z, layer, text });
            }
            LayerAction::Remove => self.remove_layer_event(z),
            LayerAction::ShowOnly => self.show_layers([layer, layer]),
            LayerAction::ShowAll => self.show_layers([0, count - 1]),
            LayerAction::GoTo => {
                self.layers.question = Some(LayerQuestion::GoTo { layer: layer as f64 + 1.0, count });
            }
        }
    }

    pub fn layer_question(&self) -> Option<&LayerQuestion> {
        self.layers.question.as_ref()
    }

    /// For the fields of the dialog.
    pub fn layer_question_mut(&mut self) -> Option<&mut LayerQuestion> {
        self.layers.question.as_mut()
    }

    /// It is about a project that is gone.
    pub(super) fn drop_layer_question(&mut self) {
        self.layers.question = None;
    }

    pub fn answer_layer_question(&mut self, is_yes: bool) {
        match self.layers.question.take().filter(|question| is_yes && question.is_complete()) {
            Some(LayerQuestion::Code { z, text, .. }) => self.add_layer_event(CustomGcodeItem {
                print_z: z,
                kind: CustomGcodeKind::Custom,
                extruder: 1,
                color: String::new(),
                extra: text.trim_end().to_owned(),
            }),
            Some(LayerQuestion::GoTo { layer, count }) => {
                let layer = (layer as usize).clamp(1, count) - 1;
                self.show_layers([self.layers.range[0].min(layer), layer]);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::command::Command;
    use crate::state::workspace::tests::{settle, workspace};

    fn sliced() -> Workspace {
        let mut w = workspace();
        w.run(Command::AddCube);
        w.run(Command::Slice);
        settle(&mut w);
        w
    }

    #[test]
    fn layers_and_moves_are_stepped_through() {
        let mut w = sliced();
        let all = w.layers_on_show().unwrap();
        let last = all.tops.len() - 1;
        assert_eq!((all.range, all.at, all.nozzle), ([0, last], all.moves.len(), None));
        assert_eq!(all.title, format!("Layer {0} of {0}", last + 1));
        w.step_layers(5);
        assert_eq!(w.layer_range(), [0, last]);
        w.show_layers([3, 10]);
        w.step_layers(-20);
        assert_eq!(w.layer_range(), [3, 3], "not below where it begins");
        assert!(w.layers_on_show().unwrap().title.starts_with("Layer 4 of"));
        w.show_layers([3, 10]);
        assert!(w.layers_on_show().unwrap().title.starts_with("Layers 4–11 of"));
        w.step_moves(-2);
        let shown = w.layers_on_show().unwrap();
        assert_eq!(shown.at, shown.moves.len() - 2);
        assert!(shown.nozzle.is_some());
        w.step_moves(i32::MIN);
        assert_eq!(w.layers_on_show().unwrap().at, 1);

        // Slicing again keeps the place.
        w.set_setting(&crate::state::settings_list::Target::Print, "wall.loops", Some("4"), None);
        w.run(Command::Slice);
        settle(&mut w);
        let shown = w.layers_on_show().unwrap();
        assert_eq!((shown.range, shown.at), ([3, 10], shown.moves.len()));
    }

    #[test]
    fn a_layer_plays_to_its_end() {
        let mut w = sliced();
        w.show_layers([0, 5]);
        w.toggle_playing();
        assert_eq!(w.layers_on_show().unwrap().at, 0, "from the beginning");
        assert!(w.play(1.0));
        let shown = w.layers_on_show().unwrap();
        assert!(shown.at >= shown.moves.len() / 8 && shown.is_playing);
        assert!(!w.play(8.0) && !w.play(1.0));
        let shown = w.layers_on_show().unwrap();
        assert_eq!(shown.at, shown.moves.len());
        w.toggle_playing();
        w.show_moves(3);
        let shown = w.layers_on_show().unwrap();
        assert!(!shown.is_playing && shown.at == 3, "the hand of the user stops it");
    }

    #[test]
    fn faster_playing_takes_less_time() {
        let mut w = sliced();
        w.show_layers([0, 5]);
        w.play_at(4.0);
        w.toggle_playing();
        assert!(w.playing_speed() == 4.0 && w.play(1.0) && !w.play(1.5));
    }

    #[test]
    fn the_line_under_the_pointer_tells_about_itself() {
        let mut w = sliced();
        let shown = w.layers_on_show().unwrap();
        let path = shown.sliced.toolpath.clone();
        let ribbon = w.ribbon(ValueRange { min: 0.0, max: 0.0 });
        assert!(ribbon.len() > 10 && ribbon.iter().any(Option::is_some));
        // In the middle of a wall of the top layer.
        let (index, step) = shown
            .moves
            .clone()
            .filter_map(|index| Some((index, path.get(index)?.0)))
            .find(|(index, step)| {
                let before = path.position(index - 1).unwrap();
                step.kind == Kind::Extrude && before.distance(step.to) > 5.0
            })
            .unwrap();
        let at = (path.position(index - 1).unwrap() + step.to) / 2.0;
        let down = Ray { origin: at + Vec3::Z * 100.0, direction: Vec3::NEG_Z };
        let facts = w.line_under(&down).unwrap();
        assert!(!facts.title.is_empty() && facts.rows[4].1.starts_with(&format!("{} ·", shown.tops.len())));
        let beside = Ray { origin: Vec3::new(-50.0, -50.0, 100.0), ..down };
        assert_eq!(w.line_under(&beside), None);
    }

    #[test]
    fn something_happens_before_a_layer() {
        let mut w = sliced();
        let menu = w.layer_menu(9).unwrap();
        assert!(menu.obstacle.is_none() && menu.title.starts_with("Before layer 10"));
        assert!(!menu.changes.iter().any(|item| item.action == LayerAction::Remove));
        w.do_at_layer(9, LayerAction::Pause);
        let events = w.layers_on_show().unwrap().events;
        assert_eq!((events.len(), events[0].layer, events[0].name), (1, 9, "Pause"));
        w.do_at_layer(9, LayerAction::EditCode);
        assert!(w.is_asking() && !w.layer_question().unwrap().is_complete());
        w.answer_layer_question(true);
        assert_eq!(w.layers_on_show().unwrap().events[0].name, "Pause", "nothing is no G-code");
        w.do_at_layer(9, LayerAction::EditCode);
        if let Some(LayerQuestion::Code { text, .. }) = w.layer_question_mut() {
            *text = "M300\n".into();
        }
        w.answer_layer_question(true);
        assert_eq!(w.layers_on_show().unwrap().events[0].name, "Custom G-code", "in its place");
        let menu = w.layer_menu(9).unwrap();
        assert!(menu.changes.iter().any(|item| item.text == "Edit G-code…"));
        w.do_at_layer(9, LayerAction::Remove);
        assert!(w.layers_on_show().unwrap().events.is_empty());
        w.do_at_layer(4, LayerAction::GoTo);
        assert_eq!(w.layer_question().unwrap().title(), "Go to layer");
        w.answer_layer_question(true);
        assert_eq!(w.layer_range(), [0, 4]);
    }

    #[test]
    fn a_row_of_the_legend_hides_its_lines() {
        let mut w = workspace();
        let walls = Subject::Feature(Feature::ALL[0]);
        assert_eq!((w.is_visible(walls), w.is_visible(Subject::Waiting)), (Some(true), None));
        w.toggle_lines(walls, false);
        assert!(w.is_visible(walls) == Some(false) && !w.shows_usual_lines());
        w.toggle_lines(Subject::Feature(Feature::ALL[1]), true);
        assert_eq!(w.is_visible(Subject::Feature(Feature::ALL[2])), Some(false));
        w.show_usual_lines();
        assert_eq!(w.is_visible(walls), Some(true));
    }
}
