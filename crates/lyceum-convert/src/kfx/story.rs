//! Sections and their stories to pages.
use super::ion::Value;
use super::{kind, style, Parts};
use crate::book::build::{escape, escape_attribute, page};
use crate::book::pack::Pages;
use crate::error::Error;
use crate::report::Warning;
use crate::util::text::collapse;
use crate::util::{media, path};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::fmt::Write;

const STYLE_PATH: &str = "style.css";

/// Element and letter.
type Place = (i64, usize);

fn place(value: &Value) -> Option<Place> {
    let letter = value.get(143).number().unwrap_or(0.0) as usize;
    Some((value.get(155).number()? as i64, letter))
}

struct Writer<'p, 'a> {
    parts: &'p Parts<'a>,
    /// Places something leads to, by element.
    wanted: FxHashMap<i64, BTreeSet<usize>>,
    /// The page each element is on.
    homes: FxHashMap<i64, usize>,
    /// Styles in use, with the class of each.
    styles: FxHashMap<String, String>,
    sheet: String,
    out: String,
    /// Elements without a page of their own that this reader cannot show.
    drawings: usize,
    media: usize,
    missing: usize,
    language: String,
}

pub(super) fn pages(parts: &Parts, warnings: &mut Vec<Warning>) -> Result<Pages, Error> {
    let mut sections: Vec<String> = Vec::new();
    for source in [kind::DOCUMENT, kind::METADATA] {
        // The first order is that of the text.
        let order = parts.only(source).get(169).list().first().map(|o| o.get(170).list()).unwrap_or_default();
        if sections.is_empty() {
            sections.extend(order.iter().filter_map(Value::name));
        }
    }
    sections.retain(|s| parts.get(kind::SECTION, s).is_some());
    if sections.is_empty() {
        sections.extend(parts.all(kind::SECTION).map(|s| s.0.to_owned()));
    }
    if sections.is_empty() {
        return Err(Error::Damaged(
            "this KFX container holds no text; the rest of the book is in other files",
        ));
    }

    let mut pages = Pages::default();
    facts(parts, &mut pages);
    let mut writer = Writer {
        parts,
        wanted: FxHashMap::default(),
        homes: FxHashMap::default(),
        styles: FxHashMap::default(),
        sheet: String::from("p, h1, h2, h3, h4, h5, h6, ul, ol, table { margin: 0; }\nh1, h2, h3, h4, h5, h6 { font-size: 1em; font-weight: normal; }\nimg { max-width: 100%; }\nrt { font-size: 0.5em; }\n"),
        out: String::new(),
        drawings: 0,
        media: 0,
        missing: 0,
        language: pages.language.clone().unwrap_or_default(),
    };
    let document = parts.only(kind::DOCUMENT);
    pages.backwards = document.get(192).symbol() == Some(375);
    if style::declarations(document).contains("vertical-rl") {
        writer.sheet.push_str("body { writing-mode: vertical-rl; }\n");
    }
    fonts(parts, &mut writer.sheet, &mut pages);

    let lists = navigation(parts);
    for anchor in parts.all(kind::ANCHOR) {
        writer.want(place(anchor.1.get(183)));
    }
    let mut entries = Vec::new();
    for list in &lists {
        units(list.1, 0, &mut entries);
    }
    entries.iter().for_each(|e| writer.want(e.3));
    for (number, name) in sections.iter().enumerate() {
        for template in writer.templates(name) {
            writer.locate(template, number, 0);
        }
    }

    for (number, name) in sections.iter().enumerate() {
        writer.out.clear();
        for template in writer.templates(name) {
            writer.element(template, 0);
        }
        let body = std::mem::take(&mut writer.out);
        let source = page(&pages.title, None, Some(&format!("../{STYLE_PATH}")), &body);
        pages.order.push(section_path(number));
        pages.files.push((section_path(number), source.into_bytes()));
    }
    let of = |wanted: u32| {
        let mut out = Vec::new();
        lists.iter().filter(|l| l.0 == wanted).for_each(|l| units(l.1, 0, &mut out));
        out
    };
    let titles = of(212);
    let href = |place: Option<Place>| Some(writer.href(place?));
    pages.contents =
        titles.into_iter().map(|(depth, title, _, p)| (depth, title, href(p).flatten())).collect();
    pages.contents.retain(|c| !c.1.is_empty());
    pages.numbers = of(237).into_iter().filter_map(|(_, label, _, p)| Some((label, href(p)??))).collect();
    pages.start = of(236).into_iter().find(|e| e.2 == Some(396)).and_then(|e| href(e.3)?);
    for (what, count) in [("drawings", writer.drawings), ("sounds and videos", writer.media)] {
        if count > 0 {
            warnings.push(Warning::Removed { what: what.into(), count });
        }
    }
    if writer.missing > 0 {
        warnings.push(Warning::MissingMedia { count: writer.missing });
    }
    let sheet = std::mem::take(&mut writer.sheet);
    pages.files.push((STYLE_PATH.into(), sheet.into_bytes()));
    pictures(parts, &mut pages);
    Ok(pages)
}

fn section_path(number: usize) -> String {
    format!("text/{:04}.xhtml", number + 1)
}

/// Where a picture lies in the new book.
fn picture_path(location: &str, data: &[u8]) -> String {
    let name = location.rsplit('/').next().unwrap_or(location);
    let drawing = || memchr::memmem::find(&data[..data.len().min(2048)], b"<svg").map(|_| "image/svg+xml");
    let extension = media::sniff(data).or_else(drawing).map_or("bin", media::extension);
    format!("images/{}.{extension}", path::normalize(name).replace(['.', ':'], "-"))
}

fn pictures(parts: &Parts, pages: &mut Pages) {
    let mut done = FxHashSet::default();
    let cover = pages.cover.take();
    for (name, resource) in parts.all(kind::RESOURCE) {
        let Some(location) = resource.get(165).name() else { continue };
        let Some(data) = parts.files.get(&location) else { continue };
        let path = picture_path(&location, data);
        if cover.as_deref() == Some(name) {
            pages.cover = Some(path.clone());
        }
        if done.insert(path.clone()) && !path.ends_with(".bin") {
            pages.files.push((path, data.to_vec()));
        }
    }
}

fn fonts(parts: &Parts, sheet: &mut String, pages: &mut Pages) {
    for (_, font) in parts.all(kind::FONT) {
        let Some(location) = font.get(165).name() else { continue };
        let Some(data) = parts.files.get(&location) else { continue };
        let extension = match data.get(..4) {
            Some(b"OTTO") => "otf",
            Some(b"\0\x01\0\0" | b"true") => "ttf",
            _ => continue,
        };
        let name = location.rsplit('/').next().unwrap_or(&location);
        let path = format!("fonts/{}.{extension}", path::normalize(name));
        let about = style::declarations(font);
        if !about.contains("font-family") {
            continue;
        }
        let _ = writeln!(sheet, "@font-face {{ {about}; src: url(\"{}\"); }}", path::encode(&path));
        if !pages.files.iter().any(|f| f.0 == path) {
            pages.files.push((path, data.to_vec()));
        }
    }
}

/// Title, authors and the rest, as old and new books write them.
fn facts(parts: &Parts, pages: &mut Pages) {
    let mut found: Vec<(String, String)> = Vec::new();
    for group in parts.all(kind::FACTS).flat_map(|f| f.1.get(491).list()) {
        for fact in group.get(258).list() {
            if let (Some(key), Some(value)) = (fact.get(492).text(), fact.get(307).name()) {
                found.push((key.to_owned(), value));
            }
        }
    }
    const OLD: [(u32, &str); 7] = [
        (10, "language"),
        (153, "title"),
        (154, "description"),
        (222, "author"),
        (232, "publisher"),
        (424, "cover_image"),
        (224, "asset_id"),
    ];
    if let Value::Struct(fields) = parts.only(kind::METADATA) {
        for (field, value) in fields {
            let name = OLD.iter().find(|o| o.0 == *field && !found.iter().any(|f| f.0 == o.1));
            if let (Some((_, name)), Some(value)) = (name, value.name()) {
                found.push(((*name).to_owned(), value));
            }
        }
    }
    for (key, value) in found {
        let value = collapse(&value);
        match key.as_str() {
            _ if value.is_empty() => {}
            "title" => pages.title = value,
            "author" => pages.authors.push(value),
            "publisher" => pages.publisher = value,
            "description" => pages.description = value,
            "language" => pages.language = Some(value),
            "cover_image" => pages.cover = Some(value),
            "ASIN" => pages.identifiers.push(("MOBI-ASIN".into(), value)),
            _ => {}
        }
    }
}

/// The lists of places of a book, with the kind of each.
fn navigation<'p, 'a>(parts: &'p Parts<'a>) -> Vec<(u32, &'p Value<'a>)> {
    let root = parts.only(kind::NAVIGATION);
    // One for each reading order.
    let first = root.list().first().unwrap_or(root);
    let mut out = Vec::new();
    for list in first.get(392).list() {
        let named = list.name().and_then(|n| parts.get(kind::NAVIGATION_LIST, &n));
        let list = named.unwrap_or(list);
        out.extend(list.get(235).symbol().map(|kind| (kind, list)));
    }
    out
}

/// Depth, label, kind and place of the entries below one.
fn units(list: &Value, depth: usize, out: &mut Vec<(usize, String, Option<u32>, Option<Place>)>) {
    for unit in list.get(247).list().iter().filter(|_| depth < 100) {
        let label = collapse(unit.get(241).get(244).text().unwrap_or(""));
        out.push((depth, label, unit.get(238).symbol(), place(unit.get(246))));
        units(unit, depth + 1, out);
    }
}

/// Something over a run of letters.
struct Event<'v, 'a> {
    start: usize,
    end: usize,
    what: &'v Value<'a>,
}

/// A letter, or an element among them.
enum Inline<'v, 'a> {
    Letter(char),
    Element(&'v Value<'a>),
}

impl<'p, 'a> Writer<'p, 'a> {
    fn want(&mut self, place: Option<Place>) {
        if let Some((element, letter)) = place {
            self.wanted.entry(element).or_default().insert(letter);
        }
    }

    /// What a section shows; of those for one kind of screen or another, one.
    fn templates(&self, section: &str) -> Vec<&'p Value<'a>> {
        let all = self.parts.get(kind::SECTION, section).map(|s| s.get(141).list()).unwrap_or_default();
        let free: Vec<&Value> = all.iter().filter(|t| t.get(171).is_null()).collect();
        if free.is_empty() {
            all.last().into_iter().collect()
        } else {
            free
        }
    }

    fn children(&self, element: &'p Value<'a>) -> &'p [Value<'a>] {
        let story = element.get(176).name().and_then(|n| self.parts.get(kind::STORY, &n));
        story.map_or(element.get(146), |s| s.get(146)).list()
    }

    fn resolved(&self, child: &'p Value<'a>) -> &'p Value<'a> {
        // Large elements may lie apart, by name.
        child
            .name()
            .filter(|_| child.symbol().is_some())
            .and_then(|n| self.parts.get(608, &n))
            .unwrap_or(child)
    }

    fn locate(&mut self, element: &'p Value<'a>, page: usize, depth: usize) {
        if let Some(id) = element.get(155).number() {
            self.homes.entry(id as i64).or_insert(page);
        }
        for child in self.children(element).iter().filter(|_| depth < 100) {
            self.locate(self.resolved(child), page, depth + 1);
        }
    }

    fn href(&self, (element, letter): Place) -> Option<String> {
        let page = section_path(*self.homes.get(&element)?);
        Some(format!("{page}#{}", id_of(element, letter)))
    }

    fn text(&self, element: &Value<'a>) -> Option<&'a str> {
        let content = element.get(145);
        if let Some(text) = content.text() {
            return Some(text);
        }
        let list = self.parts.get(kind::CONTENT, &content.get(4).name()?)?.get(146);
        list.list().get(content.get(403).number()? as usize)?.text()
    }

    fn style_of(&self, element: &Value<'a>) -> Option<&'p Value<'a>> {
        self.parts.get(kind::STYLE, &element.get(157).name()?)
    }

    /// The class of a style, whose rule is written the first time.
    fn class(&mut self, element: &Value<'a>) -> Option<String> {
        let name = element.get(157).name()?;
        if let Some(class) = self.styles.get(&name) {
            return Some(class.clone()).filter(|c| !c.is_empty());
        }
        let style = self.parts.get(kind::STYLE, &name)?;
        let mut rule = style::declarations(style);
        if style::is_centred(style) && rule.contains("width:") {
            rule.push_str("; margin-left: auto; margin-right: auto");
        }
        let initial = style::initial(style);
        let class = if rule.is_empty() && initial.is_none() {
            String::new()
        } else {
            let plain: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            let class = format!("k{}-{plain}", self.styles.len());
            if !rule.is_empty() {
                let _ = writeln!(self.sheet, ".{class} {{ {rule}; }}");
            }
            if let Some(initial) = initial {
                let _ = writeln!(self.sheet, ".{class}::first-letter {{ {initial}; }}");
            }
            class
        };
        self.styles.insert(name, class.clone());
        Some(class).filter(|c| !c.is_empty())
    }

    /// Class, own style and language, for any element.
    fn look(&mut self, element: &Value<'a>) -> String {
        let mut out = String::new();
        if let Some(class) = self.class(element) {
            let _ = write!(out, " class=\"{class}\"");
        }
        let own = style::declarations(element);
        if !own.is_empty() {
            let _ = write!(out, " style=\"{}\"", escape_attribute(&own));
        }
        let language = self.style_of(element).and_then(|s| s.get(10).text()).or(element.get(10).text());
        if let Some(language) = language.filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case(&self.language))
        {
            let _ = write!(out, " lang=\"{0}\" xml:lang=\"{0}\"", escape_attribute(language));
        }
        out
    }

    /// The id something leads to, if anything does.
    fn id(&self, element: &Value<'a>) -> String {
        let Some(id) = element.get(155).number().map(|n| n as i64) else { return String::new() };
        let first = self.wanted.get(&id).and_then(|w| w.first());
        first.map_or(String::new(), |_| format!(" id=\"{}\"", id_of(id, 0)))
    }

    fn element(&mut self, element: &'p Value<'a>, depth: usize) {
        if depth > 100 {
            return;
        }
        let kind = element.get(159).symbol().unwrap_or(if element.get(145).is_null() { 270 } else { 269 });
        match kind {
            // Hidden, and drawings and plug-ins.
            439 => return,
            272 => return self.drawings += 1,
            274 => return self.media += 1,
            _ => {}
        }
        if kind == 271 {
            let centred = self.style_of(element).is_some_and(style::is_centred);
            self.out.push_str(if centred { "<div style=\"text-align: center\">" } else { "<div>" });
            self.picture(element);
            return self.out.push_str("</div>\n");
        }
        let children = self.children(element);
        let mixed = children.iter().any(|c| c.text().is_some());
        let written = mixed || !element.get(145).is_null();
        let note = matches!(element.get(615).symbol(), Some(281 | 618 | 619));
        // Text with more elements under it.
        let nested = written && !mixed && !children.is_empty();
        let words = match element.get(790).number() {
            Some(level) => ["h1", "h2", "h3", "h4", "h5", "h6"][(level as usize).clamp(1, 6) - 1],
            None => "p",
        };
        let tag = match kind {
            596 => "hr",
            276 => {
                let own = element.get(100);
                let marker =
                    if own.is_null() { self.style_of(element).map_or(own, |s| s.get(100)) } else { own };
                match style::marker(marker) {
                    Some("disc" | "square" | "circle" | "none") | None => "ul",
                    _ => "ol",
                }
            }
            277 => "li",
            278 => "table",
            151 => "thead",
            454 => "tbody",
            455 => "tfoot",
            279 => "tr",
            _ if note => "aside",
            _ if nested => "div",
            _ if written => words,
            _ => "div",
        };
        let look = self.look(element);
        let id = self.id(element);
        let _ = write!(self.out, "<{tag}{id}{look}");
        if note {
            self.out.push_str(" epub:type=\"footnote\"");
        }
        if let Some(start) = element.get(104).number().filter(|n| tag == "ol" && *n != 1.0) {
            let _ = write!(self.out, " start=\"{start}\"");
        }
        if tag == "hr" {
            return self.out.push_str("/>\n");
        }
        self.out.push('>');
        if kind == 279 {
            children.iter().for_each(|c| self.cell(self.resolved(c), depth + 1));
        } else if written {
            let apart = tag == "aside" || nested;
            if apart {
                let _ = write!(self.out, "<{words}>");
            }
            self.letters(element, children, depth);
            if apart {
                let _ = write!(self.out, "</{words}>");
            }
            if !mixed {
                children.iter().for_each(|c| self.element(self.resolved(c), depth + 1));
            }
        } else {
            children.iter().for_each(|c| self.element(self.resolved(c), depth + 1));
        }
        let _ = writeln!(self.out, "</{tag}>");
    }

    fn cell(&mut self, cell: &'p Value<'a>, depth: usize) {
        let (look, id) = (self.look(cell), self.id(cell));
        let _ = write!(self.out, "<td{id}{look}");
        for (field, name) in [(148, "colspan"), (149, "rowspan")] {
            let own = cell.get(field).number().or_else(|| self.style_of(cell)?.get(field).number());
            if let Some(count) = own.filter(|n| *n > 1.0) {
                let _ = write!(self.out, " {name}=\"{count}\"");
            }
        }
        self.out.push('>');
        let children = self.children(cell);
        if cell.get(159).symbol() == Some(271) {
            self.picture(cell);
        } else if !cell.get(145).is_null() || children.iter().any(|c| c.text().is_some()) {
            self.letters(cell, children, depth);
        } else {
            children.iter().for_each(|c| self.element(self.resolved(c), depth + 1));
        }
        self.out.push_str("</td>");
    }

    fn picture(&mut self, element: &'p Value<'a>) {
        let resource = element.get(175).name().and_then(|n| self.parts.get(kind::RESOURCE, &n));
        let location = resource.and_then(|r| r.get(165).name());
        let data = location.as_ref().and_then(|l| self.parts.files.get(l));
        let (Some(location), Some(data)) = (location, data) else {
            self.missing += 1;
            return self.out.push_str(&escape(element.get(584).text().unwrap_or("")));
        };
        let source = path::encode(&picture_path(&location, data));
        let alt = escape_attribute(element.get(584).text().unwrap_or(""));
        let (look, id) = (self.look(element), self.id(element));
        let _ = write!(self.out, "<img{id} src=\"../{source}\" alt=\"{alt}\"{look}/>");
    }

    /// The text of an element with all that lies over it.
    fn letters(&mut self, element: &'p Value<'a>, children: &'p [Value<'a>], depth: usize) {
        let mut line: Vec<Inline> = Vec::new();
        line.extend(self.text(element).unwrap_or("").chars().map(Inline::Letter));
        if children.iter().any(|c| c.text().is_some()) {
            for child in children {
                match child.text() {
                    Some(text) => line.extend(text.chars().map(Inline::Letter)),
                    None => line.push(Inline::Element(self.resolved(child))),
                }
            }
        }
        let mut events: Vec<Event> = Vec::new();
        for what in element.get(142).list() {
            let start = what.get(143).number().unwrap_or(0.0) as usize;
            let end = start.saturating_add(what.get(144).number().unwrap_or(0.0) as usize).min(line.len());
            if start < end {
                events.push(Event { start, end, what });
            }
        }
        events.sort_by_key(|e| (e.start, std::cmp::Reverse(e.end)));
        let id = element.get(155).number().map_or(0, |n| n as i64);
        let marks: Vec<usize> =
            self.wanted.get(&id).into_iter().flatten().copied().filter(|&l| l > 0).collect();
        self.run(&line, 0..line.len(), &events, (id, &marks), depth);
        for mark in marks.iter().filter(|&&m| m >= line.len()) {
            let _ = write!(self.out, "<span id=\"{}\"></span>", id_of(id, *mark));
        }
    }

    fn run(
        &mut self,
        line: &[Inline<'p, 'a>],
        range: std::ops::Range<usize>,
        events: &[Event<'p, 'a>],
        marks: (i64, &[usize]),
        depth: usize,
    ) {
        let mut at = range.start;
        let mut next = 0;
        while at < range.end {
            let Some(event) = events.get(next).filter(|_| depth < 100) else {
                return self.plain(&line[at..range.end], at, marks, depth);
            };
            next += 1;
            // What one before it covered in part starts where that ended.
            let (start, end) = (event.start.max(at), event.end.min(range.end));
            if start >= end {
                continue;
            }
            self.plain(&line[at..start], at, marks, depth);
            let mut inner: Vec<Event> = Vec::new();
            let mut later: Vec<Event> = Vec::new();
            for e in &events[next..] {
                if e.start < end {
                    inner.push(Event { start: e.start, end: e.end.min(end), what: e.what });
                }
                if e.end > end {
                    later.push(Event { start: e.start.max(end), end: e.end, what: e.what });
                }
            }
            let close = self.open(event.what);
            self.run(line, start..end, &inner, marks, depth + 1);
            self.out.push_str(&close);
            if later.iter().zip(&events[next..]).any(|(l, e)| l.start != e.start) || !inner.is_empty() {
                later.sort_by_key(|e| (e.start, std::cmp::Reverse(e.end)));
                return self.run(line, end..range.end, &later, marks, depth);
            }
            at = end;
        }
    }

    /// Opens what lies over some letters; returns how it closes.
    fn open(&mut self, what: &'p Value<'a>) -> String {
        let mut close = String::new();
        let look = self.look(what);
        if let Some(anchor) = what.get(179).name().and_then(|n| self.parts.get(kind::ANCHOR, &n)) {
            let inside = place(anchor.get(183)).and_then(|p| self.href(p));
            let target = inside.map(|h| format!("../{h}")).or(anchor.get(186).text().map(str::to_owned));
            if let Some(target) = target {
                let note = if what.get(616).symbol() == Some(617) { " epub:type=\"noteref\"" } else { "" };
                let _ = write!(self.out, "<a href=\"{}\"{note}>", escape_attribute(&target));
                close.push_str("</a>");
            }
        }
        if !look.is_empty() {
            let _ = write!(self.out, "<span{look}>");
            close.insert_str(0, "</span>");
        }
        let ruby = what.get(757).name().and_then(|n| self.parts.get(kind::RUBY, &n));
        if let Some(ruby) = ruby {
            let mut wanted: Vec<f64> = what.get(758).number().into_iter().collect();
            wanted.extend(what.get(759).list().iter().filter_map(|r| r.get(758).number()));
            let of = |id: &f64| ruby.get(146).list().iter().find(|r| r.get(758).number() == Some(*id));
            let reading: String = wanted.iter().filter_map(of).filter_map(|r| self.text(r)).collect();
            if !reading.is_empty() {
                self.out.push_str("<ruby>");
                close.insert_str(0, &format!("<rt>{}</rt></ruby>", escape(&reading)));
            }
        }
        close
    }

    fn plain(&mut self, letters: &[Inline<'p, 'a>], from: usize, marks: (i64, &[usize]), depth: usize) {
        let mut text = String::new();
        for (i, letter) in letters.iter().enumerate() {
            if marks.1.binary_search(&(from + i)).is_ok() {
                self.out.push_str(&escape(&std::mem::take(&mut text)));
                let _ = write!(self.out, "<span id=\"{}\"></span>", id_of(marks.0, from + i));
            }
            match letter {
                Inline::Letter('\n' | '\r' | '\u{2028}' | '\u{2029}') => {
                    self.out.push_str(&escape(&std::mem::take(&mut text)));
                    self.out.push_str("<br/>");
                }
                Inline::Letter(c) => text.push(*c),
                Inline::Element(element) => {
                    self.out.push_str(&escape(&std::mem::take(&mut text)));
                    self.within(element, depth + 1);
                }
            }
        }
        self.out.push_str(&escape(&text));
    }

    /// An element between letters.
    fn within(&mut self, element: &'p Value<'a>, depth: usize) {
        match element.get(159).symbol() {
            _ if depth > 100 => {}
            Some(271) => self.picture(element),
            Some(439) => {}
            Some(272) => self.drawings += 1,
            Some(274) => self.media += 1,
            _ => {
                let children = self.children(element);
                let (look, id) = (self.look(element), self.id(element));
                let _ = write!(self.out, "<span{id}{look}>");
                self.letters(element, children, depth);
                if !children.iter().any(|c| c.text().is_some()) {
                    children.iter().for_each(|c| self.within(self.resolved(c), depth + 1));
                }
                self.out.push_str("</span>");
            }
        }
    }
}

fn id_of(element: i64, letter: usize) -> String {
    if letter == 0 {
        format!("e{element}")
    } else {
        format!("e{element}-{letter}")
    }
}
