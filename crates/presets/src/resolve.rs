//! From presets that extend each other to one value for each setting.

use std::sync::Arc;

use rslicer_config::{DynamicConfig, OptionId, Value};

use crate::facts::Facts;
use crate::libraries::{ChainError, Found};
use crate::names::PresetKey;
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
    pub scope: Scope,
    pub line: u32,
    pub value: &'a Value,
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

    fn values(&self, matches: &[bool]) -> DynamicConfig {
        let mut stated: Vec<_> = self.applied(matches).map(|(.., stated)| stated).collect();
        // The sort keeps the order of statements of the same setting.
        stated.sort_by_key(|stated| stated.id);
        let last = stated.chunk_by(|a, b| a.id == b.id).filter_map(|same| same.last());
        last.map(|stated| (stated.id, stated.value.clone())).collect()
    }

    /// The settings that the presets state for a printer. What none of them states is not in it.
    pub fn resolve(&self, facts: &Facts) -> DynamicConfig {
        self.values(&self.matches(facts))
    }

    /// Resolves for several sets of facts, such as the nozzles or tools of a printer. Those that make no difference
    /// share their result.
    pub fn resolve_each<'f>(&self, facts: impl IntoIterator<Item = &'f Facts>) -> Vec<Arc<DynamicConfig>> {
        let mut known: Vec<(Vec<bool>, Arc<DynamicConfig>)> = Vec::new();
        let resolve = |facts| {
            let matches = self.matches(facts);
            if let Some((_, values)) = known.iter().find(|(other, _)| *other == matches) {
                return values.clone();
            }
            let values = Arc::new(self.values(&matches));
            known.push((matches, values.clone()));
            values
        };
        facts.into_iter().map(resolve).collect()
    }

    /// Where every setting of [`resolve`](Self::resolve) comes from, sorted by id.
    pub fn trace(&self, facts: &Facts) -> Vec<Traced<'_>> {
        let matches = self.matches(facts);
        let mut applied: Vec<_> = self.applied(&matches).collect();
        applied.sort_by_key(|(.., stated)| stated.id);
        applied
            .chunk_by(|(.., a), (.., b)| a.id == b.id)
            .map(|same| Traced {
                id: same[0].2.id,
                origins: same
                    .iter()
                    .map(|&(link, scope, stated)| Origin {
                        preset: &link.key,
                        file: &link.file,
                        scope,
                        line: stated.line,
                        value: &stated.value,
                    })
                    .collect(),
            })
            .collect()
    }
}
