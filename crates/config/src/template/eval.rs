//! Running a syntax tree.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use fancy_regex::Regex;

use super::parse::compile;
use super::{
    Assigned, Binary, Expr, ExprKind, Fault, Name, Node, OneOf, Pattern, Reference, Rounding, Span,
    Variables, Vars,
};
use crate::keys;
use crate::option::{Kind, OptionId};
use crate::text;
use crate::value::{EnumValue, FloatOrPercent, List, Value};

/// What a template can use.
#[derive(Default)]
pub struct Env<'a> {
    /// Read-only variables; the first set that has a name decides.
    pub vars: &'a [&'a dyn Vars],
    /// Variables that templates read and change, for the caller to use afterwards.
    pub outputs: Option<&'a mut Variables>,
    /// State shared between templates. Without it there are no global variables and no random numbers.
    pub session: Option<&'a mut Session>,
    /// The current filament. Lists without an index give its value.
    pub filament: usize,
    /// Reports unknown names in branches that are not taken as well, to check a template as a whole.
    pub check_all_branches: bool,
}

/// What templates pass on to later ones.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub globals: Variables,
    /// Global variables whose declaration was skipped, for [`Env::check_all_branches`].
    skipped_globals: BTreeSet<Arc<str>>,
    random: u64,
    /// What the templates made and wrote so far, in bytes.
    spent: u64,
}

impl Session {
    /// `seed` determines all random numbers.
    pub fn new(seed: u64) -> Self {
        Self { random: seed, ..Self::default() }
    }

    /// SplitMix64.
    fn next_random(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

const NOT_NUMERIC: &str = "Not a numeric type.";
const NOT_BOOLEAN: &str = "Not a boolean expression";
const NO_VARIABLE: &str = "Not a variable name";
const NO_LEGACY_VARIABLE: &str = "Variable does not exist";
const EMPTY_LIST: &str = "Indexing an empty vector variable";
const UNSET_ELEMENT: &str = "Trying to reference an undefined (nil) element of vector of optional values";
const LIST_AS_SCALAR: &str = "Referencing a vector variable when scalar is expected";
const LIST_TO_SCALAR: &str = "Cannot assign a vector value to a scalar variable.";
const RIGHT_NOT_NUMERIC: &str = "Right side is not a numeric expression";
const RIGHT_NOT_BOOLEAN: &str = "Right side is not a boolean expression";
const DEFERRED: &str = "This value is known only after the G-code is generated. \
    It can be printed, but not used in a calculation or a comparison.";

/// The text that a template may make, copy, search and write, in bytes. Templates come with projects of strangers, and a few
/// letters can double a text again and again. There are no loops, so this also limits the time.
const MAX_WORK: usize = 16 << 20;

/// The same for all templates of a print together, since most of them run again on every layer.
const MAX_SESSION_WORK: u64 = 2 << 30;

/// What a match of a regular expression costs besides its text, and an element of a list.
const MATCH_WORK: usize = 256;
const ELEMENT_WORK: usize = 8;

/// What compiling a regular expression costs besides its text. A short one can be as large as any.
const COMPILE_WORK: usize = 64 << 10;

/// The longest text to search with regular expressions, which can take time in proportion to the square of it.
const MAX_SEARCHED: usize = 256 << 10;

const TOO_MUCH_TEXT: &str = "The template makes too much text.";

/// `repeat()` makes no longer lists than this.
const MAX_REPEAT: i32 = 1_000_000;

type Run<T> = Result<T, Fault>;

/// Whether a string holds tags of values that are not known yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Deferred {
    No,
    /// The whole string is a tag.
    Value,
    /// A tag somewhere in the string.
    Text,
}

/// The value of an expression.
#[derive(Clone, Debug)]
enum Scalar {
    /// Functions that are called for their effect.
    Nothing,
    Bool(bool),
    Int(i32),
    Float(f64),
    Str(Arc<str>, Deferred),
}

impl Scalar {
    fn str(text: impl Into<Arc<str>>) -> Self {
        Self::Str(text.into(), Deferred::No)
    }

    fn deferred(&self) -> Deferred {
        if let Self::Str(_, deferred) = self { *deferred } else { Deferred::No }
    }

    fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Nothing => "".into(),
            Self::Bool(v) => if *v { "true" } else { "false" }.into(),
            Self::Int(v) => v.to_string().into(),
            Self::Float(v) => format_number(*v).into(),
            Self::Str(v, _) => (&**v).into(),
        }
    }

    /// Bytes of text; next to nothing for everything else.
    fn len(&self) -> usize {
        if let Self::Str(text, _) = self { text.len() } else { 0 }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            _ => None,
        }
    }
}

/// Six significant digits, like C++ streams, but never an exponent: most firmware does not read those.
fn format_number(v: f64) -> String {
    let size = v.abs();
    if size == 0.0 || (1e-4..999_999.5).contains(&size) {
        rslicer_compat::general(v).to_string()
    } else {
        text::number(v)
    }
}

/// A value and where it came from, for error messages.
struct Operand {
    value: Scalar,
    span: Span,
}

impl Operand {
    /// Complains about the value. If it has the wrong type because it is not known yet, that is the better message.
    fn fail<T>(&self, message: &'static str) -> Run<T> {
        let message = if self.value.deferred() == Deferred::No { message } else { DEFERRED };
        Err(Fault::new(self.span.start, message))
    }

    fn number(&self, message: &'static str) -> Run<f64> {
        self.value.as_f64().map_or_else(|| self.fail(message), Ok)
    }

    fn bool(&self, message: &'static str) -> Run<bool> {
        if let Scalar::Bool(v) = self.value { Ok(v) } else { self.fail(message) }
    }

    fn known(&self) -> Run<()> {
        if self.value.deferred() == Deferred::No { Ok(()) } else { self.fail(DEFERRED) }
    }

    fn string(&self, message: &'static str) -> Run<&str> {
        self.known()?;
        if let Scalar::Str(v, _) = &self.value { Ok(v) } else { self.fail(message) }
    }
}

pub(super) fn render(source: &str, nodes: &[Node], env: Env) -> Run<String> {
    let mut machine = Machine::new(env);
    let mut out = String::with_capacity(source.len());
    let result = machine.run(source, nodes, &mut out);
    let spent = (MAX_WORK - machine.left) as u64;
    if let Some(session) = machine.env.session.as_deref_mut() {
        session.spent += spent;
        if session.spent > MAX_SESSION_WORK {
            return Err(Fault::new(0, "The templates of this print make too much text."));
        }
    }
    result.map(|()| out)
}

pub(super) fn condition(expr: &Expr, vars: &[&dyn Vars]) -> Run<bool> {
    Machine::new(Env { vars, ..Env::default() }).eval(expr)?.bool(NOT_BOOLEAN)
}

struct Machine<'a> {
    env: Env<'a>,
    locals: Variables,
    /// Local variables whose declaration was skipped, for [`Env::check_all_branches`].
    skipped_locals: BTreeSet<Arc<str>>,
    /// What is left of [`MAX_WORK`].
    left: usize,
}

/// Whether an option is the width of an extruded line, of which zero is the default and percentages are of the nozzle.
fn is_line_width(id: OptionId) -> bool {
    id == keys::LINE_WIDTH_DEFAULT.id || id.def().zero_is == Some(keys::LINE_WIDTH_DEFAULT.id)
}

/// Whether two lists or two scalars are of one kind.
fn same_kind(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

impl<'a> Machine<'a> {
    fn new(env: Env<'a>) -> Self {
        Self { env, locals: Variables::new(), skipped_locals: BTreeSet::new(), left: MAX_WORK }
    }

    /// To be called before making or going through text of a length.
    fn spend(&mut self, bytes: usize, at: usize) -> Run<()> {
        self.left = self.left.checked_sub(bytes).ok_or_else(|| Fault::new(at, TOO_MUCH_TEXT))?;
        Ok(())
    }

    fn write(&mut self, text: &str, at: usize, out: &mut String) -> Run<()> {
        self.spend(text.len(), at)?;
        out.push_str(text);
        Ok(())
    }

    fn run(&mut self, source: &str, nodes: &[Node], out: &mut String) -> Run<()> {
        for node in nodes {
            match node {
                Node::Text(span) => self.write(&source[span.start..span.end], span.start, out)?,
                Node::Print(expr) => {
                    let value = self.eval(expr)?.value;
                    self.write(&value.text(), expr.span.start, out)?;
                }
                Node::Legacy { name, index } => {
                    let before = out.len();
                    self.legacy(name, index.as_ref(), out)?;
                    self.spend(out.len() - before, name.span.start)?;
                }
                Node::Assign { target, value } => self.assign(target, value)?,
                Node::Declare { global, name, value } => self.declare(*global, name, value)?,
                Node::If(branches) => {
                    let mut taken = false;
                    for (condition, body) in branches {
                        let take = !taken
                            && match condition {
                                Some(condition) => self.eval(condition)?.bool(NOT_BOOLEAN)?,
                                None => true,
                            };
                        if take {
                            self.run(source, body, out)?;
                        } else {
                            if let Some(condition) = condition.as_ref().filter(|_| taken) {
                                self.check_expr(condition)?;
                            }
                            self.check(body)?;
                        }
                        taken |= take;
                    }
                }
            }
        }
        Ok(())
    }

    // Variables

    fn read_only(&self, name: &Name) -> Option<&'a Value> {
        self.env.vars.iter().find_map(|vars| vars.var(&name.text, name.id))
    }

    fn option(&self, id: OptionId) -> Option<&'a Value> {
        self.env.vars.iter().find_map(|vars| vars.var(id.orca_name().unwrap_or(id.path()), Some(id)))
    }

    fn writable(&mut self, name: &str) -> Option<&mut Value> {
        let outputs = self.env.outputs.as_deref_mut().and_then(|v| v.get_mut(name));
        let globals = self.env.session.as_deref_mut().and_then(|s| s.globals.get_mut(name));
        outputs.or(globals).or_else(|| self.locals.get_mut(name))
    }

    fn lookup(&mut self, name: &Name) -> Run<Value> {
        // Cloning is cheap: long values are shared.
        if let Some(value) = self.read_only(name) {
            return Ok(value.clone());
        }
        self.writable(&name.text).cloned().ok_or_else(|| Fault::new(name.span.start, NO_VARIABLE))
    }

    fn index(&mut self, index: &Expr) -> Run<usize> {
        match self.eval(index)? {
            Operand { value: Scalar::Int(i), .. } => Ok(i.max(0) as usize),
            other => other.fail("Non-integer index is not allowed to address a vector variable."),
        }
    }

    /// Marks text that contains tags of deferred values, wherever it came from.
    fn mark_deferred(&self, value: Scalar) -> Scalar {
        let Scalar::Str(text, _) = value else { return value };
        let mut tags = self.env.vars.iter().flat_map(|vars| vars.deferred_tags());
        let deferred = match tags.find(|tag| text.contains(&***tag)) {
            Some(tag) if *tag == text => Deferred::Value,
            Some(_) => Deferred::Text,
            None => Deferred::No,
        };
        Scalar::Str(text, deferred)
    }

    fn variable(&mut self, reference: &Reference) -> Run<Scalar> {
        let name = &reference.name;
        let index = reference.index.as_ref().map(|i| self.index(i)).transpose()?;
        let value = self.lookup(name)?;
        let fault = |message| Fault::new(name.span.start, message);
        let scalar = match (&value, value.list_len(), index) {
            (_, Some(0), _) => return Err(fault(EMPTY_LIST)),
            (_, Some(len), Some(i)) => self.element(name, &value, if i < len { i } else { 0 })?,
            // Indices of scalars are ignored, as BambuStudio does.
            (_, None, _) => self.scalar(name, &value)?,
            (Value::Floats(_) | Value::FloatsOrPercents(_), Some(len), None) => {
                let i = self.default_index(name);
                self.element(name, &value, if i < len { i } else { 0 })?
            }
            _ => return Err(fault(LIST_AS_SCALAR)),
        };
        // Below, all of it is searched, and what follows goes through it once more.
        self.spend(scalar.len(), name.span.start)?;
        Ok(self.mark_deferred(scalar))
    }

    /// The element meant by a list without an index. Settings that filaments override have one for each filament, all
    /// others one for each extruder.
    fn default_index(&self, name: &Name) -> usize {
        let filament = self.env.filament;
        // Ironing belongs to the process, which has no lists for it.
        if name.id.is_some_and(|id| id.def().overridden_by.is_some()) {
            return filament;
        }
        match self.option(keys::PROJECT_FILAMENT_TO_EXTRUDER.id) {
            Some(Value::Ints(map)) => match map.get(filament) {
                Some(Some(extruder)) if *extruder > 0 => *extruder as usize - 1,
                _ => filament,
            },
            _ => filament,
        }
    }

    fn scalar(&self, name: &Name, value: &Value) -> Run<Scalar> {
        Ok(match value {
            Value::Bool(v) => Scalar::Bool(*v),
            Value::Int(v) => Scalar::Int(*v),
            Value::Float(v) => Scalar::Float(*v),
            Value::Percent(v) => Scalar::Float(v.0),
            Value::FloatOrPercent(v) => Scalar::Float(self.amount(name, *v, self.env.filament)?),
            Value::Str(v) => our_choice(name, v).map_or_else(|| Scalar::str(v.clone()), Scalar::str),
            Value::Enum(v) => Scalar::str(if name.is_ours { v.name() } else { v.orca_name() }),
            Value::Point(_) => Scalar::str(text::format_value(value)),
            _ => return Err(Fault::new(name.span.start, "Unsupported scalar variable type")),
        })
    }

    fn element(&self, name: &Name, value: &Value, i: usize) -> Run<Scalar> {
        let fault = |message| Fault::new(name.span.start, message);
        let unset = || fault(UNSET_ELEMENT);
        Ok(match value {
            Value::Bools(v) => Scalar::Bool(v[i].ok_or_else(unset)?),
            Value::Ints(v) => Scalar::Int(v[i].ok_or_else(unset)?),
            Value::Floats(v) => Scalar::Float(v[i].ok_or_else(unset)?),
            Value::Percents(v) => Scalar::Float(v[i].ok_or_else(unset)?.0),
            Value::FloatsOrPercents(v) => Scalar::Float(self.amount(name, v[i].ok_or_else(unset)?, i)?),
            Value::Strs(v) => Scalar::str(v[i].clone()),
            Value::Points(v) => {
                Scalar::str(format!("[{}, {}]", format_number(v[i].x), format_number(v[i].y)))
            }
            Value::Enums(v) => {
                let choice = v[i].ok_or_else(unset)?;
                if name.is_ours { Scalar::str(choice.name()) } else { Scalar::Int(enum_number(choice)) }
            }
            _ => return Err(fault("Unsupported vector variable type")),
        })
    }

    /// The absolute value of a number that can be a percentage of another option, whose element `index` applies.
    fn amount(&self, name: &Name, mut value: FloatOrPercent, index: usize) -> Run<f64> {
        let fault = |message: String| Fault::new(name.span.start, message);
        if let Some(id) = name.id.filter(|id| is_line_width(*id)) {
            return self.line_width(id, value).map_err(fault);
        }
        let mut id = name.id;
        let mut factor = 1.0;
        loop {
            match value {
                FloatOrPercent::Value(v) => return Ok(v * factor),
                FloatOrPercent::Percent(p) => factor *= p / 100.0,
            }
            let over = id.and_then(|id| id.def().ratio_over);
            let base = over.and_then(|over| Some((over, amount_at(self.option(over)?, index)?)));
            let Some((over, base)) = base else {
                let message = "FloatOrPercent variable failed to resolve the \"ratio_over\" dependencies";
                return Err(fault(message.into()));
            };
            if is_line_width(over) {
                return self.line_width(over, base).map(|v| v * factor).map_err(fault);
            }
            (value, id) = (base, Some(over));
        }
    }

    /// Orca: Flow.cpp::Flow::extrusion_width
    fn line_width(&self, id: OptionId, value: FloatOrPercent) -> Result<f64, String> {
        let key = id;
        let get = |id: OptionId| {
            let value = self.option(id).and_then(|v| amount_at(v, self.env.filament));
            value.ok_or_else(|| {
                format!("Failed to calculate line width of {key}. Cannot get value of \"{id}\".")
            })
        };
        let nozzle = get(keys::NOZZLE_DIAMETER.id)?.number();
        let (mut key, mut value) = (key, value);
        if key == keys::LINE_WIDTH_BRIDGE.id {
            if value.number() > 0.0 {
                return Ok(value.over(nozzle));
            }
            let solid = keys::LINE_WIDTH_INTERNAL_SOLID_INFILL.id;
            (key, value) = (solid, get(solid)?);
        }
        if value.number() == 0.0 {
            value = get(keys::LINE_WIDTH_DEFAULT.id)?;
        }
        if value.is_percent() || value.number() != 0.0 {
            return Ok(value.over(nozzle));
        }
        let narrow = [keys::LINE_WIDTH_TOP_SURFACE.id, keys::LINE_WIDTH_SUPPORT.id].contains(&key);
        Ok(if narrow { nozzle } else { 1.125 * nozzle })
    }

    /// Prints `[name]`. This form only knows read-only variables. The index can be another variable or part of the
    /// name, as in `[nozzle_temperature_0]`.
    ///
    /// Orca: PlaceholderParser.cpp::legacy_variable_expansion
    fn legacy(&self, name: &Name, index: Option<&Name>, out: &mut String) -> Run<()> {
        let (value, i) = self.legacy_target(name, index)?;
        let fault = |message| Fault::new(name.span.start, message);
        match value.list_len() {
            None => out.push_str(&match value {
                Value::Float(v) => format_number(*v),
                Value::Str(v) if let Some(choice) = our_choice(name, v) => choice.into(),
                value if name.is_ours => text::format_value(value),
                value => text::format_typed(value),
            }),
            Some(0) => return Err(fault(EMPTY_LIST)),
            Some(len) => {
                let i = if i < len { i } else { 0 };
                match value {
                    Value::Floats(v) => {
                        out.push_str(&format_number(v[i].ok_or_else(|| fault(UNSET_ELEMENT))?))
                    }
                    value if value.is_nil_at(i) => return Err(fault(UNSET_ELEMENT)),
                    value => {
                        let items = if name.is_ours { text::list_items } else { text::typed_items };
                        out.push_str(&items(&value.select([i])).unwrap_or_default().concat());
                    }
                }
            }
        }
        Ok(())
    }

    fn legacy_target(&self, name: &Name, index: Option<&Name>) -> Run<(&'a Value, usize)> {
        let start = name.span.start;
        let missing = || Fault::new(start, NO_LEGACY_VARIABLE);
        let prefix = |text: &str| self.read_only(&Name::new(text, name.span));
        let Some(index) = index else {
            if let Some(value) = self.read_only(name) {
                return Ok((value, self.env.filament));
            }
            let (text, suffix) = name.text.rsplit_once('_').ok_or_else(missing)?;
            let value = prefix(text).ok_or_else(missing)?;
            if !value.is_list() {
                return Err(Fault::new(start, "Trying to index a scalar variable"));
            }
            let i = suffix.parse().map_err(|_| Fault::new(start, "Invalid vector index"))?;
            return Ok((value, i));
        };
        let value =
            self.read_only(name).or_else(|| prefix(name.text.strip_suffix('_')?)).ok_or_else(missing)?;
        if !value.is_list() {
            return Err(Fault::new(start, "Trying to index a scalar variable"));
        }
        match self.read_only(index).ok_or_else(missing)? {
            Value::Int(i) => match usize::try_from(*i) {
                Ok(i) => Ok((value, i)),
                Err(_) => Err(Fault::new(start, "Negative vector index")),
            },
            _ => Err(Fault::new(start, "Indexing variable has to be integer")),
        }
    }

    // Assignments

    fn assign(&mut self, target: &Reference, value: &Assigned) -> Run<()> {
        let name = &target.name;
        let fault = |message| Fault::new(name.span.start, message);
        let index = target.index.as_ref().map(|i| self.index(i)).transpose()?;
        let old = self.lookup(name)?;
        if self.read_only(name).is_some() {
            return Err(fault("Cannot modify a read-only variable"));
        }
        // Lists are copied to change an element.
        self.spend(ELEMENT_WORK * old.list_len().unwrap_or(0), name.span.start)?;
        let new = match (index, old.list_len()) {
            (Some(i), Some(len)) => {
                let item = match value {
                    Assigned::Expr(expr) => self.eval(expr)?,
                    Assigned::List(items, _) if items.len() == 1 => self.eval(&items[0])?,
                    _ => return Err(fault(LIST_TO_SCALAR)),
                };
                if len == 0 {
                    return Err(fault(EMPTY_LIST));
                }
                if i >= len {
                    return Err(fault("Index out of range"));
                }
                replace_element(&old, i, &item)?
                    .ok_or_else(|| fault("Unsupported output vector variable type"))?
            }
            _ => self.convert(name, &old, value)?,
        };
        if let Some(place) = self.writable(&name.text) {
            *place = new;
        }
        Ok(())
    }

    /// The value of the right side in the type of the variable's present value.
    fn convert(&mut self, name: &Name, old: &Value, value: &Assigned) -> Run<Value> {
        let start = name.span.start;
        if !old.is_list() {
            let item = match value {
                Assigned::Expr(expr) => self.eval(expr)?,
                Assigned::List(items, _) if items.len() == 1 => self.eval(&items[0])?,
                Assigned::List(..) | Assigned::Repeat(..) => return Err(Fault::new(start, LIST_TO_SCALAR)),
            };
            return convert_scalar(old, &item)?
                .ok_or_else(|| Fault::new(start, "Unsupported output scalar variable type"));
        }
        let items = match value {
            Assigned::List(items, _) => items.iter().map(|item| self.eval(item)).collect::<Run<Vec<_>>>()?,
            Assigned::Repeat(count, value) => {
                let (count, value) = (self.count(count)?, self.eval(value)?);
                self.spend(count * (ELEMENT_WORK + value.value.len()), start)?;
                (0..count).map(|_| Operand { value: value.value.clone(), span: value.span }).collect()
            }
            Assigned::Expr(expr) => {
                return match self.copied_list(expr)? {
                    Some(list) if same_kind(old, &list) => Ok(list),
                    Some(_) => {
                        let message = match old {
                            Value::Floats(_) => {
                                "Left hand side is a float vector, while the right hand side is not."
                            }
                            Value::Ints(_) => {
                                "Left hand side is an int vector, while the right hand side is not."
                            }
                            Value::Strs(_) => {
                                "Left hand side is a string vector, while the right hand side is not."
                            }
                            Value::Bools(_) => {
                                "Left hand side is a bool vector, while the right hand side is not."
                            }
                            _ => "Left hand side / right hand side vectors are not compatible.",
                        };
                        Err(Fault::new(start, message))
                    }
                    None => Err(Fault::new(start, "Cannot assign a scalar value to a vector variable.")),
                };
            }
        };
        list_like(old, &items)?.ok_or_else(|| Fault::new(start, "Unsupported output vector variable type"))
    }

    /// The list an expression names, if it is nothing but the name of a list.
    fn copied_list(&mut self, expr: &Expr) -> Run<Option<Value>> {
        let ExprKind::Variable(Reference { name, index: None }) = &expr.kind else { return Ok(None) };
        let value = self.lookup(name)?;
        if !value.is_list() {
            return Ok(None);
        }
        if value.has_nil() {
            let message =
                "Some elements of the right hand side vector variable of optional values are undefined (nil)";
            return Err(Fault::new(name.span.start, message));
        }
        Ok(Some(match value {
            Value::Percents(v) => Value::Floats(v.iter().map(|v| v.map(|v| v.0)).collect()),
            Value::Floats(_) | Value::Ints(_) | Value::Strs(_) | Value::Bools(_) => value,
            _ => {
                let message = "Duplicating this type of vector variable is not supported";
                return Err(Fault::new(name.span.start, message));
            }
        }))
    }

    fn count(&mut self, expr: &Expr) -> Run<usize> {
        match self.eval(expr)? {
            Operand { value: Scalar::Int(n @ 0..=MAX_REPEAT), .. } => Ok(n as usize),
            other @ Operand { value: Scalar::Int(..0), .. } => {
                other.fail("Negative number of elements specified.")
            }
            other => other.fail("Expected number of elements to fill a vector with."),
        }
    }

    fn declare(&mut self, global: bool, name: &Name, value: &Assigned) -> Run<()> {
        let fault = |message| Err(Fault::new(name.span.start, message));
        if self.read_only(name).is_some() {
            return fault("Symbol is already defined in read-only system dictionary");
        }
        if self.env.outputs.as_ref().is_some_and(|v| v.get(&name.text).is_some()) {
            return fault("Symbol is already defined as system output variable");
        }
        let in_globals = self.env.session.as_ref().and_then(|s| s.globals.get(&name.text)).cloned();
        let in_locals = self.locals.get(&name.text).cloned();
        let old = if global {
            if self.env.session.is_none() {
                return fault("Global variables are not available in this context");
            }
            if in_locals.is_some() {
                return fault("Variable name already defined in local scope");
            }
            in_globals
        } else {
            if in_globals.is_some() {
                return fault("Variable name already defined in global scope");
            }
            in_locals
        };
        let new = match (&old, value) {
            // Declaring a variable again assigns to it.
            (Some(old), value) => self.convert(name, old, value)?,
            (None, Assigned::Expr(expr)) => match self.copied_list(expr)? {
                Some(list) => list,
                None => match self.eval(expr)?.value {
                    Scalar::Bool(v) => v.into(),
                    Scalar::Int(v) => v.into(),
                    Scalar::Float(v) => v.into(),
                    Scalar::Str(v, _) => v.into(),
                    Scalar::Nothing => return Err(Fault::new(expr.span.start, "Expecting an expression.")),
                },
            },
            (None, Assigned::Repeat(count, value)) => {
                let (count, value) = (self.count(count)?, self.eval(value)?);
                self.spend(count * ELEMENT_WORK, name.span.start)?;
                let list = new_list(std::slice::from_ref(&value))?;
                list.select((0..count).map(|_| 0))
            }
            (None, Assigned::List(items, span)) => {
                if items.is_empty() {
                    let message = "Cannot create vector variable from an empty initializer list, \
                        because its type cannot be deduced.";
                    return Err(Fault::new(span.start, message));
                }
                new_list(&items.iter().map(|item| self.eval(item)).collect::<Run<Vec<_>>>()?)?
            }
        };
        match self.env.session.as_deref_mut().filter(|_| global) {
            Some(session) => session.globals.set(&name.text, new),
            None => self.locals.set(&name.text, new),
        }
        Ok(())
    }

    // Expressions

    fn eval(&mut self, expr: &Expr) -> Run<Operand> {
        let start = expr.span.start;
        let value = match &expr.kind {
            ExprKind::Bool(v) => Scalar::Bool(*v),
            ExprKind::Int(v) => Scalar::Int(*v),
            ExprKind::Float(v) => Scalar::Float(*v),
            ExprKind::Str(v) => Scalar::str(v.clone().map_err(|e| Fault::from(&e))?),
            ExprKind::Variable(reference) => self.variable(reference)?,
            ExprKind::Same(inner) => self.eval(inner)?.value,
            ExprKind::Negate(inner) => {
                let inner = self.eval(inner)?;
                match inner.value {
                    Scalar::Int(v) => Scalar::Int(v.wrapping_neg()),
                    Scalar::Float(v) => Scalar::Float(-v),
                    _ => return inner.fail("Cannot apply unary minus operator."),
                }
            }
            ExprKind::Not(inner) => Scalar::Bool(!self.eval(inner)?.bool("Cannot apply a not operator.")?),
            ExprKind::Binary(op, left, right) => {
                let (left, right) = (self.eval(left)?, self.eval(right)?);
                self.spend(left.value.len() + right.value.len(), start)?;
                binary(*op, &left, &right)?
            }
            ExprKind::Matches { text, pattern, negate } => {
                let text = self.eval(text)?;
                let text = text.string("Left hand side of a regex match must be a string.")?;
                self.search(text, start)?;
                Scalar::Bool(is_match(usable(pattern)?, text, start)? != *negate)
            }
            ExprKind::Ternary(parts) => {
                let [condition, yes, no] = &**parts;
                let (taken, other) =
                    if self.eval(condition)?.bool(NOT_BOOLEAN)? { (yes, no) } else { (no, yes) };
                let value = self.eval(taken)?.value;
                self.check_expr(other)?;
                value
            }
            ExprKind::MinMax { max, args } => {
                let (a, b) = (self.eval(&args[0])?, self.eval(&args[1])?);
                let (x, y) = (a.number(NOT_NUMERIC)?, b.number(NOT_NUMERIC)?);
                let first = if *max { x >= y } else { x <= y };
                match (&a.value, &b.value) {
                    (Scalar::Int(a), Scalar::Int(b)) => Scalar::Int(if first { *a } else { *b }),
                    _ => Scalar::Float(if first { x } else { y }),
                }
            }
            ExprKind::Random(args) => {
                let (a, b) = (self.eval(&args[0])?, self.eval(&args[1])?);
                let (x, y) = (a.number(NOT_NUMERIC)?, b.number(NOT_NUMERIC)?);
                let Some(session) = self.env.session.as_deref_mut() else {
                    return Err(Fault::new(start, "Random number generator not available in this context."));
                };
                let random = session.next_random();
                match (&a.value, &b.value) {
                    (Scalar::Int(a), Scalar::Int(b)) => {
                        let (low, high) = (*a.min(b) as i64, *a.max(b) as i64);
                        let range = (high - low + 1) as u128;
                        Scalar::Int((low + ((random as u128 * range) >> 64) as i64) as i32)
                    }
                    _ => Scalar::Float(x + (y - x) * ((random >> 11) as f64 / (1u64 << 53) as f64)),
                }
            }
            ExprKind::Digits { zeros, value, width, decimals } => {
                let value = self.eval(value)?;
                let number = value.number(NOT_NUMERIC)?;
                let width = self.digit_count(width, "digits: second parameter must be integer")?;
                let (number, decimals) = match decimals {
                    Some(decimals) => {
                        (number, self.digit_count(decimals, "digits: third parameter must be integer")?)
                    }
                    // Adding zero makes a negative zero positive.
                    None => (number.round() + 0.0, 0),
                };
                Scalar::str(if *zeros {
                    format!("{number:0width$.decimals$}")
                } else {
                    format!("{number:width$.decimals$}")
                })
            }
            ExprKind::Round(rounding, inner) => {
                let inner = self.eval(inner)?;
                let (message, round): (_, fn(f64) -> f64) = match rounding {
                    Rounding::Truncate => ("Cannot convert to integer.", f64::trunc),
                    Rounding::Nearest => ("Cannot round a non-numeric value.", f64::round),
                    Rounding::Up => ("Cannot ceil a non-numeric value.", f64::ceil),
                    Rounding::Down => ("Cannot floor a non-numeric value.", f64::floor),
                };
                Scalar::Int(round(inner.number(message)?) as i32)
            }
            ExprKind::FilamentChange(filament) => {
                self.env.filament = self.eval(filament)?.number(NOT_NUMERIC)?.max(0.0) as usize;
                Scalar::Nothing
            }
            ExprKind::RegexReplace { text, pattern, replacement } => {
                let (text, replacement) = (self.eval(text)?, self.eval(replacement)?);
                let text = text.string("regex_replace() first parameter must be a string.")?;
                self.search(text, start)?;
                let replaced =
                    replace_all(usable(pattern)?, text, &replacement.value.text(), start, &mut self.left)?;
                self.mark_deferred(Scalar::str(replaced))
            }
            ExprKind::IsNil(reference) => {
                let index = reference.index.as_ref().map(|i| self.index(i)).transpose()?;
                let value = self.lookup(&reference.name)?;
                match (value.list_len(), index) {
                    (None, _) => Scalar::Bool(false),
                    (Some(0), _) => return Err(Fault::new(reference.name.span.start, EMPTY_LIST)),
                    (Some(_), Some(i)) => Scalar::Bool(value.is_nil_at(i)),
                    (Some(_), None) => return Err(Fault::new(reference.name.span.start, LIST_AS_SCALAR)),
                }
            }
            ExprKind::IsEmpty(reference) => {
                Scalar::Bool(self.list_len(reference, "parameter of empty() is not a vector variable")? == 0)
            }
            ExprKind::Size(reference) => {
                Scalar::Int(self.list_len(reference, "parameter of size() is not a vector variable")? as i32)
            }
            ExprKind::OneOf(value, choices) => self.one_of(value, choices)?,
            ExprKind::InterpolateTable(x, points) => self.interpolate(x, points)?,
        };
        Ok(Operand { value, span: expr.span })
    }

    /// To be called before a search with a regular expression.
    fn search(&mut self, text: &str, at: usize) -> Run<()> {
        if text.len() > MAX_SEARCHED {
            return Err(Fault::new(at, "The text is too long for a regular expression."));
        }
        self.spend(MATCH_WORK + text.len(), at)
    }

    fn digit_count(&mut self, expr: &Expr, message: &'static str) -> Run<usize> {
        match self.eval(expr)? {
            Operand { value: Scalar::Int(v), .. } => Ok(v.clamp(0, 64) as usize),
            other => other.fail(message),
        }
    }

    fn list_len(&mut self, reference: &Reference, message: &'static str) -> Run<usize> {
        let len = self.lookup(&reference.name)?.list_len().filter(|_| reference.index.is_none());
        len.ok_or_else(|| Fault::new(reference.name.span.start, message))
    }

    fn one_of(&mut self, value: &Expr, choices: &[OneOf]) -> Run<Scalar> {
        let value = self.eval(value)?;
        let mut found = false;
        for choice in choices {
            let expr = match choice {
                OneOf::Text(expr) | OneOf::Computed(expr) => Some(self.eval(expr)?),
                OneOf::Pattern(_) => None,
            };
            if found {
                continue;
            }
            let text = value
                .string("one_of(): First parameter (the string to match against) has to be a string value")?;
            found = match (choice, &expr) {
                (OneOf::Pattern(pattern), _) => {
                    self.search(text, value.span.start)?;
                    is_match(usable(pattern)?, text, value.span.start)?
                }
                (_, None) => false,
                (OneOf::Text(_), Some(expr)) => {
                    self.spend(text.len(), expr.span.start)?;
                    text == expr.string("one_of(): Pattern has to be a string value")?
                }
                (OneOf::Computed(_), Some(expr)) => {
                    let pattern = expr.string("one_of(): Pattern has to be a string value")?;
                    self.search(text, value.span.start)?;
                    // Compiling takes much longer than reading.
                    self.spend(COMPILE_WORK + 16 * pattern.len(), expr.span.start)?;
                    is_match(usable(&compile(pattern, true, expr.span.start))?, text, value.span.start)?
                }
            };
        }
        Ok(Scalar::Bool(found))
    }

    fn interpolate(&mut self, x: &Expr, points: &[(Expr, Expr)]) -> Run<Scalar> {
        /// Tolerance at the ends of the table.
        const EPSILON: f64 = 1e-4;
        let x = self.eval(x)?;
        let at = x.number("Interpolation value must be a number.")?;
        let mut table = Vec::with_capacity(points.len());
        for (x, y) in points {
            let (x, y) = (self.eval(x)?, self.eval(y)?);
            let x = (x.number("X value of a table point must be a number.")?, x.span.start);
            table.push((x.0, y.number("Y value of a table point must be a number.")?, x.1));
        }
        if let Some(pair) = table.windows(2).find(|pair| pair[0].0 > pair[1].0) {
            return Err(Fault::new(pair[0].2, "X coordinates of the table must be increasing"));
        }
        let (first, last) = (table[0], table[table.len() - 1]);
        let segment = table.windows(2).find(|pair| at >= pair[0].0 && at <= pair[1].0);
        Ok(Scalar::Float(match segment {
            Some([(x0, y0, _), (x1, y1, _)]) if x1 > x0 => y0 + (y1 - y0) * ((at - x0) / (x1 - x0)),
            Some(pair) => pair[0].1,
            None if at > first.0 - EPSILON && at <= first.0 => first.1,
            None if at >= last.0 && at < last.0 + EPSILON => last.1,
            None => return x.fail("Interpolation value is outside the table range"),
        }))
    }

    // Branches that are not taken. Only the names in them are checked.

    fn check(&mut self, nodes: &[Node]) -> Run<()> {
        if !self.env.check_all_branches {
            return Ok(());
        }
        for node in nodes {
            match node {
                Node::Text(_) => {}
                Node::Print(expr) => self.check_expr(expr)?,
                Node::Legacy { name, index } => {
                    self.legacy_target(name, index.as_ref()).map_err(in_inactive_branch)?;
                }
                Node::Assign { target, value } => {
                    self.check_reference(target)?;
                    self.check_assigned(value)?;
                }
                Node::Declare { global, name, value } => {
                    match self.env.session.as_deref_mut().filter(|_| *global) {
                        Some(session) => session.skipped_globals.insert(name.text.clone()),
                        None => self.skipped_locals.insert(name.text.clone()),
                    };
                    self.check_assigned(value)?;
                }
                Node::If(branches) => {
                    for (condition, body) in branches {
                        condition.iter().try_for_each(|c| self.check_expr(c))?;
                        self.check(body)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn check_assigned(&mut self, value: &Assigned) -> Run<()> {
        match value {
            Assigned::Expr(expr) => self.check_expr(expr),
            Assigned::List(items, _) => items.iter().try_for_each(|e| self.check_expr(e)),
            Assigned::Repeat(count, value) => self.check_expr(count).and_then(|()| self.check_expr(value)),
        }
    }

    fn check_reference(&mut self, reference: &Reference) -> Run<()> {
        let name = &reference.name;
        let known = self.lookup(name).is_ok()
            || self.skipped_locals.contains(&name.text)
            || self.env.session.as_ref().is_some_and(|s| s.skipped_globals.contains(&name.text));
        if !known {
            return Err(in_inactive_branch(Fault::new(name.span.start, NO_VARIABLE)));
        }
        reference.index.iter().try_for_each(|i| self.check_expr(i))
    }

    fn check_expr(&mut self, expr: &Expr) -> Run<()> {
        if !self.env.check_all_branches {
            return Ok(());
        }
        match &expr.kind {
            ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) => Ok(()),
            ExprKind::Variable(r) | ExprKind::IsNil(r) | ExprKind::IsEmpty(r) | ExprKind::Size(r) => {
                self.check_reference(r)
            }
            ExprKind::Negate(e)
            | ExprKind::Not(e)
            | ExprKind::Same(e)
            | ExprKind::Round(_, e)
            | ExprKind::FilamentChange(e)
            | ExprKind::Matches { text: e, .. } => self.check_expr(e),
            ExprKind::Binary(_, a, b) | ExprKind::RegexReplace { text: a, replacement: b, .. } => {
                self.check_expr(a)?;
                self.check_expr(b)
            }
            ExprKind::Ternary(parts) => parts.iter().try_for_each(|e| self.check_expr(e)),
            ExprKind::MinMax { args, .. } | ExprKind::Random(args) => {
                args.iter().try_for_each(|e| self.check_expr(e))
            }
            ExprKind::Digits { value, width, decimals, .. } => {
                self.check_expr(value)?;
                self.check_expr(width)?;
                decimals.iter().try_for_each(|e| self.check_expr(e))
            }
            ExprKind::OneOf(value, choices) => {
                self.check_expr(value)?;
                choices.iter().try_for_each(|choice| match choice {
                    OneOf::Text(e) | OneOf::Computed(e) => self.check_expr(e),
                    OneOf::Pattern(_) => Ok(()),
                })
            }
            ExprKind::InterpolateTable(x, points) => {
                self.check_expr(x)?;
                points.iter().try_for_each(|(x, y)| {
                    self.check_expr(x)?;
                    self.check_expr(y)
                })
            }
        }
    }
}

fn in_inactive_branch(fault: Fault) -> Fault {
    Fault::new(fault.at, format!("{} (in an inactive branch)", fault.message))
}

/// Some choices are decided while slicing, and stand among the variables in Orca's words. `None` if this is none, or if the
/// template uses Orca's name.
fn our_choice(name: &Name, text: &str) -> Option<&'static str> {
    let Kind::Enum(info) = name.id.filter(|_| name.is_ours)?.def().kind else { return None };
    EnumValue::from_orca_name(info, text).map(EnumValue::name)
}

/// Templates see the elements of enumeration lists as numbers.
pub(super) fn enum_number(value: EnumValue) -> i32 {
    value.get::<crate::enums::NozzleFlow>().map_or(value.index() as i32, |v| v.wire_id())
}

/// The number at `index` of an option that percentages refer to.
fn amount_at(value: &Value, index: usize) -> Option<FloatOrPercent> {
    fn at<T: Copy>(list: &List<Option<T>>, index: usize) -> Option<T> {
        list.get(index).or_else(|| list.first()).copied().flatten()
    }
    match value {
        Value::Float(v) => Some(FloatOrPercent::Value(*v)),
        Value::FloatOrPercent(v) => Some(*v),
        Value::Floats(v) => at(v, index).map(FloatOrPercent::Value),
        Value::FloatsOrPercents(v) => at(v, index),
        _ => None,
    }
}

fn usable(pattern: &Pattern) -> Run<&Regex> {
    pattern.as_deref().map_err(Fault::from)
}

fn regex_failed(at: usize) -> impl Fn(fancy_regex::Error) -> Fault {
    move |error| Fault::new(at, format!("Regular expression failed: {error}"))
}

fn is_match(pattern: &Regex, text: &str, at: usize) -> Run<bool> {
    pattern.is_match(text).map_err(regex_failed(at))
}

/// Replaces all matches, for bytes that are taken from `left`. In the replacement, `$1` and `\1` stand for groups and `$&` and `$0` for the whole match.
fn replace_all(pattern: &Regex, text: &str, replacement: &str, at: usize, left: &mut usize) -> Run<String> {
    // Each marker gives at most the whole text, but there can be many in a replacement.
    let mut spend = |bytes: usize| match left.checked_sub(bytes) {
        Some(rest) => {
            *left = rest;
            Ok(())
        }
        None => Err(Fault::new(at, TOO_MUCH_TEXT)),
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    // As in Perl and Orca's Boost, an empty match right after another match counts. `captures_iter` would skip it.
    let mut next = Some(0);
    while let Some(from) = next {
        let captures = pattern.captures_from_pos(text, from).map_err(regex_failed(at))?;
        let Some((captures, whole)) = captures.and_then(|c| c.get(0).map(|whole| (c, whole))) else { break };
        next = if whole.start() < whole.end() {
            Some(whole.end())
        } else {
            text[whole.end()..].chars().next().map(|c| whole.end() + c.len_utf8())
        };
        spend(MATCH_WORK + replacement.len())?;
        out.push_str(&text[copied..whole.start()]);
        copied = whole.end();
        let mut rest = replacement;
        while let Some(i) = rest.find(['$', '\\']) {
            out.push_str(&rest[..i]);
            let marker = &rest[i..=i];
            rest = &rest[i + 1..];
            let braced = marker == "$" && rest.starts_with('{');
            let digits_at = braced as usize;
            let digits = rest[digits_at..].bytes().take_while(u8::is_ascii_digit).count();
            let group: Option<usize> = rest[digits_at..digits_at + digits].parse().ok();
            let end = digits_at + digits + braced as usize;
            match (group, rest.chars().next()) {
                (Some(group), _) if !braced || rest[..end].ends_with('}') => {
                    let group = captures.get(group).map_or("", |m| m.as_str());
                    spend(group.len())?;
                    out.push_str(group);
                    rest = &rest[end..];
                }
                (_, Some('&')) if marker == "$" => {
                    spend(whole.as_str().len())?;
                    out.push_str(whole.as_str());
                    rest = &rest[1..];
                }
                (_, Some('n')) if marker == "\\" => {
                    out.push('\n');
                    rest = &rest[1..];
                }
                (_, Some(c)) if c == '$' || marker == "\\" => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
                _ => out.push_str(marker),
            }
        }
        out.push_str(rest);
    }
    out.push_str(&text[copied..]);
    Ok(out)
}

fn binary(op: Binary, left: &Operand, right: &Operand) -> Run<Scalar> {
    match op {
        Binary::Add => add(left, right),
        Binary::Subtract | Binary::Multiply | Binary::Divide | Binary::Remainder => {
            arithmetic(op, left, right)
        }
        Binary::Or | Binary::And => {
            left.known()?;
            right.known()?;
            match (&left.value, &right.value) {
                (Scalar::Bool(a), Scalar::Bool(b)) => {
                    Ok(Scalar::Bool(if op == Binary::Or { a | b } else { a & b }))
                }
                _ => left.fail("Cannot apply logical operation to non-boolean operands."),
            }
        }
        Binary::Equal => compare(op, left, right).map(|o| Scalar::Bool(o == Some(Ordering::Equal))),
        Binary::NotEqual => compare(op, left, right).map(|o| Scalar::Bool(o != Some(Ordering::Equal))),
        Binary::Less => compare(op, left, right).map(|o| Scalar::Bool(o == Some(Ordering::Less))),
        Binary::LessEqual => compare(op, left, right).map(|o| Scalar::Bool(o != Some(Ordering::Greater))),
        Binary::Greater => compare(op, left, right).map(|o| Scalar::Bool(o == Some(Ordering::Greater))),
        Binary::GreaterEqual => compare(op, left, right).map(|o| Scalar::Bool(o != Some(Ordering::Less))),
    }
}

/// Orca: PlaceholderParser.cpp::expr::compare_op
fn compare(op: Binary, left: &Operand, right: &Operand) -> Run<Option<Ordering>> {
    left.known()?;
    right.known()?;
    let is_equality = matches!(op, Binary::Equal | Binary::NotEqual);
    match (&left.value, &right.value) {
        (Scalar::Int(a), Scalar::Int(b)) => Ok(Some(a.cmp(b))),
        (Scalar::Bool(a), Scalar::Bool(b)) if is_equality => Ok(Some(a.cmp(b))),
        (Scalar::Str(..), _) | (_, Scalar::Str(..)) => {
            Ok(Some(left.value.text().as_bytes().cmp(right.value.text().as_bytes())))
        }
        (a, b) => match (a.as_f64(), b.as_f64()) {
            (Some(a), Some(b)) if is_equality && (a - b).abs() < 1e-8 => Ok(Some(Ordering::Equal)),
            (Some(a), Some(b)) => Ok(a.partial_cmp(&b)),
            _ => left.fail("Cannot compare the types."),
        },
    }
}

/// Adds numbers or joins text.
///
/// Orca: PlaceholderParser.cpp::expr::operator+=
fn add(left: &Operand, right: &Operand) -> Run<Scalar> {
    let (a, b) = (&left.value, &right.value);
    let (a_deferred, b_deferred) = (a.deferred(), b.deferred());
    // A value that is not known yet, plus a number or another such value, is meant as a sum.
    if a_deferred == Deferred::Value && (b_deferred == Deferred::Value || !matches!(b, Scalar::Str(..))) {
        return left.fail(DEFERRED);
    }
    if b_deferred == Deferred::Value && !matches!(a, Scalar::Str(..)) {
        return right.fail(DEFERRED);
    }
    if matches!(a, Scalar::Str(..)) || matches!(b, Scalar::Str(..)) {
        let mut text = a.text().into_owned();
        // Writing to a string cannot fail.
        let _ = write!(text, "{}", b.text());
        let known = a_deferred == Deferred::No && b_deferred == Deferred::No;
        return Ok(Scalar::Str(text.into(), if known { Deferred::No } else { Deferred::Text }));
    }
    arithmetic(Binary::Add, left, right)
}

fn arithmetic(op: Binary, left: &Operand, right: &Operand) -> Run<Scalar> {
    let (left_message, right_message) = match op {
        Binary::Add => ("Cannot add non-numeric types.", "Cannot add non-numeric types."),
        Binary::Subtract => ("Cannot subtract non-numeric types.", "Cannot subtract non-numeric types."),
        Binary::Multiply => {
            ("Cannot multiply with non-numeric type.", "Cannot multiply with non-numeric type.")
        }
        _ => ("Cannot divide a non-numeric type.", "Cannot divide with a non-numeric type."),
    };
    let (a, b) = (left.number(left_message)?, right.number(right_message)?);
    if matches!(op, Binary::Divide | Binary::Remainder) && b == 0.0 {
        return right.fail("Division by zero");
    }
    Ok(match (&left.value, &right.value) {
        (Scalar::Int(a), Scalar::Int(b)) => Scalar::Int(match op {
            Binary::Add => a.wrapping_add(*b),
            Binary::Subtract => a.wrapping_sub(*b),
            Binary::Multiply => a.wrapping_mul(*b),
            Binary::Divide => a.wrapping_div(*b),
            _ => a.wrapping_rem(*b),
        }),
        _ => Scalar::Float(match op {
            Binary::Add => a + b,
            Binary::Subtract => a - b,
            Binary::Multiply => a * b,
            Binary::Divide => a / b,
            _ => a % b,
        }),
    })
}

fn as_float(item: &Operand) -> Run<f64> {
    item.number(RIGHT_NOT_NUMERIC)
}

fn as_int(item: &Operand) -> Run<i32> {
    item.number(RIGHT_NOT_NUMERIC).map(|v| v as i32)
}

/// Converts to the type of a scalar variable. `None` if templates cannot assign to that type.
fn convert_scalar(old: &Value, item: &Operand) -> Run<Option<Value>> {
    Ok(Some(match old {
        Value::Float(_) => Value::Float(as_float(item)?),
        Value::Int(_) => Value::Int(as_int(item)?),
        Value::Percent(_) => Value::Percent(crate::value::Percent(as_float(item)?)),
        Value::Str(_) => Value::Str(item.value.text().into()),
        Value::Bool(_) => Value::Bool(item.bool(RIGHT_NOT_BOOLEAN)?),
        _ => return Ok(None),
    }))
}

/// Makes a list of the type of `old`. `None` if templates cannot assign to that type.
fn list_like(old: &Value, items: &[Operand]) -> Run<Option<Value>> {
    fn all<T>(items: &[Operand], convert: impl Fn(&Operand) -> Run<T>) -> Run<List<Option<T>>> {
        items.iter().map(|item| convert(item).map(Some)).collect::<Run<Vec<_>>>().map(Into::into)
    }
    Ok(Some(match old {
        Value::Floats(_) => Value::Floats(all(items, as_float)?),
        Value::Ints(_) => Value::Ints(all(items, as_int)?),
        Value::Percents(_) => Value::Percents(all(items, |i| as_float(i).map(crate::value::Percent))?),
        Value::Bools(_) => Value::Bools(all(items, |i| i.bool(RIGHT_NOT_BOOLEAN))?),
        Value::Strs(_) => Value::Strs(items.iter().map(|i| i.value.text().into()).collect()),
        _ => return Ok(None),
    }))
}

/// Makes a list of the type that holds all items.
fn new_list(items: &[Operand]) -> Run<Value> {
    let has = |test: fn(&Scalar) -> bool| items.iter().any(|item| test(&item.value));
    let number = |v: &Scalar| matches!(v, Scalar::Int(_) | Scalar::Float(_));
    let kind = if has(|v| matches!(v, Scalar::Str(..))) {
        Value::Strs(List::Empty)
    } else if has(|v| matches!(v, Scalar::Bool(_))) {
        if has(number) {
            return items[0].fail("Right side is not valid: Mixing numeric and boolean types.");
        }
        Value::Bools(List::Empty)
    } else if has(|v| matches!(v, Scalar::Float(_))) {
        Value::Floats(List::Empty)
    } else {
        Value::Ints(List::Empty)
    };
    Ok(list_like(&kind, items)?.expect("the kinds above can be assigned to"))
}

/// Replaces one element of a list.
fn replace_element(old: &Value, index: usize, item: &Operand) -> Run<Option<Value>> {
    use crate::value::Source;
    let Some(new) = list_like(old, std::slice::from_ref(item))? else { return Ok(None) };
    let len = old.list_len().unwrap_or(0);
    let pick = (0..len).map(|i| if i == index { Source::Other(0) } else { Source::This(i) });
    Ok(old.assemble(&new, pick))
}
