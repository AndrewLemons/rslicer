//! The rules for the names of settings and choices, from docs/PRESETS.md.

use std::collections::{BTreeMap, BTreeSet};

use rslicer_config::template::Placeholder;
use rslicer_config::*;

fn settings() -> impl Iterator<Item = &'static OptionDef> {
    OptionId::all().filter(|id| id.is_setting()).map(OptionId::def)
}

fn is_word_like(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_lowercase())
        && text.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
        && !text.ends_with('_')
        && !text.contains("__")
}

#[test]
fn settings_have_a_group_and_a_name() {
    for def in settings() {
        let parts: Vec<_> = def.name.split('.').collect();
        assert!(matches!(parts.len(), 2 | 3), "{}: `{}` is not group.name", def.key, def.name);
        assert!(parts.iter().all(|part| is_word_like(part)), "{}: {}", def.key, def.name);
    }
    for id in OptionId::all().filter(|id| !id.is_setting()) {
        assert_eq!(id.name(), id.key());
        assert_eq!(OptionId::from_name(id.name()), None);
    }
}

#[test]
fn a_name_means_one_setting_for_each_kind_of_preset() {
    let mut own = BTreeSet::new();
    for id in OptionId::all().filter(|id| id.is_setting()) {
        let def = id.def();
        match def.overrides {
            None => {
                assert!(own.insert(def.name), "{} is there twice", def.name);
                assert_eq!(OptionId::from_name(def.name), Some(id));
            }
            Some(base) => {
                assert_eq!(def.name, base.name());
                assert_eq!(base.def().overridden_by, Some(id));
                assert!(def.presets == Presets::FILAMENT && !base.is_in(PresetKind::Filament), "{id}");
                assert_eq!(
                    std::mem::discriminant(&def.kind),
                    std::mem::discriminant(&base.def().kind),
                    "{id}"
                );
            }
        }
        for kind in PresetKind::ALL.into_iter().filter(|kind| def.presets.contains(kind.presets())) {
            assert_eq!(OptionId::from_name_in(kind, def.name), Some(id), "{kind}");
        }
    }
    let count: usize = PresetKind::ALL.iter().map(|kind| kind.settings().count()).sum();
    let stored = settings().filter(|def| PresetKind::ALL.iter().any(|k| def.presets.contains(k.presets())));
    assert_eq!(count, stored.count());
}

/// `[settings.speed] bridge = 25` leaves no room for `[settings.speed.bridge]`.
#[test]
fn no_setting_is_also_a_group() {
    let names: BTreeSet<_> = settings().map(|def| def.name).collect();
    for name in &names {
        for (dot, _) in name.match_indices('.') {
            assert!(!names.contains(&name[..dot]), "{} is a setting and the group of {name}", &name[..dot]);
        }
    }
}

#[test]
fn each_concept_has_one_word() {
    const INSTEAD: &[(&str, &str)] = &[
        ("accel", "acceleration"),
        ("colour", "color"),
        ("damp", "damping"),
        ("decel", "deceleration"),
        ("dia", "diameter"),
        ("dist", "distance"),
        ("elefant", "elephant"),
        ("enable", "<feature>.enabled"),
        ("external", "outer"),
        ("fibre", "fiber"),
        ("freq", "frequency"),
        ("infills", "infill"),
        ("init", "first_layer"),
        ("initial", "first_layer"),
        ("maximal", "max"),
        ("maximum", "max"),
        ("minimal", "min"),
        ("minimum", "min"),
        ("mmu", "multi_material"),
        ("num", "count"),
        ("nums", "count"),
        ("perimeter", "wall"),
        ("perimeters", "wall"),
        ("pos", "position"),
        ("prev", "previous"),
        ("temp", "temperature"),
        ("toolchange", "tool_change"),
        ("vol", "volume"),
        ("wiping", "purge"),
        // The kinds are said by the file.
        ("machine", "nothing"),
        ("printer", "nothing (but in notes.printer)"),
        // Negations.
        ("disable", "what is there if it is on"),
        ("dont", "what is done instead"),
        ("no", "what is there instead"),
        ("not", "what is there instead"),
        ("without", "what is there instead"),
    ];
    for def in settings().filter(|def| !def.name.starts_with("notes.")) {
        for word in def.name.split(['.', '_']) {
            let better = INSTEAD.iter().find(|(banned, _)| *banned == word).map(|(_, better)| better);
            assert_eq!(better, None, "{}", def.name);
        }
        for phrase in ["wipe_tower", "layer_first"] {
            assert!(!def.name.contains(phrase), "{}", def.name);
        }
        let group = def.name.split('.').next().unwrap();
        assert!(!["filament", "process", "print"].contains(&group), "{}: groups are no kinds", def.name);
        for part in def.name.split('.') {
            let mut words = part.split('_').skip(1);
            assert!(!words.any(|word| ["min", "max"].contains(&word)), "{}: min and max go first", def.name);
        }
    }
}

#[test]
fn placeholders_and_settings_do_not_mix() {
    let names: BTreeSet<_> = settings().map(|def| def.name).collect();
    for placeholder in Placeholder::all() {
        // The dot also keeps apart what is added later.
        assert!(!placeholder.name.contains('.') && !names.contains(placeholder.name), "{}", placeholder.name);
    }
}

#[test]
fn choices_have_plain_names() {
    let mut enums = BTreeMap::new();
    for id in OptionId::all() {
        if let Kind::Enum(info) = id.def().kind {
            enums.insert(info.type_name, info);
        }
    }
    for info in enums.values() {
        assert_eq!(info.names.len(), info.canonical.len());
        for (i, name) in info.canonical.iter().enumerate() {
            let is_percentage = name.strip_suffix('%').is_some_and(|n| n.parse::<u8>().is_ok());
            // `3dprinteros` is a brand.
            let is_fine = is_word_like(name) || is_percentage || info.type_name == "HostType";
            assert!(is_fine, "{}: {name}", info.type_name);
            assert_eq!(
                info.index_of_canonical(name),
                Some(i as u8),
                "{}: {name} is there twice",
                info.type_name
            );
        }
    }
    assert_eq!(enums::BedType::TexturedPei.canonical(), "textured_pei");
    assert_eq!(enums::SupportType::from_canonical("tree_auto"), Some(enums::SupportType::TreeAuto));
    assert_eq!(enums::SupportType::from_canonical("tree(auto)"), None);
}
