//! The presets for quality that stand next to each other as tiles: the one in use and what is a bit finer and coarser.

use rslicer_config::{Lookup, keys};
use rslicer_presets::{PresetKey, ProcessOffer};

use crate::state::catalogue::{Scope, sentence_case};
use crate::state::settings_list::Target;
use crate::state::workspace::Workspace;

/// How fine a layer is for the nozzle: heights up to these shares of its width, and the word for them.
const WORDS: [(f64, &str); 6] = [
    (0.25, "Extra fine"),
    (0.35, "Fine"),
    (0.45, "Optimal"),
    (0.55, "Standard"),
    (0.65, "Draft"),
    (f64::INFINITY, "Extra draft"),
];

/// The word for a layer height, the same for every printer. Both in mm.
pub fn height_word(height: f64, nozzle: f64) -> &'static str {
    let share = height / if nozzle > 0.0 { nozzle } else { 0.4 };
    WORDS.iter().find(|(most, _)| share <= *most).map_or("", |(_, word)| word)
}

/// What the preset of a maker is called here. Makers have several of one name, such as "High Quality" for five heights.
pub fn quality_name(name: &str, height: Option<f64>, nozzle: f64) -> String {
    let name = match sentence_case(name) {
        // One of the dials is called like that.
        name if name == "Strength" => "Strong".to_owned(),
        name => name,
    };
    match height {
        Some(height) if name.to_lowercase().ends_with("quality") => {
            format!("{}, {}", height_word(height, nozzle), name.to_lowercase())
        }
        _ => name,
    }
}

/// Sorts what is called by its height alone before what adds something to that: *Optimal*, then *Optimal, high quality*.
pub fn by_height(offer: &ProcessOffer) -> (i64, bool) {
    (offer.layer_height.map_or(i64::MAX, micrometers), offer.name.contains(','))
}

/// Whole ones, so that heights can be compared.
fn micrometers(height: f64) -> i64 {
    (height * 1000.0).round() as i64
}

#[derive(Clone, PartialEq, Debug)]
pub struct QualityTile {
    pub key: PresetKey,
    /// Short: what the height is called, unless the preset is for something special or the user's own.
    pub name: String,
    /// What is used, in mm.
    pub layer_height: Option<f64>,
    /// What the preset has, if that is something else.
    pub was: Option<f64>,
    pub is_in_use: bool,
    /// The project has settings of its own on top of it.
    pub is_changed: bool,
}

impl Workspace {
    /// At most three, the finest first, with the one in use among them.
    pub fn quality_tiles(&mut self) -> Vec<QualityTile> {
        let Some(key) = self.key(Scope::Print, 0).cloned() else { return Vec::new() };
        let offers = self.offers();
        let nozzle = self.number(Scope::Printer, 0, keys::NOZZLE_DIAMETER);
        let preset = self.presets().saved(Scope::Print, 0).and_then(|saved| saved.get(keys::LAYER_HEIGHT));
        let in_use = QualityTile {
            name: self.preset_name(Scope::Print, 0),
            layer_height: preset,
            was: None,
            is_in_use: true,
            is_changed: self.change_count(Scope::Print, 0) > 0,
            key,
        };
        let is_height_changed = self
            .catalogue
            .find(keys::LAYER_HEIGHT.id)
            .is_some_and(|height| self.editor().row(&Target::Print, height).changed);
        let mut tiles = around(in_use, &offers.processes);
        for tile in &mut tiles {
            let is_makers = offers.processes.iter().any(|offer| offer.key == tile.key && !offer.is_own);
            if let Some(height) = tile.layer_height.filter(|_| is_makers) {
                tile.name = short(&tile.name, height_word(height, nozzle));
            }
            if tile.is_in_use && is_height_changed {
                let now = self.number(Scope::Print, 0, keys::LAYER_HEIGHT);
                (tile.layer_height, tile.was) = (Some(now), preset);
            }
        }
        tiles
    }
}

/// `word` for all names that say no more than how fine the layers are.
fn short(name: &str, word: &str) -> String {
    let is_plain = WORDS.iter().any(|(_, word)| *word == name) || name.ends_with("quality");
    if is_plain { word.to_owned() } else { name.to_owned() }
}

/// The tile in use between its neighbors. Many printers have several presets for a layer height: each height counts once.
fn around(in_use: QualityTile, offers: &[ProcessOffer]) -> Vec<QualityTile> {
    let Some(height) = in_use.layer_height else { return vec![in_use] };
    let height = micrometers(height);
    let mut others: Vec<(i64, &ProcessOffer)> = offers
        .iter()
        .filter_map(|offer| Some((micrometers(offer.layer_height?), offer)))
        .filter(|(other, _)| *other != height)
        .collect();
    // What the user knows stands for its height, or else what the maker of the printer made.
    let rank = |offer: &ProcessOffer| {
        (!offer.is_favorite, offer.recent.unwrap_or(usize::MAX), !offer.is_default, !offer.is_makers)
    };
    others.sort_by_key(|(height, offer)| (*height, rank(offer)));
    others.dedup_by_key(|(height, _)| *height);
    let at = others.partition_point(|(other, _)| *other < height);
    // One on each side, and two on the same side at either end.
    let first = at.saturating_sub(1).min(others.len().saturating_sub(2));
    let mut tiles: Vec<QualityTile> = others[first..]
        .iter()
        .take(2)
        .map(|(_, offer)| QualityTile {
            key: offer.key.clone(),
            name: offer.name.clone(),
            layer_height: offer.layer_height,
            was: None,
            is_in_use: false,
            is_changed: false,
        })
        .collect();
    tiles.insert(at - first, in_use);
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings_list::Target;
    use crate::state::workspace::tests::{for_printer, workspace};

    fn heights(tiles: &[QualityTile]) -> Vec<f64> {
        tiles.iter().filter_map(|tile| tile.layer_height).collect()
    }

    #[test]
    fn tiles_are_the_neighbors_of_the_preset_in_use() {
        let mut w = workspace();
        let tiles = w.quality_tiles();
        assert_eq!(heights(&tiles), [0.16, 0.2, 0.24]);
        assert!(tiles[1].is_in_use && !tiles[1].is_changed);
        assert_eq!(tiles.iter().filter(|tile| tile.is_in_use).count(), 1);
        // At either end there are two on one side.
        let offers = w.offers();
        w.choose_quality(&offers.processes[0].key.clone());
        let tiles = w.quality_tiles();
        assert!(tiles.len() == 3 && tiles[0].is_in_use, "{tiles:?}");
        w.choose_quality(&offers.processes.last().unwrap().key.clone());
        let tiles = w.quality_tiles();
        assert!(tiles.len() == 3 && tiles[2].is_in_use, "{tiles:?}");
        assert!(tiles.is_sorted_by(|a, b| a.layer_height < b.layer_height));
    }

    #[test]
    fn the_tile_in_use_says_the_height_in_use_and_stays_in_its_place() {
        let mut w = workspace();
        w.set_setting(&Target::Print, "layer.height", Some("0.08"), None);
        let tiles = w.quality_tiles();
        assert_eq!(heights(&tiles), [0.16, 0.08, 0.24]);
        assert_eq!((tiles[1].was, tiles[1].is_changed, tiles[0].is_changed), (Some(0.2), true, false));
    }

    #[test]
    fn a_height_has_one_name_on_every_printer() {
        let name = |name: &str, height| quality_name(name, Some(height), 0.4);
        assert_eq!(name("Extra Fine", 0.08), "Extra fine");
        assert_eq!(name("High Quality", 0.16), "Optimal, high quality");
        assert_eq!(name("Strength", 0.2), "Strong", "one of the dials is called Strength");
        assert_eq!(height_word(0.3, 0.6), "Standard");
        for printer in ["rslicer:bambu/p1s", "rslicer:bambu/a1-mini", "rslicer:creality/k1"] {
            for tile in for_printer(printer).quality_tiles() {
                assert_eq!(tile.name, height_word(tile.layer_height.unwrap(), 0.4), "{printer}");
            }
        }
    }

    #[test]
    fn every_printer_has_a_tile_in_use() {
        for printer in
            ["rslicer:prusa/mk4s", "rslicer:creality/ender-3-v2", "rslicer:generic/klipper-printer"]
        {
            let tiles = for_printer(printer).quality_tiles();
            assert!((1..=3).contains(&tiles.len()) && tiles.iter().any(|tile| tile.is_in_use), "{printer}");
        }
    }
}
