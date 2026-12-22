//! Plain text and Markdown out. Blocks become paragraphs separated by a
//! blank line; Markdown keeps headings, emphasis, links, lists, quotes,
//! code, tables and pictures (as data URLs, so the file stands alone).
use crate::book::{Book, Document, Node};
use crate::util::{base64, path};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    Plain,
    Markdown,
}

pub(crate) fn write(book: &Book, flavour: Flavour) -> Vec<u8> {
    let mut writer = Writer::new(book, flavour);
    let metadata = &book.metadata;
    let authors: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    match flavour {
        Flavour::Markdown => {
            let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
            writer.out.push_str("---\n");
            writer.out.push_str(&format!("title: {}\n", quote(&metadata.title)));
            if !authors.is_empty() {
                writer.out.push_str(&format!("author: {}\n", quote(&authors.join(" & "))));
            }
            if metadata.language() != "und" {
                writer.out.push_str(&format!("lang: {}\n", metadata.language()));
            }
            writer.out.push_str("---\n\n");
        }
        Flavour::Plain => {
            if !metadata.title.is_empty() {
                writer.out.push_str(&metadata.title);
                writer.out.push('\n');
                if !authors.is_empty() {
                    writer.out.push_str(&authors.join(", "));
                    writer.out.push('\n');
                }
                writer.out.push('\n');
            }
        }
    }
    // The reading order first, then files off it, like notes.
    let order =
        book.chapters.iter().filter(|c| !c.auxiliary).chain(book.chapters.iter().filter(|c| c.auxiliary));
    for chapter in order {
        writer.chapter(&chapter.document, &chapter.path);
        writer.block();
    }
    let mut out = writer.out;
    while out.ends_with("\n\n") {
        out.pop();
    }
    out.into_bytes()
}

struct List {
    ordered: bool,
    next: u32,
}

struct Table {
    rows: Vec<Vec<String>>,
    simple: bool,
}

struct Writer<'b> {
    book: &'b Book,
    flavour: Flavour,
    out: String,
    /// Text of the block being read.
    line: String,
    /// What starts each line of the block: quotes and list indents.
    prefixes: Vec<String>,
    /// Marker of the next line, for a list item.
    marker: Option<String>,
    lists: Vec<List>,
    pre: usize,
    links: Vec<Option<String>>,
    tables: Vec<Table>,
    /// Elements whose text is left out, open.
    muted: usize,
    /// Marks of emphasis that no text follows yet.
    pending: Vec<&'static str>,
    chapter_path: String,
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "aside"
            | "nav"
            | "figure"
            | "figcaption"
            | "main"
            | "address"
            | "dd"
            | "dt"
            | "dl"
            | "caption"
            | "center"
            | "body"
            | "details"
            | "summary"
    )
}

impl<'b> Writer<'b> {
    fn new(book: &'b Book, flavour: Flavour) -> Self {
        Writer {
            book,
            flavour,
            out: String::new(),
            line: String::new(),
            prefixes: Vec::new(),
            marker: None,
            lists: Vec::new(),
            pre: 0,
            links: Vec::new(),
            tables: Vec::new(),
            muted: 0,
            pending: Vec::new(),
            chapter_path: String::new(),
        }
    }

    fn markdown(&self) -> bool {
        self.flavour == Flavour::Markdown
    }

    fn chapter(&mut self, doc: &Document, path: &str) {
        self.chapter_path = path.to_owned();
        let body = doc.body();
        let Some(end) = doc.element(body).map(|e| e.close as usize) else { return };
        let mut names: Vec<&str> = Vec::new();
        for index in body + 1..end {
            match &doc.nodes()[index] {
                Node::Open(element) => {
                    let name = doc.name(element);
                    names.push(name);
                    self.open(doc, index, name);
                }
                Node::Close => {
                    if let Some(name) = names.pop() {
                        self.close(name);
                    }
                }
                Node::Text(text) => {
                    if self.muted == 0 {
                        self.text(doc.text(text));
                    }
                }
                Node::Removed => {}
            }
        }
        self.block();
    }

    /// Ends the block being read, if it has text.
    fn block(&mut self) {
        if !self.tables.is_empty() {
            // In a cell, a space is all that sets paragraphs apart.
            self.push(" ");
            return;
        }
        let line = std::mem::take(&mut self.line);
        let text = if self.pre > 0 { line.trim_end_matches('\n').to_owned() } else { line.trim().to_owned() };
        if text.is_empty() {
            return;
        }
        let marker = self.marker.take().unwrap_or_default();
        let indent = " ".repeat(marker.chars().count());
        let prefix: String = self.prefixes.concat();
        for (i, line) in text.split('\n').enumerate() {
            self.out.push_str(&prefix);
            if i == 0 {
                self.out.push_str(&marker);
            } else {
                self.out.push_str(&indent);
            }
            let line = if self.markdown() && self.pre == 0 && i == 0 && marker.is_empty() {
                escape_line_start(line)
            } else {
                line.to_owned()
            };
            self.out.push_str(line.trim_end());
            self.out.push('\n');
        }
        // Items of a list stay together; other blocks get a blank line.
        if self.lists.is_empty() || self.pre > 0 {
            self.out.push_str(&prefix);
            if !prefix.trim().is_empty() {
                self.out.truncate(self.out.trim_end_matches(' ').len());
            }
            self.out.push('\n');
        }
    }

    /// The cell or the block being read.
    fn target(&mut self) -> Option<&mut String> {
        match self.tables.last_mut() {
            Some(table) => table.rows.last_mut()?.last_mut(),
            None => Some(&mut self.line),
        }
    }

    fn push(&mut self, text: &str) {
        let marks =
            if text.trim().is_empty() { String::new() } else { std::mem::take(&mut self.pending).concat() };
        if let Some(target) = self.target() {
            target.push_str(&marks);
            target.push_str(text);
        }
    }

    /// Ends emphasis, which must touch its text; with no text there is none.
    fn end_mark(&mut self, mark: &'static str) {
        if self.pending.last() == Some(&mark) {
            self.pending.pop();
            return;
        }
        if let Some(target) = self.target() {
            let kept = target.trim_end_matches(' ').len();
            let spaces = target.split_off(kept);
            target.push_str(mark);
            target.push_str(&spaces);
        }
    }

    fn text(&mut self, text: &str) {
        if self.pre > 0 {
            if self.markdown() || self.tables.is_empty() {
                self.push(text);
            }
            return;
        }
        let mut collapsed = String::with_capacity(text.len());
        let mut space = self.target().is_none_or(|t| t.is_empty() || t.ends_with(' '));
        // The space before emphasis stands outside it.
        if !space
            && !self.pending.is_empty()
            && text.starts_with(|c: char| c.is_whitespace() && c != '\u{a0}')
        {
            self.push(" ");
            space = true;
        }
        for c in text.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if !space {
                    collapsed.push(' ');
                }
                space = true;
            } else {
                if self.markdown() && matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '|') {
                    collapsed.push('\\');
                }
                collapsed.push(c);
                space = false;
            }
        }
        self.push(&collapsed);
    }

    fn open(&mut self, doc: &Document, index: usize, name: &str) {
        let element = doc.element(index).expect("an open node");
        let attribute = |n: &str| doc.attribute(element, n);
        let md = self.markdown();
        match name {
            // The reading of characters, after them.
            "rt" => self.push("（"),
            "head" | "script" | "style" | "template" | "rp" => self.muted += 1,
            "svg" if attribute("aria-hidden") == Some("true") => self.muted += 1,
            h if h.len() == 2 && h.starts_with('h') && h.as_bytes()[1].is_ascii_digit() => {
                self.block();
                if md {
                    let level = (h.as_bytes()[1] - b'0') as usize;
                    self.marker = Some(format!("{} ", "#".repeat(level.clamp(1, 6))));
                }
            }
            "blockquote" => {
                self.block();
                self.prefixes.push(if md { "> ".into() } else { "    ".into() });
            }
            "ul" | "ol" => {
                self.block();
                let start = attribute("start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push(List { ordered: name == "ol", next: start });
            }
            "li" => {
                self.block();
                let depth = self.lists.len().saturating_sub(1);
                let value = doc.attribute(element, "value").and_then(|v| v.trim().parse().ok());
                if let (Some(value), Some(list)) = (value, self.lists.last_mut()) {
                    list.next = value;
                }
                let marker = match self.lists.last_mut() {
                    Some(list) if list.ordered => {
                        let n = list.next;
                        list.next += 1;
                        format!("{n}. ")
                    }
                    _ => (if md { "- " } else { "• " }).to_owned(),
                };
                self.marker = Some(format!("{}{marker}", "    ".repeat(depth)));
            }
            "pre" => {
                self.block();
                self.pre += 1;
                if md && self.pre == 1 && self.tables.is_empty() {
                    self.out.push_str("```\n");
                }
            }
            "br" => {
                if md && self.pre == 0 {
                    self.push("\\\n");
                } else {
                    self.push("\n");
                }
            }
            "hr" => {
                self.block();
                self.out.push_str(if md { "---\n\n" } else { "* * *\n\n" });
            }
            "img" | "image" => {
                let alt = attribute("alt").unwrap_or("").trim();
                let source = attribute("src").or_else(|| attribute("xlink:href")).unwrap_or("");
                if md {
                    let data = self.data_url(source);
                    self.push(&format!("![{}]({})", alt.replace(['[', ']'], ""), data.unwrap_or_default()));
                } else if !alt.is_empty() {
                    self.push(&format!("[{alt}]"));
                }
            }
            "a" => {
                let href = attribute("href").filter(|h| !h.starts_with('/') && !h.starts_with('#'));
                let href = href.filter(|_| md).map(str::to_owned);
                if href.is_some() {
                    self.push("[");
                }
                self.links.push(href);
            }
            "em" | "i" | "cite" | "var" | "dfn" if md && self.pre == 0 => self.pending.push("*"),
            "strong" | "b" if md && self.pre == 0 => self.pending.push("**"),
            "code" | "kbd" | "samp" | "tt" if md && self.pre == 0 => self.pending.push("`"),
            "s" | "del" | "strike" if md && self.pre == 0 => self.pending.push("~~"),
            "table" => {
                self.block();
                self.tables.push(Table { rows: Vec::new(), simple: true });
            }
            "tr" => {
                if let Some(table) = self.tables.last_mut() {
                    table.rows.push(Vec::new());
                }
            }
            "td" | "th" => {
                let spans = attribute("colspan").is_some_and(|s| s != "1")
                    || attribute("rowspan").is_some_and(|s| s != "1");
                if let Some(table) = self.tables.last_mut() {
                    table.simple &= !spans;
                    if let Some(row) = table.rows.last_mut() {
                        row.push(String::new());
                    }
                }
            }
            n if is_block(n) => self.block(),
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        let md = self.markdown();
        match name {
            "rt" => self.push("）"),
            "head" | "script" | "style" | "template" | "rp" => self.muted = self.muted.saturating_sub(1),
            "svg" if self.muted > 0 => self.muted -= 1,
            h if h.len() == 2 && h.starts_with('h') && h.as_bytes()[1].is_ascii_digit() => self.block(),
            "blockquote" => {
                self.block();
                self.prefixes.pop();
            }
            "ul" | "ol" => {
                self.block();
                self.lists.pop();
                if self.lists.is_empty() {
                    let prefix: String = self.prefixes.concat();
                    self.out.push_str(prefix.trim_end());
                    self.out.push('\n');
                }
            }
            "li" => self.block(),
            "pre" => {
                self.block();
                self.pre = self.pre.saturating_sub(1);
                if md && self.pre == 0 && self.tables.is_empty() {
                    let fenced = self.out.trim_end_matches('\n').len();
                    self.out.truncate(fenced);
                    self.out.push_str("\n```\n\n");
                }
            }
            "a" => {
                if let Some(Some(href)) = self.links.pop() {
                    self.push(&format!("]({})", href.replace(' ', "%20").replace(')', "%29")));
                }
            }
            "em" | "i" | "cite" | "var" | "dfn" if md && self.pre == 0 => self.end_mark("*"),
            "strong" | "b" if md && self.pre == 0 => self.end_mark("**"),
            "code" | "kbd" | "samp" | "tt" if md && self.pre == 0 => self.end_mark("`"),
            "s" | "del" | "strike" if md && self.pre == 0 => self.end_mark("~~"),
            "table" => {
                if let Some(table) = self.tables.pop() {
                    if self.tables.is_empty() {
                        self.table(table);
                    } else {
                        // A table in a table: its cells, in the outer cell.
                        let text: Vec<String> = table.rows.into_iter().map(|r| r.join(" ")).collect();
                        self.push(&text.join(" "));
                    }
                }
            }
            "td" | "th" if !md => self.push("\t"),
            n if is_block(n) => self.block(),
            _ => {}
        }
    }

    fn table(&mut self, table: Table) {
        let rows: Vec<Vec<String>> = table
            .rows
            .into_iter()
            .map(|r| {
                r.into_iter().map(|c| c.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
            })
            .filter(|r| !r.is_empty())
            .collect();
        if rows.is_empty() {
            return;
        }
        let prefix: String = self.prefixes.concat();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if self.markdown() && table.simple {
            for (i, row) in rows.iter().enumerate() {
                let mut cells = row.clone();
                cells.resize(columns, String::new());
                self.out.push_str(&format!("{prefix}| {} |\n", cells.join(" | ")));
                if i == 0 {
                    self.out.push_str(&format!("{prefix}|{}\n", " --- |".repeat(columns)));
                }
            }
        } else {
            for row in &rows {
                let cells: Vec<&str> = row.iter().map(|c| c.trim_end_matches('\t')).collect();
                self.out.push_str(&format!(
                    "{prefix}{}\n",
                    cells.join(if self.markdown() { " · " } else { "\t" })
                ));
            }
        }
        self.out.push_str(prefix.trim_end());
        self.out.push('\n');
    }

    /// A picture of the book as a data URL.
    fn data_url(&self, source: &str) -> Option<String> {
        let target = if source.starts_with('/') {
            source.trim_start_matches('/').split('#').next()?.to_owned()
        } else if source.starts_with("data:") {
            return Some(source.to_owned());
        } else {
            path::resolve(&self.chapter_path, source).0
        };
        let resource = self.book.resources.iter().find(|r| r.path == target)?;
        Some(format!("data:{};base64,{}", resource.media_type, base64::encode(&resource.data.bytes())))
    }
}

/// A line that Markdown would read as a heading, quote, list or rule,
/// escaped to stay text.
fn escape_line_start(line: &str) -> String {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next();
    let numbered = trimmed
        .find(['.', ')'])
        .is_some_and(|at| at > 0 && at < 10 && trimmed[..at].bytes().all(|b| b.is_ascii_digit()))
        && trimmed[trimmed.find(['.', ')']).unwrap_or(0) + 1..].starts_with(' ');
    match first {
        Some('#' | '>' | '+' | '=') => format!("\\{trimmed}"),
        Some('-') if trimmed.len() == 1 || trimmed.starts_with("- ") || trimmed.starts_with("--") => {
            format!("\\{trimmed}")
        }
        _ if numbered => {
            let at = trimmed.find(['.', ')']).unwrap_or(0);
            format!("{}\\{}", &trimmed[..at], &trimmed[at..])
        }
        _ => trimmed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emphasis_touches_its_text() {
        let source = "<p>A <i>big</i><i></i><b> x <i>y </i></b>k</p><table><tr><td>a<span></span> in</td></tr></table>";
        let book = crate::html::read(&crate::util::input::Input::memory(source.as_bytes()), &mut Vec::new())
            .unwrap();
        let text = String::from_utf8(write(&book, Flavour::Markdown)).unwrap();
        assert!(text.contains("A *big* **x *y*** k"), "{text}");
        assert!(text.contains("| a in |"), "{text}");
    }

    #[test]
    fn keeps_text_that_looks_like_markup() {
        assert_eq!(escape_line_start("# not a title"), "\\# not a title");
        assert_eq!(escape_line_start("1984. A year"), "1984\\. A year");
        assert_eq!(escape_line_start("— dialogue"), "— dialogue");
    }
}
