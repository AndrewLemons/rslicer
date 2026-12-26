//! Changing templates from Orca's names of settings to ours and back.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use super::eval::enum_number;
use super::{Assigned, Binary, Expr, ExprKind, Name, Node, OneOf, Reference, Span, Template};
use crate::option::{Kind, OptionDef};
use crate::value::{EnumInfo, EnumValue, Value};

/// The same template with our names of settings instead of Orca's. Everything else stays as it is: the names of
/// [placeholders](super::Placeholder), text, comments and blanks. Damaged templates stay as they are.
///
/// Choices change with their setting, so `curr_bed_type == "Cool Plate"` becomes `bed.type == "cool"`. Where a template prints
/// a choice or gives it to a function, the setting keeps Orca's name, because the result would be another text.
pub fn to_our_names(source: &str) -> Cow<'_, str> {
    let Some(text) = renamed(source, true) else { return source.into() };
    // The way back is what projects for other programs need.
    let is_same = to_orca_names(&text) == source && outline(&text) == outline(source);
    if is_same { text.into() } else { source.into() }
}

/// The same template as Orca understands it. The way back from [`to_our_names`], to the letter.
///
/// Orca has no words for our spelling of a choice, so what prints one prints Orca's instead.
pub fn to_orca_names(source: &str) -> Cow<'_, str> {
    renamed(source, false).map_or(source.into(), Cow::Owned)
}

/// A value from a file of Orca, with our names if it is a template.
pub(crate) fn value_from_orca(def: &OptionDef, value: Value) -> Value {
    if !def.is_template {
        return value;
    }
    in_text(&value, to_our_names).unwrap_or(value)
}

/// The value for a file of Orca.
pub(crate) fn value_for_orca<'a>(def: &OptionDef, value: &'a Value) -> Cow<'a, Value> {
    let changed = if def.is_template { in_text(value, to_orca_names) } else { None };
    changed.map_or(Cow::Borrowed(value), Cow::Owned)
}

/// `None` if nothing changes.
fn in_text(value: &Value, change: fn(&str) -> Cow<str>) -> Option<Value> {
    let changed = |text: &Arc<str>| match change(text) {
        Cow::Borrowed(_) => None,
        Cow::Owned(new) => Some(Arc::from(new)),
    };
    match value {
        Value::Str(text) => changed(text).map(Value::Str),
        Value::Strs(texts) if texts.iter().any(|text| changed(text).is_some()) => Some(Value::Strs(
            texts.iter().map(|text| changed(text).unwrap_or_else(|| text.clone())).collect(),
        )),
        _ => None,
    }
}

/// `None` if nothing changes.
fn renamed(source: &str, to_ours: bool) -> Option<String> {
    // Most templates have no names at all.
    if !source.contains(['{', '[']) {
        return None;
    }
    let mut nodes = Template::parse(source).ok()?.nodes;
    let mut edits: Vec<(Span, Cow<'static, str>)> = Vec::new();
    let mut declared = HashSet::new();
    visit(&mut nodes, &mut |site| match site {
        Site::Declared(name) => drop(declared.insert(name.text.clone())),
        Site::Name { name, is_shown } => {
            if !(to_ours && is_shown && choices(name).is_some()) {
                edits.extend(other_name(name, to_ours).map(|new| (name.span, new.into())));
            }
        }
        Site::Choice { name, literal } => {
            let Some(new) = other_name(name, to_ours) else { return };
            let word = Choice::of(name, literal).map(|choice| choice.literal(to_ours));
            if word.is_none() && to_ours {
                return;
            }
            edits.push((name.span, new.into()));
            edits.extend(word.map(|word| (literal.span, word.into())));
        }
    });
    // A variable of the template may have the name of a setting that is not there.
    edits.retain(|(span, _)| !declared.contains(&source[span.start..span.end]));
    if edits.is_empty() {
        return None;
    }
    edits.sort_unstable_by_key(|(span, _)| span.start);
    let mut out = String::with_capacity(source.len() + 16 * edits.len());
    let mut done = 0;
    for (span, new) in edits {
        out.push_str(&source[done..span.start]);
        out.push_str(&new);
        done = span.end;
    }
    out.push_str(&source[done..]);
    Some(out)
}

fn other_name(name: &Name, to_ours: bool) -> Option<&'static str> {
    let id = name.id.filter(|id| id.is_setting() && name.is_ours != to_ours)?;
    if to_ours { Some(id.path()) } else { id.orca_name() }
}

fn choices(name: &Name) -> Option<&'static EnumInfo> {
    if let Kind::Enum(info) = name.id?.def().kind { Some(info) } else { None }
}

/// A choice that a template compares a setting with.
struct Choice {
    value: EnumValue,
    /// Templates see the elements of lists as numbers under Orca's names.
    is_number: bool,
}

impl Choice {
    fn of(name: &Name, literal: &Expr) -> Option<Self> {
        let info = choices(name)?;
        let is_number = name.id?.def().is_list;
        let value = match &literal.kind {
            ExprKind::Str(Ok(text)) if name.is_ours => EnumValue::from_name(info, text),
            ExprKind::Str(Ok(text)) if !is_number => EnumValue::from_orca_name(info, text),
            ExprKind::Int(number) if !name.is_ours && is_number => {
                let mut all = (0..info.names.len()).filter_map(|index| EnumValue::from_index(info, index));
                all.find(|value| enum_number(*value) == *number)
            }
            // Some choices are numbers in Orca's files.
            ExprKind::Int(number) if !name.is_ours => EnumValue::from_orca_name(info, &number.to_string()),
            _ => None,
        };
        Some(Self { value: value?, is_number })
    }

    fn literal(&self, to_ours: bool) -> String {
        let name = self.value.orca_name();
        match name.parse::<i32>() {
            _ if to_ours => format!("\"{}\"", self.value.name()),
            _ if self.is_number => enum_number(self.value).to_string(),
            Ok(number) if number.to_string() == name => name.to_owned(),
            _ => format!("\"{name}\""),
        }
    }
}

/// What a template means apart from names: its syntax tree, in which both names of a setting and both spellings of a choice are
/// the same. `None` if it is damaged.
fn outline(source: &str) -> Option<String> {
    let mut nodes = Template::parse(source).ok()?.nodes;
    visit(&mut nodes, &mut |site| {
        if let Site::Choice { name, literal } = site
            && let Some(choice) = Choice::of(name, literal)
        {
            literal.kind = ExprKind::Str(Ok(choice.value.name().into()));
            name.is_ours = true;
        }
    });
    let mut out = String::new();
    describe(source, &nodes, &mut out);
    Some(out)
}

/// Like `Debug`, with text instead of its place.
fn describe(source: &str, nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(span) => out.push_str(&format!("{:?};", &source[span.start..span.end])),
            Node::If(branches) => {
                for (condition, body) in branches {
                    out.push_str(&format!("If({condition:?}) {{"));
                    describe(source, body, out);
                    out.push('}');
                }
                out.push(';');
            }
            node => out.push_str(&format!("{node:?};")),
        }
    }
}

/// A place where a template says a name.
enum Site<'a> {
    /// The name of a new variable.
    Declared(&'a Name),
    /// `is_shown` unless the template only asks something about the setting.
    Name { name: &'a mut Name, is_shown: bool },
    /// A setting that is one of several choices, and what it is compared with.
    Choice { name: &'a mut Name, literal: &'a mut Expr },
}

type Visitor<'a> = dyn FnMut(Site) + 'a;

fn visit(nodes: &mut [Node], f: &mut Visitor) {
    for node in nodes {
        match node {
            Node::Text(_) => {}
            Node::Print(expr) => visit_expr(expr, f),
            Node::Legacy { name, index } => {
                f(Site::Name { name, is_shown: true });
                if let Some(name) = index {
                    f(Site::Name { name, is_shown: true });
                }
            }
            Node::Assign { target, value } => {
                visit_index(target, f);
                visit_assigned(value, f);
            }
            Node::Declare { name, value, .. } => {
                f(Site::Declared(name));
                visit_assigned(value, f);
            }
            Node::If(branches) => {
                for (condition, body) in branches {
                    if let Some(condition) = condition {
                        visit_expr(condition, f);
                    }
                    visit(body, f);
                }
            }
        }
    }
}

fn visit_assigned(value: &mut Assigned, f: &mut Visitor) {
    match value {
        Assigned::Expr(expr) => visit_expr(expr, f),
        Assigned::List(items, _) => items.iter_mut().for_each(|item| visit_expr(item, f)),
        Assigned::Repeat(count, value) => [count, value].into_iter().for_each(|expr| visit_expr(expr, f)),
    }
}

fn visit_index(reference: &mut Reference, f: &mut Visitor) {
    if let Some(index) = &mut reference.index {
        visit_expr(index, f);
    }
}

fn visit_reference(reference: &mut Reference, is_shown: bool, f: &mut Visitor) {
    visit_index(reference, f);
    f(Site::Name { name: &mut reference.name, is_shown });
}

/// The depth is limited by the parser.
fn visit_expr(expr: &mut Expr, f: &mut Visitor) {
    match &mut expr.kind {
        ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) => {}
        ExprKind::Variable(reference) => visit_reference(reference, true, f),
        ExprKind::IsNil(reference) | ExprKind::IsEmpty(reference) | ExprKind::Size(reference) => {
            visit_reference(reference, false, f);
        }
        ExprKind::Binary(op, left, right) => {
            if matches!(op, Binary::Equal | Binary::NotEqual) {
                let is_choice =
                    |expr: &Expr| matches!(&expr.kind, ExprKind::Variable(of) if choices(&of.name).is_some());
                let (setting, other) =
                    if is_choice(right) { (&mut **right, &mut **left) } else { (&mut **left, &mut **right) };
                if let ExprKind::Variable(reference) = &mut setting.kind
                    && matches!(other.kind, ExprKind::Str(_) | ExprKind::Int(_))
                    && choices(&reference.name).is_some()
                {
                    visit_index(reference, f);
                    f(Site::Choice { name: &mut reference.name, literal: other });
                    return;
                }
            }
            visit_expr(left, f);
            visit_expr(right, f);
        }
        ExprKind::Negate(inner)
        | ExprKind::Not(inner)
        | ExprKind::Same(inner)
        | ExprKind::Round(_, inner)
        | ExprKind::FilamentChange(inner)
        | ExprKind::Matches { text: inner, .. } => visit_expr(inner, f),
        ExprKind::Ternary(parts) => parts.iter_mut().for_each(|part| visit_expr(part, f)),
        ExprKind::MinMax { args, .. } | ExprKind::Random(args) => {
            args.iter_mut().for_each(|arg| visit_expr(arg, f));
        }
        ExprKind::Digits { value, width, decimals, .. } => {
            let parts = [Some(value), Some(width), decimals.as_mut()];
            parts.into_iter().flatten().for_each(|part| visit_expr(part, f));
        }
        ExprKind::RegexReplace { text, replacement, .. } => {
            visit_expr(text, f);
            visit_expr(replacement, f);
        }
        ExprKind::OneOf(value, others) => {
            visit_expr(value, f);
            for other in others {
                if let OneOf::Text(expr) | OneOf::Computed(expr) = other {
                    visit_expr(expr, f);
                }
            }
        }
        ExprKind::InterpolateTable(value, points) => {
            visit_expr(value, f);
            for (x, y) in points {
                visit_expr(x, f);
                visit_expr(y, f);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_get_our_names_and_back() {
        for (orca, ours) in [
            ("G1 Z{layer_z} F[travel_speed]", "G1 Z{layer_z} F[speed.travel]"),
            ("{nozzle_temperature[0]}.5", "{temperature.nozzle[0]}.5"),
            // An override of a filament, which shares the name of what it overrides.
            ("{filament_retraction_length[1]}", "{filament.retraction.length[1]}"),
            ("[nozzle_diameter[initial_extruder]]", "[nozzle.diameter[initial_extruder]]"),
            (
                "{if is_nil(wall_loops)}a{elsif size(nozzle_diameter)>1}b{endif}",
                "{if is_nil(wall.loops)}a{elsif size(nozzle.diameter)>1}b{endif}",
            ),
            // Choices of settings, and of lists, which are numbers for Orca.
            (
                r#"{if curr_bed_type=="Textured PEI Plate"}a{endif}"#,
                r#"{if bed.type=="textured_pei"}a{endif}"#,
            ),
            (r#"{if "Cool Plate" != curr_bed_type}a{endif}"#, r#"{if "cool" != bed.type}a{endif}"#),
        ] {
            assert_eq!(to_our_names(orca), ours);
            assert_eq!(to_orca_names(ours), orca);
            assert_eq!(outline(orca), outline(ours));
        }
    }

    #[test]
    fn everything_else_stays() {
        for text in [
            "M104 S200 ; wall_loops",
            "{layer_num} [printer_model] [nozzle_temperature_0]",
            // The text would be another.
            "{curr_bed_type} [curr_bed_type]",
            r#"{if curr_bed_type =~ /.*PEI.*/}a{endif}"#,
            r#"{if curr_bed_type == "A plate of tomorrow"}a{endif}"#,
            // A variable of its own.
            "{local wall_loops = 3}{wall_loops}",
            "{if wall_loops",
        ] {
            assert!(matches!(to_our_names(text), Cow::Borrowed(_)), "{}", to_our_names(text));
        }
    }

    #[test]
    fn the_outline_tells_other_templates_apart() {
        let same = |a: &str, b: &str| outline(a).unwrap() == outline(b).unwrap();
        assert!(same("{wall_loops}", "{wall.loops}") && same("{wall_loops}", "{ wall.loops }"));
        assert!(!same("{wall_loops}", "{wall.sequence}"));
        assert!(!same("{curr_bed_type}", "{bed.type}"));
        assert!(!same(r#"{curr_bed_type == "Cool Plate"}"#, r#"{bed.type == "engineering"}"#));
        assert!(!same("a{wall_loops}", "b{wall_loops}") && !same("{1 + 2}", "{1 - 2}"));
    }
}
