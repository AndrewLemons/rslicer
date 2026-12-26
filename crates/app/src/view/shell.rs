//! The frame of the window: the scene under everything, and the [`Layout`] that says where each region goes.

use egui::{Align2, Id, InnerResponse, Pos2, Rangef, Rect, Response, Sense, Ui, UiBuilder, Vec2, pos2, vec2};
use rslicer_ui::theme::{motion, size, space};
use rslicer_ui::{Backdrop, EdgeHandle, Surface};

use super::{Region, Shell};
use crate::state::stage::{Place, Side};

const GAP: f32 = space::GAP;
/// The search field in the Places capsule, at most and at least.
const SEARCH: [f32; 2] = [220.0, 180.0];
/// What the panels leave to the scene in any case.
const STAGE: f32 = 240.0;
/// Room for the dock or the scrubber.
const FOOT: f32 = size::CAPSULE;
/// The view controls on top of each other: how wide and how high.
const CONTROLS: Vec2 = vec2(size::CAPSULE, 3.0 * size::PRIMARY + size::CAPSULE);
/// The axes, and half of the disc they are on.
const NAVIGATOR: f32 = 28.0;
const DISC: f32 = 41.0;
/// Around the axes and what is below them, as wide as the disc.
const CLUSTER: f32 = 2.0 * DISC + GAP;
/// What the G-code leaves for the scene beside it.
const BESIDE_CODE: f32 = 300.0;
/// With less room than this, the view controls stand above the scrubber or the dock and not beside them.
const FOOT_NARROW: f32 = 240.0;
const LAYER_RULE: f32 = 64.0;
/// The scrubber where there is room, and what it needs for all that is in it.
const SCRUBBER: [f32; 2] = [760.0, 560.0];
/// The curve of layer heights beside the plate.
const CURVE: f32 = 140.0;
/// Something small that floats under the top row.
const PILL: f32 = size::PRIMARY + space::XS;
/// How wide the column with G-code can be.
pub(super) const CODE: std::ops::RangeInclusive<f32> = 300.0..=560.0;
const SHEET: Vec2 = vec2(880.0, 640.0);
/// In narrower windows a page over everything goes to the middle of the window, not to that of the stage.
const WIDE: f32 = 1180.0;

/// A panel at the side.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fold {
    pub width: f32,
    pub is_open: bool,
    /// How much of the way out it has come: from 0 when folded to 1.
    pub share: f32,
}

/// How much of the Places capsule is written out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Words {
    /// With a field for the search.
    All,
    /// The search is an icon.
    Places,
    /// Everything is.
    None,
}

/// What the capsules of the top row need for what is in them now.
#[derive(Clone, Copy, Debug)]
pub(super) struct Needs {
    /// The project without undo and redo, with ever more of its name.
    pub project: [f32; 3],
    /// One of these two, and how many of them there are.
    pub step: f32,
    pub steps: usize,
    /// The places from [`Words::Places`] on.
    pub places: [f32; 2],
    /// The primary button without padding, with a few letters of the name of the printer, with all of it, and with a word on
    /// how that is doing.
    pub next: [f32; 3],
    /// The last of it with padding, and with more words.
    pub state: f32,
    pub whole: f32,
    /// A printer stands beside the primary button.
    pub has_printer: bool,
}

/// How the width of the top row is shared.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shares {
    project: f32,
    next: f32,
    words: Words,
    /// How many of undo and redo are there. Menus and keys have them too.
    steps: usize,
}

impl Needs {
    /// What matters least gives way first: empty room, the word on the printer, then the names of the places. The project and
    /// what is next end where the panel below them does, and are wider only if a name and the button do not fit in there.
    /// `None` is for a panel that is not there.
    fn share(&self, room: f32, left: Option<f32>, inspector: Option<f32>) -> Shares {
        let all = self.steps;
        let one = all.min(1);
        let ways = [
            (Words::Places, 1, all, 1),
            (Words::None, 1, all, 1),
            (Words::None, 1, one, 1),
            (Words::None, 1, 0, 1),
            (Words::None, 1, 0, 0),
            (Words::None, 0, 0, 0),
        ];
        let of_steps = |steps: usize| steps as f32 * self.step;
        let ways = ways.map(|(words, name, steps, next)| Shares {
            project: self.project[name] + of_steps(steps),
            next: self.next[next],
            words,
            steps,
        });
        let spare = |way: &Shares| room - way.project - way.next - self.of(way.words);
        let mut way = ways.into_iter().find(|way| spare(way) >= 0.0).unwrap_or(ways[5]);
        let mut spare = spare(&way);
        if spare < 0.0 {
            // Only on the smallest of screens. The name of the printer can be cut further, its mark says the rest.
            way.next += std::mem::take(&mut spare);
        }
        let mut widen = |width: &mut f32, wanted: f32| {
            let more = (wanted - *width).clamp(0.0, spare);
            spare -= more;
            *width += more;
        };
        let has_names = way.words != Words::None;
        match inspector.filter(|_| self.has_printer) {
            Some(edge) => widen(&mut way.next, edge),
            None if has_names => widen(&mut way.next, self.next[2]),
            None => {}
        }
        widen(&mut way.project, left.unwrap_or(self.project[2] + of_steps(way.steps)));
        if inspector.is_none() && has_names {
            widen(&mut way.next, self.state);
            widen(&mut way.next, self.whole);
        }
        if way.words == Words::Places && room - way.project - way.next >= self.of(Words::All) {
            way.words = Words::All;
        }
        way
    }

    /// How wide the places are, at least.
    fn of(&self, words: Words) -> f32 {
        match words {
            Words::All => self.places[0] + SEARCH[1],
            Words::Places => self.places[0],
            Words::None => self.places[1],
        }
    }
}

/// What the layout depends on.
#[derive(Clone, Copy, Debug)]
pub(super) struct Parts {
    pub window: Rect,
    pub left: Fold,
    pub inspector: Fold,
    /// The same for what the focus mode hides at the top and the bottom.
    pub chrome: Fold,
    /// The layer rule stands at the right edge.
    pub has_rule: bool,
    /// How wide the column with G-code beside it is, if it is there.
    pub code: Option<f32>,
    /// Tools are used here: there is a dock, and a strip above it whenever one is in use.
    pub has_tools: bool,
    /// The curve of layer heights stands at the right edge.
    pub has_curve: bool,
    /// How many pills stay under the top row for as long as something is on.
    pub pills: usize,
    pub needs: Needs,
    /// How wide the dock is with names, and with icons only.
    pub dock: [f32; 2],
    /// How wide the view controls are in a row, all of them and only the ones with names.
    pub controls: [f32; 2],
}

/// How the view controls stand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Controls {
    /// All of them side by side.
    Row,
    /// The two with names. The others are in the menu of the second.
    Named,
    /// On top of each other, by their icons only.
    Upright,
}

/// Where everything is in this frame. Regions ask it, and never decide it for themselves.
#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub window: Rect,
    /// The scene behind the panels, for their [`Surface`]s.
    pub backdrop: Option<Backdrop>,
    pub project: Rect,
    pub places: Rect,
    pub words: Words,
    /// How many of undo and redo are there.
    pub steps: usize,
    pub next: Rect,
    /// `None` while folded. While it moves, a part of it is outside of the window.
    pub left: Option<Rect>,
    pub inspector: Option<Rect>,
    /// The one place that says where the scene is free, once all panels have stopped moving: nothing is ever in it but the
    /// `cluster` and what stands at the objects. What tools and jobs bring along has its room kept, so that nothing moves when
    /// they come. The camera frames things in here.
    pub free: Rect,
    /// The axes and the view controls, at the lower left end of the scene.
    pub cluster: Option<Rect>,
    /// The scene between the panels as they are now.
    pub stage: Rect,
    /// Names give way to icons in the dock.
    pub is_dock_compact: bool,
    pub controls: Controls,
    pub layer_rule: Rect,
    /// The curve of layer heights.
    pub curve: Option<Rect>,
    /// The commands of a layer, beside the rule.
    pub code: Option<Rect>,
    pub scrubber: Rect,
    foot: Slot,
    /// From where to where there can be something directly above the dock.
    above: Rangef,
    /// Where the view controls are.
    controls_place: Rect,
    /// The pills that stay.
    pills: usize,
}

/// A place for something that is as large as what is in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    /// The corner or side of it that stays where it is.
    pub pivot: Align2,
    pub at: Pos2,
    pub most: Vec2,
    /// It moves aside from `at` as far as needed to stay in here.
    pub within: Rangef,
    pub backdrop: Option<Backdrop>,
}

impl Layout {
    pub fn new(parts: &Parts) -> Self {
        let &Parts { window, chrome, .. } = parts;
        let inner = window.shrink(GAP);
        let (left, inspector) = widths(parts, inner.width());

        let top = inner.with_max_y(inner.top() + size::CAPSULE);
        let edge = |fold: Fold, width: f32| fold.is_open.then_some(width);
        let (edges, room) =
            ([edge(parts.left, left), edge(parts.inspector, inspector)], top.width() - 2.0 * GAP);
        let shares = parts.needs.share(room, edges[0], edges[1]);
        let Shares { project, next, words, steps } = shares;
        let between = top.with_min_x(top.left() + project + GAP).with_max_x(top.right() - next - GAP);
        let room = between.width().max(0.0);
        let width = room.min(match words {
            Words::All => parts.needs.places[0] + SEARCH[0],
            _ => parts.needs.of(words),
        });
        let center = window.center().x.clamp(
            (between.left() + width / 2.0).min(between.center().x),
            (between.right() - width / 2.0).max(between.center().x),
        );
        let places = Rect::from_center_size(pos2(center, top.center().y), vec2(width, top.height()));
        let up = vec2(0.0, -(1.0 - chrome.share) * (size::CAPSULE + 3.0 * GAP));

        let body = inner.with_min_y(top.bottom() + GAP);
        let aside = |fold: Fold, width: f32| (1.0 - fold.share) * (width + 2.0 * GAP);
        let at_left = body.with_max_x(body.left() + left).translate(vec2(-aside(parts.left, left), 0.0));
        let at_right =
            body.with_min_x(body.right() - inspector).translate(vec2(aside(parts.inspector, inspector), 0.0));
        let stage = body
            .with_min_x((at_left.right() + GAP).max(body.left()))
            .with_max_x((at_right.left() - GAP).min(body.right()));
        let taken = |fold: Fold, width: f32| if fold.is_open { width + GAP } else { 0.0 };
        let mut free = body
            .with_min_x(body.left() + taken(parts.left, left))
            .with_max_x(body.right() - taken(parts.inspector, inspector));
        let settled = free;

        // At the right edge, from there on.
        let rule = if parts.has_rule { LAYER_RULE + GAP } else { 0.0 };
        // The G-code is as high as the stage, or ends above the bottom row where that needs the width.
        let beside_rule = stage.with_max_x(stage.right() - rule);
        let has_column = parts.code.is_some_and(|width| beside_rule.width() - width - GAP >= BESIDE_CODE);
        let column = parts.code.filter(|_| has_column).map_or(0.0, |width| width + GAP);
        let code = parts.code.map(|width| {
            let most = beside_rule.width() - if has_column { 0.0 } else { CLUSTER };
            let foot = if has_column { 0.0 } else { 2.0 * (FOOT + GAP) };
            beside_rule
                .with_min_x(beside_rule.right() - width.min(most))
                .with_max_y(beside_rule.bottom() - foot)
        });
        let covered = code.map_or(0.0, |code| code.width() + GAP);
        free.max.x -= rule + covered + if parts.has_curve { CURVE + GAP } else { 0.0 };

        // The bottom row: the view controls at its left end, and the dock or the scrubber in the middle of what is free, or as
        // close to that as the controls let it.
        let row = beside_rule.with_max_x(beside_rule.right() - column);
        let foot = if parts.has_tools { parts.dock } else { SCRUBBER };
        let wanted = if parts.has_tools { parts.dock[0] } else { SCRUBBER[1] };
        let [all, named] = parts.controls;
        let controls = if wanted + 2.0 * (all + GAP) <= row.width() {
            Controls::Row
        } else if wanted + named + GAP <= row.width() {
            Controls::Named
        } else {
            Controls::Upright
        };
        let beside = match controls {
            Controls::Row => all + GAP,
            Controls::Named => named + GAP,
            Controls::Upright => CLUSTER,
        };
        let has_low_controls = row.width() - beside >= FOOT_NARROW;
        let lane = if has_low_controls { row.with_min_x(row.left() + beside) } else { row };
        let most = lane.width().max(0.0);
        let is_dock_compact = parts.dock[0] > most;
        let width = if parts.has_tools { foot[usize::from(is_dock_compact)] } else { foot[0] }.min(most);
        let center = (row.center().x).clamp(lane.left() + width / 2.0, lane.right() - width / 2.0);
        let down = vec2(0.0, (1.0 - chrome.share) * (FOOT + 3.0 * GAP));
        let foot = Slot {
            pivot: Align2::CENTER_BOTTOM,
            at: pos2(center, stage.bottom()) + down,
            most: vec2(width, FOOT),
            within: lane.x_range(),
            backdrop: None,
        };
        let above = Rangef::new((row.left() + CLUSTER).min(row.right()), row.right());

        let controls_foot = foot.at.y - if has_low_controls { 0.0 } else { FOOT + GAP };
        let controls_size = match controls {
            Controls::Row => vec2(all, FOOT),
            Controls::Named => vec2(named, FOOT),
            Controls::Upright => CONTROLS,
        };
        let controls_left =
            stage.left() + if controls == Controls::Upright { DISC - CONTROLS.x / 2.0 } else { 0.0 };
        let controls_place =
            Rect::from_min_size(pos2(controls_left, controls_foot - controls_size.y), controls_size);

        if chrome.is_open {
            let strip = if parts.has_tools { FOOT + GAP } else { 0.0 };
            free.max.y -= FOOT + GAP + strip;
            free.min.y += parts.pills.max(1) as f32 * (PILL + GAP);
        }
        let mut layout = Self {
            window,
            backdrop: None,
            project: top.with_max_x(top.left() + project).translate(up),
            places: places.translate(up),
            words,
            steps,
            next: top.with_min_x(top.right() - next),
            left: (parts.left.share > 0.0).then_some(at_left),
            inspector: (parts.inspector.share > 0.0).then_some(at_right),
            free,
            cluster: None,
            stage,
            is_dock_compact,
            controls,
            layer_rule: stage.with_min_x(stage.right() - LAYER_RULE),
            curve: None,
            code,
            scrubber: foot.rect(),
            foot,
            above,
            controls_place,
            pills: parts.pills,
        };
        if chrome.is_open {
            // Panels on their way take it along.
            let ahead = vec2(settled.left() - stage.left(), 0.0);
            let axes = layout.navigator().map(|(at, _)| Rect::from_center_size(at, Vec2::splat(2.0 * DISC)));
            let cluster = axes.map_or(controls_place, |axes| axes.union(controls_place)).expand(GAP);
            layout.cluster = Some(cluster.translate(ahead));
            let from = free.right() + GAP + stage.right() - settled.right();
            let curve = Rect::from_x_y_ranges(from..=from + CURVE, stage.top()..=free.bottom());
            layout.curve = parts.has_curve.then_some(curve);
        }
        layout
    }

    fn slot(&self, pivot: Align2, at: Pos2, most: Vec2) -> Slot {
        Slot { pivot, at, most, within: self.window.x_range(), backdrop: self.backdrop }
    }

    /// The tool dock.
    pub fn dock(&self) -> Slot {
        Slot { backdrop: self.backdrop, ..self.foot }
    }

    /// Directly above the dock or the scrubber: the options of the tool in use, and what else needs a hand on it for now.
    pub fn strip(&self) -> Slot {
        let at = pos2(self.foot.at.x, self.foot.at.y - FOOT - GAP);
        let most = vec2(self.above.span(), self.stage.height() / 2.0);
        Slot { within: self.above, ..self.slot(Align2::CENTER_BOTTOM, at, most) }
    }

    /// Buttons for looking at the plate, below the navigator.
    pub fn view_controls(&self) -> Slot {
        let place = self.controls_place;
        self.slot(Align2::CENTER_BOTTOM, place.center_bottom(), place.size())
    }

    /// Center and radius of the axes, above the view controls. There are none in very low windows.
    pub fn navigator(&self) -> Option<(Pos2, f32)> {
        let at = pos2(self.stage.left() + DISC, self.controls_place.top() - GAP - DISC);
        (self.stage.height() > 360.0).then_some((at, NAVIGATOR))
    }

    /// Under the Places capsule: a job, or what is to be known about the plate as a whole. Below the pills that stay.
    pub fn job(&self) -> Slot {
        self.pill(self.pills)
    }

    /// One of the places under the Places capsule, from the top.
    pub fn pill(&self, index: usize) -> Slot {
        let at = pos2(self.places.center().x, self.stage.top() + index as f32 * (PILL + GAP));
        let within = self.free.x_range();
        Slot { within, ..self.slot(Align2::CENTER_TOP, at, vec2(within.span().max(0.0), PILL)) }
    }

    /// The bottom center of the messages, above `strip` if that is in use.
    pub fn toasts(&self, strip: Option<Rect>) -> Slot {
        let slot = self.strip();
        Slot { at: strip.map_or(slot.at, |strip| pos2(slot.at.x, strip.top() - GAP)), ..slot }
    }

    /// The middle of what goes over everything: of the stage if it fits in there, or else of the window. Half of a panel is
    /// never covered at one side only.
    pub fn middle(&self, width: f32) -> f32 {
        let is_beside = self.window.width() >= WIDE && width <= self.stage.width();
        if is_beside { self.stage.center().x } else { self.window.center().x }
    }

    /// A page that needs room.
    pub fn sheet(&self, most: Vec2) -> Rect {
        let room = self.window.shrink(space::XXL);
        let size = most.min(SHEET).min(room.size());
        let center = pos2(self.middle(size.x), self.stage.center().y);
        Rect::from_center_size(center.clamp(room.min + size / 2.0, room.max - size / 2.0), size)
    }
}

/// How wide the panels are. They give way before the scene is gone.
fn widths(parts: &Parts, room: f32) -> (f32, f32) {
    let (mut left, mut inspector) = (parts.left.width, parts.inspector.width);
    if parts.left.is_open && parts.inspector.is_open {
        let lacking = (left + inspector + STAGE + 2.0 * GAP - room).max(0.0);
        inspector -= lacking.min(inspector - Side::Inspector.widths().start());
        left -= (left + inspector + STAGE + 2.0 * GAP - room)
            .clamp(0.0, (left - Side::Left.widths().start()).max(0.0));
    }
    (left, inspector)
}

impl Slot {
    /// Where it is when it takes all of its room.
    pub fn rect(&self) -> Rect {
        self.place(self.most)
    }

    fn place(&self, size: Vec2) -> Rect {
        let rect = self.pivot.anchor_size(self.at, size);
        if rect.width() > self.within.span() + 0.5 {
            return rect;
        }
        let aside = (self.within.min - rect.left()).max(0.0) - (rect.right() - self.within.max).max(0.0);
        rect.translate(vec2(aside, 0.0))
    }

    /// Draws `surface` with `add` in it.
    pub fn show<R>(
        self,
        ui: &mut Ui,
        id: Id,
        surface: Surface,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        self.float(ui, id, |ui| surface.backdrop(self.backdrop).show(ui, add).inner)
    }

    /// Draws what brings its own surface. It is placed by the size that it had in the frame before.
    pub fn float<R>(self, ui: &mut Ui, id: Id, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let known: Option<Vec2> = ui.data(|d| d.get_temp(id));
        let rect = self.place(known.unwrap_or(self.most));
        let cover = cover(ui, id, rect);
        let place = Rect::from_min_size(rect.min, self.most);
        let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(place));
        let inner = add(&mut child);
        let size = child.min_rect().size();
        if known.is_none_or(|known| (known - size).abs().max_elem() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, size));
            match known {
                // Nobody has to see it in the wrong place.
                None => ui.ctx().request_discard("measuring something that floats"),
                Some(_) => ui.ctx().request_repaint(),
            }
        }
        InnerResponse::new(inner, cover)
    }
}

/// Keeps the pointer from what is behind `rect`.
pub(super) fn cover(ui: &Ui, id: Id, rect: Rect) -> Response {
    ui.interact(rect, id.with("cover"), Sense::click_and_drag() - Sense::FOCUSABLE)
}

impl Shell {
    /// Where everything is now. Panels that fold are still on their way in it.
    pub(super) fn lay_out(&mut self, ui: &Ui) -> Layout {
        let window = ui.ctx().content_rect();
        self.workspace.fit_window(window.width());
        let w = &self.workspace;
        let (place, is_focused) = (w.stage().place(), w.stage().is_focused());
        let share = |name: &str, is_open| motion::toggled(ui.ctx(), Id::unique(name), is_open, motion::PANEL);
        let fold = |name: &str, side: Side, is_open: bool| Fold {
            width: w.prefs.layout.of(place).side(side).width,
            is_open,
            share: share(name, is_open),
        };
        let left = fold("left panel", Side::Left, w.panel(Side::Left).is_some());
        let has_inspector = w.panel(Side::Inspector).is_some() && w.has_inspector();
        let mut layout = Layout::new(&Parts {
            window,
            left,
            inspector: fold("inspector", Side::Inspector, has_inspector),
            chrome: Fold { width: 0.0, is_open: !is_focused, share: share("chrome", !is_focused) },
            has_rule: place == Place::Preview || self.shows_print(),
            code: w.shows_code().then_some(self.viewport.code_width()),
            has_tools: place == Place::Prepare && !w.is_viewing(),
            has_curve: place == Place::Prepare && w.shows_curve(),
            pills: w.lasting().len(),
            needs: self.top_needs(ui),
            dock: [false, true].map(|is_compact| self.dock_width(ui, is_compact)),
            controls: Self::controls_width(ui),
        });
        if place == Place::Printers {
            // The card about the print stands at the bottom, and nothing else.
            layout.free.min.y = layout.stage.top();
            layout.free.max.y = layout.stage.bottom() - self.watched_foot() - GAP;
            layout.cluster = None;
        }
        layout
    }

    /// A panel at the side, with the edge that makes it wider.
    pub(super) fn panel(&mut self, ui: &mut Ui, layout: &Layout, side: Side) {
        let is_left = side == Side::Left;
        let Some(rect) = (if is_left { layout.left } else { layout.inspector }) else { return };
        cover(ui, Id::unique(("panel", is_left)), rect);
        let name = if is_left { "Plates and objects" } else { "Inspector" };
        Surface::panel()
            .named(name)
            .backdrop(layout.backdrop)
            .show_in(ui, rect, |ui| if is_left { self.left_panel(ui) } else { self.inspector(ui) });
        self.edge(ui, side, rect);
    }

    fn edge(&mut self, ui: &mut Ui, side: Side, panel: Rect) {
        // A panel on its way out has no width to choose.
        let Some(mut width) = self.workspace.panel(side) else { return };
        let is_left = side == Side::Left;
        let at =
            if is_left { panel.right()..=panel.right() + GAP } else { panel.left() - GAP..=panel.left() };
        let handle = EdgeHandle {
            id: Id::unique(("edge", is_left)),
            name: if is_left { "Width of the left panel" } else { "Width of the inspector" },
            is_right_edge: is_left,
            usual: side.usual_width(),
            range: side.widths(),
        };
        if handle.show(ui, Rect::from_x_y_ranges(at, panel.y_range()), &mut width).changed() {
            self.workspace.resize_panel(side, width);
        }
    }

    /// Says how to get out of the focus mode, as long as that is new.
    pub(super) fn focus_hint(&mut self, ui: &mut Ui, layout: &Layout) {
        if !self.workspace.has_focus_hint() {
            return;
        }
        let at = layout.stage.center_bottom() - vec2(0.0, GAP);
        let slot = Slot {
            pivot: Align2::CENTER_BOTTOM,
            at,
            most: vec2(layout.stage.width(), size::CAPSULE),
            within: layout.stage.x_range(),
            backdrop: layout.backdrop,
        };
        let margin = egui::Margin::symmetric(12, 4);
        slot.show(ui, Id::unique("focus hint"), Surface::bar().margin(margin), |ui| {
            rslicer_ui::key_hint(ui, "Esc", "Show the panels again");
        });
    }

    /// Notes which control F6 goes to in a region.
    pub(super) fn begins(&mut self, region: Region, first: Id) {
        self.regions[region as usize] = Some(first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(width: f32, height: f32) -> Parts {
        let fold = |width| Fold { width, is_open: true, share: 1.0 };
        Parts {
            window: Rect::from_min_size(Pos2::ZERO, vec2(width, height)),
            left: fold(248.0),
            inspector: fold(320.0),
            chrome: fold(0.0),
            has_rule: false,
            code: None,
            has_tools: true,
            has_curve: false,
            pills: 0,
            needs: Needs {
                project: [130.0, 160.0, 200.0],
                step: 25.0,
                steps: 2,
                places: [310.0, 160.0],
                next: [220.0, 270.0, 310.0],
                state: 330.0,
                whole: 390.0,
                has_printer: true,
            },
            dock: [600.0, 360.0],
            controls: [260.0, 150.0],
        }
    }

    fn folded(parts: Parts) -> Parts {
        Parts { left: Fold { is_open: false, share: 0.0, ..parts.left }, ..parts }
    }

    #[test]
    fn nothing_overlaps_however_small_the_window_is() {
        let sizes = [
            (1440.0, 900.0),
            (2560.0, 1440.0),
            (1180.0, 700.0),
            (960.0, 600.0),
            (900.0, 600.0),
            (680.0, 442.0),
        ];
        for (width, height) in sizes {
            for (has_rule, code, has_curve) in
                [(false, None, false), (false, None, true), (true, None, false), (true, Some(300.0), false)]
            {
                let pills = usize::from(has_curve);
                let has_tools = !has_rule;
                let mut parts = Parts { has_rule, code, has_curve, has_tools, pills, ..parts(width, height) };
                if width < 1180.0 {
                    parts = folded(parts);
                }
                if (code.is_some() && width < 1300.0) || (has_curve && width < 780.0) {
                    parts.inspector = Fold { is_open: false, share: 0.0, ..parts.inspector };
                }
                let layout = Layout::new(&parts);
                let foot = if has_rule { layout.scrubber } else { layout.dock().rect() };
                let mut all = vec![layout.project, layout.places, layout.next, foot];
                all.extend(layout.left.into_iter().chain(layout.inspector).chain(layout.curve));
                all.extend(has_rule.then_some(layout.layer_rule));
                all.extend(layout.code);
                all.push(layout.view_controls().rect());
                all.push(layout.job().rect());
                let strip = layout.strip();
                let across = strip.within;
                all.extend(has_tools.then(|| Rect::from_x_y_ranges(across, strip.at.y - FOOT..=strip.at.y)));
                all.extend(
                    layout.navigator().map(|(at, _)| Rect::from_center_size(at, Vec2::splat(2.0 * DISC))),
                );
                for (i, one) in all.iter().enumerate() {
                    assert!(layout.window.contains_rect(*one), "{width} x {height}: {one:?} sticks out");
                    for other in &all[i + 1..] {
                        assert!(is_apart(*one, *other), "{width} x {height}: {one:?} and {other:?}");
                    }
                    let is_cluster = layout.cluster.is_some_and(|cluster| cluster.contains_rect(*one));
                    // A job comes and goes, and must not move the plate.
                    let is_job = pills > 0 && *one == layout.job().rect();
                    let is_free = is_job || is_apart(*one, layout.free);
                    assert!(is_free || is_cluster, "{width} x {height}: {one:?} in {}", layout.free);
                }
                assert!(foot.width() > 180.0, "{width}: {foot:?}");
                let beside = layout.free.right() - layout.cluster.unwrap().right();
                assert!(
                    beside > 130.0 && layout.free.height() > 150.0,
                    "{width}: {beside} in {}",
                    layout.free
                );
            }
        }
    }

    fn is_apart(one: Rect, other: Rect) -> bool {
        let common = one.intersect(other);
        common.width() <= 0.1 || common.height() <= 0.1
    }

    #[test]
    fn choosing_a_tool_moves_nothing() {
        let without = Layout::new(&parts(1440.0, 900.0));
        assert!(without.free.bottom() <= without.strip().at.y - FOOT, "the strip has its place already");
        let one = Layout::new(&Parts { pills: 1, ..parts(1440.0, 900.0) });
        assert_eq!(without.free, one.free, "and so has the first pill");
        let two = Layout::new(&Parts { pills: 2, ..parts(1440.0, 900.0) });
        assert!(two.free.top() > one.free.top());
    }

    #[test]
    fn a_folding_panel_gives_its_room_away_at_once() {
        let open = parts(1440.0, 900.0);
        let folding = Parts { left: Fold { is_open: false, share: 0.5, ..open.left }, ..open };
        let (before, now) = (Layout::new(&open), Layout::new(&folding));
        let after = Layout::new(&folded(open));
        assert_eq!(now.free, after.free);
        assert!(before.stage.left() > now.stage.left() && now.stage.left() > after.stage.left());
        assert_eq!((after.left, after.stage.left()), (None, GAP));
    }

    #[test]
    fn the_plate_and_what_is_below_it_share_one_axis_where_there_is_room() {
        for (width, has_rule, controls) in [
            (2560.0, false, Controls::Row),
            (2560.0, true, Controls::Row),
            (1440.0, false, Controls::Named),
            (900.0, true, Controls::Upright),
        ] {
            let parts = Parts { has_rule, has_tools: !has_rule, ..parts(width, 900.0) };
            let layout = Layout::new(&if width < 1180.0 { folded(parts) } else { parts });
            let foot = if has_rule { layout.scrubber } else { layout.dock().rect() };
            let aside = foot.center().x - layout.free.center().x;
            assert_eq!(layout.controls, controls, "{width}");
            assert!(if width > 2000.0 { aside.abs() < 0.1 } else { (0.0..60.0).contains(&aside) }, "{aside}");
            assert_eq!(layout.strip().at.x, foot.center().x);
            assert!(
                !has_rule || layout.free.right() <= layout.layer_rule.left(),
                "the plate is beside the rule"
            );
        }
    }

    #[test]
    fn the_places_are_in_the_middle_of_the_window_if_they_can_be() {
        let layout = Layout::new(&parts(1440.0, 900.0));
        assert_eq!((layout.places.center().x, layout.places.width()), (720.0, 530.0));
        assert_eq!((layout.project.width(), layout.next.width()), (248.0, 320.0), "as the panels");
        assert_eq!(layout.project.right(), layout.left.expect("open").right());
        assert_eq!(layout.next.left(), layout.inspector.expect("open").left());
        let narrow = Layout::new(&folded(parts(900.0, 600.0)));
        assert!(narrow.places.width() == 310.0 && narrow.next.width() == 320.0, "{narrow:?}");
        let mut alone = folded(parts(1440.0, 900.0));
        alone.inspector.is_open = false;
        assert_eq!(Layout::new(&alone).next.width(), 390.0, "without a panel, words have their room");
    }

    #[test]
    fn what_matters_least_gives_way_first() {
        let needs = parts(0.0, 0.0).needs;
        let mut last: Option<Shares> = None;
        let mut seen = Vec::new();
        for room in (510..1500).rev() {
            let room = room as f32;
            let now = needs.share(room, None, None);
            assert!(now.project + now.next + needs.of(now.words) <= room, "{room}: {now:?}");
            assert!(now.project - now.steps as f32 * needs.step >= needs.project[0], "{room}: {now:?}");
            assert!(now.next >= needs.next[0], "{room}: {now:?}");
            if last.is_none_or(|last| (last.words, last.steps) != (now.words, now.steps)) {
                seen.push((now.words, now.steps));
            }
            last = Some(now);
        }
        let expected =
            [(Words::All, 2), (Words::Places, 2), (Words::None, 2), (Words::None, 1), (Words::None, 0)];
        assert_eq!(seen, expected);
        let last = last.expect("many");
        assert_eq!((last.project, last.next), (130.0, 220.0), "nothing is left to give");
        // The word on the printer goes before the names of the places, and does not come back in their room.
        let small = needs.share(800.0, None, None);
        assert_eq!((small.words, small.next), (Words::Places, 280.0));
        let smaller = needs.share(780.0, None, None);
        assert_eq!((smaller.words, smaller.next), (Words::None, 270.0));
    }

    #[test]
    fn a_sheet_stays_in_the_window() {
        for (width, height) in [(1440.0, 900.0), (680.0, 442.0)] {
            let layout = Layout::new(&parts(width, height));
            let sheet = layout.sheet(SHEET);
            assert!(layout.window.contains_rect(sheet) && sheet.width() <= SHEET.x);
            assert_eq!(sheet.center().x, width / 2.0, "it covers both panels or none");
        }
    }
}
