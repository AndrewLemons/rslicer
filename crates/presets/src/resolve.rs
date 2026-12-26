//! From presets that extend each other to one value for each setting.

use std::borrow::Cow;
use std::sync::Arc;

use rslicer_config::enums::{NozzleFlow, NozzleMaterial};
use rslicer_config::{ConfigEnum, DynamicConfig, EnumValue, OptionId, Value};

use crate::facts::Facts;
use crate::libraries::{ChainError, Found};
use crate::names::{Kind, PresetKey};
use crate::preset::{Preset, Problem, Scope, Stated};

/// A preset and all it extends, loaded.
///
/// Settings apply from the root down. In each preset, `[settings]` come first, then every `[[when]]` that matches, in the
/// order of the file.
#[derive(Clone, Debug)]
pub struct Chain {
    /// The root first.
    links: Vec<Link>,
}

#[derive(Clone, Debug)]
struct Link {
    key: PresetKey,
    file: Arc<str>,
    preset: Arc<Preset>,
}

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin<'a> {
    pub preset: &'a PresetKey,
    pub file: &'a str,
    /// `None` if it is filled in from what is installed in the printer; then there is no line either.
    pub scope: Option<Scope>,
    pub line: u32,
    pub value: Cow<'a, Value>,
}

/// How a setting got its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Traced<'a> {
    pub id: OptionId,
    /// What stated the setting, in the order it was applied. The last one counts and replaced those before it.
    pub origins: Vec<Origin<'a>>,
}

impl<'a> Traced<'a> {
    /// What supplied the value.
    pub fn origin(&self) -> &Origin<'a> {
        self.origins.last().expect("a traced setting is stated somewhere")
    }

    /// What this replaced, the most recent first.
    pub fn replaced(&self) -> impl Iterator<Item = &Origin<'a>> {
        self.origins.iter().rev().skip(1)
    }
}

impl Chain {
    pub(crate) fn load(line: &[Found]) -> Result<Self, ChainError> {
        let load = |found: &Found| {
            let file = found.library.file_name(found.entry()).into();
            Ok(Link { key: found.key(), file, preset: found.load()? })
        };
        Ok(Self { links: line.iter().map(load).collect::<Result<_, ChainError>>()? })
    }

    /// The presets, the root first.
    pub fn presets(&self) -> impl DoubleEndedIterator<Item = (&PresetKey, &Preset)> {
        self.links.iter().map(|link| (&link.key, &*link.preset))
    }

    /// The part of the chain that ends with a preset: what others of it build on.
    pub fn up_to(&self, preset: &PresetKey) -> Option<Self> {
        let index = self.links.iter().position(|link| link.key == *preset)?;
        Some(Self { links: self.links[..=index].to_vec() })
    }

    /// What of the files could not be used.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &Problem)> {
        self.links.iter().flat_map(|link| link.preset.problems.iter().map(|problem| (&*link.file, problem)))
    }

    /// Whether each `[[when]]` table of the chain matches.
    fn matches(&self, facts: &Facts) -> Vec<bool> {
        let tables = self.links.iter().flat_map(|link| link.preset.when.iter().map(move |when| (link, when)));
        tables.map(|(link, when)| when.conditions.hold(facts, &link.key.library)).collect()
    }

    /// All statements that apply, in order.
    fn applied<'a>(&'a self, matches: &[bool]) -> impl Iterator<Item = (&'a Link, Scope, &'a Stated)> {
        let mut matches = matches.iter();
        self.links.iter().flat_map(move |link| {
            let when = link.preset.when.iter().enumerate();
            let when = when.zip(matches.by_ref()).filter(|(_, is_match)| **is_match);
            let scopes = when.map(|((index, when), _)| (Scope::When(index), &when.settings));
            // The tables are collected because the next link goes on with `matches`.
            let scopes: Vec<_> =
                std::iter::once((Scope::Always, &link.preset.settings)).chain(scopes).collect();
            let each = move |(scope, settings): (Scope, &'a Vec<Stated>)| {
                settings.iter().map(move |stated| (link, scope, stated))
            };
            scopes.into_iter().flat_map(each)
        })
    }

    /// Settings of a printer that say what is installed. Files do not state them.
    fn installed(&self, facts: &Facts) -> Vec<(OptionId, Value)> {
        fn word<E: ConfigEnum>(id: OptionId, word: &Option<String>) -> Option<(OptionId, Value)> {
            let value = EnumValue::from_name(E::INFO, word.as_deref()?)?;
            Some((id, Value::Enums([Some(value)].into())))
        }
        if self.links.last().is_none_or(|link| link.preset.kind() != Kind::Printer) {
            return Vec::new();
        }
        let [diameter, flow, material] = crate::options::DERIVED;
        let nozzle = facts.nozzle.map(|nozzle| (diameter, Value::Floats([Some(nozzle)].into())));
        let flow = word::<NozzleFlow>(flow, &facts.nozzle_flow);
        nozzle
            .into_iter()
            .chain(flow)
            .chain(word::<NozzleMaterial>(material, &facts.nozzle_material))
            .collect()
    }

    fn values(&self, matches: &[bool], installed: &[(OptionId, Value)]) -> DynamicConfig {
        let mut stated: Vec<_> = self.applied(matches).map(|(.., stated)| stated).collect();
        // The sort keeps the order of statements of the same setting.
        stated.sort_by_key(|stated| stated.id);
        let last = stated.chunk_by(|a, b| a.id == b.id).filter_map(|same| same.last());
        last.map(|stated| (stated.id, stated.value.clone())).chain(installed.iter().cloned()).collect()
    }

    /// The settings that the presets state for a printer, and for a printer itself also what its nozzle is. What none of
    /// them states is not in it.
    pub fn resolve(&self, facts: &Facts) -> DynamicConfig {
        self.values(&self.matches(facts), &self.installed(facts))
    }

    /// Resolves for several sets of facts, such as the nozzles or tools of a printer. Those that make no difference
    /// share their result.
    pub fn resolve_each<'f>(&self, facts: impl IntoIterator<Item = &'f Facts>) -> Vec<Arc<DynamicConfig>> {
        let mut known: Vec<((Vec<bool>, Vec<(OptionId, Value)>), Arc<DynamicConfig>)> = Vec::new();
        let resolve = |facts| {
            let key = (self.matches(facts), self.installed(facts));
            if let Some((_, values)) = known.iter().find(|(other, _)| *other == key) {
                return values.clone();
            }
            let values = Arc::new(self.values(&key.0, &key.1));
            known.push((key, values.clone()));
            values
        };
        facts.into_iter().map(resolve).collect()
    }

    /// Where every setting of [`resolve`](Self::resolve) comes from, sorted by id.
    pub fn trace(&self, facts: &Facts) -> Vec<Traced<'_>> {
        let matches = self.matches(facts);
        let mut applied: Vec<_> = self.applied(&matches).collect();
        applied.sort_by_key(|(.., stated)| stated.id);
        let mut traced: Vec<_> = applied
            .chunk_by(|(.., a), (.., b)| a.id == b.id)
            .map(|same| Traced {
                id: same[0].2.id,
                origins: same
                    .iter()
                    .map(|&(link, scope, stated)| Origin {
                        preset: &link.key,
                        file: &link.file,
                        scope: Some(scope),
                        line: stated.line,
                        value: Cow::Borrowed(&stated.value),
                    })
                    .collect(),
            })
            .collect();
        for (id, value) in self.installed(facts) {
            let Some(link) = self.links.last() else { break };
            let origin = Origin {
                preset: &link.key,
                file: &link.file,
                scope: None,
                line: 0,
                value: Cow::Owned(value),
            };
            match traced.binary_search_by_key(&id, |one| one.id) {
                Ok(index) => traced[index].origins.push(origin),
                Err(index) => traced.insert(index, Traced { id, origins: vec![origin] }),
            }
        }
        traced
    }
}
