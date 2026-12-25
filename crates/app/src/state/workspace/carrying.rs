//! Takes the user's changes along to another preset.

use rslicer_config::variants::{Columns, Table};
use rslicer_config::{Lookup, OptionId, Source, Value};
use rslicer_presets::Choice;

/// Why a change, or a part of it, does not come along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    /// It was for a nozzle that the other preset has no values for.
    NoNozzle,
    /// The other preset has the same value for some of the nozzles. In a list nothing tells that value from the preset's
    /// own, so the preset after that will not get it.
    AlreadySo,
}

/// Carries changes over to another preset. Returns the options of which something is left behind.
#[must_use]
pub(super) fn carry_over(old: &Choice, new: &mut Choice) -> Vec<(OptionId, Left)> {
    let mut left = Vec::new();
    for (id, value) in old.edits.iter() {
        let Translated { value, is_complete, is_told_apart } = translated(id, value, old, new);
        let is_taken = value.is_none_or(|value| {
            let is_taken = new.set(id, value.clone()).is_ok();
            // The other preset may happen to have the same. It is still what the user wants, also in the preset after that.
            is_taken && (new.edits.contains(id) || !is_told_apart || new.edits.set_value(id, value).is_ok())
        });
        if !is_complete || !is_taken {
            left.push((id, Left::NoNozzle));
        }
        if !is_told_apart {
            left.push((id, Left::AlreadySo));
        }
    }
    left
}

/// A changed value as another preset would store it.
struct Translated {
    value: Option<Value>,
    /// Whether that is all of the change.
    is_complete: bool,
    /// Whether [`carry_over`] can still see in it what the user changed. See [`Left::AlreadySo`].
    is_told_apart: bool,
}

fn translated(id: OptionId, value: &Value, old: &Choice, new: &Choice) -> Translated {
    let whole =
        |value: Option<Value>| Translated { is_complete: value.is_some(), value, is_told_apart: true };
    let saved = [old, new].map(|choice| choice.preset.config.value(id));
    let [Some(before), Some(theirs)] = saved else { return whole(None) };
    let (Some(len), Some(their_len), Some(_)) = (value.list_len(), theirs.list_len(), id.def().per) else {
        return whole(Some(value.clone()));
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
        let all = value.select(0..their_len.max(1));
        let same = (0..their_len).filter(|i| at(&all, *i) == at(theirs, *i)).count();
        return Translated { is_told_apart: same == 0 || same == their_len, ..whole(Some(all)) };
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
    let (mut found, mut same) = (0, 0);
    for i in &changed {
        if let Some(to) = place(*i).filter(|to| *to < their_len) {
            slots[to] = Source::This(*i);
            found += 1;
            same += usize::from(at(value, *i) == at(theirs, to));
        }
    }
    let merged = (found > 0).then(|| value.assemble(theirs, slots)).flatten();
    Translated {
        value: merged,
        is_complete: found == changed.len(),
        // If all of the list is the user's and as in the preset, `is_same` finds it again.
        is_told_apart: same == 0 || (same == found && found == their_len),
    }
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

    /// What becomes of a change, and whether something has no place.
    fn after(id: OptionId, change: &str, mut old: Choice, mut new: Choice) -> (String, bool) {
        old.edits.set_text(id, change).unwrap();
        let left = carry_over(&old, &mut new);
        let is_lost = left.contains(&(id, Left::NoNozzle));
        (rslicer_config::text::format_value(new.value(id).unwrap()), is_lost)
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
    fn a_nozzle_that_cannot_be_told_from_the_preset_is_reported() {
        let left = |change: &str, theirs: &str| {
            let mut old = preset(FLOW, "0.95,0.96", TWO, None);
            old.edits.set_text(FLOW, change).unwrap();
            let mut new = preset(FLOW, theirs, TWO, None);
            let left = carry_over(&old, &mut new);
            (rslicer_config::text::format_value(new.value(FLOW).unwrap()), new.is_modified(), left)
        };
        let told = vec![(FLOW, Left::AlreadySo)];
        assert_eq!(left("0.92,0.91", "0.98,0.91"), ("0.92,0.91".into(), true, told.clone()));
        assert_eq!(left("0.91,0.91", "0.98,0.91"), ("0.91,0.91".into(), true, told.clone()));
        // The other value is the preset's, and must not become one of the user's.
        assert_eq!(left("0.95,0.91", "0.98,0.91"), ("0.98,0.91".into(), false, told));
        assert_eq!(left("0.92,0.91", "0.92,0.91"), ("0.92,0.91".into(), true, vec![]));
        // Both reasons at once.
        let mut old = preset(SPEED, "10,20,30,40", &format!("{TWO};{TWO}"), Some("1,1,2,2"));
        old.edits.set_text(SPEED, "10,50,30,60").unwrap();
        let both = carry_over(&old, &mut preset(SPEED, "200,50", TWO, Some("1,1")));
        assert_eq!(both, [(SPEED, Left::NoNozzle), (SPEED, Left::AlreadySo)]);
        assert_eq!(left("0.92,0.91", "0.97,0.98"), ("0.92,0.91".into(), true, vec![]));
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
