//! What people make their own: colors, density, the tools at hand, and the settings that they keep in view.

use rslicer_ui::Icon;
use serde::{Deserialize, Serialize};

use super::catalogue::{Scope, Setting, catalogue};
use super::command::Command;
use super::units::Clock;
use super::workspace::{Tool, Workspace};

/// The one color of the interface that means "this one".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Accent {
    #[default]
    Cobalt,
    Teal,
    Violet,
    Magenta,
    Orange,
    Green,
    Graphite,
    /// Whatever the operating system uses, or cobalt where it does not say.
    System,
}

impl Accent {
    pub const ALL: [Self; 8] = [
        Self::Cobalt,
        Self::Teal,
        Self::Violet,
        Self::Magenta,
        Self::Orange,
        Self::Green,
        Self::Graphite,
        Self::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cobalt => "Cobalt",
            Self::Teal => "Teal",
            Self::Violet => "Violet",
            Self::Magenta => "Magenta",
            Self::Orange => "Orange",
            Self::Green => "Green",
            Self::Graphite => "Graphite",
            Self::System => "System",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Contrast {
    #[default]
    Standard,
    Increased,
}

/// How much room rows and controls take.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

/// What the user told the operating system. Asked again whenever the window gets the focus.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct SystemTaste {
    pub accent: Option<[u8; 3]>,
    pub increases_contrast: bool,
    pub reduces_motion: bool,
    pub reduces_transparency: bool,
    pub clock: Clock,
}

/// Settings that are always at hand, in the user's order. By scope and name, so that a file with names of another version
/// still loads.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pins(Vec<String>);

impl Pins {
    /// A filament has settings with the names of what they replace of the printer.
    fn name(setting: &Setting) -> String {
        format!("{}/{}", setting.scope.key(), setting.name)
    }

    pub fn settings(&self) -> impl Iterator<Item = &'static Setting> + '_ {
        let c = catalogue();
        self.0.iter().filter_map(move |pin| {
            let (scope, name) = pin.split_once('/')?;
            let scope = Scope::ALL.into_iter().find(|one| one.key() == scope)?;
            c.settings.get(c.index_in(scope, name)?)
        })
    }

    pub fn contains(&self, setting: &Setting) -> bool {
        self.0.contains(&Self::name(setting))
    }

    /// Pins a setting below the others, or lets go of it.
    pub fn toggle(&mut self, setting: &Setting) {
        let name = Self::name(setting);
        match self.0.iter().position(|pin| *pin == name) {
            Some(at) => _ = self.0.remove(at),
            None => self.0.push(name),
        }
    }

    /// Puts a pinned setting before another one, or at the end.
    pub fn put_before(&mut self, setting: &Setting, next: Option<&Setting>) {
        let (name, next) = (Self::name(setting), next.map(Self::name));
        if !self.0.contains(&name) || next.as_ref() == Some(&name) {
            return;
        }
        self.0.retain(|pin| *pin != name);
        let to = next.and_then(|next| self.0.iter().position(|pin| *pin == next));
        self.0.insert(to.unwrap_or(self.0.len()), name);
    }
}

/// Something in the dock: a tool, or a button with a menu of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DockItem {
    Tool(Command),
    /// Supports, seam, color, fuzzy skin.
    Paint,
    /// Shapes, text, drawings.
    Add,
}

pub const PAINTS: [Command; 4] =
    [Command::PaintSupports, Command::PaintSeam, Command::PaintColor, Command::PaintFuzzy];

pub const ADDS: [Command; 8] = [
    Command::AddCube,
    Command::AddCylinder,
    Command::AddSphere,
    Command::AddCone,
    Command::AddTorus,
    Command::AddDisc,
    Command::AddText,
    Command::AddDrawing,
];

/// Everything that can be in the dock, by what it is for. A hairline goes between the groups.
const KINDS: [&[DockItem]; 4] = {
    use Command as C;
    use DockItem::{Add, Paint, Tool};
    [
        &[Tool(C::Select), Tool(C::Move), Tool(C::Rotate), Tool(C::Scale), Tool(C::PlaceOnFace)],
        &[Tool(C::Orient), Tool(C::Arrange), Tool(C::FillPlate), Tool(C::DropToPlate)],
        &[
            Tool(C::Cut),
            Paint,
            Tool(C::PaintSupports),
            Tool(C::PaintSeam),
            Tool(C::PaintColor),
            Tool(C::PaintFuzzy),
            Tool(C::Measure),
            Tool(C::LayerHeights),
            Tool(C::BrimEars),
            Tool(C::Simplify),
            Tool(C::Repair),
            Tool(C::Combine),
            Tool(C::Carve),
        ],
        &[Add, Tool(C::AddText), Tool(C::AddDrawing)],
    ]
};

impl DockItem {
    /// Stands for it in the preferences.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tool(command) => command.id(),
            Self::Paint => "paint",
            Self::Add => "add",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Tool(Command::Arrange) => "Arrange",
            Self::Tool(Command::Orient) => "Orient",
            Self::Tool(command) => command.title().trim_end_matches('…'),
            Self::Paint => "Paint",
            Self::Add => "Add",
        }
    }

    /// What its menu holds. Empty for a tool.
    pub fn menu(self) -> &'static [Command] {
        match self {
            Self::Tool(_) => &[],
            Self::Paint => &PAINTS,
            Self::Add => &ADDS,
        }
    }

    pub fn all() -> impl Iterator<Item = Self> {
        KINDS.into_iter().flatten().copied()
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Tool(command) => command.icon(),
            Self::Paint => Icon::Paintbrush,
            Self::Add => Icon::Plus,
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|item| item.id() == id)
    }

    fn kind(self) -> usize {
        KINDS.iter().position(|kind| kind.contains(&self)).unwrap_or(KINDS.len())
    }

    /// Whether a hairline goes between these two in the dock.
    pub fn is_apart(self, next: Self) -> bool {
        self.kind() != next.kind()
    }
}

impl Workspace {
    /// Whether an item of the dock can be used, and whether it is the tool in use.
    pub fn dock_state(&self, item: DockItem) -> DockState {
        let commands: &[Command] = match &item {
            DockItem::Tool(command) => std::slice::from_ref(command),
            menu => menu.menu(),
        };
        // Text and drawings have a tool of their own, which was begun there.
        let is_added = item == DockItem::Add && self.tool == Tool::Emboss;
        let is_on = is_added || commands.iter().any(|command| self.is_on(*command));
        let can = commands.iter().any(|command| self.can(*command));
        DockState { is_on, can: is_on || can }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DockState {
    pub is_on: bool,
    pub can: bool,
}

/// The tools at the bottom of the plate, in the user's order. The rest is under *More*.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Dock(Vec<String>);

impl Default for Dock {
    fn default() -> Self {
        let ids =
            ["select", "move", "rotate", "scale", "orient", "arrange", "cut", "paint", "measure", "add"];
        Self(ids.map(String::from).into())
    }
}

impl Dock {
    pub fn items(&self) -> impl Iterator<Item = DockItem> + '_ {
        self.0.iter().filter_map(|id| DockItem::from_id(id))
    }

    pub fn contains(&self, item: DockItem) -> bool {
        self.items().any(|known| known == item)
    }

    /// What is under *More*: everything that cannot be reached in the dock itself.
    pub fn more(&self) -> Vec<DockItem> {
        let is_there = |item: DockItem| {
            let is_in_menu = |command| self.items().any(|known| known.menu().contains(&command));
            self.contains(item) || matches!(item, DockItem::Tool(command) if is_in_menu(command))
        };
        // While a menu is under More, so is all of it. Its tools need not be listed once more.
        let all: Vec<_> = DockItem::all().filter(|item| !is_there(*item)).collect();
        let menus: Vec<_> = all.iter().flat_map(|item| item.menu()).collect();
        all.iter()
            .copied()
            .filter(|item| !matches!(item, DockItem::Tool(command) if menus.contains(&command)))
            .collect()
    }

    /// Adds a tool at the end, or puts it under *More*.
    pub fn toggle(&mut self, item: DockItem) {
        match self.0.iter().position(|id| id == item.id()) {
            Some(at) => _ = self.0.remove(at),
            None => self.0.push(item.id().into()),
        }
    }

    /// Where a tool goes that is dragged to `x`, for the middles of those in the dock.
    pub fn place_at(middles: &[f32], from: usize, x: f32) -> usize {
        middles.iter().enumerate().filter(|(i, middle)| *i != from && **middle < x).count()
    }

    /// Puts a tool of the dock before the one that is `to` places from the start.
    pub fn put(&mut self, item: DockItem, to: usize) {
        self.0.retain(|id| DockItem::from_id(id).is_some());
        move_to(&mut self.0, |id| id == item.id(), to);
    }
}

fn move_to(names: &mut Vec<String>, is_it: impl Fn(&str) -> bool, to: usize) {
    if let Some(at) = names.iter().position(|name| is_it(name)) {
        let name = names.remove(at);
        names.insert(to.min(names.len()), name);
    }
}

/// An amount in the user's currency: "$1.20", or "1.20 kr" for one that is a word.
pub fn money(amount: f32, currency: &str) -> String {
    let currency = currency.trim();
    match currency.chars().next() {
        None => format!("{amount:.2}"),
        Some(first) if first.is_alphabetic() => format!("{amount:.2} {currency}"),
        Some(_) => format!("{currency}{amount:.2}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_dragged_past_the_middle_of_others() {
        let middles = [10.0, 30.0, 50.0, 70.0];
        let at = |from, x| Dock::place_at(&middles, from, x);
        assert_eq!([at(1, 30.0), at(1, 49.0), at(1, 51.0), at(1, 90.0)], [1, 1, 2, 3]);
        assert_eq!([at(3, 51.0), at(3, 29.0), at(3, 0.0)], [3, 1, 0]);
    }

    #[test]
    fn pins_keep_the_order_of_the_user_across_scopes() {
        let c = catalogue();
        let [walls, infill, price] =
            ["wall.loops", "sparse_infill.density", "material.price"].map(|name| c.get(name).unwrap());
        let mut pins: Pins = serde_json::from_str(r#"["Process/from.another.version", "odd"]"#).unwrap();
        [walls, price, infill].into_iter().for_each(|setting| pins.toggle(setting));
        let names = |pins: &Pins| pins.settings().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(&pins), [walls.name, price.name, infill.name]);
        pins.put_before(infill, Some(walls));
        assert_eq!(names(&pins), [infill.name, walls.name, price.name]);
        pins.put_before(infill, None);
        pins.put_before(walls, Some(walls));
        assert_eq!(names(&pins), [walls.name, price.name, infill.name]);
        pins.toggle(infill);
        assert!(!pins.contains(infill) && pins.contains(walls));
    }

    #[test]
    fn every_tool_is_in_the_dock_or_under_more() {
        let mut dock = Dock::default();
        let reach = |dock: &Dock| {
            let mut all: Vec<_> = dock.items().chain(dock.more()).collect();
            let of_menus: Vec<_> = all.iter().flat_map(|item| item.menu()).copied().collect();
            all.extend(of_menus.into_iter().map(DockItem::Tool));
            DockItem::all().all(|item| all.contains(&item) || !item.menu().is_empty())
        };
        assert_eq!(dock.items().count(), 10);
        assert!(reach(&dock) && !dock.more().contains(&DockItem::Tool(Command::PaintSeam)));
        dock.toggle(DockItem::Paint);
        assert!(reach(&dock) && dock.more().contains(&DockItem::Paint));
        dock.toggle(DockItem::Tool(Command::PaintSeam));
        assert!(reach(&dock) && dock.contains(DockItem::Tool(Command::PaintSeam)));
        DockItem::all().for_each(|item| assert_eq!(DockItem::from_id(item.id()), Some(item)));
    }

    #[test]
    fn the_dock_can_be_put_in_another_order() {
        let mut dock: Dock = serde_json::from_str(r#"["move", "gone", "cut", "arrange"]"#).unwrap();
        dock.put(DockItem::Tool(Command::Arrange), 0);
        let ids: Vec<_> = dock.items().map(DockItem::id).collect();
        assert_eq!(ids, ["arrange", "move", "cut"]);
        let [arrange, mover, cut] = [Command::Arrange, Command::Move, Command::Cut].map(DockItem::Tool);
        assert!(arrange.is_apart(mover) && !cut.is_apart(DockItem::Paint));
        dock.put(cut, 99);
        assert_eq!(dock.items().last(), Some(cut));
    }

    #[test]
    fn the_dock_tells_what_can_be_done_and_what_is() {
        let mut w = crate::state::workspace::tests::workspace();
        let state = |w: &Workspace, item| {
            let DockState { is_on, can } = w.dock_state(item);
            (is_on, can)
        };
        assert_eq!(state(&w, DockItem::Paint), (false, false), "there is nothing to paint on");
        assert_eq!(state(&w, DockItem::Add), (false, true));
        w.run(Command::AddCube);
        assert_eq!(state(&w, DockItem::Tool(Command::Move)), (false, true));
        w.run(Command::PaintSeam);
        assert_eq!(state(&w, DockItem::Paint), (true, true));
        assert_eq!(state(&w, DockItem::Tool(Command::Select)), (false, true));
    }

    #[test]
    fn amounts_read_as_people_write_them() {
        assert_eq!(money(1.2, "$"), "$1.20");
        assert_eq!(money(0.625, " kr"), "0.62 kr");
        assert_eq!(money(3.0, ""), "3.00");
    }
}
