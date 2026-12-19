//! Blocks to XHTML.
use super::blocks::{is_bullet, marker, Align, Block, Content, Habits};
use super::document::Target;
use super::extract::Area;
use super::lines::{Line, Look, Span};
use super::structure::{note_mark, Section};
use super::tables::Table;
use crate::util::text::{push_attribute, push_text};
use rustc_hash::FxHashMap;

/// A part of a page as a key; positions do not change after extraction.
pub type Key = (usize, u32, u32);

pub fn key(page: usize, area: &Area) -> Key {
    (page, area.x0.to_bits(), area.y0.to_bits())
}

/// Everything a chapter needs from the rest of the book.
pub struct Scope<'a> {
    pub habits: &'a Habits,
    pub images: &'a FxHashMap<Key, String>,
    /// For each page, the targets of its links as hrefs.
    pub links: &'a [Vec<Option<String>>],
    pub labels: &'a [String],
    pub words: &'a Words,
    /// Blocks something leads to, by section and position.
    pub anchors: &'a FxHashMap<(usize, usize), String>,
}

/// Words seen whole in the document, to tell a hyphen of the language from one
/// put there by the end of a line.
#[derive(Default)]
pub struct Words(FxHashMap<String, u32>);

impl Words {
    pub fn add(&mut self, line: &Line) {
        let text = line.text();
        let mut words =
            text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).peekable();
        while let Some(word) = words.next() {
            // The last one may be cut, the first one may be a rest.
            if words.peek().is_some() && word.len() > 3 {
                *self.0.entry(word.to_lowercase()).or_default() += 1;
            }
        }
    }

    fn count(&self, word: &str) -> u32 {
        self.0.get(&word.to_lowercase()).copied().unwrap_or(0)
    }

    /// Whether `before-after` should lose its hyphen.
    fn closes(&self, before: &str, after: &str) -> bool {
        let left: String = before.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '-').collect();
        let left: String = left.chars().rev().collect();
        let right: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '-').collect();
        if left.contains('-') && self.count(&format!("{left}-{right}")) > 0 {
            return false;
        }
        let joined = self.count(&format!("{left}{right}"));
        let hyphened = self.count(&format!("{left}-{right}"));
        if joined == 0 && hyphened == 0 {
            // Two words of this book next to each other, or one cut in two?
            let known = |word: &str| word.chars().count() >= 4 && self.count(word) >= 2;
            return !(known(&left) && known(&right));
        }
        joined >= hyphened
    }
}

/// How a line goes on into the next one.
enum Seam {
    Space,
    None,
    /// The hyphen at the end of the line goes.
    Drop,
}

fn is_ideograph(c: char) -> bool {
    matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FF60}' | '\u{20000}'..='\u{3FFFF}')
}

fn seam(words: &Words, before: &str, after: &str) -> Seam {
    let (Some(last), Some(first)) = (before.chars().next_back(), after.chars().next()) else {
        return Seam::Space;
    };
    if last == '\u{AD}' {
        return Seam::Drop;
    }
    let stem = &before[..before.len() - last.len_utf8()];
    if matches!(last, '-' | '\u{2010}') && stem.ends_with(char::is_alphabetic) {
        if first.is_lowercase() {
            return if words.closes(stem, after) { Seam::Drop } else { Seam::None };
        }
        if first.is_alphanumeric() {
            return Seam::None;
        }
    }
    let tight = matches!(last, '—' | '/') && !stem.ends_with(' ') && stem.ends_with(char::is_alphanumeric);
    if tight || (is_ideograph(last) && is_ideograph(first)) {
        return Seam::None;
    }
    Seam::Space
}

enum Piece {
    Text { text: String, look: Look, link: Option<String>, note: Option<String> },
    Picture { key: Key, text: String, area: Area, size: f32, baseline: f32 },
    Page(usize),
    Break,
}

pub struct Writer<'a> {
    scope: &'a Scope<'a>,
    out: Vec<u8>,
    page: Option<usize>,
    section: usize,
    /// Notes of this section, by page and mark: id, and whether something leads to it.
    notes: FxHashMap<(usize, String), (String, bool)>,
    /// Page marks whose place is in this file.
    pub pages: Vec<(usize, String)>,
}

pub const STYLE: &str = "\
html { line-height: 1.4; }
body { margin: 0; padding: 0; }
h1, h2, h3, h4, h5, h6 { line-height: 1.25; text-align: left; margin: 1.4em 0 0.7em; page-break-after: avoid; break-after: avoid; -webkit-hyphens: none; hyphens: none; }
h1 { font-size: 1.6em; margin-top: 2em; }
h2 { font-size: 1.35em; }
h3 { font-size: 1.15em; }
h4, h5, h6 { font-size: 1em; }
.center { text-align: center; text-indent: 0; }
.right { text-align: right; text-indent: 0; }
p.flush { text-indent: 0; }
p.gap { margin-top: 1.2em; }
p.hang { margin-left: 1.6em; text-indent: -1.6em; }
p.item { margin: 0.2em 0 0.2em 1.6em; text-indent: -1.6em; }
.inset { margin-left: 2em; margin-right: 2em; }
.small { font-size: 0.85em; }
.large { font-size: 1.25em; }
.sc { font-variant: small-caps; }
ul { margin: 0.6em 0; padding-left: 1.6em; }
li { margin: 0.2em 0; }
pre { font-size: 0.8em; line-height: 1.35; margin: 1em 0; white-space: pre-wrap; text-align: left; overflow-wrap: break-word; }
code { font-family: monospace; font-size: 0.92em; }
pre code { font-size: 1em; }
figure { margin: 1.2em 0; padding: 0; text-align: center; page-break-inside: avoid; break-inside: avoid; }
figure img { max-width: 100%; height: auto; }
figure img.page { max-height: 98vh; }
figcaption { font-size: 0.85em; text-align: center; margin: 0.5em 1em 0; text-indent: 0; }
.formula { text-align: center; text-indent: 0; margin: 0.8em 0; }
.formula img { max-width: 92%; height: auto; vertical-align: middle; }
.number { margin-left: 1.5em; }
img.math { height: auto; max-width: 100%; }
table { border-collapse: collapse; margin: 0.5em auto; font-size: 0.85em; line-height: 1.3; }
th, td { padding: 0.25em 0.6em; border: 1px solid #999; vertical-align: top; text-align: left; }
td.num { text-align: right; }
table.open th, table.open td { border: 0; }
table.open { border-top: 1px solid #888; border-bottom: 1px solid #888; }
table.open thead th { border-bottom: 1px solid #888; }
.notes { margin-top: 2em; border-top: 1px solid #999; padding-top: 0.6em; font-size: 0.85em; }
aside p { text-indent: 0; margin: 0.3em 0; }
a.ref { text-decoration: none; }
sup, sub { font-size: 0.7em; line-height: 0; }
";

/// The rules that follow the habits of the document.
pub fn style(habits: &Habits) -> String {
    let justify =
        if habits.justified { " text-align: justify; -webkit-hyphens: auto; hyphens: auto;" } else { "" };
    let paragraph = if habits.indents {
        format!("p {{ margin: 0; text-indent: {:.1}em; widows: 2; orphans: 2;{justify} }}\n", habits.indent)
    } else {
        format!("p {{ margin: 0 0 0.8em; widows: 2; orphans: 2;{justify} }}\n")
    };
    paragraph + STYLE
}

/// One section to the body of a content document.
pub fn write<'a>(section: &Section, index: usize, scope: &'a Scope<'a>) -> (String, Vec<(usize, String)>) {
    let mut writer = Writer {
        scope,
        out: Vec::new(),
        page: None,
        section: index,
        notes: FxHashMap::default(),
        pages: Vec::new(),
    };
    for (i, block) in section.blocks.iter().enumerate().filter(|b| b.1.note) {
        if let Some(mark) = note_mark(block) {
            writer.notes.entry((block.page, mark)).or_insert_with(|| (format!("note-{i}"), false));
        }
    }
    let mut at = 0;
    while at < section.blocks.len() {
        at += writer.block(&section.blocks, at);
    }
    writer.write_notes(&section.blocks);
    (String::from_utf8(writer.out).unwrap_or_default(), writer.pages)
}

impl Writer<'_> {
    fn raw(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    fn text(&mut self, text: &str) {
        push_text(&mut self.out, text);
    }

    fn attribute(&mut self, name: &str, value: &str) {
        push_attribute(&mut self.out, name, value);
    }

    fn open(&mut self, tag: &str, at: usize, class: &str) {
        self.raw("<");
        self.raw(tag);
        if let Some(id) = self.scope.anchors.get(&(self.section, at)) {
            self.attribute("id", id);
        }
        if !class.is_empty() {
            self.attribute("class", class);
        }
        self.raw(">");
    }

    /// A mark where a page of the PDF starts, before a block.
    fn page_before(&mut self, page: usize) {
        if self.page.is_none_or(|p| page > p) {
            self.page_mark(page);
        }
    }

    fn page_mark(&mut self, page: usize) {
        self.page = Some(page);
        let id = format!("page-{}", page + 1);
        self.raw("<span epub:type=\"pagebreak\" role=\"doc-pagebreak\"");
        self.attribute("id", &id);
        let label = self.scope.labels[page].clone();
        self.attribute("aria-label", &label);
        self.raw("></span>");
        self.pages.push((page, id));
    }

    /// Writes a block, or the list it starts, and tells how many it took.
    fn block(&mut self, blocks: &[Block], at: usize) -> usize {
        let block = &blocks[at];
        if block.note {
            return 1;
        }
        match &block.content {
            Content::Code(lines) => {
                self.open("pre", at, "");
                self.page_before(block.page);
                self.raw("<code>");
                self.text(&lines.join("\n"));
                self.raw("</code></pre>\n");
            }
            Content::Figure { area, caption, formula, .. } => {
                let Some(image) = self.scope.images.get(&key(block.page, area)) else { return 1 };
                let em = if formula.is_some() && block.size > 0.0 {
                    block.size
                } else {
                    self.scope.habits.size.max(6.0)
                };
                let width = format!("width: {:.2}em", area.width() / em);
                if let Some(text) = formula {
                    self.open("div", at, "formula");
                    self.page_before(block.page);
                    self.image(image, text, &width, "");
                    if let Some(number) = caption.as_ref().and_then(|c| c.first()) {
                        self.raw("<span class=\"number\">");
                        self.text(&number.text());
                        self.raw("</span>");
                    }
                    self.raw("</div>\n");
                } else {
                    self.open("figure", at, "");
                    self.page_before(block.page);
                    let text = caption.as_ref().map(|c| self.plain(c)).unwrap_or_default();
                    let whole = block.whole;
                    self.image(
                        image,
                        &text,
                        if whole { "" } else { &width },
                        if whole { "page" } else { "" },
                    );
                    self.caption(caption.as_deref());
                    self.raw("</figure>\n");
                }
            }
            Content::Table { table, caption } => {
                self.page_outside(block.page);
                self.open("figure", at, "");
                self.caption(caption.as_deref());
                self.table(table);
                self.raw("</figure>\n");
            }
            Content::Text(lines) => {
                if is_item(block) {
                    return self.list(blocks, at);
                }
                self.paragraph(block, lines, at);
            }
        }
        1
    }

    fn image(&mut self, path: &str, text: &str, style: &str, class: &str) {
        self.raw("<img");
        self.attribute("src", &format!("../{path}"));
        self.attribute("alt", text);
        for (name, value) in [("style", style), ("class", class)] {
            if !value.is_empty() {
                self.attribute(name, value);
            }
        }
        self.raw("/>");
    }

    fn caption(&mut self, caption: Option<&[Line]>) {
        if let Some(lines) = caption {
            self.raw("<figcaption>");
            self.inline(lines, false, false);
            self.raw("</figcaption>");
        }
    }

    fn list(&mut self, blocks: &[Block], at: usize) -> usize {
        let count = blocks[at..].iter().take_while(|b| is_item(b)).count();
        self.raw("<ul>\n");
        for (i, block) in blocks.iter().enumerate().skip(at).take(count) {
            self.open("li", i, "");
            self.page_before(block.page);
            let mut lines = block.lines().to_vec();
            if let Some(span) = lines[0].spans.first_mut() {
                let text = span.text.trim_start();
                let mark = text.chars().next().map_or(0, char::len_utf8);
                span.text = text[mark..].trim_start().to_owned();
            }
            self.inline(&lines, false, false);
            self.raw("</li>\n");
        }
        self.raw("</ul>\n");
        count
    }

    fn paragraph(&mut self, block: &Block, lines: &[Line], at: usize) {
        let habits = self.scope.habits;
        let mut classes: Vec<&str> = Vec::new();
        if let Some(level) = block.heading {
            let tag = ["h1", "h2", "h3", "h4", "h5", "h6"][level.clamp(1, 6) - 1];
            self.page_outside(block.page);
            self.open(tag, at, if block.align == Align::Center { "center" } else { "" });
            self.inline(lines, block.broken_lines, true);
            self.raw("</");
            self.raw(tag);
            self.raw(">\n");
            return;
        }
        match block.align {
            Align::Center => classes.push("center"),
            Align::End => classes.push("right"),
            Align::Start => {}
        }
        let numbered = marker(&block.text()).is_some() && (block.hanging || block.inset > 0.0);
        if numbered {
            classes.push("item");
        } else if block.hanging {
            classes.push("hang");
        } else if habits.indents && !block.indented && block.align == Align::Start {
            classes.push("flush");
        }
        if habits.indents && block.spaced && !numbered {
            classes.push("gap");
        }
        if block.inset > 1.0 && !block.hanging && !numbered && block.align == Align::Start {
            classes.push("inset");
        }
        let ratio = block.size / habits.size.max(1.0);
        if ratio < 0.92 {
            classes.push("small");
        } else if ratio > 1.12 {
            classes.push("large");
        }
        self.open("p", at, &classes.join(" "));
        self.page_before(block.page);
        self.inline(lines, block.broken_lines, false);
        self.raw("</p>\n");
    }

    /// Inside a title the mark would end up in the contents some apps build.
    fn page_outside(&mut self, page: usize) {
        if self.page.is_none_or(|p| page > p) {
            self.raw("<div>");
            self.page_mark(page);
            self.raw("</div>\n");
        }
    }

    fn table(&mut self, table: &Table) {
        let ruled = table.rows.iter().flatten().any(|c| c.rows > 1) || table.header == 0;
        self.raw(if ruled { "<table>" } else { "<table class=\"open\">" });
        for (r, row) in table.rows.iter().enumerate() {
            if r == 0 {
                self.raw(if table.header > 0 { "<thead>" } else { "<tbody>" });
            } else if r == table.header {
                self.raw("</thead><tbody>");
            }
            self.raw("<tr>");
            for cell in row {
                let tag = if r < table.header { "th" } else { "td" };
                self.raw("<");
                self.raw(tag);
                if cell.columns > 1 {
                    self.attribute("colspan", &cell.columns.to_string());
                }
                if cell.rows > 1 {
                    self.attribute("rowspan", &cell.rows.to_string());
                }
                if cell.numeric && r >= table.header {
                    self.attribute("class", "num");
                }
                self.raw(">");
                self.inline(&cell.lines, false, r < table.header);
                self.raw("</");
                self.raw(tag);
                self.raw(">");
            }
            self.raw("</tr>\n");
        }
        self.raw(if table.rows.len() > table.header { "</tbody></table>" } else { "</thead></table>" });
    }

    fn write_notes(&mut self, blocks: &[Block]) {
        let notes: Vec<(usize, &Block)> = blocks.iter().enumerate().filter(|b| b.1.note).collect();
        if notes.is_empty() {
            return;
        }
        self.raw("<div class=\"notes\">\n");
        let mut open = false;
        for (i, block) in notes {
            let mark = note_mark(block).filter(|m| {
                self.notes.get(&(block.page, m.clone())).is_some_and(|n| n.0 == format!("note-{i}"))
            });
            if mark.is_some() || !open {
                if open {
                    self.raw("</aside>\n");
                }
                let reached =
                    mark.as_ref().and_then(|m| self.notes.get(&(block.page, m.clone()))).is_some_and(|n| n.1);
                self.raw(if reached {
                    "<aside epub:type=\"footnote\" role=\"doc-footnote\""
                } else {
                    "<aside"
                });
                self.attribute("id", &format!("note-{i}"));
                self.raw(">");
                open = true;
            }
            self.open("p", i, "");
            let mut lines = block.lines().to_vec();
            if let Some([mark, text, ..]) = lines[0].spans.get_mut(..) {
                if mark.look.rise == 1 && !mark.text.ends_with(' ') && !text.text.starts_with(' ') {
                    mark.text.push(' ');
                }
            }
            self.inline(&lines, false, false);
            self.raw("</p>");
        }
        self.raw("</aside>\n</div>\n");
    }

    fn plain(&self, lines: &[Line]) -> String {
        let pieces = self.pieces(lines, false);
        let text = pieces.iter().map(|p| match p {
            Piece::Text { text, .. } | Piece::Picture { text, .. } => text.as_str(),
            _ => " ",
        });
        text.collect::<String>().trim().to_owned()
    }

    /// The text of some lines as runs of one look.
    fn pieces(&self, lines: &[Line], keep_breaks: bool) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        let mut page = self.page;
        for (i, line) in lines.iter().enumerate() {
            let first = line.spans.first().map_or("", |s| s.text.as_str());
            if i > 0 {
                let seam = match out.last() {
                    _ if keep_breaks => None,
                    Some(Piece::Text { text, .. }) => {
                        Some(seam(self.scope.words, text.trim_end(), first.trim_start()))
                    }
                    _ => Some(Seam::Space),
                };
                match (seam, out.last_mut()) {
                    (None, _) => out.push(Piece::Break),
                    (Some(Seam::Drop), Some(Piece::Text { text, .. })) => {
                        text.truncate(text.trim_end().len());
                        text.pop();
                    }
                    (Some(Seam::None), Some(Piece::Text { text, .. })) => {
                        text.truncate(text.trim_end().len())
                    }
                    (_, Some(Piece::Text { text, .. } | Piece::Picture { text, .. }))
                        if !text.ends_with(' ') =>
                    {
                        text.push(' ')
                    }
                    _ => {}
                }
            }
            if page.is_some_and(|p| line.page > p) {
                page = Some(line.page);
                out.push(Piece::Page(line.page));
            }
            for span in &line.spans {
                if span.drawn {
                    out.push(Piece::Picture {
                        key: key(line.page, &span.area),
                        text: span.text.clone(),
                        area: span.area,
                        size: line.size,
                        baseline: line.baseline,
                    });
                    continue;
                }
                let link = (span.link as usize)
                    .checked_sub(1)
                    .and_then(|l| self.scope.links.get(line.page)?.get(l)?.clone());
                let note = self.note_of(span, line.page).filter(|_| link.is_none());
                let look = simple(span);
                match out.last_mut() {
                    Some(Piece::Text { text, look: last, link: to, note: None })
                        if note.is_none()
                            && (*last == look || span.text.trim().is_empty())
                            && *to == link =>
                    {
                        text.push_str(&span.text);
                    }
                    _ => out.push(Piece::Text { text: span.text.clone(), look, link, note }),
                }
            }
        }
        out
    }

    fn note_of(&self, span: &Span, page: usize) -> Option<String> {
        if span.look.rise != 1 {
            return None;
        }
        let mark = span.text.trim().to_owned();
        self.notes.contains_key(&(page, mark.clone())).then_some(mark)
    }

    fn inline(&mut self, lines: &[Line], keep_breaks: bool, title: bool) {
        let mut pieces = self.pieces(lines, keep_breaks);
        if let Some(Piece::Text { text, .. }) = pieces.last_mut() {
            text.truncate(text.trim_end().len());
        }
        let note_page = lines.first().map_or(0, |l| l.page);
        for piece in pieces {
            match piece {
                Piece::Break => self.raw("<br/>"),
                Piece::Page(page) if title => self.page = Some(page),
                Piece::Page(page) => self.page_mark(page),
                Piece::Picture { key, text, area, size, baseline } => {
                    if let Some(image) = self.scope.images.get(&key) {
                        let down = (area.y1 - baseline) / size;
                        let style =
                            format!("width: {:.2}em; vertical-align: {:.2}em", area.width() / size, -down);
                        self.image(image, text.trim(), &style, "math");
                    } else {
                        self.text(text.trim());
                    }
                    if text.ends_with(' ') {
                        self.raw(" ");
                    }
                }
                Piece::Text { text, mut look, link, note } => {
                    if title {
                        // A title is bold already; only a change inside it means something.
                        look.bold = false;
                    }
                    self.run(&text, look, link, note.map(|n| (note_page, n)));
                }
            }
        }
    }

    fn run(&mut self, text: &str, look: Look, link: Option<String>, note: Option<(usize, String)>) {
        let inner = text.trim();
        if inner.is_empty() {
            self.raw(if text.is_empty() { "" } else { " " });
            return;
        }
        if text.starts_with(' ') {
            self.raw(" ");
        }
        let mut close: Vec<&str> = Vec::new();
        if let Some(href) = &link {
            self.raw("<a");
            self.attribute("href", href);
            self.raw(">");
            close.push("</a>");
        }
        let note = note.and_then(|n| {
            let found = self.notes.get_mut(&n)?;
            found.1 = true;
            Some(found.0.clone())
        });
        if let Some(id) = note {
            self.raw("<a class=\"ref\" epub:type=\"noteref\" role=\"doc-noteref\"");
            self.attribute("href", &format!("#{id}"));
            self.raw(">");
            close.push("</a>");
        }
        let tags = [
            (look.bold, "<b>", "</b>"),
            (look.italic, "<i>", "</i>"),
            (look.small_caps, "<span class=\"sc\">", "</span>"),
            (look.mono, "<code>", "</code>"),
            (look.rise > 0, "<sup>", "</sup>"),
            (look.rise < 0, "<sub>", "</sub>"),
        ];
        for (on, start, end) in tags {
            if on {
                self.raw(start);
                close.push(end);
            }
        }
        self.text(inner);
        close.iter().rev().for_each(|t| self.raw(t));
        if text.ends_with(' ') {
            self.raw(" ");
        }
    }
}

/// Letters of a formula are variables, which print slants.
fn simple(span: &Span) -> Look {
    let mut look = span.look;
    if look.math {
        look.italic = span.text.chars().any(|c| c.is_ascii_alphabetic() || ('α'..='ω').contains(&c));
        look.math = false;
    }
    if look.small_caps && !span.text.chars().any(char::is_lowercase) {
        look.small_caps = false;
    }
    look
}

/// Bulleted items. A dash may also open a line of dialogue, unless the text
/// hangs from it.
fn is_item(block: &Block) -> bool {
    let text = block.text();
    let Some(mark) = marker(&text).filter(|m| is_bullet(m)) else { return false };
    let dash = matches!(mark, "–" | "—" | "-" | "*" | "·");
    let plain = block.heading.is_none() && !block.note && block.align == Align::Start;
    plain && text.trim().len() > mark.len() + 1 && (!dash || block.hanging)
}

/// The href of each link of each page, once the blocks have their place.
pub fn hrefs(
    targets: &[Vec<Target>],
    href_of: impl Fn(&Target) -> Option<String>,
) -> Vec<Vec<Option<String>>> {
    targets.iter().map(|page| page.iter().map(&href_of).collect()).collect()
}
