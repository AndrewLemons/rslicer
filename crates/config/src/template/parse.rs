//! From text to syntax tree.

use super::{
    Assigned, Binary, Expr, ExprKind, Fault, Name, Node, OneOf, Pattern, Reference, Rounding, SharedFault,
    Span,
};

type Parsed<T> = Result<T, Fault>;

/// Limits that keep hostile input from exhausting the stack.
const MAX_NESTING: usize = 100;
const MAX_HEIGHT: u16 = 500;
/// Regular expressions in a template. A few letters can stand for one of [`MAX_PATTERN_SIZE`].
const MAX_PATTERNS: usize = 200;
/// Memory for a compiled regular expression, in bytes.
const MAX_PATTERN_SIZE: usize = 1 << 20;
/// Steps of a search that has to try combinations. A bad pattern would need more than the age of the universe.
const MAX_BACKTRACKING: usize = 100_000;

const TOO_COMPLEX: &str = "The expression is too complex.";
const EXPECTED_EXPRESSION: &str = "Expecting an expression.";
const EXPECTED_ENDIF: &str = "Not an {if}{else}{endif} macro.";

/// Words that cannot name variables.
const KEYWORDS: &[&str] = &[
    "and",
    "ceil",
    "digits",
    "else",
    "elsif",
    "empty",
    "endif",
    "false",
    "filament_change",
    "floor",
    "global",
    "if",
    "int",
    "interpolate_table",
    "is_nil",
    "local",
    "max",
    "min",
    "not",
    "one_of",
    "or",
    "random",
    "regex_replace",
    "repeat",
    "round",
    "size",
    "true",
    "zdigits",
];

pub(super) fn template(source: &str) -> Parsed<Vec<Node>> {
    // Orca drops blanks and line breaks at the start.
    let pos = source.len() - source.trim_start_matches([' ', '\t', '\r', '\n']).len();
    Parser { source, pos, nesting: 0, patterns: 0 }.text_block(true)
}

pub(super) fn condition(source: &str) -> Parsed<Expr> {
    let mut parser = Parser { source, pos: 0, nesting: 0, patterns: 0 };
    let expr = parser.expression()?;
    parser.space()?;
    if parser.pos < source.len() { parser.fail("Unknown syntax error") } else { Ok(expr) }
}

struct Parser<'a> {
    source: &'a str,
    pos: usize,
    nesting: usize,
    patterns: usize,
}

/// The word that a text begins with; empty if it begins with something else. Dots between words belong to it, since the names of
/// settings have them: `filament_change.manual` does not begin with the function `filament_change`.
fn word_at(text: &str) -> &str {
    let mut end = 0;
    loop {
        let rest = &text[end..];
        let word = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        if word == 0 || rest.starts_with(|c: char| c.is_ascii_digit()) {
            // Neither blanks nor `.5` go on with a name.
            return &text[..end.saturating_sub(1)];
        }
        end += word;
        if !text[end..].starts_with('.') {
            return &text[..end];
        }
        end += 1;
    }
}

impl Parser<'_> {
    fn fail<T>(&self, message: &'static str) -> Parsed<T> {
        Err(Fault::new(self.pos, message))
    }

    fn byte(&self, offset: usize) -> u8 {
        self.source.as_bytes().get(self.pos + offset).copied().unwrap_or(0)
    }

    fn at_end(&self) -> bool {
        self.pos >= self.source.len()
    }

    /// Skips blanks and line breaks between the tokens of code.
    fn space(&mut self) -> Parsed<()> {
        while matches!(self.byte(0), b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
        if self.byte(0).is_ascii() {
            return Ok(());
        }
        self.fail("Non-ASCII7 characters are only allowed inside text blocks and string literals, not inside code blocks.")
    }

    fn eat(&mut self, token: &str) -> Parsed<bool> {
        self.space()?;
        let found = self.source[self.pos..].starts_with(token);
        if found {
            self.pos += token.len();
        }
        Ok(found)
    }

    fn expect(&mut self, token: &'static str) -> Parsed<()> {
        if self.eat(token)? { Ok(()) } else { Err(Fault::new(self.pos, format!("Expecting `{token}`."))) }
    }

    /// The word at the current position, without consuming it.
    fn word(&mut self) -> Parsed<&str> {
        self.space()?;
        Ok(word_at(&self.source[self.pos..]))
    }

    fn eat_word(&mut self, word: &str) -> Parsed<bool> {
        let found = self.word()? == word;
        if found {
            self.pos += word.len();
        }
        Ok(found)
    }

    fn span_from(&self, start: usize) -> Span {
        Span { start, end: self.pos }
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        if self.nesting >= MAX_NESTING {
            return self.fail(TOO_COMPLEX);
        }
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        result
    }

    /// Text with macros. Inside an `{if}` it ends before the word of an `{elsif}`, `{else}` or `{endif}`.
    fn text_block(&mut self, outermost: bool) -> Parsed<Vec<Node>> {
        let mut nodes = Vec::new();
        while !self.at_end() {
            let start = self.pos;
            let rest = &self.source[start..];
            match self.byte(0) {
                b'[' => {
                    self.pos += 1;
                    nodes.push(self.legacy()?);
                }
                b'{' => {
                    self.pos += 1;
                    if matches!(self.word()?, "elsif" | "else" | "endif") {
                        if outermost {
                            self.pos = start;
                            return self.fail(EXPECTED_ENDIF);
                        }
                        return Ok(nodes);
                    }
                    self.nested(|p| p.macros(&mut nodes))?;
                }
                _ => {
                    self.pos += rest.find(['[', '{']).unwrap_or(rest.len());
                    nodes.push(Node::Text(self.span_from(start)));
                }
            }
        }
        if outermost { Ok(nodes) } else { self.fail(EXPECTED_ENDIF) }
    }

    fn legacy(&mut self) -> Parsed<Node> {
        let name = self.identifier()?;
        let index = if self.eat("[")? {
            let index = self.identifier()?;
            self.expect("]")?;
            Some(index)
        } else {
            None
        };
        self.expect("]")?;
        Ok(Node::Legacy { name, index })
    }

    /// Statements up to the closing brace.
    fn macros(&mut self, nodes: &mut Vec<Node>) -> Parsed<()> {
        let mut is_empty = true;
        loop {
            if self.eat("}")? {
                if is_empty {
                    self.pos -= 1;
                    return self.fail(EXPECTED_EXPRESSION);
                }
                return Ok(());
            }
            is_empty = false;
            if self.eat(";")? {
                continue;
            }
            if self.eat_word("if")? {
                nodes.push(self.nested(Self::if_block)?);
                continue;
            }
            nodes.push(self.statement()?);
            self.space()?;
            if !matches!(self.byte(0), b';' | b'}') {
                return self.fail("Expecting `;` or `}`.");
            }
        }
    }

    /// The rest of an `if`, up to and including `endif`.
    fn if_block(&mut self) -> Parsed<Node> {
        let mut branches = Vec::new();
        let condition = self.expression()?;
        branches.push((Some(condition), self.branch(false)?));
        loop {
            if self.eat_word("elsif")? {
                let condition = self.expression()?;
                branches.push((Some(condition), self.branch(false)?));
            } else if self.eat_word("else")? {
                branches.push((None, self.branch(true)?));
                break;
            } else {
                break;
            }
        }
        if self.eat_word("endif")? { Ok(Node::If(branches)) } else { self.fail(EXPECTED_ENDIF) }
    }

    /// One branch: either text, after a closing brace, or statements after `then`.
    fn branch(&mut self, is_else: bool) -> Parsed<Vec<Node>> {
        if self.eat("}")? {
            return self.text_block(false);
        }
        if !is_else && !self.eat_word("then")? {
            return self.fail("Expecting `}` or `then`.");
        }
        let mut nodes = Vec::new();
        loop {
            let word = self.word()?;
            if word == "endif" || (!is_else && matches!(word, "elsif" | "else")) {
                return Ok(nodes);
            }
            if self.eat(";")? {
                continue;
            }
            if self.eat_word("if")? {
                nodes.push(self.nested(Self::if_block)?);
                continue;
            }
            if self.at_end() {
                return self.fail(EXPECTED_ENDIF);
            }
            nodes.push(self.statement()?);
            if !matches!(self.word()?, "elsif" | "else" | "endif") && self.byte(0) != b';' {
                return self.fail("Expecting `;` or `endif`.");
            }
        }
    }

    fn statement(&mut self) -> Parsed<Node> {
        for (word, global) in [("local", false), ("global", true)] {
            if self.eat_word(word)? {
                let name = self.identifier()?;
                if name.is_ours || name.text.contains('.') {
                    return Err(Fault::new(name.span.start, "The names of variables have no dots."));
                }
                self.expect("=")?;
                return Ok(Node::Declare { global, name, value: self.assigned()? });
            }
        }
        let start = self.pos;
        let word = self.word()?;
        if !word.is_empty() && !KEYWORDS.contains(&word) {
            let target = self.reference()?;
            self.space()?;
            if self.byte(0) == b'=' && !matches!(self.byte(1), b'=' | b'~') {
                self.pos += 1;
                return Ok(Node::Assign { target, value: self.assigned()? });
            }
            self.pos = start;
        }
        self.expression().map(Node::Print)
    }

    /// The right side of an assignment.
    fn assigned(&mut self) -> Parsed<Assigned> {
        if self.eat_word("repeat")? {
            self.expect("(")?;
            let count = self.expression()?;
            self.expect(",")?;
            let value = self.expression()?;
            self.expect(")")?;
            return Ok(Assigned::Repeat(count, value));
        }
        self.space()?;
        let start = self.pos;
        if !self.eat("(")? {
            return self.expression().map(Assigned::Expr);
        }
        let mut items = Vec::new();
        if !self.eat(")")? {
            loop {
                items.push(self.expression()?);
                if !self.eat(",")? {
                    break;
                }
            }
            self.expect(")")?;
        }
        let span = self.span_from(start);
        // One value in parentheses makes a list, unless the expression goes on: `(1 + 2) * 3`.
        let ends =
            matches!(self.word()?, "elsif" | "else" | "endif") || matches!(self.byte(0), b';' | b'}' | 0);
        if items.len() == 1 && !ends {
            self.pos = start;
            return self.expression().map(Assigned::Expr);
        }
        Ok(Assigned::List(items, span))
    }

    fn identifier(&mut self) -> Parsed<Name> {
        let word = self.word()?;
        if word.is_empty() || KEYWORDS.contains(&word) {
            return self.fail("Expecting an identifier.");
        }
        let len = word.len();
        let start = self.pos;
        self.pos += len;
        Ok(Name::new(&self.source[start..self.pos], self.span_from(start)))
    }

    fn reference(&mut self) -> Parsed<Reference> {
        let name = self.identifier()?;
        let index = if self.eat("[")? {
            let index = self.nested(Self::additive)?;
            self.expect("]")?;
            Some(Box::new(index))
        } else {
            None
        };
        Ok(Reference { name, index })
    }

    fn expression(&mut self) -> Parsed<Expr> {
        self.nested(|p| {
            let condition = p.logical_or()?;
            if !p.eat("?")? {
                return Ok(condition);
            }
            let yes = p.expression()?;
            p.expect(":")?;
            let no = p.expression()?;
            let (span, height) =
                (condition.span.to(no.span), condition.height.max(yes.height).max(no.height));
            p.tree(span, height, ExprKind::Ternary(Box::new([condition, yes, no])))
        })
    }

    fn tree(&self, span: Span, child_height: u16, kind: ExprKind) -> Parsed<Expr> {
        if child_height >= MAX_HEIGHT {
            return Err(Fault::new(span.start, TOO_COMPLEX));
        }
        Ok(Expr { span, height: child_height + 1, kind })
    }

    fn binary(&self, op: Binary, left: Expr, right: Expr) -> Parsed<Expr> {
        let (span, height) = (left.span.to(right.span), left.height.max(right.height));
        self.tree(span, height, ExprKind::Binary(op, Box::new(left), Box::new(right)))
    }

    fn logical_or(&mut self) -> Parsed<Expr> {
        let mut left = self.logical_and()?;
        while self.eat_word("or")? || self.eat("||")? {
            let right = self.logical_and()?;
            left = self.binary(Binary::Or, left, right)?;
        }
        Ok(left)
    }

    fn logical_and(&mut self) -> Parsed<Expr> {
        let mut left = self.equality()?;
        while self.eat_word("and")? || self.eat("&&")? {
            let right = self.equality()?;
            left = self.binary(Binary::And, left, right)?;
        }
        Ok(left)
    }

    fn equality(&mut self) -> Parsed<Expr> {
        let mut left = self.relational()?;
        loop {
            let op = if self.eat("==")? {
                Binary::Equal
            } else if self.eat("!=")? || self.eat("<>")? {
                Binary::NotEqual
            } else if self.eat("=~")? {
                left = self.matches(left, false)?;
                continue;
            } else if self.eat("!~")? {
                left = self.matches(left, true)?;
                continue;
            } else {
                return Ok(left);
            };
            let right = self.relational()?;
            left = self.binary(op, left, right)?;
        }
    }

    fn matches(&mut self, text: Expr, negate: bool) -> Parsed<Expr> {
        let pattern = self.pattern(true)?;
        let span = self.span_from(text.span.start);
        self.tree(span, text.height, ExprKind::Matches { text: Box::new(text), pattern, negate })
    }

    fn relational(&mut self) -> Parsed<Expr> {
        let mut left = self.additive()?;
        loop {
            self.space()?;
            let op = match (self.byte(0), self.byte(1)) {
                (b'<', b'=') => Binary::LessEqual,
                (b'>', b'=') => Binary::GreaterEqual,
                (b'<', b'>') => return Ok(left),
                (b'<', _) => Binary::Less,
                (b'>', _) => Binary::Greater,
                _ => return Ok(left),
            };
            self.pos += if matches!(op, Binary::LessEqual | Binary::GreaterEqual) { 2 } else { 1 };
            let right = self.additive()?;
            left = self.binary(op, left, right)?;
        }
    }

    fn additive(&mut self) -> Parsed<Expr> {
        let mut left = self.multiplicative()?;
        loop {
            let op = if self.eat("+")? {
                Binary::Add
            } else if self.eat("-")? {
                Binary::Subtract
            } else {
                return Ok(left);
            };
            let right = self.multiplicative()?;
            left = self.binary(op, left, right)?;
        }
    }

    fn multiplicative(&mut self) -> Parsed<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = if self.eat("*")? {
                Binary::Multiply
            } else if self.eat("/")? {
                Binary::Divide
            } else if self.eat("%")? {
                Binary::Remainder
            } else {
                return Ok(left);
            };
            let right = self.unary()?;
            left = self.binary(op, left, right)?;
        }
    }

    fn unary(&mut self) -> Parsed<Expr> {
        self.space()?;
        let start = self.pos;
        let word = self.word()?;
        if !word.is_empty() {
            if !KEYWORDS.contains(&word) {
                let reference = self.reference()?;
                let height = reference.index.as_ref().map_or(0, |i| i.height);
                return self.tree(self.span_from(start), height, ExprKind::Variable(reference));
            }
            let word = word.to_owned();
            self.pos += word.len();
            return self.nested(|p| p.keyword(&word, start));
        }
        let wrap = |p: &mut Self, kind: fn(Box<Expr>) -> ExprKind| {
            p.pos += 1;
            let inner = p.nested(Self::unary)?;
            p.tree(p.span_from(start), inner.height, kind(Box::new(inner)))
        };
        match self.byte(0) {
            b'(' => {
                self.pos += 1;
                let inner = self.expression()?;
                self.expect(")")?;
                self.tree(self.span_from(start), inner.height, ExprKind::Same(Box::new(inner)))
            }
            b'-' => wrap(self, ExprKind::Negate),
            b'+' => wrap(self, ExprKind::Same),
            b'!' => wrap(self, ExprKind::Not),
            b'"' => self.string(),
            b'0'..=b'9' | b'.' => self.number(),
            _ => self.fail(EXPECTED_EXPRESSION),
        }
    }

    /// Constants and functions; the word is already consumed.
    fn keyword(&mut self, word: &str, start: usize) -> Parsed<Expr> {
        let leaf = |p: &Self, kind| p.tree(p.span_from(start), 0, kind);
        match word {
            "true" | "false" => return leaf(self, ExprKind::Bool(word == "true")),
            "not" => {
                let inner = self.unary()?;
                return self.tree(self.span_from(start), inner.height, ExprKind::Not(Box::new(inner)));
            }
            "and" | "else" | "elsif" | "endif" | "global" | "if" | "local" | "or" | "repeat" => {
                self.pos = start;
                return self.fail(EXPECTED_EXPRESSION);
            }
            _ => {}
        }
        self.expect("(")?;
        if matches!(word, "is_nil" | "empty" | "size") {
            let reference = self.reference()?;
            self.expect(")")?;
            let height = reference.index.as_ref().map_or(0, |i| i.height);
            let kind = match word {
                "is_nil" => ExprKind::IsNil(reference),
                "empty" => ExprKind::IsEmpty(reference),
                _ => ExprKind::Size(reference),
            };
            return self.tree(self.span_from(start), height, kind);
        }
        if matches!(word, "one_of" | "interpolate_table") {
            let value = self.unary()?;
            let mut height = value.height;
            let value = Box::new(value);
            let kind = if word == "one_of" {
                ExprKind::OneOf(value, self.one_of(&mut height)?)
            } else {
                ExprKind::InterpolateTable(value, self.table(&mut height)?)
            };
            self.expect(")")?;
            return self.tree(self.span_from(start), height, kind);
        }

        let first = self.expression()?;
        let mut height = first.height;
        let mut next = |p: &mut Self| -> Parsed<Expr> {
            p.expect(",")?;
            let arg = p.expression()?;
            height = height.max(arg.height);
            Ok(arg)
        };
        let kind = match word {
            "min" | "max" => ExprKind::MinMax { max: word == "max", args: Box::new([first, next(self)?]) },
            "random" => ExprKind::Random(Box::new([first, next(self)?])),
            "digits" | "zdigits" => {
                let width = Box::new(next(self)?);
                self.space()?;
                let decimals = if self.byte(0) == b',' { Some(Box::new(next(self)?)) } else { None };
                ExprKind::Digits { zeros: word == "zdigits", value: Box::new(first), width, decimals }
            }
            "regex_replace" => {
                self.expect(",")?;
                let pattern = self.pattern(false)?;
                ExprKind::RegexReplace { text: Box::new(first), pattern, replacement: Box::new(next(self)?) }
            }
            "filament_change" => ExprKind::FilamentChange(Box::new(first)),
            "int" => ExprKind::Round(Rounding::Truncate, Box::new(first)),
            "round" => ExprKind::Round(Rounding::Nearest, Box::new(first)),
            "ceil" => ExprKind::Round(Rounding::Up, Box::new(first)),
            _ => ExprKind::Round(Rounding::Down, Box::new(first)),
        };
        self.expect(")")?;
        self.tree(self.span_from(start), height, kind)
    }

    fn one_of(&mut self, height: &mut u16) -> Parsed<Vec<OneOf>> {
        let mut choices = Vec::new();
        if !self.eat(",")? {
            return Ok(choices);
        }
        loop {
            self.space()?;
            choices.push(match self.byte(0) {
                b')' => return Ok(choices),
                b'/' => OneOf::Pattern(self.pattern(true)?),
                first => {
                    self.pos += (first == b'~') as usize;
                    let expr = self.unary()?;
                    *height = expr.height.max(*height);
                    if first == b'~' { OneOf::Computed(expr) } else { OneOf::Text(expr) }
                }
            });
            self.eat(",")?;
        }
    }

    fn table(&mut self, height: &mut u16) -> Parsed<Vec<(Expr, Expr)>> {
        self.expect(",")?;
        let mut points = Vec::new();
        while self.eat("(")? {
            let x = self.unary()?;
            self.expect(",")?;
            let y = self.unary()?;
            self.expect(")")?;
            self.eat(",")?;
            *height = x.height.max(y.height).max(*height);
            points.push((x, y));
        }
        if points.is_empty() { self.fail("Expecting a table point.") } else { Ok(points) }
    }

    /// `/.../`
    fn pattern(&mut self, whole: bool) -> Parsed<Pattern> {
        self.space()?;
        if self.byte(0) != b'/' {
            return self.fail("Expecting a regular expression.");
        }
        let start = self.pos;
        self.patterns += 1;
        if self.patterns > MAX_PATTERNS {
            return self.fail(TOO_COMPLEX);
        }
        let text = self.delimited(b'/', "Expecting a regular expression.")?;
        Ok(compile(text, whole, start))
    }

    /// Text up to an unescaped delimiter, of which one is at the current position.
    fn delimited(&mut self, delimiter: u8, message: &'static str) -> Parsed<&str> {
        let start = self.pos + 1;
        let bytes = self.source.as_bytes();
        let mut end = start;
        loop {
            match bytes.get(end) {
                None => return self.fail(message),
                Some(b'\\') => end += 2,
                Some(b) if *b == delimiter => break,
                Some(_) => end += 1,
            }
        }
        self.pos = end + 1;
        Ok(&self.source[start..end])
    }

    fn string(&mut self) -> Parsed<Expr> {
        let start = self.pos;
        let text = self.delimited(b'"', "The string is not closed.")?;
        let mut out = String::with_capacity(text.len());
        let mut chars = text.char_indices();
        let mut value = Ok(());
        while let Some((i, c)) = chars.next() {
            let c = if c == '\\' {
                chars.next().map_or('\\', |(_, c)| c)
            } else {
                out.push(c);
                continue;
            };
            match c {
                'r' => out.push('\r'),
                'n' => out.push('\n'),
                '"' | '\\' => out.push(c),
                _ => {
                    value = Err(SharedFault { at: start + 1 + i, message: "Invalid escape sequence".into() });
                    break;
                }
            }
        }
        self.tree(self.span_from(start), 0, ExprKind::Str(value.map(|()| out.into())))
    }

    fn number(&mut self) -> Parsed<Expr> {
        let start = self.pos;
        let digits = |p: &mut Self| {
            let from = p.pos;
            while p.byte(0).is_ascii_digit() {
                p.pos += 1;
            }
            p.pos > from
        };
        let mut is_float = false;
        let mut has_digits = digits(self);
        if self.byte(0) == b'.' {
            self.pos += 1;
            is_float = true;
            has_digits |= digits(self);
        }
        if !has_digits {
            self.pos = start;
            return self.fail(EXPECTED_EXPRESSION);
        }
        if matches!(self.byte(0), b'e' | b'E') {
            let before = self.pos;
            self.pos += if matches!(self.byte(1), b'+' | b'-') { 2 } else { 1 };
            if digits(self) {
                is_float = true;
            } else {
                self.pos = before;
            }
        }
        let text = &self.source[start..self.pos];
        let kind = if is_float {
            text.parse().ok().map(ExprKind::Float)
        } else {
            text.parse().ok().map(ExprKind::Int)
        };
        match kind {
            Some(kind) => self.tree(self.span_from(start), 0, kind),
            None => Err(Fault::new(start, "The number is too large.")),
        }
    }
}

/// Compiles a regular expression. `whole` demands that it matches all of a text.
///
/// Dots match line breaks and anchors match at them, as in Boost's Perl syntax. Conditions on `printer_notes`, which
/// has several lines, rely on it.
pub(super) fn compile(pattern: &str, whole: bool, at: usize) -> Pattern {
    let text = if whole { format!(r"(?sm)\A(?:{pattern})\z") } else { format!("(?sm){pattern}") };
    let mut builder = fancy_regex::RegexBuilder::new(&text);
    builder
        .backtrack_limit(MAX_BACKTRACKING)
        .delegate_size_limit(MAX_PATTERN_SIZE)
        .max_prog_size(MAX_PATTERN_SIZE);
    builder.build().map(Box::new).map_err(|error| SharedFault {
        at,
        message: format!("Regular expression compilation failed: {error}").into(),
    })
}
