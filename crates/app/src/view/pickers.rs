//! Lists of presets to choose from: what each row says, and in which order.

use std::sync::Arc;

use rslicer_presets::{Kind, Libraries, MyPrinter, Offers, PresetKey};
use rslicer_ui::{Icon, SelectItem};

use crate::state::models::nozzles_in_words;

/// A preset in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: PresetKey,
    pub name: String,
    /// What it is made of or how thick its layers are.
    pub detail: String,
    pub group: Arc<str>,
    pub is_own: bool,
    /// Made for the printer in use.
    pub is_tuned: bool,
    pub is_favorite: bool,
    /// It is also listed below, where it belongs.
    pub is_first: bool,
    pub tip: String,
}

/// What can be chosen for the printer in use.
#[derive(Default)]
pub struct Rows {
    pub filaments: Vec<Row>,
    pub processes: Vec<Row>,
    /// Says what the mark of those that are tuned means.
    tuned: String,
}

const FIRST: &str = "Favorites and last used";
const OWN: &str = "Yours";

impl Rows {
    /// `model` is what users call the printer in use. Filaments `in_use` are among the first ones.
    pub fn of(offers: &Offers, libraries: &Libraries, model: &str, in_use: &[PresetKey]) -> Self {
        let mut first = offers.first_filaments.clone();
        for key in in_use {
            if !first.contains(key) {
                first.push(key.clone());
            }
        }
        let mut filaments = Vec::new();
        for brand in &offers.brands {
            let group: Arc<str> = if brand.name.is_empty() { "Without a maker" } else { &brand.name }.into();
            filaments.extend(brand.materials.iter().flat_map(|material| &material.filaments).map(|one| {
                Row {
                    key: one.key.clone(),
                    name: one.name.clone(),
                    detail: one.material.clone(),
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
        self.filaments.iter().map(|row| self.item(row, row.is_tuned)).collect()
    }

    /// Their groups say already what is made for the printer.
    pub fn process_items(&self) -> Vec<SelectItem<'_>> {
        self.processes.iter().map(|row| self.item(row, false)).collect()
    }

    pub fn tuned(&self) -> &str {
        &self.tuned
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
    // A list that is short enough to see at once has no use for them.
    if rows.len() < 8 {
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

/// `P1S · 0.4 mm`, without what the name says already.
pub fn printer_detail(printer: &MyPrinter) -> String {
    let Ok(details) = &printer.details else { return "Cannot be used now".into() };
    let nozzles = nozzles_in_words(&details.facts);
    let model =
        details.model.as_ref().map(|(_, name)| name).filter(|name| !printer.name.contains(name.as_str()));
    [model.cloned().unwrap_or_default(), nozzles]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
