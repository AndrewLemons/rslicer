//! The language of custom G-code, file names and compatibility conditions.
//!
//! ```text
//! M104 S[nozzle_temperature]                  ; the value for the current filament
//! {if layer_num > 0}G1 Z{layer_z + 0.2}{endif}
//! {local n = max(0, 5 - layer_num); n * 2}
//! ```
//!
//! Text is copied; `{...}` holds statements, separated by semicolons, whose values are printed; `[name]` is an older
//! way to print a variable. A [`Template`] is compiled once and can then be rendered any number of times.
//!
//! A setting has two names here. `{retraction.length[0]}` and `[layer.height]` use [ours](crate::OptionDef::name), with the dot
//! as part of the name and no blanks around it; `{retraction_length[0]}` and `[layer_height]` use
//! [Orca's](crate::OptionDef::orca), which will always work. Both mean the same value, but a choice is spelled the way the
//! setting is: `{if bed.type == "textured_pei"}` or `{if curr_bed_type == "Textured PEI Plate"}`. Lists of choices, which
//! give the number of the choice under Orca's name, give its spelling as well under ours. A setting of the printer that
//! filaments can override has the value for the current filament under either name; what the filament itself says is
//! `filament.retraction.length` or `filament_retraction_length`. Variables that templates make for themselves have no dots.
//!
//! Templates that come from Orca's files are changed to our names with [`to_our_names`], and those that go into such files back
//! with [`to_orca_names`].
//!
//! Names are looked up in the [`Vars`] of an [`Env`], where configs stand next to [`Variables`] that only exist while
//! slicing, such as `layer_z`.
//!
//! Orca: PlaceholderParser.cpp

mod eval;
mod parse;
mod placeholders;
mod rename;
mod vars;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use fancy_regex::Regex;

use crate::option::{Kind, OptionId};

pub use eval::{Env, Session};
pub use placeholders::{Placeholder, PlaceholderGroup};
pub use rename::{to_orca_names, to_our_names};
pub(crate) use rename::{value_for_orca, value_from_orca};
pub use vars::{Variables, Vars};

/// A template or condition is malformed, or fails for the values it was given.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct TemplateError {
    pub message: String,
    /// Counted from one.
    pub line: usize,
    /// In characters, counted from zero.
    pub column: usize,
    /// The line of the template that the error is in.
    pub excerpt: String,
}

impl fmt::Display for TemplateError {
    /// Orca's dialogs look for an excerpt followed by a line with a caret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Parsing error at line {}: {}", self.line, self.message)?;
        writeln!(f, "{}", self.excerpt)?;
        writeln!(f, "{:1$}^", "", self.column)
    }
}

/// A compiled template.
#[derive(Clone, Debug)]
pub struct Template {
    source: Arc<str>,
    nodes: Vec<Node>,
}

impl Template {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        let nodes = parse::template(source).map_err(|fault| fault.locate(source))?;
        Ok(Self { source: source.into(), nodes })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Fills in the template.
    pub fn render(&self, env: Env) -> Result<String, TemplateError> {
        eval::render(&self.source, &self.nodes, env).map_err(|fault| fault.locate(&self.source))
    }
}

/// A compiled boolean expression, as in `compatible_printers_condition`.
#[derive(Clone, Debug)]
pub struct Condition {
    source: Arc<str>,
    expr: Expr,
}

impl Condition {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        let expr = parse::condition(source).map_err(|fault| fault.locate(source))?;
        Ok(Self { source: source.into(), expr })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Orca: PlaceholderParser::evaluate_boolean_expression
    pub fn evaluate(&self, vars: &[&dyn Vars]) -> Result<bool, TemplateError> {
        eval::condition(&self.expr, vars).map_err(|fault| fault.locate(&self.source))
    }
}

/// Compiled templates by their text, for callers that get the same text again and again.
#[derive(Debug, Default)]
pub struct TemplateCache {
    templates: Mutex<HashMap<Arc<str>, Arc<Template>>>,
}

impl TemplateCache {
    pub fn get(&self, source: &str) -> Result<Arc<Template>, TemplateError> {
        let lock = || self.templates.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(template) = lock().get(source) {
            return Ok(template.clone());
        }
        let template = Arc::new(Template::parse(source)?);
        lock().insert(template.source.clone(), template.clone());
        Ok(template)
    }
}

/// A range of bytes in the source.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
}

impl fmt::Debug for Span {
    /// Syntax trees say what a template means, wherever that is.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("_")
    }
}

impl Span {
    fn to(self, other: Span) -> Self {
        Self { start: self.start, end: other.end }
    }
}

/// An error at a place in the source.
#[derive(Debug)]
struct Fault {
    at: usize,
    message: std::borrow::Cow<'static, str>,
}

impl Fault {
    fn new(at: usize, message: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Self { at, message: message.into() }
    }

    fn locate(self, source: &str) -> TemplateError {
        let before = &source[..source.floor_char_boundary(self.at)];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        TemplateError {
            message: self.message.into_owned(),
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count(),
            excerpt: source[line_start..].lines().next().unwrap_or_default().to_owned(),
        }
    }
}

/// An identifier. If it names an option, its id saves looking up the text.
#[derive(Clone)]
struct Name {
    /// For options that Orca has its name, whichever the template uses, because that is what [`Vars`] know.
    text: Arc<str>,
    id: Option<OptionId>,
    /// Whether the template uses our own name, and expects our own spellings of choices.
    is_ours: bool,
    span: Span,
}

impl fmt::Debug for Name {
    /// The two names of a setting mean the same unless it is a choice.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_choice = self.id.is_some_and(|id| matches!(id.def().kind, Kind::Enum(_)));
        write!(f, "{}{}", self.text, if self.is_ours && is_choice { " in our words" } else { "" })
    }
}

impl Name {
    fn new(text: &str, span: Span) -> Self {
        let ours = OptionId::from_name(text).or_else(|| OptionId::from_path(text));
        let id = ours.or_else(|| OptionId::from_orca_name(text));
        Self {
            text: id.and_then(OptionId::orca_name).unwrap_or(text).into(),
            id,
            is_ours: ours.is_some(),
            span,
        }
    }
}

#[derive(Clone, Debug)]
struct Reference {
    name: Name,
    index: Option<Box<Expr>>,
}

#[derive(Clone, Debug)]
enum Node {
    Text(Span),
    Print(Expr),
    /// `[name]` or `[name[index]]`.
    Legacy {
        name: Name,
        index: Option<Name>,
    },
    Assign {
        target: Reference,
        value: Assigned,
    },
    Declare {
        global: bool,
        name: Name,
        value: Assigned,
    },
    /// Conditions with their branches; `{else}` has none.
    If(Vec<(Option<Expr>, Vec<Node>)>),
}

#[derive(Clone, Debug)]
enum Assigned {
    Expr(Expr),
    /// `(1, 2, 3)`
    List(Vec<Expr>, Span),
    /// `repeat(count, value)`
    Repeat(Expr, Expr),
}

#[derive(Clone, Debug)]
struct Expr {
    span: Span,
    /// Longest path to a leaf. It is limited, because evaluation recurses.
    height: u16,
    kind: ExprKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binary {
    Or,
    And,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

#[derive(Clone, Copy, Debug)]
enum Rounding {
    Truncate,
    Nearest,
    Up,
    Down,
}

/// A regular expression, or what is wrong with it: that only matters if it is used.
type Pattern = Result<Box<Regex>, SharedFault>;

/// A [`Fault`] that can be reported more than once.
#[derive(Clone, Debug)]
struct SharedFault {
    at: usize,
    message: Arc<str>,
}

impl From<&SharedFault> for Fault {
    fn from(fault: &SharedFault) -> Self {
        Fault::new(fault.at, fault.message.to_string())
    }
}

#[derive(Clone, Debug)]
enum OneOf {
    Text(Expr),
    /// `~ expression`: a regular expression that is computed.
    Computed(Expr),
    Pattern(Pattern),
}

#[derive(Clone, Debug)]
enum ExprKind {
    Bool(bool),
    Int(i32),
    Float(f64),
    Str(Result<Arc<str>, SharedFault>),
    Variable(Reference),
    Negate(Box<Expr>),
    Not(Box<Expr>),
    /// Parentheses and unary plus, which only widen the span.
    Same(Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Matches {
        text: Box<Expr>,
        pattern: Pattern,
        negate: bool,
    },
    Ternary(Box<[Expr; 3]>),
    MinMax {
        max: bool,
        args: Box<[Expr; 2]>,
    },
    Random(Box<[Expr; 2]>),
    Digits {
        zeros: bool,
        value: Box<Expr>,
        width: Box<Expr>,
        decimals: Option<Box<Expr>>,
    },
    Round(Rounding, Box<Expr>),
    FilamentChange(Box<Expr>),
    RegexReplace {
        text: Box<Expr>,
        pattern: Pattern,
        replacement: Box<Expr>,
    },
    IsNil(Reference),
    IsEmpty(Reference),
    Size(Reference),
    OneOf(Box<Expr>, Vec<OneOf>),
    InterpolateTable(Box<Expr>, Vec<(Expr, Expr)>),
}
