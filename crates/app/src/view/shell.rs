//! The frame of the window: the scene under everything, and the [`Layout`] that says where each region goes.

use egui::{Align2, Id, InnerResponse, Pos2, Rangef, Rect, Response, Sense, Ui, UiBuilder, Vec2, pos2, vec2};
use rslicer_ui::theme::{motion, size, space};
use rslicer_ui::{Backdrop, EdgeHandle, Surface};

use super::{Region, Shell};
use crate::state::stage::{Place, Side};

const GAP: f32 = space::GAP;
/// The Places capsule with the search field, at most and at least.
const ALL_PLACES: f32 = 492.0;
const SHORT_SEARCH: f32 = 460.0;
/// What the panels leave to the scene in any case.
const STAGE: f32 = 240.0;
/// Room for the dock or the scrubber, which is the same in Prepare and Preview so that the camera is.
const FOOT: f32 = size::DOCK_TOOL.y + 2.0 * space::XS;
/// The view controls: four buttons in a row, or on top of each other.
const CONTROLS: Vec2 = vec2(4.0 * size::PRIMARY + 2.0 * space::S, size::CAPSULE);
const NAVIGATOR: f32 = 28.0;
const LAYER_RULE: f32 = 64.0;
const SCRUBBER: Vec2 = vec2(560.0, 52.0);
const SHEET: Vec2 = vec2(880.0, 640.0);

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
    /// So are the printers.
    Views,
    /// Everything is.
    None,
    /// Not even undo and redo are there, which menus and keys have too.
    Least,
}

/// What the capsules of the top row need for what is in them now.
#[derive(Clone, Copy, Debug)]
pub(super) struct Needs {
    /// The project with next to nothing of its name, and with as much as one can expect.
    pub project: [f32; 2],
    /// What the project saves without undo and redo, and with a few letters of its name.
    pub saved: f32,
    /// The places from [`Words::Places`] on.
    pub places: [f32; 3],
    /// The primary button, which never gives way, with no more than the sign of the printer, with a part of its name, and
    /// with all of that.
    pub next: [f32; 3],
    /// The same with a few words on how the printer is doing.
    pub state: f32,
}

impl Needs {
    /// The width of the project and of what is next, and what is written out between them. What matters least gives way
    /// first. Both are as wide as the panel below them where there is room, or wider if they need it.
    fn share(&self, room: f32, left: f32, inspector: f32) -> (f32, f32, Words) {
        let ways = [
            (Words::Places, self.project[1], self.next[2]),
            (Words::Views, self.project[0], self.next[1]),
            (Words::None, self.project[0], self.next[0]),
            (Words::Least, self.project[0] - self.saved, self.next[0]),
        ];
        let spare = |(words, project, next): (Words, f32, f32)| room - project - next - self.of(words);
        let way = ways.into_iter().find(|way| spare(*way) >= 0.0).unwrap_or(ways[3]);
        let (words, mut project, mut next) = way;
        let mut spare = spare(way).max(0.0);
        let mut widen = |width: f32, wanted: f32| {
            let more = (wanted - width).clamp(0.0, spare);
            spare -= more;
            width + more
        };
        next = widen(next, self.next[2]);
        project = widen(project, self.project[1]);
        next = widen(next, inspector);
        project = widen(project, left);
        next = widen(next, self.state);
        let has_field = words == Words::Places && room - project - next >= SHORT_SEARCH;
        (project, next, if has_field { Words::All } else { words })
    }

    /// How wide the places are.
    fn of(&self, words: Words) -> f32 {
        match words {
            Words::All => SHORT_SEARCH,
            Words::Places => self.places[0],
            Words::Views => self.places[1],
            Words::None | Words::Least => self.places[2],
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
    pub needs: Needs,
    /// How wide the dock is with names, and with icons only.
    pub dock: [f32; 2],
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
    pub next: Rect,
    /// `None` while folded. While it moves, a part of it is outside of the window.
    pub left: Option<Rect>,
    pub inspector: Option<Rect>,
    /// What no panel covers once all of them have stopped moving: the camera keeps the plate in its middle.
    pub free: Rect,
    /// The scene between the panels as they are now. Whatever floats over it is placed in here.
    pub stage: Rect,
    /// Names give way to icons in the dock.
    pub is_dock_compact: bool,
    /// The view controls stand on top of each other.
    pub has_upright_controls: bool,
    pub layer_rule: Rect,
    pub scrubber: Rect,
    foot: Slot,
    lift: f32,
    /// Middle and width of what is directly above the dock.
    above: [f32; 2],
    /// What a wide strip can use beside the axes.
    beside_axes: Rangef,
}

/// A place for something that is as large as what is in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    /// The corner or side of it that stays where it is.
    pub pivot: Align2,
    pub at: Pos2,
    pub most: Vec2,
    pub backdrop: Option<Backdrop>,
}

impl Layout {
    pub fn new(parts: &Parts) -> Self {
        let &Parts { window, chrome, .. } = parts;
        let inner = window.shrink(GAP);
        let (left, inspector) = widths(parts, inner.width());

        let top = inner.with_max_y(inner.top() + size::CAPSULE);
        let (project, next, words) = parts.needs.share(top.width() - 2.0 * GAP, left, inspector);
        let between = top.with_min_x(top.left() + project + GAP).with_max_x(top.right() - next - GAP);
        let room = between.width().max(0.0);
        let width = room.min(match words {
            Words::All => ALL_PLACES,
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
        if chrome.is_open {
            free.max.y -= FOOT + GAP;
        }

        let beside = CONTROLS.x + GAP;
        let has_upright_controls = parts.dock[1] + beside > stage.width();
        let beside = if has_upright_controls { CONTROLS.y + GAP } else { beside };
        let is_dock_compact = parts.dock[0] + beside > stage.width();
        let rule = if parts.has_rule { LAYER_RULE + GAP } else { 0.0 };
        // In the middle, or further to the right if the view controls are in the way.
        let across = |width: f32, end: f32| {
            let (first, last) = (stage.left() + beside + width / 2.0, stage.right() - end - width / 2.0);
            stage.center().x.min(last).max(first)
        };
        let dock = parts.dock[usize::from(is_dock_compact)].min(stage.width() - beside);
        let scrubber = SCRUBBER.x.min(stage.width() - beside - rule).max(0.0);
        let lift = if is_dock_compact { size::CAPSULE } else { FOOT };
        let center = if parts.has_rule { across(scrubber, rule) } else { across(dock, 0.0) };
        let down = vec2(0.0, (1.0 - chrome.share) * (FOOT + 3.0 * GAP));
        let foot = Slot {
            pivot: Align2::CENTER_BOTTOM,
            at: pos2(center, stage.bottom()) + down,
            most: vec2(dock, FOOT),
            backdrop: None,
        };
        // As wide as fits on both sides of the middle, or beside the view controls.
        let above = if has_upright_controls {
            let (first, last) = (stage.left() + beside, stage.right() - rule);
            [(first + last) / 2.0, last - first]
        } else {
            [center, 2.0 * (center - stage.left()).min(stage.right() - rule - center)]
        };
        let from = if has_upright_controls { beside } else { 3.0 * NAVIGATOR + GAP };
        let beside_axes = Rangef::new(stage.left() + from, stage.right() - rule);
        let corner = pos2(center - scrubber / 2.0, stage.bottom() - SCRUBBER.y);
        Self {
            window,
            backdrop: None,
            project: top.with_max_x(top.left() + project).translate(up),
            places: places.translate(up),
            words,
            next: top.with_min_x(top.right() - next),
            left: (parts.left.share > 0.0).then_some(at_left),
            inspector: (parts.inspector.share > 0.0).then_some(at_right),
            free,
            stage,
            is_dock_compact,
            has_upright_controls,
            layer_rule: stage.with_min_x(stage.right() - LAYER_RULE),
            scrubber: Rect::from_min_size(corner, vec2(scrubber, SCRUBBER.y)).translate(down),
            foot,
            above,
            beside_axes,
            lift: if parts.has_rule { SCRUBBER.y } else { lift },
        }
    }

    fn slot(&self, pivot: Align2, at: Pos2, most: Vec2) -> Slot {
        Slot { pivot, at, most, backdrop: self.backdrop }
    }

    /// The tool dock.
    pub fn dock(&self) -> Slot {
        Slot { backdrop: self.backdrop, ..self.foot }
    }

    /// Directly above the dock or the scrubber: the options of the tool in use, and what else needs a hand on it for now.
    pub fn strip(&self) -> Slot {
        let [center, width] = self.above;
        let at = pos2(center, self.foot.at.y - self.lift - GAP);
        self.slot(Align2::CENTER_BOTTOM, at, vec2(width.max(0.0), self.stage.height() / 2.0))
    }

    /// The same for a strip that was `width` wide: it moves out of the middle rather than over the axes.
    pub fn tool_strip(&self, width: f32) -> Slot {
        let Rangef { min, max } = self.beside_axes;
        let slot = self.strip();
        let first = min + width / 2.0;
        let x = slot.at.x.min(max - width / 2.0).max(first);
        Slot { at: pos2(x, slot.at.y), most: vec2((max - min).max(0.0), slot.most.y), ..slot }
    }

    fn controls_height(&self) -> f32 {
        if self.has_upright_controls { CONTROLS.x } else { CONTROLS.y }
    }

    /// Buttons for looking at the plate.
    pub fn view_controls(&self) -> Slot {
        let at = pos2(self.stage.left(), self.foot.at.y);
        self.slot(Align2::LEFT_BOTTOM, at, vec2(CONTROLS.x, CONTROLS.x))
    }

    /// Center and radius of the axes, above the view controls. There are none in very low windows.
    pub fn navigator(&self) -> Option<(Pos2, f32)> {
        let half = 1.5 * NAVIGATOR;
        let at = vec2(half, -self.controls_height() - half);
        (self.stage.height() > 360.0).then(|| (pos2(self.stage.left(), self.foot.at.y) + at, NAVIGATOR))
    }

    /// Under the Places capsule: a job, or what is to be known about the plate as a whole.
    pub fn job(&self) -> Slot {
        let at = pos2(self.places.center().x, self.stage.top());
        self.slot(Align2::CENTER_TOP, at, vec2(self.stage.width(), size::CAPSULE))
    }

    /// The bottom center of the messages, above `strip` if that is in use.
    pub fn toasts(&self, strip: Option<Rect>) -> Slot {
        let slot = self.strip();
        Slot { at: strip.map_or(slot.at, |strip| pos2(slot.at.x, strip.top() - GAP)), ..slot }
    }

    /// In the middle of what is free, for an empty plate.
    pub fn center(&self, most: Vec2) -> Rect {
        Rect::from_center_size(self.free.center(), most.min(self.free.size() - vec2(GAP, GAP)))
    }

    /// A page that needs room: in the middle of the stage, but wholly in the window.
    pub fn sheet(&self, most: Vec2) -> Rect {
        let room = self.window.shrink(space::XXL);
        let size = most.min(SHEET).min(room.size());
        let center = self.stage.center().clamp(room.min + size / 2.0, room.max - size / 2.0);
        Rect::from_center_size(center, size)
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
        let rect = self.pivot.anchor_size(self.at, known.unwrap_or(self.most));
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
        Layout::new(&Parts {
            window,
            left,
            inspector: fold("inspector", Side::Inspector, has_inspector),
            chrome: Fold { width: 0.0, is_open: !is_focused, share: share("chrome", !is_focused) },
            has_rule: place == Place::Preview,
            needs: self.top_needs(ui),
            dock: [false, true].map(|is_compact| self.dock_width(ui, is_compact)),
        })
    }

    /// The panels at the sides, with the edges that make them wider.
    pub(super) fn panels(&mut self, ui: &mut Ui, layout: &Layout) {
        let surface = Surface::panel().backdrop(layout.backdrop);
        if let Some(rect) = layout.left {
            cover(ui, Id::unique("left"), rect);
            surface.show_in(ui, rect, |ui| self.left_panel(ui));
            self.edge(ui, Side::Left, rect);
        }
        if let Some(rect) = layout.inspector {
            cover(ui, Id::unique("inspector"), rect);
            surface.show_in(ui, rect, |ui| self.inspector(ui));
            self.edge(ui, Side::Inspector, rect);
        }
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
            needs: Needs {
                project: [190.0, 250.0],
                places: [330.0, 270.0, 180.0],
                next: [220.0, 270.0, 310.0],
                state: 330.0,
                saved: 50.0,
            },
            dock: [600.0, 470.0],
        }
    }

    fn folded(parts: Parts) -> Parts {
        Parts { left: Fold { is_open: false, share: 0.0, ..parts.left }, ..parts }
    }

    #[test]
    fn nothing_overlaps_however_small_the_window_is() {
        for (width, height) in
            [(1440.0, 900.0), (2560.0, 1440.0), (1180.0, 700.0), (900.0, 600.0), (680.0, 442.0)]
        {
            for has_rule in [false, true] {
                let mut parts = Parts { has_rule, ..parts(width, height) };
                if width < 1180.0 {
                    parts = folded(parts);
                }
                let layout = Layout::new(&parts);
                let foot = if has_rule { layout.scrubber } else { layout.dock().rect() };
                let mut all = vec![layout.project, layout.places, layout.next, foot];
                all.extend(layout.left.into_iter().chain(layout.inspector));
                all.extend(has_rule.then_some(layout.layer_rule));
                all.push(layout.view_controls().at_height(layout.controls_height()));
                for (i, one) in all.iter().enumerate() {
                    assert!(layout.window.contains_rect(*one), "{width} x {height}: {one:?} sticks out");
                    for other in &all[i + 1..] {
                        let common = one.intersect(*other);
                        assert!(
                            common.width() <= 0.1 || common.height() <= 0.1,
                            "{width} x {height}: {one:?} and {other:?}"
                        );
                    }
                }
                assert!(foot.width() > 180.0, "{width}: {foot:?}");
            }
        }
    }

    impl Slot {
        fn rect(&self) -> Rect {
            self.pivot.anchor_size(self.at, self.most)
        }

        fn at_height(&self, height: f32) -> Rect {
            let width = CONTROLS.x + CONTROLS.y - height;
            self.pivot.anchor_size(self.at, vec2(width, height))
        }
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
    fn prepare_and_preview_leave_the_same_room_for_the_plate() {
        let prepare = parts(1440.0, 900.0);
        let preview = Parts { has_rule: true, ..prepare };
        assert_eq!(Layout::new(&prepare).free, Layout::new(&preview).free);
    }

    #[test]
    fn the_places_are_in_the_middle_of_the_window_if_they_can_be() {
        let layout = Layout::new(&parts(1440.0, 900.0));
        assert_eq!((layout.places.center().x, layout.places.width()), (720.0, ALL_PLACES));
        assert_eq!((layout.project.width(), layout.next.width()), (250.0, 330.0), "words have their room");
        let narrow = Layout::new(&folded(parts(900.0, 600.0)));
        assert!(narrow.places.width() == 270.0 && narrow.next.width() == 330.0, "{narrow:?}");
    }

    #[test]
    fn what_matters_least_gives_way_first() {
        let needs = parts(0.0, 0.0).needs;
        let mut last = (0.0, 0.0, Words::None);
        let mut seen = Vec::new();
        for room in (540..1500).rev() {
            let room = room as f32;
            let now = needs.share(room, 248.0, 320.0);
            let (project, next, words) = now;
            assert!(project + next + needs.of(words) <= room, "{room}: {now:?}");
            let saved = if words == Words::Least { needs.saved } else { 0.0 };
            assert!(project >= needs.project[0] - saved && next >= needs.next[0], "{room}: {now:?}");
            if words != last.2 {
                seen.push((words, project, next));
            }
            last = now;
        }
        let expected = [
            (Words::All, 250.0, 330.0),
            (Words::Places, 250.0, 330.0),
            (Words::Views, 250.0, 330.0),
            (Words::None, 239.0, 310.0),
            (Words::Least, 140.0, 269.0),
        ];
        assert_eq!(seen, expected);
        assert_eq!((last.0, last.1), (140.0, 220.0), "nothing is left to give");
    }

    #[test]
    fn a_sheet_stays_in_the_window() {
        for (width, height) in [(1440.0, 900.0), (680.0, 442.0)] {
            let layout = Layout::new(&parts(width, height));
            let sheet = layout.sheet(SHEET);
            assert!(layout.window.contains_rect(sheet) && sheet.width() <= SHEET.x);
        }
    }
}
