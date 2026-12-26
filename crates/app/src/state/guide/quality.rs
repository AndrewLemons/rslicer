//! The presets for quality that stand next to each other as tiles: the one in use and what is a bit finer and coarser.

use rslicer_config::{Lookup, keys};
use rslicer_presets::{PresetKey, ProcessOffer};

use crate::state::catalogue::Scope;
use crate::state::workspace::Workspace;

#[derive(Clone, PartialEq, Debug)]
pub struct QualityTile {
    pub key: PresetKey,
    pub name: String,
    /// Of the preset, in mm.
    pub layer_height: Option<f64>,
    pub is_in_use: bool,
    /// The project has settings of its own on top of it.
    pub is_changed: bool,
}

impl Workspace {
    /// At most three, the finest first, with the one in use among them.
    pub fn quality_tiles(&mut self) -> Vec<QualityTile> {
        let Some(key) = self.key(Scope::Print, 0).cloned() else { return Vec::new() };
        let offers = self.offers();
        let saved = self.presets().saved(Scope::Print, 0);
        let in_use = QualityTile {
            name: self.preset_name(Scope::Print, 0),
            layer_height: saved.and_then(|saved| saved.get(keys::LAYER_HEIGHT)),
            is_in_use: true,
            is_changed: self.change_count(Scope::Print, 0) > 0,
            key,
        };
        around(in_use, &offers.processes)
    }
}

/// The tile in use between its neighbors. Many printers have several presets for a layer height: each height counts once.
fn around(in_use: QualityTile, offers: &[ProcessOffer]) -> Vec<QualityTile> {
    let Some(height) = in_use.layer_height else { return vec![in_use] };
    // In whole micrometers, so that heights can be compared.
    let micrometers = |height: f64| (height * 1000.0).round() as i64;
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
    fn a_changed_layer_height_moves_no_tile() {
        let mut w = workspace();
        let before = w.quality_tiles();
        w.set_setting(&Target::Print, "layer.height", Some("0.08"), None);
        let after = w.quality_tiles();
        assert_eq!(heights(&before), heights(&after));
        assert!(after[1].is_changed && !after[0].is_changed);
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
