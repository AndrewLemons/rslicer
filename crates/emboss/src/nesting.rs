//! How deep a drawing leads from one element to the next. The parser and we follow all of it on the stack, whose end is
//! the end of the program.

use rustc_hash::FxHashMap;
use usvg::roxmltree::{Document, Node};

/// Steps from an element to its children and to what they refer to, one after the other. Drawing programs need some
/// dozens.
const MOST: usize = 500;

/// Where a step can lead to.
#[derive(Clone, Copy)]
enum Place<'a, 'input> {
    Element(Node<'a, 'input>),
    /// All elements with a name, or all that style sheets apply to something. Together, so that there are no more steps
    /// than there is text.
    Shared(usize),
}

/// Whether nothing in a drawing leads too deep, or back to itself.
pub(crate) fn is_shallow(document: &Document) -> bool {
    let graph = Graph::new(document);
    // Steps from here to the end, once known. Those that are being looked at are on the way.
    const UNKNOWN: u16 = u16::MAX;
    const ON_THE_WAY: u16 = u16::MAX - 1;
    let elements = document.descendants().count();
    let mut depths = vec![UNKNOWN; elements + graph.shared.len()];
    let index = |place: Place| match place {
        Place::Element(node) => node.id().get_usize(),
        Place::Shared(i) => elements + i,
    };
    let mut way = vec![(Place::Element(document.root()), graph.next(Place::Element(document.root())), 0u16)];
    depths[0] = ON_THE_WAY;
    while let Some((place, next, deepest)) = way.last_mut() {
        let Some(step) = next.pop() else {
            let depth = *deepest + 1;
            depths[index(*place)] = depth;
            way.pop();
            if let Some((_, _, deepest)) = way.last_mut() {
                *deepest = depth.max(*deepest);
            }
            continue;
        };
        match depths[index(step)] {
            ON_THE_WAY => return false,
            UNKNOWN => {
                depths[index(step)] = ON_THE_WAY;
                way.push((step, graph.next(step), 0));
                if way.len() > MOST {
                    return false;
                }
            }
            depth => {
                *deepest = depth.max(*deepest);
                if way.len() + usize::from(depth) > MOST {
                    return false;
                }
            }
        }
    }
    true
}

struct Graph<'a, 'input> {
    /// Places in `shared`: `#name` for elements, and `.class`, `tag`, `@name` and `*` for what style sheets say about them.
    names: FxHashMap<String, usize>,
    shared: Vec<Vec<Place<'a, 'input>>>,
}

impl<'a, 'input> Graph<'a, 'input> {
    fn new(document: &'a Document<'input>) -> Self {
        let mut graph = Self { names: FxHashMap::default(), shared: Vec::new() };
        for node in document.descendants().filter(Node::is_element) {
            if let Some(name) = node.attribute("id") {
                let i = graph.share(format!("#{name}"));
                graph.shared[i].push(Place::Element(node));
            }
        }
        for sheet in document.descendants().filter(|n| n.tag_name().name() == "style") {
            let text: String = sheet.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect();
            graph.read_sheet(&text);
        }
        graph
    }

    fn share(&mut self, name: String) -> usize {
        *self.names.entry(name).or_insert_with(|| {
            self.shared.push(Vec::new());
            self.shared.len() - 1
        })
    }

    /// Notes which elements a style sheet makes refer to others. If in doubt, it is more than there are.
    fn read_sheet(&mut self, text: &str) {
        let mut plain = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, comment)) = rest.split_once("/*") {
            plain.push_str(before);
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        }
        plain.push_str(rest);
        for rule in plain.split('}') {
            let Some((selectors, body)) = rule.rsplit_once('{') else { continue };
            let targets: Vec<_> =
                urls(body).filter_map(|name| self.names.get(&format!("#{name}")).copied()).collect();
            if targets.is_empty() {
                continue;
            }
            // All selectors of a rule lead to one place, and from there to all of its targets.
            self.shared.push(targets.into_iter().map(Place::Shared).collect());
            let rule = Place::Shared(self.shared.len() - 1);
            let selectors = selectors.rsplit('{').next().unwrap_or_default();
            for selector in selectors.split(',') {
                let i = self.share(key_of(selector));
                self.shared[i].push(rule);
            }
        }
    }

    fn next(&self, place: Place<'a, 'input>) -> Vec<Place<'a, 'input>> {
        let node = match place {
            Place::Shared(i) => return self.shared[i].clone(),
            Place::Element(node) => node,
        };
        let mut next: Vec<_> = node.children().filter(Node::is_element).map(Place::Element).collect();
        if !node.is_element() {
            return next;
        }
        let mut add = |name: &str| next.extend(self.names.get(name).map(|i| Place::Shared(*i)));
        add("*");
        add(node.tag_name().name());
        for attribute in node.attributes() {
            let value = attribute.value();
            match attribute.name() {
                "id" => add(&format!("@{value}")),
                "class" => value.split_ascii_whitespace().for_each(|class| add(&format!(".{class}"))),
                // Links are for clicking.
                "href" if node.tag_name().name() != "a" => add(value.trim()),
                _ => urls(value).for_each(|name| add(&format!("#{name}"))),
            }
        }
        next
    }
}

/// What the elements that a selector is about have in common: the last part of `g > .a rect#b`.
fn key_of(selector: &str) -> String {
    let last = selector.trim().rsplit([' ', '\t', '\r', '\n', '>', '+', '~']).next().unwrap_or_default();
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii();
    let name = |text: &str| text.chars().take_while(|c| is_name(*c)).collect::<String>();
    if last.contains(['\\', '[', ':']) {
        "*".into()
    } else if let Some((_, id)) = last.split_once('#') {
        format!("@{}", name(id))
    } else if let Some((_, class)) = last.split_once('.') {
        format!(".{}", name(class))
    } else {
        let tag = name(last);
        if tag.is_empty() { "*".into() } else { tag }
    }
}

/// The names in all `url(#name)`.
fn urls(text: &str) -> impl Iterator<Item = &str> {
    text.split("url(").skip(1).filter_map(|rest| {
        let inside = rest.split(')').next()?.trim().trim_matches(['"', '\'']).trim();
        inside.strip_prefix('#')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EmbossError, SVG_TOLERANCE, Svg};

    fn drawing(defs: &str, body: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><defs>{defs}</defs>{body}</svg>"##
        )
    }

    /// Elements that each refer to the next.
    fn chain(count: usize, link: impl Fn(usize) -> String) -> String {
        let links: String = (0..count).map(link).collect();
        drawing(
            &links,
            r##"<rect width="9" height="9" clip-path="url(#n0)" mask="url(#n0)" filter="url(#n0)" marker-start="url(#n0)" stroke="url(#n0)" fill="url(#n0)"/><use href="#n0"/><path d="M0 0L9 0L9 9" marker-mid="url(#n0)"/>"##,
        )
    }

    type Link = fn(usize) -> String;
    const RECT: &str = r##"<rect width="50" height="50""##;

    const LINKS: [Link; 9] = [
        |i| format!(r##"<clipPath id="n{i}" clip-path="url(#n{})">{RECT}/></clipPath>"##, i + 1),
        |i| format!(r##"<clipPath id="n{i}">{RECT} clip-path="url( '#n{}' )"/></clipPath>"##, i + 1),
        |i| format!(r##"<mask id="n{i}" mask="url(#n{})">{RECT}/></mask>"##, i + 1),
        |i| format!(r##"<mask id="n{i}">{RECT} style="fill:red;mask:url(#n{})"/></mask>"##, i + 1),
        |i| {
            format!(
                r##"<pattern id="n{i}" width="9" height="9" patternUnits="userSpaceOnUse">{RECT} fill="url(#n{})"/></pattern>"##,
                i + 1
            )
        },
        |i| {
            format!(
                r##"<marker id="n{i}" markerWidth="9" markerHeight="9"><path d="M0 0L9 0L9 9" marker-mid="url(#n{})"/></marker>"##,
                i + 1
            )
        },
        |i| {
            format!(
                r##"<filter id="n{i}"><feImage href="#e{i}"/></filter><g id="e{i}" filter="url(#n{})">{RECT}/></g>"##,
                i + 1
            )
        },
        |i| format!(r##"<g id="n{i}"><use xlink:href="#n{}"/>{RECT}/></g>"##, i + 1),
        |i| {
            format!(
                r##"<style>.c{i}, #n{i} {{ clip-path: url("#n{}") }}</style><clipPath id="n{i}">{RECT}/></clipPath>"##,
                i + 1
            )
        },
    ];

    #[test]
    fn long_chains_are_refused_and_short_ones_drawn() {
        for (kind, link) in LINKS.into_iter().enumerate() {
            for count in [2000, 30_000] {
                let error = Svg::parse(chain(count, link).as_bytes()).unwrap_err();
                assert!(matches!(error, EmbossError::TooDeep), "{kind}: {error}");
            }
            for count in [3, 120] {
                let read = Svg::parse(chain(count, link).as_bytes());
                let read = read.unwrap_or_else(|error| panic!("{kind}, {count}: {error}"));
                read.drawing(SVG_TOLERANCE, Default::default()).unwrap();
            }
        }
    }

    #[test]
    fn deep_groups_are_refused() {
        for count in [2000, 200_000] {
            let body = format!("{}{RECT}/>{}", "<g opacity=\"0.5\">".repeat(count), "</g>".repeat(count));
            assert!(Svg::parse(drawing("", &body).as_bytes()).is_err());
        }
    }

    #[test]
    fn circles_are_refused() {
        let own = drawing(&format!(r##"<clipPath id="a">{RECT} clip-path="url(#a)"/></clipPath>"##), "");
        assert!(matches!(Svg::parse(own.as_bytes()), Err(EmbossError::TooDeep)));
    }

    #[test]
    fn usual_drawings_are_shallow() {
        // As Illustrator writes them, with links back for clicking.
        let clips: String =
            (0..3000).map(|i| format!(r##"<clipPath id="c{i}">{RECT}/></clipPath>"##)).collect();
        let rules: String = (0..3000).map(|i| format!(".k{i}{{clip-path:url(#c{i});}}")).collect();
        let shapes: String =
            (0..3000).map(|i| format!(r##"<a href="#top"><g class="k{i}">{RECT}/></g></a>"##)).collect();
        let text = drawing(
            &format!("<style>/* {{ */{rules}</style>{clips}"),
            &format!(r##"<g id="top">{shapes}</g>"##),
        );
        assert!(is_shallow(&Document::parse(&text).unwrap()));
    }

    #[test]
    fn selectors_are_about_their_last_part() {
        for (selector, key) in [
            ("rect", "rect"),
            (" g > .a ", ".a"),
            ("svg rect#b", "@b"),
            ("*", "*"),
            ("g:first-child", "*"),
            ("path.x.y", ".x"),
        ] {
            assert_eq!(key_of(selector), key);
        }
    }
}
