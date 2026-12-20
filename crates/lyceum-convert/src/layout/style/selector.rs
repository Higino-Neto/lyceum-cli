//! CSS selectors, matched against a document.
use crate::book::{Document, Element};

#[derive(Debug, PartialEq)]
pub(super) struct Selector {
    /// From the element itself outwards; each step says how it relates to the one before.
    steps: Vec<(Relation, Compound)>,
    pub pseudo: Pseudo,
    pub weight: (u16, u16, u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Pseudo {
    None,
    Before,
    After,
    FirstLetter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Relation {
    Itself,
    Ancestor,
    Parent,
    Previous,
    Earlier,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Compound {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    attributes: Vec<(String, Test, String)>,
    states: Vec<State>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Test {
    Exists,
    Equals,
    Word,
    Language,
    Starts,
    Ends,
    Contains,
}

#[derive(Debug, PartialEq)]
enum State {
    Root,
    Link,
    Empty,
    /// `an + b`, counted from the end, among elements of the same name.
    Nth(i32, i32, bool, bool),
    Not(Vec<Compound>),
    Any(Vec<Compound>),
    Never,
}

/// Where an element stands; built once for a document.
#[derive(Clone, Copy, Default)]
pub(super) struct Place {
    pub parent: u32,
    /// The element before it under the same parent, or itself for the first.
    previous: u32,
    number: u32,
    from_end: u32,
}

pub(super) fn places(doc: &Document) -> Vec<Place> {
    let mut places = vec![Place::default(); doc.nodes().len()];
    for parent in 0..places.len() {
        if doc.element(parent).is_none() {
            continue;
        }
        let mut previous = None;
        let mut count = 0;
        for (i, _) in doc.children(parent) {
            count += 1;
            places[i] = Place {
                parent: parent as u32,
                previous: previous.unwrap_or(i) as u32,
                number: count,
                from_end: 0,
            };
            previous = Some(i);
        }
        for (i, _) in doc.children(parent) {
            places[i].from_end = count + 1 - places[i].number;
        }
    }
    places
}

struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn eat(&mut self, what: &str) -> bool {
        match self.rest.strip_prefix(what) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn name(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut chars = self.rest.char_indices();
        let mut end = self.rest.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => out.extend(chars.next().map(|c| c.1)),
                c if c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii() => out.push(c),
                _ => {
                    end = i;
                    break;
                }
            }
        }
        self.rest = &self.rest[end..];
        (!out.is_empty()).then_some(out)
    }

    /// What is between parentheses, when they come next.
    fn argument(&mut self) -> Option<&'a str> {
        let inside = self.rest.strip_prefix('(')?;
        let mut depth = 1;
        for (i, c) in inside.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                self.rest = &inside[i + 1..];
                return Some(inside[..i].trim());
            }
        }
        None
    }

    fn compound(&mut self, weight: &mut (u16, u16, u16), pseudo: &mut Pseudo) -> Option<Compound> {
        let mut out = Compound::default();
        let start = self.rest.len();
        if !self.eat("*") {
            if let Some(name) = self.name() {
                out.tag = Some(name.to_ascii_lowercase());
                weight.2 += 1;
            }
        }
        if self.eat("|") {
            out.tag = self.name().map(|n| n.to_ascii_lowercase());
        }
        loop {
            if self.eat("#") {
                out.id = Some(self.name()?);
                weight.0 += 1;
            } else if self.eat(".") {
                out.classes.push(self.name()?);
                weight.1 += 1;
            } else if self.eat("[") {
                let end = self.rest.find(']')?;
                out.attributes.push(attribute(&self.rest[..end])?);
                self.rest = &self.rest[end + 1..];
                weight.1 += 1;
            } else if self.eat("::") || self.rest.starts_with(':') {
                self.eat(":");
                let name = self.name()?.to_ascii_lowercase();
                match name.as_str() {
                    "before" => *pseudo = Pseudo::Before,
                    "after" => *pseudo = Pseudo::After,
                    "first-letter" => *pseudo = Pseudo::FirstLetter,
                    _ => {
                        out.states.push(self.state(&name, weight)?);
                        weight.1 += 1;
                    }
                }
            } else {
                break;
            }
        }
        (self.rest.len() < start).then_some(out)
    }

    fn state(&mut self, name: &str, weight: &mut (u16, u16, u16)) -> Option<State> {
        Some(match name {
            "root" => State::Root,
            "link" | "any-link" => State::Link,
            "empty" => State::Empty,
            "first-child" => State::Nth(0, 1, false, false),
            "last-child" => State::Nth(0, 1, true, false),
            "first-of-type" => State::Nth(0, 1, false, true),
            "last-of-type" => State::Nth(0, 1, true, true),
            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                let (a, b) = formula(self.argument()?)?;
                State::Nth(a, b, name.contains("last"), name.ends_with("type"))
            }
            "not" | "is" | "where" | "matches" => {
                let argument = self.argument()?;
                let mut ignored = (0, 0, 0);
                let list: Option<Vec<Compound>> = argument
                    .split(',')
                    .map(|s| {
                        let mut reader = Reader { rest: s.trim() };
                        let one = reader.compound(&mut ignored, &mut Pseudo::None.clone())?;
                        reader.rest.is_empty().then_some(one)
                    })
                    .collect();
                if name != "where" {
                    weight.1 += ignored.1.min(1);
                }
                if name == "not" {
                    State::Not(list?)
                } else {
                    State::Any(list?)
                }
            }
            "visited" | "hover" | "active" | "focus" | "target" | "checked" | "disabled" => State::Never,
            _ => return None,
        })
    }
}

fn attribute(inside: &str) -> Option<(String, Test, String)> {
    let clean = |name: &str| {
        name.trim().trim_start_matches("*|").replace('|', ":").replace('\\', "").to_ascii_lowercase()
    };
    let Some(at) = inside.find('=') else {
        return Some((clean(inside), Test::Exists, String::new()));
    };
    let (test, cut) = match inside.as_bytes().get(at.checked_sub(1)?)? {
        b'~' => (Test::Word, 1),
        b'|' => (Test::Language, 1),
        b'^' => (Test::Starts, 1),
        b'$' => (Test::Ends, 1),
        b'*' => (Test::Contains, 1),
        _ => (Test::Equals, 0),
    };
    let value = inside[at + 1..].trim();
    let value = match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split(quote).next()?,
        _ => value.split_whitespace().next()?,
    };
    Some((clean(&inside[..at - cut]), test, value.to_owned()))
}

fn formula(text: &str) -> Option<(i32, i32)> {
    let text: String = text.to_ascii_lowercase().split_whitespace().collect();
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some((a, b)) = text.split_once('n') else { return Some((0, text.parse().ok()?)) };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => a.parse().ok()?,
    };
    Some((a, if b.is_empty() { 0 } else { b.parse().ok()? }))
}

impl Selector {
    /// `None` for one that cannot be understood, which by the rules of CSS matches nothing.
    pub fn parse(text: &str) -> Option<Selector> {
        let mut reader = Reader { rest: text.trim() };
        let (mut weight, mut pseudo) = ((0, 0, 0), Pseudo::None);
        let mut parts = vec![(Relation::Itself, reader.compound(&mut weight, &mut pseudo)?)];
        loop {
            let spaced = reader.rest.starts_with(char::is_whitespace);
            reader.rest = reader.rest.trim_start();
            if reader.rest.is_empty() {
                break;
            }
            let relation = if reader.eat(">") {
                Relation::Parent
            } else if reader.eat("+") {
                Relation::Previous
            } else if reader.eat("~") {
                Relation::Earlier
            } else if spaced {
                Relation::Ancestor
            } else {
                return None;
            };
            reader.rest = reader.rest.trim_start();
            parts.push((relation, reader.compound(&mut weight, &mut pseudo)?));
        }
        if pseudo != Pseudo::None {
            weight.2 += 1;
        }
        // The relation written before a part belongs to the next one outwards.
        let mut steps = Vec::with_capacity(parts.len());
        let mut relation = Relation::Itself;
        for (written, compound) in parts.into_iter().rev() {
            steps.push((relation, compound));
            relation = written;
        }
        Some(Selector { steps, pseudo, weight })
    }

    /// The part that describes the element itself.
    pub fn subject(&self) -> &Compound {
        &self.steps[0].1
    }

    pub fn matches(&self, doc: &Document, places: &[Place], index: usize) -> bool {
        self.matches_from(0, doc, places, index)
    }

    fn matches_from(&self, step: usize, doc: &Document, places: &[Place], index: usize) -> bool {
        let Some((relation, compound)) = self.steps.get(step) else { return true };
        let test = |i: usize| compound.matches(doc, places, i) && self.matches_from(step + 1, doc, places, i);
        match relation {
            Relation::Itself => test(index),
            Relation::Parent => index != 0 && test(places[index].parent as usize),
            Relation::Ancestor => {
                let mut at = index;
                while at != 0 {
                    at = places[at].parent as usize;
                    if test(at) {
                        return true;
                    }
                }
                false
            }
            Relation::Previous => {
                let before = places[index].previous as usize;
                before != index && test(before)
            }
            Relation::Earlier => {
                let mut at = index;
                while places[at].previous as usize != at && at != 0 {
                    at = places[at].previous as usize;
                    if test(at) {
                        return true;
                    }
                }
                false
            }
        }
    }
}

impl Compound {
    fn matches(&self, doc: &Document, places: &[Place], index: usize) -> bool {
        let Some(element) = doc.element(index) else { return false };
        self.tag.as_ref().is_none_or(|t| doc.name(element).eq_ignore_ascii_case(t))
            && self.id.as_ref().is_none_or(|id| doc.attribute(element, "id") == Some(id))
            && (self.classes.is_empty() || {
                let own = doc.attribute(element, "class").unwrap_or("");
                self.classes.iter().all(|c| own.split_ascii_whitespace().any(|o| o == c))
            })
            && self.attributes.iter().all(|a| holds(a, doc, element))
            && self.states.iter().all(|s| s.holds(doc, places, index, element))
    }
}

fn holds((name, test, wanted): &(String, Test, String), doc: &Document, element: &Element) -> bool {
    let Some(value) = doc.attribute(element, name) else { return false };
    match test {
        Test::Exists => true,
        Test::Equals => value == wanted,
        Test::Word => value.split_ascii_whitespace().any(|w| w == wanted),
        Test::Language => value.strip_prefix(&**wanted).is_some_and(|r| r.is_empty() || r.starts_with('-')),
        Test::Starts => !wanted.is_empty() && value.starts_with(&**wanted),
        Test::Ends => !wanted.is_empty() && value.ends_with(&**wanted),
        Test::Contains => !wanted.is_empty() && value.contains(&**wanted),
    }
}

impl State {
    fn holds(&self, doc: &Document, places: &[Place], index: usize, element: &Element) -> bool {
        match self {
            State::Root => index == 0,
            State::Link => doc.name(element) == "a" && doc.attribute(element, "href").is_some(),
            State::Empty => doc.text_content(index).is_empty() && doc.children(index).next().is_none(),
            State::Not(list) => !list.iter().any(|c| c.matches(doc, places, index)),
            State::Any(list) => list.iter().any(|c| c.matches(doc, places, index)),
            State::Never => false,
            &State::Nth(a, b, from_end, same_name) => {
                let number = if same_name {
                    let siblings = doc.children(places[index].parent as usize);
                    let same = siblings.filter(|(_, e)| doc.name(e) == doc.name(element));
                    let counted = same.filter(|(i, _)| if from_end { *i >= index } else { *i <= index });
                    counted.count() as i32
                } else if from_end {
                    places[index].from_end as i32
                } else {
                    places[index].number as i32
                };
                if a == 0 {
                    number == b
                } else {
                    (number - b) % a == 0 && (number - b) / a >= 0
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::parse_xml;

    #[test]
    fn matches_like_a_browser() {
        let doc = parse_xml("<r><a class='x y' id='i'/><b><c epub-type='t u'/></b><b/><d href='/z.x'/></r>")
            .unwrap();
        let places = places(&doc);
        let hits = |text: &str| {
            let selector = Selector::parse(text)?;
            let hit = |i: &usize| doc.element(*i).is_some() && selector.matches(&doc, &places, *i);
            Some(
                (0..doc.nodes().len())
                    .filter(hit)
                    .map(|i| doc.name(doc.element(i).unwrap()))
                    .collect::<String>(),
            )
        };
        for (text, wanted) in [
            ("a", "a"),
            (".x.y", "a"),
            (".x .y", ""),
            ("#i + b", "b"),
            ("a ~ b", "bb"),
            ("r > c", ""),
            ("r c", "c"),
            ("r>b>c[epub-type~=\"u\"]", "c"),
            ("b:nth-child(odd)", "b"),
            ("b:last-of-type", "b"),
            ("b:not(:first-child):empty", "b"),
            ("[href$='.x']", "d"),
            ("*:hover", ""),
            (":is(a, d)", "ad"),
        ] {
            assert_eq!(hits(text).as_deref(), Some(wanted), "{text}");
        }
        for bad in ["", "a >", "a::selection", "a{", ":has(b)", "a:not(b c)", "[", "a$"] {
            assert_eq!(Selector::parse(bad), None, "{bad}");
        }
        assert_eq!(Selector::parse("a#b.c d::before").unwrap().weight, (1, 1, 3));
    }
}
