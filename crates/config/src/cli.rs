//! Orca's command line: print settings, and options that say what to do with them.

use std::collections::BTreeMap;

use crate::dynamic::{DynamicConfig, Lookup};
use crate::option::{Choice, Kind, OptionId};
use crate::text;
use crate::value::{EnumValue, List, Source, Value};

/// What a command-line option is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CliGroup {
    /// Produces output.
    Action,
    /// Changes the models before slicing.
    Transform,
    Misc,
}

/// A command-line option that is not a print setting.
#[derive(Debug)]
pub struct CliOption {
    pub key: &'static str,
    pub group: CliGroup,
    /// The names to use after the dashes.
    pub names: &'static [&'static str],
    pub kind: Kind,
    pub is_list: bool,
    default: &'static [&'static str],
    pub label: &'static str,
    pub tooltip: &'static str,
    pub unit: &'static str,
    /// What the help shows as the value.
    pub params: &'static str,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub choices: &'static [Choice],
}

impl CliOption {
    /// All options, in the order for the help.
    pub fn all() -> &'static [CliOption] {
        &CLI_OPTIONS
    }

    pub fn from_key(key: &str) -> Option<&'static CliOption> {
        CLI_OPTIONS.iter().find(|o| o.key == key)
    }

    /// The value when the option is not given; `None` for options without one.
    pub fn default_value(&self) -> Option<Value> {
        if self.default.is_empty() {
            return None;
        }
        let separator = if matches!(self.kind, Kind::String) { ";" } else { "," };
        text::parse_typed(self.kind, self.is_list, false, &self.default.join(separator))
    }
}

/// A command line, taken apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandLine {
    /// Print settings.
    pub settings: DynamicConfig,
    /// The values of the [`CliOption`]s by key.
    pub options: BTreeMap<&'static str, Value>,
    /// The keys of `settings` and `options` in the order they were given: transformations apply in this order.
    pub order: Vec<&'static str>,
    /// Arguments that are not options: the files to load.
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    #[error("Invalid option --{0}")]
    UnknownOption(String),
    #[error("Need values for option --{0}")]
    MissingValue(String),
    #[error("Invalid value for option --{name}: `{value}`")]
    InvalidValue { name: String, value: String },
}

impl CommandLine {
    /// Reads the arguments that follow the program's name.
    ///
    /// Settings go by our name, as in `--layer.height 0.2`, or by Orca's, as in `--layer-height 0.2`. With our name, choices
    /// have our spelling. Options are `--name value` or `--name=value`, with one dash or two. Flags are on without a value and never take
    /// the next argument. Repeating an option for a list appends to it. After `--` everything is a file.
    ///
    /// Orca: Config.cpp::DynamicConfig::read_cli
    pub fn parse<S: Into<String>>(args: impl IntoIterator<Item = S>) -> Result<Self, CliError> {
        let mut out = Self::default();
        let mut args = args.into_iter().map(Into::into);
        let mut only_files = false;
        while let Some(arg) = args.next() {
            if only_files || !arg.starts_with('-') {
                out.files.push(arg);
                continue;
            }
            if arg == "--" {
                only_files = true;
                continue;
            }
            if cfg!(target_os = "macos") && arg.starts_with("-psn_") {
                // The process number that macOS passes to applications started from the Finder.
                continue;
            }
            let option = arg.strip_prefix("--").unwrap_or(&arg[1..]);
            let (name, given) = option.split_once('=').unwrap_or((option, ""));
            let target = Target::find(name).ok_or_else(|| CliError::UnknownOption(name.to_owned()))?;
            let is_flag = matches!(target.kind, Kind::Bool);
            let mut text = given.to_owned();
            if text.is_empty() && !is_flag {
                text = args.next().ok_or_else(|| CliError::MissingValue(name.to_owned()))?;
            }
            let value = target
                .parse(&text)
                .ok_or_else(|| CliError::InvalidValue { name: name.to_owned(), value: text.clone() })?;
            out.add(&target, value);
        }
        Ok(out)
    }

    /// The value of a [`CliOption`], if it was given.
    pub fn option(&self, key: &str) -> Option<&Value> {
        self.options.get(key)
    }

    /// Whether the flag `key` was given and not turned off.
    pub fn flag(&self, key: &str) -> bool {
        self.option(key) == Some(&Value::Bool(true))
    }

    fn add(&mut self, target: &Target, value: Value) {
        let old = match target.setting {
            Some(id) => self.settings.value(id),
            None => self.options.get(target.key),
        };
        let value = match old {
            None => {
                self.order.push(target.key);
                value
            }
            Some(old) => {
                let slots = |v: &Value| 0..v.list_len().unwrap_or(0);
                old.assemble(&value, slots(old).map(Source::This).chain(slots(&value).map(Source::Other)))
                    .unwrap_or(value)
            }
        };
        match target.setting {
            Some(id) => self.settings.insert(id, value),
            None => drop(self.options.insert(target.key, value)),
        }
    }
}

/// What a name on the command line stands for.
struct Target {
    key: &'static str,
    /// `None` for [`CliOption`]s.
    setting: Option<OptionId>,
    kind: Kind,
    is_list: bool,
    nullable: bool,
    /// Whether this is our name for a setting.
    is_ours: bool,
}

impl Target {
    fn find(name: &str) -> Option<Self> {
        if let Some(o) = CLI_OPTIONS.iter().find(|o| o.names.contains(&name)) {
            return Some(Self {
                key: o.key,
                setting: None,
                kind: o.kind,
                is_list: o.is_list,
                nullable: false,
                is_ours: false,
            });
        }
        let ours = OptionId::from_name(name).filter(|id| id.def().cli);
        // Underscores never occur in names on the command line, so that each option has one spelling.
        let by_key = OptionId::from_key(&name.replace('-', "_")).filter(|_| !name.contains('_'));
        let id = ours
            .or_else(|| by_key.filter(|id| id.def().cli))
            .or_else(|| OptionId::all().find(|id| id.def().cli_names().any(|n| n == name)))?;
        let def = id.def();
        Some(Self {
            key: def.key,
            setting: Some(id),
            kind: def.kind,
            is_list: def.is_list,
            nullable: def.nullable,
            is_ours: ours.is_some(),
        })
    }

    fn parse(&self, text: &str) -> Option<Value> {
        match self.kind {
            // Unescaping is up to the shell.
            Kind::String if !self.is_list => return Some(text.into()),
            Kind::Bool if text.is_empty() && self.is_list => {
                return Some(Value::Bools(List::One(Some(true))));
            }
            Kind::Bool if text.is_empty() => return Some(true.into()),
            Kind::Bool => {
                let items: Vec<_> = text.split(',').map(|t| flag_digit(t.trim())).collect();
                return text::parse_typed(self.kind, self.is_list, self.nullable, &items.join(","));
            }
            Kind::Enum(info) if self.is_ours => {
                let choice = |text: &str| EnumValue::from_canonical(info, text.trim());
                return if self.is_list {
                    let choices =
                        text.split(',').map(|text| choice(text).map(Some)).collect::<Option<Vec<_>>>()?;
                    Some(Value::Enums(choices.into()))
                } else {
                    choice(text).map(Value::Enum)
                };
            }
            _ => {}
        }
        text::parse_typed(self.kind, self.is_list, self.nullable, text)
    }
}

/// Files only have `0` and `1`; scripts write flags in many ways.
fn flag_digit(text: &str) -> &str {
    let is = |names: [&str; 4]| names.iter().any(|name| text.eq_ignore_ascii_case(name));
    if is(["true", "yes", "on", "enabled"]) {
        "1"
    } else if is(["false", "no", "off", "disabled"]) {
        "0"
    } else {
        text
    }
}

include!(concat!(env!("OUT_DIR"), "/cli.rs"));
