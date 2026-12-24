use std::borrow::Cow;

use memchr::{memchr, memchr2};

use super::chunks::Chunks;
use crate::error::{FormatError, Result};

/// Elements inside each other. Files of all formats need far fewer.
const MAX_DEPTH: usize = 64;

/// Elements and attributes of a file that is read as a tree.
const MAX_ITEMS: usize = 3_000_000;

pub(crate) enum Token<'a> {
    Start(Tag<'a>),
    End(&'a [u8]),
    /// Text between tags, with its escapes.
    Text(&'a [u8]),
}

pub(crate) struct Tag<'a> {
    pub name: &'a [u8],
    pub attributes: Attributes<'a>,
    /// Whether the element ends with this tag.
    pub is_empty: bool,
}

/// Goes through the attributes of a tag. Values still have their escapes.
#[derive(Clone)]
pub(crate) struct Attributes<'a>(&'a [u8]);

/// Splits what [`Chunks`] gives into tags and text.
pub(crate) struct Tokens<'a> {
    text: &'a [u8],
}

fn damaged(problem: &str) -> FormatError {
    FormatError::damaged("", problem)
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// A name without its prefix.
pub(crate) fn local(name: &[u8]) -> &[u8] {
    match memchr(b':', name) {
        Some(colon) => &name[colon + 1..],
        None => name,
    }
}

impl<'a> Tokens<'a> {
    pub fn new(text: &'a [u8]) -> Self {
        Self { text }
    }

    pub fn skip_space(&mut self) {
        while let Some((first, rest)) = self.text.split_first()
            && is_space(*first)
        {
            self.text = rest;
        }
    }

    /// What has not been read yet.
    pub fn rest(&self) -> &'a [u8] {
        self.text
    }

    pub fn next(&mut self) -> Result<Option<Token<'a>>> {
        loop {
            let Some(&first) = self.text.first() else { return Ok(None) };
            if first != b'<' {
                let end = memchr(b'<', self.text).unwrap_or(self.text.len());
                let (text, rest) = self.text.split_at(end);
                self.text = rest;
                if text.iter().all(|c| is_space(*c)) {
                    continue;
                }
                return Ok(Some(Token::Text(text)));
            }
            let end = end_of_tag(self.text).ok_or_else(|| damaged("a tag does not end"))?;
            let tag = &self.text[1..end];
            self.text = &self.text[end + 1..];
            return Ok(Some(match tag.first() {
                Some(b'/') => Token::End(tag[1..].trim_ascii_end()),
                _ => {
                    let (tag, is_empty) = match tag.strip_suffix(b"/") {
                        Some(tag) => (tag, true),
                        None => (tag, false),
                    };
                    let end = tag.iter().position(|c| is_space(*c)).unwrap_or(tag.len());
                    let (name, attributes) = tag.split_at(end);
                    if name.is_empty() {
                        return Err(damaged("a tag has no name"));
                    }
                    Token::Start(Tag { name, attributes: Attributes(attributes), is_empty })
                }
            }));
        }
    }
}

/// Finds the `>` that ends a tag; values may contain others.
fn end_of_tag(text: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        // Tags are short, so that this is faster than a search for three characters.
        let c = *text.get(at)?;
        match c {
            b'>' => return Some(at),
            b'"' | b'\'' => at += 1 + memchr(c, &text[at + 1..])? + 1,
            _ => at += 1,
        }
    }
}

impl<'a> Attributes<'a> {
    pub fn next(&mut self) -> Result<Option<(&'a [u8], &'a [u8])>> {
        let text = self.0.trim_ascii_start();
        if text.is_empty() {
            return Ok(None);
        }
        let equals =
            text.iter().position(|c| *c == b'=').ok_or_else(|| damaged("an attribute has no value"))?;
        let name = text[..equals].trim_ascii_end();
        let value = text[equals + 1..].trim_ascii_start();
        let quote = value.first().copied().filter(|c| matches!(c, b'"' | b'\''));
        let quote = quote.ok_or_else(|| damaged("the value of an attribute is not in quotes"))?;
        let end =
            value[1..].iter().position(|c| *c == quote).ok_or_else(|| damaged("a value does not end"))?;
        self.0 = &value[end + 2..];
        Ok(Some((name, &value[1..end + 1])))
    }
}

/// Resolves escapes. Line breaks in values stay, although they should count as spaces: the reference writes multi-line
/// G-code that way.
pub(crate) fn unescape(text: &[u8]) -> Cow<'_, str> {
    let plain = String::from_utf8_lossy(text);
    if memchr2(b'&', b'\r', text).is_none() {
        return plain;
    }
    let mut out = String::with_capacity(plain.len());
    let mut rest = plain.as_ref();
    while let Some(c) = rest.chars().next() {
        if c != '&' {
            rest = &rest[c.len_utf8()..];
            match c {
                '\r' if rest.starts_with('\n') => {}
                '\r' => out.push('\n'),
                c => out.push(c),
            }
            continue;
        }
        let entity = rest.find(';').filter(|end| *end < 12).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let code = name.strip_prefix('#')?;
                    char::from_u32(match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    })?
                }
            };
            Some((c, end + 1))
        });
        // Not every program escapes `&`.
        let (c, length) = entity.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out.into()
}

/// An element with everything in it, for files that are small.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    /// With its prefix.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.attribute(name)?.trim().parse().ok()
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |child| child.name == name)
    }

    pub fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name == name)
    }
}

/// Reads a whole file. Returns its outermost element.
pub(crate) fn parse(text: &[u8]) -> Result<Element> {
    let text = Chunks::new(text, usize::MAX).next()?.unwrap_or_default();
    let mut tokens = Tokens::new(&text);
    let mut open: Vec<Element> = Vec::new();
    let mut count = 0;
    loop {
        let Some(token) = tokens.next()? else { return Err(damaged("the file ends too early")) };
        let done = match token {
            Token::Text(text) => {
                if let Some(element) = open.last_mut() {
                    element.text.push_str(&unescape(text));
                }
                continue;
            }
            Token::Start(mut tag) => {
                count += 1;
                let mut element =
                    Element { name: String::from_utf8_lossy(tag.name).into_owned(), ..Default::default() };
                while let Some((name, value)) = tag.attributes.next()? {
                    let name = String::from_utf8_lossy(name).into_owned();
                    element.attributes.push((name, unescape(value).into_owned()));
                    count += 1;
                }
                if count > MAX_ITEMS {
                    return Err(FormatError::TooLarge("the number of elements".into()));
                }
                if !tag.is_empty {
                    if open.len() == MAX_DEPTH {
                        return Err(damaged("too many elements inside each other"));
                    }
                    open.push(element);
                    continue;
                }
                element
            }
            Token::End(name) => match open.pop() {
                Some(element) if element.name.as_bytes() == name => element,
                _ => return Err(damaged("the tags do not match")),
            },
        };
        match open.last_mut() {
            Some(parent) => parent.children.push(done),
            None => return Ok(done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_has_elements_values_and_text() {
        let text = b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- <no> --><a:b c = 'x > \"y\"&#10;&amp;&lt;' d=\"\">\r\n t&#x20;e <e/>\
            <![CDATA[1 < 2 & 3]]><f g=\"a & b &bad; \n\">\n</f ></a:b>";
        let root = parse(text).unwrap();
        assert_eq!(root.name, "a:b");
        assert_eq!(root.attribute("c"), Some("x > \"y\"\n&<"));
        assert_eq!(root.attribute("d"), Some(""));
        assert_eq!(root.text, "\n t e 1 < 2 & 3");
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.child("f").unwrap().attribute("g"), Some("a & b &bad; \n"));
    }

    #[test]
    fn damaged_files_are_refused() {
        for text in [
            "",
            "<a>",
            "<a></b>",
            "</a>",
            "<a b></a>",
            "<a b=c></a>",
            "<a b=\"c></a>",
            "<a",
            "< a/>",
            "<a><!-- </a>",
        ] {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
        assert!(parse("<a>".repeat(100_000).as_bytes()).is_err());
        assert!(matches!(parse(b"<!DOCTYPE a><a/>"), Err(FormatError::Unsupported(_))));
        assert!(matches!(parse(b"\xff\xfe<\0a\0/\0>\0"), Err(FormatError::Unsupported(_))));
    }

    #[test]
    fn cutting_a_stream_does_not_change_it() {
        let text =
            "<a><!-- x <b> --><b c='-->'/>text<![CDATA[<z>]]> more<?p <q>?><d>&lt;</d><!----></a>".repeat(3);
        let whole = Chunks::new(text.as_bytes(), usize::MAX).next().unwrap().unwrap();
        for size in 1..60 {
            let mut chunks = Chunks::new(text.as_bytes(), size);
            let mut joined = Vec::new();
            while let Some(chunk) = chunks.next().unwrap() {
                let mut tokens = Tokens::new(&chunk);
                while tokens.next().unwrap().is_some() {}
                joined.extend(chunk);
            }
            assert_eq!(String::from_utf8_lossy(&joined), String::from_utf8_lossy(&whole), "{size}");
        }
    }
}
