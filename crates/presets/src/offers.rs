//! What goes with a printer: lists to choose from, what a new project begins with, and what is closest on another printer.

use rslicer_config::{DynamicConfig, Lookup, OptionId, Value, keys};

use crate::compose::{ComposeError, Place};
use crate::edits::Slots;
use crate::facts::{Facts, contains_diameter};
use crate::favorites::Favorites;
use crate::libraries::{ChainError, Found, Libraries};
use crate::names::{Kind, PresetKey, Reference};
use crate::options::DERIVED;
use crate::own::OwnLibrary;
use crate::preset::PrinterSection;
use crate::setup::{Choice, PrinterInUse, Setup};

/// Layer heights this close to each other, in mm, are the same.
const SAME_HEIGHT: f64 = 5e-4;

/// The filaments and processes for a printer in use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offers {
    /// By name.
    pub brands: Vec<Brand>,
    /// The thinnest layers first.
    pub processes: Vec<ProcessOffer>,
    /// The filaments to show first: favorites, and then those used last. They are in [`brands`](Self::brands) too.
    pub first_filaments: Vec<PresetKey>,
    /// The same for processes.
    pub first_processes: Vec<PresetKey>,
}

/// The filaments of a maker.
#[derive(Clone, Debug, PartialEq)]
pub struct Brand {
    /// Empty if the presets do not say.
    pub name: String,
    /// By name.
    pub materials: Vec<Material>,
}

/// The filaments of a maker that are made of the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    /// `PLA`, `PETG` and so on; empty if the presets do not say.
    pub name: String,
    /// By name.
    pub filaments: Vec<FilamentOffer>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilamentOffer {
    pub key: PresetKey,
    pub name: String,
    pub brand: String,
    pub material: String,
    /// Made for this printer or its family, not for printers in general.
    pub is_tuned: bool,
    /// A new project begins with it.
    pub is_default: bool,
    /// The printer's maker suggests it to new owners.
    pub is_starter: bool,
    /// One of the user's own.
    pub is_own: bool,
    pub is_favorite: bool,
    /// Its place among those used last; 0 is the latest.
    pub recent: Option<usize>,
    /// The tools it can be printed with, counted from 1.
    pub tools: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessOffer {
    pub key: PresetKey,
    pub name: String,
    /// In mm.
    pub layer_height: Option<f64>,
    /// From the library that has the model, and made for it.
    pub is_makers: bool,
    /// A new project begins with it.
    pub is_default: bool,
    /// One of the user's own.
    pub is_own: bool,
    pub is_favorite: bool,
    /// Its place among those used last; 0 is the latest.
    pub recent: Option<usize>,
}

/// One of the choices of a [`Setup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Process,
    /// Counted from 0.
    Filament(usize),
    /// What the project sets for itself, which is no preset.
    Project,
}

/// What became of a setup on another printer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapted {
    pub replaced: Vec<Replaced>,
    /// Unsaved changes that mean nothing for what is chosen now.
    pub dropped: Vec<DroppedEdit>,
    /// Filaments that were added for tools without one, counted from 0.
    pub added: Vec<usize>,
}

/// A preset that is not offered for the printer.
#[derive(Clone, Debug, PartialEq)]
pub struct Replaced {
    pub slot: Slot,
    /// With all changes that were not saved.
    pub old: Choice,
    pub new: PresetKey,
    pub likeness: Likeness,
}

/// How close a replacement is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Likeness {
    /// Another material or layer height.
    Different,
    /// The same material or layer height.
    Similar,
    /// A version of the same preset: one extends the other or stands in for it.
    Related,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DroppedEdit {
    pub slot: Slot,
    pub id: OptionId,
    pub value: Value,
}

#[derive(Debug, thiserror::Error)]
pub enum OfferError {
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error(transparent)]
    Compose(#[from] ComposeError),
    #[error("no {kind} is offered for `{printer}` with what is installed")]
    Nothing { kind: Kind, printer: PresetKey },
}

/// A printer in use with what decides about offers.
struct Printer<'a> {
    libraries: &'a Libraries,
    key: PresetKey,
    facts: Vec<Facts>,
    section: PrinterSection,
}

impl Libraries {
    fn in_use(&self, printer: &PrinterInUse) -> Result<Printer<'_>, ChainError> {
        let facts = self.facts_in_use(printer)?;
        let missing = || ChainError::Missing { kind: Kind::Printer, key: printer.preset.clone(), by: None };
        let found = self.find(Kind::Printer, &printer.preset).ok_or_else(missing)?;
        let section = self.printer(found, facts.first().unwrap_or(&Facts::default()))?;
        Ok(Printer { libraries: self, key: found.key(), facts, section })
    }

    /// What to offer for a printer. Some filaments are only offered with certain processes. With `favorites`, the offers have
    /// the user's marks.
    pub fn offers_for(
        &self,
        printer: &PrinterInUse,
        process: Option<&PresetKey>,
        favorites: Option<&Favorites>,
    ) -> Result<Offers, ChainError> {
        let printer = self.in_use(printer)?;
        let mut offers = Offers { processes: printer.processes(), ..Offers::default() };
        let mut filaments = printer.filaments(process);
        if let Some(favorites) = favorites {
            let marks = Marks::new(self, favorites, Kind::Process);
            for one in &mut offers.processes {
                (one.is_favorite, one.recent) = marks.of(&one.key);
            }
            let all = offers.processes.iter().map(|one| (&one.key, &*one.name, one.is_favorite, one.recent));
            offers.first_processes = first(all);
            let marks = Marks::new(self, favorites, Kind::Filament);
            for one in &mut filaments {
                (one.is_favorite, one.recent) = marks.of(&one.key);
            }
            let all = filaments.iter().map(|one| (&one.key, &*one.name, one.is_favorite, one.recent));
            offers.first_filaments = first(all);
        }
        let order =
            |one: &FilamentOffer| [&one.brand, &one.material, &one.name].map(|text| text.to_lowercase());
        filaments.sort_by_cached_key(order);
        for filament in filaments {
            let is_same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
            if offers.brands.last().is_none_or(|brand| !is_same(&brand.name, &filament.brand)) {
                offers.brands.push(Brand { name: filament.brand.clone(), materials: Vec::new() });
            }
            let Some(brand) = offers.brands.last_mut() else { continue };
            match brand.materials.last_mut().filter(|one| is_same(&one.name, &filament.material)) {
                Some(material) => material.filaments.push(filament),
                None => {
                    let name = filament.material.clone();
                    brand.materials.push(Material { name, filaments: vec![filament] });
                }
            }
        }
        Ok(offers)
    }

    /// What a new project for a printer begins with: what its maker suggests, or else something usual.
    pub fn start(&self, printer: PrinterInUse) -> Result<Setup, OfferError> {
        let in_use = self.in_use(&printer)?;
        let process = in_use.pick_process(None, None)?.0;
        let slots = in_use.least_filaments(&printer)?;
        let filaments = in_use.filaments(Some(&process));
        let filaments: Vec<_> = (0..slots)
            .map(|slot| Ok(in_use.pick_filament(&filaments, None, slot)?.0.into()))
            .collect::<Result<_, OfferError>>()?;
        Ok(Setup { printer, process: process.into(), filaments, project: DynamicConfig::new() })
    }

    /// Changes the printer of a setup, or what is installed in it. What is still offered stays, the rest is replaced by what is
    /// closest. Changes that were not saved go along as far as they still mean something. Nothing changes if this fails.
    pub fn adapt(&self, setup: &mut Setup, printer: PrinterInUse) -> Result<Adapted, OfferError> {
        let in_use = self.in_use(&printer)?;
        // The old printer may be gone.
        let before = self.facts_in_use(&setup.printer).unwrap_or_default();
        let mut new = Setup { printer, ..setup.clone() };
        let mut adapted = Adapted::default();

        let processes = in_use.processes();
        let is_same_process =
            processes.iter().any(|one| self.is_same(Kind::Process, &one.key, &new.process.preset));
        if !is_same_process {
            let (key, likeness) = in_use.pick_process(Some(&setup.process), before.first())?;
            let old = std::mem::replace(&mut new.process.preset, key.clone());
            let old = Choice { preset: old, edits: setup.process.edits.clone() };
            adapted.replaced.push(Replaced { slot: Slot::Process, old, new: key, likeness });
        }
        let filaments = in_use.filaments(Some(&new.process.preset));
        for (index, choice) in new.filaments.iter_mut().enumerate() {
            if filaments.iter().any(|one| self.is_same(Kind::Filament, &one.key, &choice.preset)) {
                continue;
            }
            let (key, likeness) = in_use.pick_filament(&filaments, Some(choice), index)?;
            let old = choice.clone();
            choice.preset = key.clone();
            let slot = Slot::Filament(index);
            if likeness == Likeness::Different {
                // What was tried out for one material is wrong for another.
                let edits = std::mem::take(&mut choice.edits);
                let edits = edits.iter().map(|(id, value)| DroppedEdit { slot, id, value: value.clone() });
                adapted.dropped.extend(edits);
            }
            adapted.replaced.push(Replaced { slot, old, new: key, likeness });
        }
        for index in new.filaments.len()..in_use.least_filaments(&new.printer)? {
            let filament = match new.filaments.last() {
                Some(last) => last.clone(),
                None => in_use.pick_filament(&filaments, None, index)?.0.into(),
            };
            new.filaments.push(filament);
            adapted.added.push(index);
        }

        let nozzles = |facts: &[Facts]| facts.iter().filter_map(|facts| facts.nozzle).collect::<Vec<_>>();
        let (old_nozzles, new_nozzles) = (nozzles(&before), nozzles(&in_use.facts));
        let has_other_nozzle = !new_nozzles.iter().all(|one| contains_diameter(&old_nozzles, *one));
        if has_other_nozzle {
            // Lines and layers are made for a nozzle.
            new.process.edits.retain(|id, value| {
                let is_kept = !id.def().is_nozzle_sized;
                if !is_kept {
                    adapted.dropped.push(DroppedEdit { slot: Slot::Process, id, value: value.clone() });
                }
                is_kept
            });
        }
        // What the project says is installed was in the old printer.
        new.project.retain(|id, value| {
            let is_kept = !DERIVED.contains(&id);
            if !is_kept {
                adapted.dropped.push(DroppedEdit { slot: Slot::Project, id, value: value.clone() });
            }
            is_kept
        });
        self.carry_edits(setup, &mut new, &mut adapted)?;
        *setup = new;
        Ok(adapted)
    }

    /// Gives lists in changes the elements that the tools and nozzles of the new printer need.
    fn carry_edits(&self, old: &Setup, new: &mut Setup, adapted: &mut Adapted) -> Result<(), OfferError> {
        let facts = |places: Vec<Place>| places.into_iter().map(|place| place.facts).collect::<Vec<_>>();
        let slots = |setup: &Setup| {
            let (printer, filaments) = self.places(setup)?;
            Ok::<_, ComposeError>((facts(printer), filaments.into_iter().map(facts).collect::<Vec<_>>()))
        };
        let after = slots(new)?;
        let before = match slots(old) {
            Ok(before) if before == after => return Ok(()),
            Ok(before) => before,
            Err(error) => {
                tracing::warn!("what lists were for is not known any more: {error}");
                Default::default()
            }
        };
        // New filaments are copies of the last one.
        let last = before.1.len().saturating_sub(1);
        let sources: Vec<_> = (0..after.1.len()).map(|index| index.min(last)).collect();
        let mut carry = |edits: &mut DynamicConfig, slot: Slot, of: &dyn Fn(OptionId) -> (Slots, Slots)| {
            for (id, value) in std::mem::take(edits).iter() {
                let (before, after) = of(id);
                let sources = if id.is_in(Kind::Filament) && slot == Slot::Project { &*sources } else { &[] };
                let carried = before.carry(id, value, &after, sources);
                match carried.map(|value| edits.set_value(id, value)) {
                    Some(Ok(())) => {}
                    _ => adapted.dropped.push(DroppedEdit { slot, id, value: value.clone() }),
                }
            }
        };
        let of_tools =
            |_| (Slots::new(Kind::Process, before.0.clone()), Slots::new(Kind::Process, after.0.clone()));
        carry(&mut new.process.edits, Slot::Process, &of_tools);
        for (index, choice) in new.filaments.iter_mut().enumerate() {
            let old = before.1.get(sources[index]).cloned().unwrap_or_default();
            let of = |_| {
                (Slots::new(Kind::Filament, old.clone()), Slots::new(Kind::Filament, after.1[index].clone()))
            };
            carry(&mut choice.edits, Slot::Filament(index), &of);
        }
        let of = |id: OptionId| match id.is_in(Kind::Filament) {
            true => (Slots::of_filaments(&before.1), Slots::of_filaments(&after.1)),
            false => of_tools(id),
        };
        // Settings that only projects have are filled in when the project is composed.
        let is_of_preset = |id: OptionId| Kind::ALL.iter().any(|kind| id.is_in(*kind));
        let mut rest = new.project.clone();
        rest.retain(|id, _| !is_of_preset(id));
        new.project.retain(|id, _| is_of_preset(id));
        carry(&mut new.project, Slot::Project, &of);
        new.project.apply(&rest);
        Ok(())
    }

    /// Whether two keys mean the same preset, which can have had another id.
    pub(crate) fn is_same(&self, kind: Kind, a: &PresetKey, b: &PresetKey) -> bool {
        a == b || matches!((self.find(kind, a), self.find(kind, b)), (Some(a), Some(b)) if a.is(b))
    }

    /// Whether one of two presets extends the other or stands in for it.
    fn is_related(&self, a: Found, b: Found) -> bool {
        let is_above = |a: Found, b: Found| {
            self.ancestry(b).is_ok_and(|line| {
                line.iter().any(|one| {
                    let other = one.entry().replaces.as_ref();
                    let other =
                        other.and_then(|other| self.find(b.entry().kind(), &other.within(one.library.id())));
                    one.is(a) || other.is_some_and(|other| other.is(a))
                })
            })
        };
        is_above(a, b) || is_above(b, a)
    }
}

/// The user's favorites and latest presets of a kind, by the ids they have now.
struct Marks {
    favorites: Vec<PresetKey>,
    recent: Vec<PresetKey>,
}

impl Marks {
    fn new(libraries: &Libraries, favorites: &Favorites, kind: Kind) -> Self {
        let now = |key: PresetKey| libraries.find(kind, &key).map_or(key, |found| found.key());
        Self {
            favorites: favorites.marked(kind).map(now).collect(),
            recent: favorites.recent(kind).map(now).collect(),
        }
    }

    fn of(&self, key: &PresetKey) -> (bool, Option<usize>) {
        (self.favorites.contains(key), self.recent.iter().position(|one| one == key))
    }
}

/// Favorites by name, and then what was used last.
fn first<'a>(offers: impl Iterator<Item = (&'a PresetKey, &'a str, bool, Option<usize>)>) -> Vec<PresetKey> {
    let mut marked: Vec<_> =
        offers.filter(|(.., is_favorite, recent)| *is_favorite || recent.is_some()).collect();
    marked.sort_by_cached_key(|(_, name, is_favorite, recent)| {
        if *is_favorite { (0, 0, name.to_lowercase()) } else { (1, recent.unwrap_or(0), String::new()) }
    });
    marked.into_iter().map(|(key, ..)| key.clone()).collect()
}

impl Printer<'_> {
    /// How many filaments a project needs at least: one for each nozzle.
    fn least_filaments(&self, printer: &PrinterInUse) -> Result<usize, ChainError> {
        let facts = self.facts.first().cloned().unwrap_or_default();
        Ok(if self.libraries.needs_one_filament(printer, &facts)? { 1 } else { self.facts.len().max(1) })
    }

    /// Whether a preset is made for this very printer or what it extends.
    fn is_tuned(&self, found: Found, facts: &Facts) -> bool {
        let Ok((offers, home)) = self.libraries.offers(found) else { return false };
        offers.iter().any(|table| !table.printer.is_empty() && table.hold(facts, home))
    }

    fn is_named(&self, kind: Kind, one: &Reference, key: &PresetKey) -> bool {
        // The references of a resolved section name their libraries.
        self.libraries.is_same(kind, &one.within(&self.key.library), key)
    }

    fn processes(&self) -> Vec<ProcessOffer> {
        // The library of the model, for the user's own printers.
        let is_own = |library: &crate::LibraryId| *library == OwnLibrary::id();
        let names = self.facts.first().map(|facts| facts.printer.as_slice()).unwrap_or_default();
        let maker = names.iter().map(|key| &key.library).find(|library| !is_own(library));
        let mut offers: Vec<ProcessOffer> = Vec::new();
        for facts in &self.facts {
            for found in self.libraries.offered(Kind::Process, facts) {
                let key = found.key();
                if offers.iter().any(|offer| offer.key == key) {
                    continue;
                }
                let default = self.section.default.process.as_ref();
                offers.push(ProcessOffer {
                    name: found.entry().name.to_string(),
                    layer_height: self.layer_height(&key, facts),
                    is_makers: maker == Some(&key.library) && self.is_tuned(found, facts),
                    is_default: default.is_some_and(|one| self.is_named(Kind::Process, one, &key)),
                    is_own: is_own(&key.library),
                    is_favorite: false,
                    recent: None,
                    key,
                });
            }
        }
        offers.sort_by(|a, b| {
            let height = |offer: &ProcessOffer| offer.layer_height.unwrap_or(f64::INFINITY);
            height(a).total_cmp(&height(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        offers
    }

    fn layer_height(&self, process: &PresetKey, facts: &Facts) -> Option<f64> {
        let chain = self.libraries.chain(Kind::Process, process);
        let chain = chain.inspect_err(|error| tracing::warn!("{error}")).ok()?;
        chain.resolve(facts).get(keys::LAYER_HEIGHT)
    }

    fn filaments(&self, process: Option<&PresetKey>) -> Vec<FilamentOffer> {
        let named = |list: &Option<Vec<Reference>>| -> Vec<Found> {
            let keys = list.iter().flatten().map(|one| one.within(&self.key.library));
            keys.filter_map(|key| self.libraries.find(Kind::Filament, &key)).collect()
        };
        let default = named(&self.section.default.filaments);
        let starters = named(&self.section.starter_filaments);
        let mut offers: Vec<FilamentOffer> = Vec::new();
        for (tool, facts) in (1..).zip(&self.facts) {
            let facts = process.and_then(|key| self.libraries.with_process(facts.clone(), key).ok());
            let facts = facts.unwrap_or_else(|| self.facts[tool as usize - 1].clone());
            for found in self.libraries.offered(Kind::Filament, &facts) {
                let key = found.key();
                if let Some(offer) = offers.iter_mut().find(|offer| offer.key == key) {
                    offer.tools.push(tool);
                    continue;
                }
                let Ok(summary) = self.libraries.summary(found) else { continue };
                let is_in = |list: &[Found]| list.iter().any(|one| one.is(found));
                offers.push(FilamentOffer {
                    name: found.entry().name.to_string(),
                    brand: summary.shown.brand.map(Into::into).unwrap_or_default(),
                    material: summary.shown.material.map(Into::into).unwrap_or_default(),
                    is_tuned: self.is_tuned(found, &facts),
                    is_default: is_in(&default),
                    is_starter: is_in(&starters),
                    is_own: key.library == OwnLibrary::id(),
                    is_favorite: false,
                    recent: None,
                    tools: vec![tool],
                    key,
                });
            }
        }
        offers
    }

    /// `before` is what was in use with the old process.
    fn pick_process(
        &self,
        old: Option<&Choice>,
        before: Option<&Facts>,
    ) -> Result<(PresetKey, Likeness), OfferError> {
        let offers = self.processes();
        let old_found = old.and_then(|old| self.libraries.find(Kind::Process, &old.preset));
        // For a new project, half of the nozzle is usual.
        let nozzle = self.facts.first().and_then(|facts| facts.nozzle).unwrap_or(0.4);
        let old_height = old.and_then(|old| {
            let shown = || self.libraries.summary(old_found?).ok()?.shown.layer_height;
            old.edits.get(keys::LAYER_HEIGHT).or_else(shown)
        });
        // A larger nozzle makes higher layers of the same quality.
        let scale =
            before.and_then(|facts| facts.nozzle).filter(|old| *old > 0.0).map_or(1.0, |old| nozzle / old);
        let wanted = old_height.map_or(nozzle / 2.0, |height| height * scale);
        let distance = |offer: &ProcessOffer| {
            let height = offer.layer_height.unwrap_or(f64::INFINITY);
            // In steps, so that rounding does not decide.
            ((height - wanted).abs() / SAME_HEIGHT).round()
        };
        let is_related = |offer: &ProcessOffer| {
            let found = self.libraries.find(Kind::Process, &offer.key);
            old_found.zip(found).is_some_and(|(old, new)| self.libraries.is_related(old, new))
        };
        let name = old_found.map(|old| old.entry().name.to_lowercase());
        let has_name = |offer: &ProcessOffer| name.as_deref() == Some(&*offer.name.to_lowercase());
        let best = offers.iter().min_by(|a, b| {
            let rank = |one: &ProcessOffer| {
                // The suggestion decides at the start, and between equals later. The user's own are never a surprise.
                let is_suggested = old.is_none() && one.is_default;
                let first = !is_suggested && (old.is_none() || !is_related(one));
                (first, distance(one), !has_name(one), !one.is_default, !one.is_makers, one.is_own)
            };
            let (a, b) = (rank(a), rank(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then((a.2, a.3, a.4, a.5).cmp(&(b.2, b.3, b.4, b.5)))
        });
        let best = best.ok_or_else(|| self.nothing(Kind::Process))?;
        let likeness = match () {
            () if is_related(best) => Likeness::Related,
            () if old_height.is_some() && distance(best) == 0.0 => Likeness::Similar,
            () => Likeness::Different,
        };
        Ok((best.key.clone(), likeness))
    }

    fn pick_filament(
        &self,
        offers: &[FilamentOffer],
        old: Option<&Choice>,
        slot: usize,
    ) -> Result<(PresetKey, Likeness), OfferError> {
        let old_found = old.and_then(|old| self.libraries.find(Kind::Filament, &old.preset));
        let shown = old_found.and_then(|old| self.libraries.summary(old).ok()).map(|all| all.shown);
        let shown = shown.unwrap_or_default();
        let old_material = shown.material.as_deref();
        let material = old_material.unwrap_or("PLA");
        let family =
            |material: &str| material.split(['-', ' ', '+']).next().unwrap_or_default().to_uppercase();
        let is_similar = |offer: &FilamentOffer| offer.material.eq_ignore_ascii_case(material);
        let is_related = |offer: &FilamentOffer| {
            let found = self.libraries.find(Kind::Filament, &offer.key);
            old_found.zip(found).is_some_and(|(old, new)| self.libraries.is_related(old, new))
        };
        let defaults = self.section.default.filaments.as_deref().unwrap_or_default();
        let default = defaults.get(slot).or(defaults.first());
        let is_default =
            |offer: &FilamentOffer| default.is_some_and(|one| self.is_named(Kind::Filament, one, &offer.key));
        // Slots stand for tools until the user says otherwise.
        let tool = slot as u32 + 1;
        let has_brand = |offer: &FilamentOffer| shown.brand.as_deref() == Some(&*offer.brand);
        let best = offers.iter().min_by_key(|one| {
            (
                old.is_some() || !is_default(one),
                self.facts.len() > 1 && !one.tools.contains(&tool),
                !is_similar(one),
                family(&one.material) != family(material),
                !is_related(one),
                !has_brand(one),
                !is_default(one),
                !one.is_tuned,
                one.is_own,
                &one.name,
            )
        });
        let best = best.ok_or_else(|| self.nothing(Kind::Filament))?;
        let likeness = match () {
            () if old_material.is_none() || !is_similar(best) => Likeness::Different,
            () if is_related(best) => Likeness::Related,
            () => Likeness::Similar,
        };
        Ok((best.key.clone(), likeness))
    }

    fn nothing(&self, kind: Kind) -> OfferError {
        OfferError::Nothing { kind, printer: self.key.clone() }
    }
}
