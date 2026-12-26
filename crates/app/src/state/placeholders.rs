//! What G-code can refer to, for the list beside the editor.

use rslicer_config::OptionId;
use rslicer_config::template::{Placeholder, PlaceholderGroup};
use rslicer_ui::fuzzy;

#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub name: &'static str,
    /// What stands in its place in the end.
    pub about: String,
}

/// The placeholders of the template in a setting that match what somebody looks for. Those about its occasion come first, and
/// without a search the settings are left out: there are hundreds.
pub fn placeholders(template: OptionId, query: &str) -> Vec<Known> {
    let query = query.trim();
    let mut own: Vec<&Placeholder> = Placeholder::in_template(template)
        .filter(|one| one.group != PlaceholderGroup::Undocumented)
        .collect();
    own.sort_by_key(|one| (one.group != PlaceholderGroup::Event, one.name));
    let own = own.into_iter().map(|one| {
        let about = if one.tooltip.is_empty() { one.label } else { one.tooltip };
        Known { name: one.name, about: about.to_owned() }
    });
    if query.is_empty() {
        return own.collect();
    }
    let settings = super::catalogue::catalogue().settings.iter().map(|setting| Known {
        name: setting.name,
        about: if setting.tip.is_empty() { setting.title.clone() } else { setting.tip.to_owned() },
    });
    let mut found: Vec<(i32, Known)> = own
        .chain(settings)
        .filter_map(|one| Some((fuzzy::score_with(query, one.name, "")?, one)))
        .collect();
    found.sort_by_key(|(score, one)| (-score, one.name));
    found.dedup_by_key(|(_, one)| one.name);
    found.into_iter().map(|(_, one)| one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn those_of_the_occasion_come_first() {
        let template = |name: &str| OptionId::from_name(name).unwrap();
        let change = super::super::catalogue::catalogue()
            .settings
            .iter()
            .find(|one| Placeholder::in_template(one.id).any(|two| two.group == PlaceholderGroup::Event))
            .unwrap();
        let of_event = |name: &str| {
            Placeholder::in_template(change.id).any(|one| one.name == name && one.group == PlaceholderGroup::Event)
        };
        let all = placeholders(change.id, "");
        assert!(of_event(all[0].name) && !of_event(all.last().unwrap().name));
        let found = placeholders(template("wall.loops"), "layer_height");
        assert!(found.iter().any(|one| one.name.contains("layer_height")), "{found:?}");
        assert!(placeholders(change.id, "unobtainium").is_empty());
    }
}
