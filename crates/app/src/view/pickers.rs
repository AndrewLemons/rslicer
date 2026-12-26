//! Lists of presets to choose from: what each row says, and in which order.

use std::sync::Arc;

use rslicer_presets::{Kind, Libraries, Offers, PresetKey};
use rslicer_ui::{Icon, SelectItem};

/// A preset in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: PresetKey,
    pub name: String,
    /// What it is made of or how thick its layers are.
    pub detail: String,
    pub group: Arc<str>,
    pub is_own: bool,
    /// Of filaments.
    pub family: Option<Family>,
    /// Made for the printer in use.
    pub is_tuned: bool,
    pub is_favorite: bool,
    /// It is also listed below, where it belongs.
    pub is_first: bool,
    pub tip: String,
}

/// Materials that are printed alike, as people ask for them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Pla,
    Petg,
    Tpu,
    Abs,
    Other,
}

impl Family {
    pub const ALL: [Self; 5] = [Self::Pla, Self::Petg, Self::Tpu, Self::Abs, Self::Other];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pla => "PLA",
            Self::Petg => "PETG",
            Self::Tpu => "TPU",
            Self::Abs => "ABS, ASA",
            Self::Other => "Other",
        }
    }

    /// Of a material as presets name it, such as `PLA-CF`.
    pub fn of(material: &str) -> Self {
        let base = material.split(['-', ' ', '+']).next().unwrap_or_default().to_uppercase();
        match base.as_str() {
            "PLA" => Self::Pla,
            "PETG" | "PCTG" | "PET" => Self::Petg,
            "TPU" | "TPE" | "TPC" | "TPV" => Self::Tpu,
            "ABS" | "ASA" => Self::Abs,
            _ => Self::Other,
        }
    }
}

/// What can be chosen for the printer in use.
#[derive(Default)]
pub struct Rows {
    pub filaments: Vec<Row>,
    pub processes: Vec<Row>,
    /// Says what the mark of those that are tuned means.
    tuned: String,
}

/// A list that is short enough to see at once.
const SHORT: usize = 8;
const FIRST: &str = "Favorites and last used";
const OWN: &str = "Yours";

impl Rows {
    /// `maker` and `model` are what users call the printer in use. Filaments `in_use` are among the first ones.
    pub fn of(
        offers: &Offers,
        libraries: &Libraries,
        (maker, model): (&str, &str),
        in_use: &[PresetKey],
    ) -> Self {
        let mut first = offers.first_filaments.clone();
        for key in in_use {
            if !first.contains(key) {
                first.push(key.clone());
            }
        }
        let mut filaments = Vec::new();
        // Whoever buys a printer buys the filament of its maker first.
        let is_its_own = |name: &str| !maker.is_empty() && name.eq_ignore_ascii_case(maker);
        let (its_own, others): (Vec<_>, Vec<_>) =
            offers.brands.iter().partition(|brand| is_its_own(&brand.name));
        for brand in its_own.into_iter().chain(others) {
            let group: Arc<str> = if brand.name.is_empty() { "Without a maker" } else { &brand.name }.into();
            filaments.extend(brand.materials.iter().flat_map(|material| &material.filaments).map(|one| {
                Row {
                    key: one.key.clone(),
                    name: one.name.clone(),
                    detail: one.material.clone(),
                    family: Some(Family::of(&one.material)),
                    group: group.clone(),
                    is_own: one.is_own,
                    is_tuned: one.is_tuned,
                    is_favorite: one.is_favorite,
                    is_first: false,
                    tip: String::new(),
                }
            }));
        }
        let makers: Arc<str> =
            if model.is_empty() { "By its maker".into() } else { format!("Made for the {model}").into() };
        let (own, general): (Arc<str>, Arc<str>) = (OWN.into(), "For printers in general".into());
        let mut processes: Vec<Row> = offers
            .processes
            .iter()
            .map(|one| Row {
                key: one.key.clone(),
                name: one.name.clone(),
                detail: one.layer_height.map(|height| format!("{height:.2} mm")).unwrap_or_default(),
                family: None,
                group: if one.is_own {
                    &own
                } else if one.is_makers {
                    &makers
                } else {
                    &general
                }
                .clone(),
                is_own: one.is_own,
                is_tuned: one.is_makers,
                is_favorite: one.is_favorite,
                is_first: false,
                tip: description(libraries, &one.key),
            })
            .collect();
        // Within each group they stay in the order of their layer heights.
        processes.sort_by_key(|row| (!row.is_own, !row.is_tuned));
        Self {
            filaments: with_first(filaments, &first, true),
            processes: with_first(processes, &offers.first_processes, false),
            tuned: if model.is_empty() {
                "Tuned for your printer".into()
            } else {
                format!("Tuned for the {model}")
            },
        }
    }

    pub fn filament_items(&self) -> Vec<SelectItem<'_>> {
        self.filaments_of(None).1
    }

    /// The filaments of one family, or all, each with its place in the list of all.
    pub fn filaments_of(&self, family: Option<Family>) -> (Vec<usize>, Vec<SelectItem<'_>>) {
        let is_wanted = |row: &Row| family.is_none() || row.family == family;
        let wanted = self.filaments.iter().enumerate().filter(|(_, row)| is_wanted(row));
        wanted.map(|(at, row)| (at, self.item(row, row.is_tuned))).unzip()
    }

    /// The families that there are, if it is worth asking for one.
    pub fn families(&self) -> Vec<Family> {
        let has = |family: &Family| self.filaments.iter().any(|row| row.family == Some(*family));
        let all: Vec<_> = Family::ALL.into_iter().filter(has).collect();
        if all.len() > 1 && self.filaments.len() > SHORT { all } else { Vec::new() }
    }

    /// The plainest filament of the same material, for making a new one from.
    pub fn plainest(&self, material: &str) -> Option<&Row> {
        let of_material = || self.filaments.iter().filter(|row| !row.is_first && row.detail == material);
        of_material().find(|row| &*row.group == "Generic").or_else(|| of_material().next())
    }

    /// Their groups say already what is made for the printer.
    pub fn process_items(&self) -> Vec<SelectItem<'_>> {
        self.processes.iter().map(|row| self.item(row, false)).collect()
    }

    fn item<'a>(&'a self, row: &'a Row, is_marked: bool) -> SelectItem<'a> {
        let mark = match (row.is_own, is_marked) {
            (true, _) if &*row.group != OWN => Some((Icon::Pencil, "Your own preset")),
            (false, true) => Some((Icon::BadgeCheck, &*self.tuned)),
            _ => None,
        };
        SelectItem {
            label: &row.name,
            detail: &row.detail,
            group: &row.group,
            mark,
            star: Some(row.is_favorite),
            tip: &row.tip,
            is_repeated: row.is_first,
        }
    }
}

/// Puts copies of the first ones above all others.
fn with_first(rows: Vec<Row>, first: &[PresetKey], has_makers: bool) -> Vec<Row> {
    if rows.len() < SHORT {
        return rows;
    }
    let group: Arc<str> = FIRST.into();
    let copy = |key: &PresetKey| {
        let row = rows.iter().find(|row| row.key == *key)?;
        // Without the heading of the maker, the row has to say it.
        let detail = match (has_makers, row.detail.as_str()) {
            (true, "") => row.group.to_string(),
            (true, material) => format!("{} · {material}", row.group),
            (false, detail) => detail.to_owned(),
        };
        Some(Row { group: group.clone(), detail, is_first: true, ..row.clone() })
    };
    let mut all: Vec<Row> = first.iter().filter_map(copy).collect();
    all.extend(rows);
    all
}

fn description(libraries: &Libraries, process: &PresetKey) -> String {
    let preset = libraries.find(Kind::Process, process).and_then(|found| found.load().ok());
    preset.map(|preset| preset.description.clone()).unwrap_or_default()
}

/// Which of the rows is in use, as its place in the list of its group.
pub fn position(rows: &[Row], key: Option<&PresetKey>) -> Option<usize> {
    let key = key?;
    rows.iter().position(|row| row.key == *key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::workspace::tests::workspace;

    #[test]
    fn materials_go_into_families() {
        let of = |names: &[&str]| names.iter().map(|name| Family::of(name)).collect::<Vec<_>>();
        assert_eq!(of(&["PLA", "PLA-CF", "PLA Silk", "pla+"]), [Family::Pla; 4]);
        assert_eq!(
            of(&["PETG", "PCTG", "ASA-GF", "TPU"]),
            [Family::Petg, Family::Petg, Family::Abs, Family::Tpu]
        );
        assert_eq!(of(&["PVA", "PA-CF", "PETROL", ""]), [Family::Other; 4]);
    }

    #[test]
    fn filaments_of_the_maker_of_the_printer_come_first() {
        let mut w = workspace();
        let offers = w.offers();
        let (maker, model) = w.maker_and_model();
        let rows = Rows::of(&offers, &w.presets().libraries, (&maker, &model), &[]);
        let groups: Vec<&str> = rows.filaments.iter().map(|row| &*row.group).collect();
        assert_eq!(groups[0].to_lowercase(), maker.to_lowercase(), "{groups:?}");
        let (places, items) = rows.filaments_of(Some(Family::Pla));
        assert!(!items.is_empty());
        assert!(places.iter().zip(&items).all(|(at, item)| rows.filaments[*at].name == item.label));
        assert!(items.iter().all(|item| Family::of(item.detail) == Family::Pla));
        assert_eq!(rows.filament_items().len(), rows.filaments.len());
    }
}
