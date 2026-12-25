//! Which presets of Orca are the same thing: printer models, filament products and process qualities.

use std::collections::{BTreeMap, BTreeSet};

use super::corpus::{Corpus, Machine, Row, names_in};
use super::model::Flow;
use super::names::{Brand, Quality, slug, tidy, without_nozzle};
use super::report::{Deviation, Report};
use crate::kind::Kind;
use crate::library::Model;
use crate::pack::PackError;

/// A printer model of the new library.
pub struct Printer {
    pub brand: Brand,
    pub slug: String,
    pub name: String,
    /// Models that were one in Orca, with several presets for the same nozzle, share this.
    pub shared: Option<(String, String)>,
    pub members: Vec<Member>,
    /// Orca's models that it stands for, the first of which provides pictures and the like.
    pub models: Vec<Model<'static>>,
}

/// A preset of Orca for one nozzle of a printer.
pub struct Member {
    /// Position in [`Corpus::machines`].
    pub machine: usize,
    /// For presets that stand for a type of nozzle, while Orca's lists do not tell it apart from others.
    pub flow: Option<Flow>,
}

/// A filament or process of the new library.
pub struct Family {
    pub brand: Brand,
    pub slug: String,
    pub name: String,
    /// The presets of Orca, as positions in [`Corpus::rows`], with the machines on which each is offered.
    pub members: Vec<(usize, Vec<usize>)>,
    /// More presets of Orca that say the same as the members that are offered for the same machines.
    pub duplicates: Vec<(usize, Vec<usize>)>,
}

impl Printer {
    pub fn id(&self) -> String {
        format!("{}/{}", self.brand.slug, self.slug)
    }
}

impl Family {
    pub fn id(&self) -> String {
        format!("{}/{}", self.brand.slug, self.slug)
    }

    pub fn is_offered(&self, machine: usize) -> bool {
        self.members.iter().any(|(_, machines)| machines.contains(&machine))
    }
}

/// What the preset of a machine says about the type of its nozzle beyond Orca's lists.
fn named_flow(machine: &Machine) -> Option<Flow> {
    let (preset, model) = (machine.preset.name(), machine.preset.model()?.name());
    let is_high = machine.preset.variant().ends_with("HF")
        || model.ends_with(" HF")
        || preset.ends_with(" HS Nozzle")
        || preset.ends_with(" High-Speed nozzle");
    is_high.then_some(Flow::High)
}

/// What sets the preset apart from others for the same model and nozzle.
fn distinction(machine: &Machine, model: &str) -> String {
    let name = without_nozzle(machine.preset.name());
    let rest = name.strip_prefix(model).unwrap_or(&name);
    tidy(rest.trim_matches(|c: char| c.is_whitespace() || "-()".contains(c)))
}

pub fn printers(corpus: &Corpus, report: &mut Report) -> Vec<Printer> {
    let machines = &corpus.machines;
    let mut groups: BTreeMap<(String, String), (Vec<Member>, Vec<Model<'static>>)> = BTreeMap::new();
    let used: BTreeSet<_> =
        machines.iter().filter_map(|machine| Some(machine.preset.model()?.name())).collect();
    for (index, machine) in machines.iter().enumerate() {
        let vendor = machine.preset.vendor();
        let Some(mut model) = machine.preset.model() else { continue };
        // One preset states the model of its neighbour, whose name it does not have.
        let own = |m: &Model| !used.contains(m.name()) && machine.preset.name().starts_with(m.name());
        if let Some(better) = vendor.models().find(own) {
            report.note(Deviation::WrongModel, machine.preset.name());
            model = better;
        }
        // High-flow nozzles are a fact, not a printer.
        let name = model.name().strip_suffix(" HF");
        let name = name.filter(|name| vendor.models().any(|m| m.name() == *name)).unwrap_or(model.name());
        if name != model.name() {
            report.note(Deviation::FlowOfModel, machine.preset.name());
        }
        let group = groups.entry((vendor.id().to_owned(), name.to_owned())).or_default();
        group.0.push(Member { machine: index, flow: named_flow(machine) });
        if !group.1.iter().any(|m| m.name() == model.name()) {
            group.1.push(model);
        }
    }

    let mut printers = Vec::new();
    for ((vendor, name), (members, mut models)) in groups {
        models.sort_by_key(|model| (model.name() != name, model.name()));
        let brand = Brand::of(&vendor);
        // Hardened nozzles and nozzles of mixed sizes are no facts, and neither are the ways to use two print heads.
        let mut variants: BTreeMap<String, Vec<Member>> = BTreeMap::new();
        let mut taken: BTreeSet<(u32, Option<Flow>)> = BTreeSet::new();
        let mut members = members;
        members.sort_by_key(|member| {
            let name = machines[member.machine].preset.name();
            (name.len(), name)
        });
        for member in members {
            let machine = &machines[member.machine];
            let mixed = machine.nozzles.iter().any(|nozzle| *nozzle != machine.nozzles[0]);
            let distinction = if machine.preset.name().contains("Hardened Steel nozzle") {
                "Hardened Steel".to_owned()
            } else if mixed {
                let sizes: BTreeSet<_> = machine.nozzles.iter().collect();
                let sizes: Vec<_> =
                    sizes.into_iter().map(|size| (*size as f64 / 1000.0).to_string()).collect();
                sizes.join(" + ")
            } else if taken.insert((machine.nozzles[0], member.flow)) {
                String::new()
            } else {
                distinction(machine, &name)
            };
            variants.entry(distinction).or_default().push(member);
        }
        let shared = (variants.len() > 1).then(|| {
            let bare = tidy(brand.strip(&name));
            (format!("{}-common", slug(&bare)), bare)
        });
        for (distinction, members) in variants {
            let bare = tidy(brand.strip(&name));
            let name = if distinction.is_empty() { bare } else { format!("{bare} {distinction}") };
            if !distinction.is_empty() {
                report.note(Deviation::SplitPrinter, format!("{}/{}", brand.slug, slug(&name)));
            }
            printers.push(Printer {
                slug: slug(&name),
                brand: brand.clone(),
                name,
                shared: shared.clone(),
                members,
                models: models.clone(),
            });
        }
    }
    printers.sort_by_key(Printer::id);
    let mut ids = BTreeSet::new();
    for printer in &mut printers {
        printer.slug = unique(&mut ids, &printer.brand, &printer.slug, report);
    }
    printers
}

/// Makes an id unique by counting. Callers go through the presets in a fixed order.
fn unique(ids: &mut BTreeSet<String>, brand: &Brand, slug: &str, report: &mut Report) -> String {
    let mut candidate = slug.to_owned();
    for number in 2.. {
        if ids.insert(format!("{}/{candidate}", brand.slug)) {
            break;
        }
        candidate = format!("{slug}-{number}");
    }
    if candidate != slug {
        report.note(Deviation::IdCollision, format!("{}/{candidate}", brand.slug));
    }
    candidate
}

/// The name of a product or quality in Orca, up to the `@`, and who makes it.
fn title(row: &Row) -> (Brand, String, String) {
    let preset = row.preset;
    let alias = tidy(preset.alias());
    if preset.kind() == Kind::Process {
        let brand = Brand::of(preset.vendor().id());
        let quality = Quality::parse(brand.strip(&alias));
        return (brand, quality.slug(), quality.name);
    }
    let brand = Brand::of_filament(preset.brand(), &alias);
    let alias = without_nozzle(&alias);
    let mut words: Vec<_> = brand.strip(&alias).split(' ').collect();
    if preset.vendor().id() == "Snapmaker" && words.len() > 1 {
        // Here the printer comes before the `@`, and sometimes in place of it. Polymaker's "Dual" are colours.
        words.retain(|word| *word != "J1" && (*word != "Dual" || brand.slug != "snapmaker"));
    }
    let name = words.join(" ");
    (brand, slug(&name), name)
}

/// The part of a preset's name behind the `@`, as words.
fn suffix_words(name: &str) -> Vec<String> {
    let suffix = name.split_once('@').map_or("", |(_, suffix)| suffix);
    let words = suffix.split_whitespace().map(|word| word.trim_matches(['(', ')', ',', '-']));
    words.filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

/// Groups filaments or processes, and settles which preset applies where several of a family are offered.
pub fn families(corpus: &Corpus, kind: Kind, report: &mut Report) -> Result<Vec<Family>, PackError> {
    let rows = corpus.rows(kind);
    let mut offered: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    for (index, machine) in corpus.machines.iter().enumerate() {
        corpus.offered(machine, kind).iter().for_each(|row| offered[*row].push(index));
    }
    let defaults: BTreeSet<String> = {
        let mut names = BTreeSet::new();
        for machine in corpus.machines.iter().filter(|_| kind == Kind::Process) {
            names.extend(machine.preset.resolve()?.text(rslicer_config::keys::DEFAULT_PRINT_PROFILE));
        }
        names
    };

    let mut groups: BTreeMap<(String, String), (Brand, String, Vec<usize>)> = BTreeMap::new();
    let mut titles = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if kind == Kind::Process
            && row.preset.printers().is_none()
            && row.preset.printers_condition().is_empty()
        {
            // Nothing says which printer these are for, so Orca offers them for all of them. Their names say it.
            report.note(Deviation::ProcessForAll, row.preset.name());
            let size = suffix_words(row.preset.name()).iter().find_map(|word| word.parse::<f64>().ok());
            offered[index].retain(|machine| {
                let machine = &corpus.machines[*machine];
                machine.preset.vendor().key == row.preset.vendor().key
                    && size.is_none_or(|size| super::corpus::micrometres(size) == machine.nozzles[0])
            });
        }
        if offered[index].is_empty() {
            report.note(Deviation::NeverOffered, row.preset.name());
        }
        let (brand, slug, name) = title(row);
        let group = groups.entry((brand.slug.clone(), slug)).or_insert((brand, name.clone(), Vec::new()));
        group.2.push(index);
        titles.push(name);
    }

    let mut families = Vec::new();
    for ((_, slug), (brand, name, members)) in groups {
        if members.iter().any(|index| titles[*index] != name) {
            report.note(Deviation::Spelling, format!("{}/{slug}", brand.slug));
        }
        let mut duplicates = Vec::new();
        for (distinction, members) in
            settle(corpus, kind, members, &mut offered, &defaults, &mut duplicates, report)
        {
            let suffix = super::names::slug(&distinction);
            families.push(Family {
                brand: brand.clone(),
                slug: if suffix.is_empty() { slug.clone() } else { format!("{slug}-{suffix}") },
                name: if distinction.is_empty() { name.clone() } else { format!("{name} ({distinction})") },
                members: members.into_iter().map(|row| (row, offered[row].clone())).collect(),
                duplicates: std::mem::take(&mut duplicates),
            });
        }
    }
    families.sort_by_key(Family::id);
    let mut ids = BTreeSet::new();
    for family in &mut families {
        family.slug = unique(&mut ids, &family.brand, &family.slug, report);
    }
    Ok(families)
}

/// Splits a family until no machine has two presets of it. Returns what sets each part apart; the first has nothing.
fn settle(
    corpus: &Corpus,
    kind: Kind,
    mut members: Vec<usize>,
    offered: &mut [Vec<usize>],
    defaults: &BTreeSet<String>,
    duplicates: &mut Vec<(usize, Vec<usize>)>,
    report: &mut Report,
) -> Vec<(String, Vec<usize>)> {
    let rows = corpus.rows(kind);
    let name = |row: usize| rows[row].preset.name();
    // The narrower a preset, the better it knows the printer. Orca applies the same rule to filaments of its library.
    let narrow_first = |offered: &[Vec<usize>], row: &usize| {
        (offered[*row].len(), !defaults.contains(name(*row)), name(*row).len(), name(*row).to_owned())
    };
    members.sort_by_cached_key(|row| narrow_first(offered, row));
    let mut kept: Vec<usize> = Vec::new();
    let mut apart: Vec<(String, Vec<usize>)> = Vec::new();
    for row in members {
        let taken = |machine: &usize| kept.iter().any(|other| offered[*other].contains(machine));
        let (hidden, left): (Vec<_>, Vec<_>) = offered[row].iter().partition(|machine| taken(machine));
        if hidden.is_empty() {
            kept.push(row);
            continue;
        }
        let rivals: Vec<_> =
            kept.iter().copied().filter(|other| offered[*other].iter().any(|m| hidden.contains(m))).collect();
        if !left.is_empty() && rivals.iter().all(|other| offered[*other].len() < offered[row].len()) {
            report.note(Deviation::HiddenByNarrower, format!("{} by {}", name(row), name(rivals[0])));
            offered[row] = left;
            kept.push(row);
            continue;
        }
        let is_same = |machine: &usize| {
            let rival = rivals.iter().find(|other| offered[**other].contains(machine));
            rival.is_some_and(|rival| agree(corpus, kind, *rival, row, *machine))
        };
        if hidden.iter().all(is_same) {
            report.note(Deviation::Duplicate, format!("{} of {}", name(row), name(rivals[0])));
            duplicates.push((row, hidden));
            offered[row] = left;
            if !offered[row].is_empty() {
                kept.push(row);
            }
            continue;
        }
        // Both are made for exactly this printer: they are different things with one name.
        let known: BTreeSet<String> = {
            let machines = offered[row].iter().map(|machine| corpus.machines[*machine].preset.name());
            let words = machines.flat_map(|name| name.split_whitespace().map(str::to_owned));
            words.chain(rivals.iter().flat_map(|other| suffix_words(name(*other)))).collect()
        };
        let is_size = |word: &str| {
            let word = word.trim_end_matches("mm");
            word.eq_ignore_ascii_case("nozzle") || word.parse::<f64>().is_ok()
        };
        let mut words = suffix_words(name(row));
        words.retain(|word| !is_size(word));
        let mut distinction: Vec<_> = words.iter().filter(|word| !known.contains(*word)).cloned().collect();
        if distinction.is_empty() {
            let theirs = suffix_words(name(rivals[0]));
            words.retain(|word| !theirs.contains(word));
            distinction = words;
        }
        let distinction = if distinction.is_empty() { "Alternative".into() } else { distinction.join(" ") };
        report.note(Deviation::SplitFamily, format!("{} from {}", name(row), name(rivals[0])));
        let free = apart.iter_mut().find(|(other, rows)| {
            *other == distinction
                && !rows.iter().any(|other| offered[*other].iter().any(|m| offered[row].contains(m)))
        });
        match free {
            Some((_, rows)) => rows.push(row),
            None => apart.push((distinction, vec![row])),
        }
    }
    let mut parts = vec![(String::new(), kept)];
    parts.extend(apart);
    parts
}

/// Whether two presets give all settings the same values on a machine.
fn agree(corpus: &Corpus, kind: Kind, a: usize, b: usize, machine: usize) -> bool {
    let (a, b) = (&corpus.rows(kind)[a], &corpus.rows(kind)[b]);
    let machine = &corpus.machines[machine];
    machine.spots(kind).into_iter().all(|spot| {
        let (first, second) = (a.slot(machine, spot), b.slot(machine, spot));
        let mut options = corpus.options[kind as usize].iter().enumerate();
        options.all(|(i, id)| a.value(i, *id, first, spot) == b.value(i, *id, second, spot))
    })
}

/// The names in a list of Orca's printer presets that say which printers' G-code they can run.
pub fn runs_gcode_of(machine: &Machine) -> Result<Vec<String>, PackError> {
    Ok(names_in(&machine.preset.resolve()?, rslicer_config::keys::UPWARD_COMPATIBLE_MACHINE))
}
