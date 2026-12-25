//! Takes the user's changes along to another preset.

use rslicer_config::variants::{Columns, Table};
use rslicer_config::{Lookup, OptionId, Source, Value};
use rslicer_presets::Choice;

/// Carries changes over to another preset. Returns the options of which something had to stay behind, because it was meant
/// for a nozzle that the other preset has no values for.
#[must_use]
pub(super) fn carry_over(old: &Choice, new: &mut Choice) -> Vec<OptionId> {
    let mut lost = Vec::new();
    for (id, value) in old.edits.iter() {
        let (value, is_complete) = translated(id, value, old, new);
        let is_taken = value.is_none_or(|value| {
            let is_taken = new.set(id, value.clone()).is_ok();
            // The other preset may happen to have the same. It is still what the user wants, also in the preset after that.
            is_taken && (new.edits.contains(id) || new.edits.set_value(id, value).is_ok())
        });
        if !is_complete || !is_taken {
            lost.push(id);
        }
    }
    lost
}

/// A changed value as the other preset would store it, and whether that is all of the change.
fn translated(id: OptionId, value: &Value, old: &Choice, new: &Choice) -> (Option<Value>, bool) {
    let saved = [old, new].map(|choice| choice.preset.config.value(id));
    let [Some(before), Some(theirs)] = saved else { return (None, false) };
    let (Some(len), Some(their_len), Some(_)) = (value.list_len(), theirs.list_len(), id.def().per) else {
        return (Some(value.clone()), true);
    };
    let table = Table::of(id).map(|(table, _)| table);
    let [from, to] = [old, new].map(|choice| table.map(|t| Columns::of(choice, t)).unwrap_or_default());
    let len = len.max(from.len());
    let at = |list: &Value, i: usize| list.select([i]);
    // A change that says the same as the preset is there because the user wanted it in one before.
    let is_same = value == before;
    let changed: Vec<usize> = (0..len).filter(|i| is_same || at(value, *i) != at(before, *i)).collect();
    if changed.len() == len && (1..len).all(|i| at(value, i) == at(value, 0)) {
        // One value for all nozzles.
        return (Some(value.select(0..their_len.max(1))), true);
    }
    // Otherwise each value goes to the same nozzle. The rest of the list came from the old preset, not from the user.
    let their_len = their_len.max(to.len());
    let place = |i: usize| match (from.names.get(i), to.names.is_empty()) {
        // A filament does not say which extruder it is in.
        (Some(name), false) => {
            to.exact(from.ids.get(i).copied().filter(|_| table != Some(Table::Filament)), name)
        }
        (None, true) => Some(i),
        _ => None,
    };
    let mut slots: Vec<Source> = (0..their_len).map(Source::Other).collect();
    let mut found = 0;
    for i in &changed {
        if let Some(slot) = place(*i).and_then(|to| slots.get_mut(to)) {
            *slot = Source::This(*i);
            found += 1;
        }
    }
    let merged = (found > 0).then(|| value.assemble(theirs, slots)).flatten();
    (merged, found == changed.len())
}

#[cfg(test)]
mod tests {
    use rslicer_config::keys;
    use rslicer_presets::{Kind, Preset};

    use super::*;

    const FLOW: OptionId = keys::FILAMENT_FLOW_RATIO.id;
    const SPEED: OptionId = keys::OUTER_WALL_SPEED.id;

    /// A preset with a value for each nozzle: `variants` as in the file, for a process with the extruders they are for.
    fn preset(id: OptionId, values: &str, variants: &str, extruders: Option<&str>) -> Choice {
        let kind = if extruders.is_some() { Kind::Process } else { Kind::Filament };
        let mut preset = Preset::default(kind);
        let mut set = |id, text: &str| preset.config.set_text(id, text).unwrap();
        set(id, values);
        match extruders {
            Some(ids) => {
                set(keys::PRINT_EXTRUDER_ID.id, ids);
                set(keys::PRINT_EXTRUDER_VARIANT.id, variants);
            }
            None => set(keys::FILAMENT_EXTRUDER_VARIANT.id, variants),
        }
        preset.into()
    }

    /// What becomes of a change, and whether something is lost.
    fn after(id: OptionId, change: &str, mut old: Choice, mut new: Choice) -> (String, bool) {
        old.edits.set_text(id, change).unwrap();
        let lost = carry_over(&old, &mut new);
        (rslicer_config::text::format_value(new.value(id).unwrap()), !lost.is_empty())
    }

    const ONE: &str = "Direct Drive Standard";
    const TWO: &str = "Direct Drive Standard;Direct Drive High Flow";
    const SWAPPED: &str = "Direct Drive High Flow;Direct Drive Standard";

    #[test]
    fn one_value_for_all_nozzles_stays_one() {
        let (one, two) = (preset(FLOW, "0.95", ONE, None), preset(FLOW, "0.97,0.98", TWO, None));
        assert_eq!(after(FLOW, "0.91", one.clone(), two.clone()), ("0.91,0.91".into(), false));
        assert_eq!(after(FLOW, "0.91,0.91", two, one), ("0.91".into(), false));
    }

    #[test]
    fn a_change_survives_a_preset_that_has_the_same_value() {
        let presets = [("0.98", ONE), ("0.91,0.91", TWO), ("0.95", ONE)];
        let mut at = preset(FLOW, "0.97", ONE, None);
        at.edits.set_text(FLOW, "0.91").unwrap();
        for (values, variants) in presets {
            let mut next = preset(FLOW, values, variants, None);
            assert_eq!(carry_over(&at, &mut next), []);
            assert!(next.edits.contains(FLOW), "{values}");
            at = next;
        }
        assert_eq!(rslicer_config::text::format_value(at.value(FLOW).unwrap()), "0.91");
    }

    #[test]
    fn values_go_to_the_same_nozzle() {
        let two = preset(FLOW, "0.95,0.96", TWO, None);
        let swapped = preset(FLOW, "0.97,0.98", SWAPPED, None);
        // The value that the user left alone is that of the new preset.
        assert_eq!(after(FLOW, "0.95,0.91", two.clone(), swapped.clone()), ("0.91,0.98".into(), false));
        assert_eq!(after(FLOW, "0.92,0.91", two, swapped), ("0.91,0.92".into(), false));
        // A preset can have one value for several nozzles.
        let short = preset(SPEED, "100", TWO, Some("1,1"));
        let long = preset(SPEED, "200,300", TWO, Some("1,1"));
        assert_eq!(after(SPEED, "200,50", long, short), ("100,50".into(), false));
    }

    #[test]
    fn extruders_are_told_apart() {
        let single = preset(SPEED, "200,300", TWO, Some("1,1"));
        let double = preset(SPEED, "10,20,30,40", &format!("{TWO};{TWO}"), Some("1,1,2,2"));
        assert_eq!(after(SPEED, "200,50", single.clone(), double.clone()), ("10,50,30,40".into(), false));
        assert_eq!(after(SPEED, "10,20,30,50", double, single), ("200,300".into(), true));
    }

    #[test]
    fn what_has_no_place_is_reported() {
        let (one, two) = (preset(FLOW, "0.97", ONE, None), preset(FLOW, "0.95,0.96", TWO, None));
        assert_eq!(after(FLOW, "0.95,0.91", two.clone(), one.clone()), ("0.97".into(), true));
        assert_eq!(after(FLOW, "0.92,0.91", two, one), ("0.92".into(), true), "half of it fits");
    }
}
