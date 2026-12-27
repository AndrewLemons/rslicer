//! The settings as the interface presents them: what each is called, how it is edited and where it is listed.
//!
//! Everything about a setting comes from `rslicer-config`; the order of the panel is in `assets/settings-layout.txt`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use rslicer_config::{Choice, Editor, Kind, Mode, OptionDef, OptionId, Per, PresetKind, Value, text};

use rslicer_ui::expr;

use super::guide;

/// How the unit of a price begins, in the definitions of the settings.
const MONEY: &str = "money/";

/// Which preset a setting belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Scope {
    Print,
    Filament,
    Printer,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Self::Print, Self::Filament, Self::Printer];

    pub fn kind(self) -> PresetKind {
        match self {
            Self::Print => PresetKind::Process,
            Self::Filament => PresetKind::Filament,
            Self::Printer => PresetKind::Printer,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Print => "Quality",
            Self::Filament => "Filament",
            Self::Printer => "Printer",
        }
    }

    /// What it is in files. Labels may change.
    pub fn key(self) -> &'static str {
        match self {
            Self::Print => "Process",
            Self::Filament => "Filament",
            Self::Printer => "Printer",
        }
    }

    /// Where presets store an option, if they do.
    pub fn of(id: OptionId) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| id.is_in(scope.kind()))
    }
}

/// How much experience a setting asks for. Settings for everybody come first where several match.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Level {
    Standard,
    Advanced,
    Expert,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueKind {
    Bool,
    Integer,
    Number,
    Percent,
    /// A length, or a percentage of something else.
    NumberOrPercent,
    Choice,
    Text,
    /// Text over several lines, such as G-code.
    Block,
}

#[derive(Debug)]
pub struct Setting {
    pub id: OptionId,
    /// Of the setting. A filament has the same names for what it replaces of the printer.
    pub name: &'static str,
    /// May only make sense under its heading: "Length".
    pub label: &'static str,
    /// A label that stands on its own: "Retraction length".
    pub title: String,
    pub tip: &'static str,
    pub unit: &'static str,
    pub kind: ValueKind,
    pub level: Level,
    pub scope: Scope,
    /// Objects and parts may have a value of their own.
    pub per_object: bool,
    /// Indices into [`Catalogue::pages`] and its groups.
    pub place: (usize, usize),
}

impl Setting {
    pub fn def(&self) -> &'static OptionDef {
        self.id.def()
    }

    pub fn choices(&self) -> &'static [Choice] {
        self.def().choices
    }

    /// Numbers that are worth choosing from, beside typing another one.
    pub fn suggestions(&self) -> &'static [Choice] {
        if matches!(self.kind, ValueKind::Bool | ValueKind::Choice | ValueKind::Text | ValueKind::Block) {
            return &[];
        }
        self.choices()
    }

    /// What a number stands for, if it is more than a number: "Same as top".
    pub fn meaning(&self, value: &str) -> Option<&'static str> {
        let same = |choice: &&Choice| number(choice.value) == number(value) && number(choice.label).is_none();
        self.suggestions().iter().find(same).map(|choice| choice.label)
    }

    /// A color, as `#RRGGBB`.
    pub fn is_color(&self) -> bool {
        self.def().editor == Editor::Color && self.kind == ValueKind::Text
    }

    /// One place, as `10x20`.
    pub fn is_point(&self) -> bool {
        matches!(self.def().kind, Kind::Point) && !whole_list(self.def())
    }

    /// The corners of an outline, as `0x0, 10x0, 10x20`.
    pub fn is_outline(&self) -> bool {
        matches!(self.def().kind, Kind::Point) && whole_list(self.def())
    }

    /// Where it is listed: *Quality · Strength · Infill*.
    pub fn place_text(&self) -> String {
        let page = &catalogue().pages[self.place.0];
        let group = page.groups[self.place.1].title;
        let scope = page.scope.label();
        match page.title {
            title if title == scope => format!("{scope} · {group}"),
            title if title == group => format!("{scope} · {title}"),
            title => format!("{scope} · {title} · {group}"),
        }
    }

    /// The unit of so many of them. What an amount of money is per stands alone: "kg".
    fn unit_of(&self, value: f64) -> &'static str {
        let unit = self.unit.split(" or").next().unwrap_or_default();
        match unit.strip_prefix(MONEY) {
            Some(per) => per,
            None if unit == "layers" && value == 1.0 => "layer",
            None if self.kind == ValueKind::Percent => "%",
            None => unit,
        }
    }

    /// The unit beside a field with this value, with the user's currency in it: "$/kg".
    pub fn field_unit(&self, value: f64, currency: &str) -> Cow<'static, str> {
        let unit = self.unit_of(value);
        if self.unit.starts_with(MONEY) { format!("{}/{unit}", currency.trim()).into() } else { unit.into() }
    }

    pub fn is_length(&self) -> bool {
        self.unit_of(0.0) == "mm"
    }

    /// A number with its unit: "0.20 mm", "15%", "1 layer", "25 per kg".
    pub fn amount(&self, value: f64) -> String {
        let number = if self.is_length() { expr::shown_length } else { expr::shown }(value, 3);
        match self.unit_of(value) {
            "" => number,
            unit if self.unit.starts_with(MONEY) => format!("{number} per {unit}"),
            unit @ ("%" | "°") => format!("{number}{unit}"),
            unit => format!("{number} {unit}"),
        }
    }

    /// Several numbers of which none says anything, such as a fit that nobody measured.
    pub fn is_unset(&self, value: &str) -> bool {
        let is_zero = |text: &str| number(text) == Some(0.0);
        self.kind == ValueKind::Text && value.contains(' ') && value.split_whitespace().all(is_zero)
    }

    /// The value as a person reads it: with its unit, or the choice's label.
    pub fn display(&self, value: &str) -> String {
        match self.kind {
            _ if self.is_unset(value) => "Not set".to_owned(),
            _ if value == text::NIL => "As the printer".to_owned(),
            ValueKind::Bool => (if is_on(value) { "On" } else { "Off" }).to_owned(),
            ValueKind::Choice => self
                .choices()
                .iter()
                .find(|c| c.value == value)
                .map_or_else(|| value.to_owned(), |c| c.label.to_owned()),
            ValueKind::Text if value.is_empty() => "Empty".to_owned(),
            ValueKind::Block => match value.lines().count() {
                0 => "Empty".to_owned(),
                1 => "1 line".to_owned(),
                n => format!("{n} lines"),
            },
            _ if self.is_outline() => super::workspace::counted(value.split(',').count(), "point"),
            _ if self.is_point() => match value.split_once('x') {
                Some((x, y)) => format!("X {x} · Y {y}"),
                None => value.to_owned(),
            },
            ValueKind::Text => value.to_owned(),
            _ if let Some(meaning) = self.meaning(value) => meaning.to_owned(),
            _ => match number(value) {
                Some(v) if value.trim().ends_with('%') => format!("{}%", expr::shown(v, 3)),
                Some(v) => self.amount(v),
                None => value.to_owned(),
            },
        }
    }
}

#[derive(Debug)]
pub struct Page {
    pub scope: Scope,
    pub title: &'static str,
    pub groups: Vec<Group>,
}

#[derive(Debug)]
pub struct Group {
    pub title: &'static str,
    /// Indices into [`Catalogue::settings`].
    pub settings: Vec<usize>,
}

/// Every setting there is, in the order it is listed.
#[derive(Debug)]
pub struct Catalogue {
    pub settings: Vec<Setting>,
    pub pages: Vec<Page>,
    by_id: HashMap<OptionId, usize>,
}

static CATALOGUE: LazyLock<Catalogue> =
    LazyLock::new(|| Catalogue::new(include_str!("../../assets/settings-layout.txt")));

pub fn catalogue() -> &'static Catalogue {
    &CATALOGUE
}

impl Catalogue {
    fn new(layout: &'static str) -> Self {
        // A filament has the same names for what it replaces of the printer.
        let mut uses: HashMap<&str, HashSet<&str>> = HashMap::new();
        for id in OptionId::all() {
            uses.entry(id.def().label).or_default().insert(id.name());
        }
        let mut result = Self { settings: Vec::new(), pages: Vec::new(), by_id: HashMap::new() };
        let mut scope = Scope::Print;
        for line in layout.lines().skip_while(|line| !line.starts_with("= ")) {
            if let Some(title) = line.strip_prefix("= ") {
                scope = match title {
                    "Filament" => Scope::Filament,
                    "Printer" => Scope::Printer,
                    _ => Scope::Print,
                };
            } else if let Some(title) = line.strip_prefix("## ") {
                if let Some(page) = result.pages.last_mut() {
                    page.groups.push(Group { title, settings: Vec::new() });
                }
            } else if let Some(title) = line.strip_prefix("# ") {
                result.pages.push(Page { scope, title, groups: Vec::new() });
            } else {
                for id in
                    line.split_whitespace().filter_map(|name| OptionId::from_name_in(scope.kind(), name))
                {
                    result.add(id, scope, &uses);
                }
            }
        }
        result
    }

    fn add(&mut self, id: OptionId, scope: Scope, uses: &HashMap<&str, HashSet<&str>>) {
        let def = id.def();
        let page = self.pages.len().wrapping_sub(1);
        let Some(group) = self.pages.last_mut().and_then(|p| p.groups.last_mut()) else { return };
        let names = [def.label, def.full_label, group.title];
        let label = names.into_iter().find(|name| !name.is_empty()).unwrap_or_default();
        let title = match guide::title(id.name()) {
            Some(title) => title.to_owned(),
            None if !def.full_label.is_empty() => def.full_label.to_owned(),
            None if group.title.to_lowercase().ends_with(&label.to_lowercase()) => group.title.to_owned(),
            None if uses.get(label).is_some_and(|names| names.len() > 1) => {
                format!("{}: {label}", group.title)
            }
            None => label.to_owned(),
        };
        group.settings.push(self.settings.len());
        let place = (page, self.pages[page].groups.len() - 1);
        self.by_id.insert(id, self.settings.len());
        self.settings.push(Setting {
            id,
            name: id.name(),
            label,
            title,
            tip: def.tooltip,
            unit: if def.unit == "℃" { "°C" } else { def.unit },
            kind: kind(def),
            level: match def.mode {
                Mode::Simple => Level::Standard,
                Mode::Advanced => Level::Advanced,
                Mode::Expert | Mode::Develop => Level::Expert,
            },
            scope,
            per_object: scope == Scope::Print
                && matches!(def.scope, rslicer_config::Scope::Region | rslicer_config::Scope::Object),
            place,
        });
    }

    pub fn find(&self, id: OptionId) -> Option<&Setting> {
        self.by_id.get(&id).map(|&i| &self.settings[i])
    }

    pub fn index_of(&self, id: OptionId) -> Option<usize> {
        self.by_id.get(&id).copied()
    }

    /// The setting that a kind of preset has under a name.
    pub fn index_in(&self, scope: Scope, name: &str) -> Option<usize> {
        self.index_of(OptionId::from_name_in(scope.kind(), name)?)
    }

    /// The setting with a name: that of the printer or the process if filaments have one of the same name.
    pub fn get(&self, name: &str) -> Option<&Setting> {
        self.find(OptionId::from_name(name)?)
    }
}

fn kind(def: &OptionDef) -> ValueKind {
    match def.kind {
        _ if whole_list(def) => ValueKind::Text,
        Kind::Bool => ValueKind::Bool,
        Kind::Int if def.editor == Editor::Default => ValueKind::Integer,
        Kind::Int if def.editor == Editor::IntOrChoice && !def.choices.is_empty() => ValueKind::Integer,
        Kind::Float => ValueKind::Number,
        Kind::Percent => ValueKind::Percent,
        Kind::FloatOrPercent => ValueKind::NumberOrPercent,
        Kind::Enum(_) => ValueKind::Choice,
        Kind::String if def.multiline => ValueKind::Block,
        Kind::Int if !def.choices.is_empty() => ValueKind::Choice,
        _ if !def.choices.is_empty() && def.editor == Editor::Default => ValueKind::Choice,
        _ => ValueKind::Text,
    }
}

/// Whether the list is one value to the user, such as an outline, rather than a value for each nozzle.
fn whole_list(def: &OptionDef) -> bool {
    def.is_list && def.per.is_none()
}

/// Which element of a list belongs to one of the nozzle variants that a preset covers.
fn slot(def: &OptionDef, variant: usize, extruder: usize) -> usize {
    match def.per {
        Some(Per::Extruder) => extruder,
        // Normal and silent mode for each; silent mode is the same everywhere but on two old printers.
        Some(Per::MachineMode) => variant * 2,
        Some(Per::Filament) | None => 0,
        Some(_) => variant,
    }
}

/// One of the nozzle variants that the values of a preset are for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Variant {
    pub index: usize,
    /// Counted from zero.
    pub extruder: usize,
}

/// The text of a value, or for lists of the element that belongs to `variant`.
pub fn read(def: &OptionDef, value: &Value, variant: Variant) -> String {
    match value {
        Value::Str(text) => text.to_string(),
        _ if whole_list(def) => match text::list_items(value) {
            Some(items) if matches!(value, Value::Strs(_)) => items.join("; "),
            _ => text::format_value(value),
        },
        _ => match text::list_items(value) {
            Some(items) => {
                let at = slot(def, variant.index, variant.extruder);
                items.get(at).or(items.first()).cloned().unwrap_or_default()
            }
            None => text::format_value(value),
        },
    }
}

/// `old` with the text of one element replaced; of all elements if they were the same so far.
pub fn write(def: &OptionDef, old: &Value, variant: Variant, new: &str) -> Option<Value> {
    if matches!(def.kind, Kind::String) && !def.is_list {
        return Some(Value::Str(new.into()));
    }
    let Some(mut items) = text::list_items(old).filter(|_| !whole_list(def)) else {
        let parts = |separator| new.split(separator).map(|s| s.trim().to_owned()).collect::<Vec<_>>();
        return match def.kind {
            Kind::String => text::parse_value(def, &text::join_strings(&parts(';'))),
            _ => text::parse_value(def, new.trim()),
        };
    };
    let at = slot(def, variant.index, variant.extruder);
    if items.is_empty() {
        items.push(new.to_owned());
    } else if items.iter().all(|i| *i == items[0]) {
        items.fill(new.to_owned());
    } else {
        let last = items.len() - 1;
        items[at.min(last)] = new.to_owned();
    }
    let joined = if matches!(def.kind, Kind::String) { text::join_strings(&items) } else { items.join(",") };
    text::parse_value(def, &joined)
}

/// Whether the nozzle variants have different values.
pub fn varies(def: &OptionDef, value: &Value) -> bool {
    let step = if def.per == Some(Per::MachineMode) { 2 } else { 1 };
    !whole_list(def)
        && def.is_list
        && text::list_items(value).is_some_and(|i| i.iter().step_by(step).any(|x| *x != i[0]))
}

/// "Extra Fine" as "Extra fine". Names and abbreviations keep their capitals, and so does what stands in parentheses.
pub fn sentence_case(text: &str) -> String {
    let mut is_inside = false;
    let words = text.split(' ').enumerate().map(|(i, word)| {
        is_inside |= word.starts_with('(');
        let is_plain = word.chars().skip(1).all(|c| c.is_lowercase()) && word.chars().count() > 1;
        let word = if i > 0 && is_plain && !is_inside { word.to_lowercase() } else { word.to_owned() };
        is_inside &= !word.ends_with(')');
        word
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Reads "0.2", "15%" or "215,220" (the first of a list).
pub fn number(value: &str) -> Option<f64> {
    value.split(',').next()?.trim().trim_end_matches('%').parse().ok()
}

pub fn is_on(value: &str) -> bool {
    matches!(value.trim(), "1" | "true")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Handled in other places or by the program itself, not values to set.
    const UNLISTED: &[&str] = &[
        "extruder.main",
        "nozzle.diameter",
        "nozzle.material",
        "prime_tower.load_unload_volumes",
        "project.filament_colors",
    ];

    #[test]
    fn settings_of_one_kind_have_names_of_their_own() {
        let mut names = HashMap::new();
        let same = catalogue().settings.iter().filter_map(|setting| {
            let before = names.insert((setting.scope, &setting.title), setting.name)?;
            Some(format!("{}: {before}, {}", setting.title, setting.name))
        });
        assert_eq!(same.collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[test]
    fn rows_below_one_heading_can_be_told_apart() {
        for group in catalogue().pages.iter().flat_map(|page| &page.groups) {
            let mut labels: Vec<_> = group.settings.iter().map(|i| catalogue().settings[*i].label).collect();
            labels.sort_unstable();
            assert!(labels.windows(2).all(|pair| pair[0] != pair[1]), "{}: {labels:?}", group.title);
        }
    }

    #[test]
    fn headings_are_in_sentence_case() {
        const CAPITALIZED: [&str; 5] = ["G-code", "X", "Y", "Y)", "Z"];
        for page in &catalogue().pages {
            for title in page.groups.iter().map(|group| group.title).chain([page.title]) {
                let odd = title.split(' ').skip(1).find(|word| {
                    word.contains(char::is_uppercase) && !CAPITALIZED.contains(&word.trim_start_matches('('))
                });
                assert_eq!(odd, None, "{title}");
            }
        }
    }

    #[test]
    fn every_setting_has_its_place() {
        let layout = include_str!("../../assets/settings-layout.txt");
        let names: Vec<&str> =
            layout.lines().filter(|l| !l.starts_with(['#', '='])).flat_map(str::split_whitespace).collect();
        let unknown: Vec<_> = names.iter().filter(|name| OptionId::from_name(name).is_none()).collect();
        assert!(unknown.is_empty(), "not settings: {unknown:?}");
        let catalogue = catalogue();
        assert_eq!(catalogue.by_id.len(), names.len(), "listed twice, or in the wrong tab");
        let mut missing: Vec<_> = OptionId::all()
            .filter(|id| {
                let def = id.def();
                Scope::of(*id).is_some()
                    && !def.label.is_empty()
                    && def.mode != Mode::Develop
                    && !def.readonly
            })
            .filter(|id| catalogue.find(*id).is_none())
            .map(OptionId::name)
            .collect();
        missing.sort_unstable();
        assert_eq!(missing, UNLISTED);
    }

    #[test]
    fn values_of_one_nozzle_change_alone_once_they_differ() {
        let setting = catalogue().get("speed.outer_wall").unwrap();
        let def = setting.def();
        let same = text::parse_value(def, "200,200").unwrap();
        let second = Variant { index: 1, extruder: 0 };
        assert_eq!(write(def, &same, second, "150"), text::parse_value(def, "150,150"));
        let different = text::parse_value(def, "200,350").unwrap();
        assert!(varies(def, &different) && !varies(def, &same));
        assert_eq!(read(def, &different, second), "350");
        assert_eq!(write(def, &different, second, "300"), text::parse_value(def, "200,300"));
        assert_eq!(write(def, &different, second, "fast"), None);
    }

    #[test]
    fn values_read_like_words() {
        let shown = |name: &str, value: &str| catalogue().get(name).unwrap().display(value);
        assert_eq!(shown("layer.height", "0.2"), "0.20 mm");
        assert_eq!(shown("top_shell.layers", "1"), "1 layer");
        assert_eq!(shown("top_shell.layers", "5"), "5 layers");
        assert_eq!(shown("top_surface.direction", "-1"), "Automatic");
        assert_eq!(shown("skirt.start_angle", "-135"), "−135°");
        assert_eq!(shown("sparse_infill.density", "15%"), "15%");
        assert_eq!(shown("line_width.outer_wall", "0.4"), "0.40 mm");
        assert_eq!(shown("line_width.outer_wall", "105%"), "105%");
    }

    #[test]
    fn prices_are_in_the_currency_of_the_user() {
        let price = catalogue().settings.iter().find(|setting| setting.unit == "money/kg").unwrap();
        assert_eq!(price.display("25"), "25 per kg");
        assert_eq!(price.field_unit(25.0, "$"), "$/kg");
        assert_eq!(price.field_unit(25.0, " kr"), "kr/kg");
        let shown = catalogue().settings.iter().map(|setting| setting.display("1"));
        assert_eq!(shown.filter(|text| text.contains("money")).count(), 0);
    }

    #[test]
    fn places_and_outlines_are_told_in_words() {
        let point = catalogue().get("extruder.offset").unwrap();
        assert!(point.is_point() && !point.is_outline());
        assert_eq!(point.display("0x2"), "X 0 · Y 2");
        let outline = catalogue().get("bed.printable_area").unwrap();
        assert!(outline.is_outline() && !outline.is_point());
        assert_eq!(outline.display("0x0, 10x0, 10x20"), "3 points");
        assert_eq!(outline.display(""), "Empty");
    }
}
