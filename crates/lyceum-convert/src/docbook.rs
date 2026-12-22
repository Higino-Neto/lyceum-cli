//! DocBook in: books, articles and reference pages, versions 4 and 5.
use crate::book::build::{escape, escape_attribute, page, Builder};
use crate::book::{Book, Contents, Document, Element, Metadata, Node};
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::{encoding, input::Input, text::collapse};
use rustc_hash::FxHashMap;

const STYLE: &str = "\
body { margin: 0 2%; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #999; padding: 0.2em 0.5em; vertical-align: top; }
pre { white-space: pre-wrap; font-size: 0.9em; }
figure { margin: 1em 0; text-align: center; }
img { max-width: 100%; }
.box { margin: 1em 0; padding: 0.4em 1em; border-left: 0.2em solid #999; }
.subtitle { font-style: italic; }
";

const ROOTS: [&str; 14] = [
    "book",
    "article",
    "chapter",
    "set",
    "part",
    "refentry",
    "section",
    "sect1",
    "preface",
    "appendix",
    "reference",
    "glossary",
    "bibliography",
    "topic",
];

/// Whether a file that starts like this is DocBook.
pub(crate) fn is_docbook(head: &str) -> bool {
    if head.contains("docbook.org/ns/docbook") || head.contains("DTD DocBook") {
        return true;
    }
    let mut rest = head.trim_start();
    while rest.starts_with("<?") || rest.starts_with("<!") {
        let Some(end) = rest.find('>') else { return false };
        rest = rest[end + 1..].trim_start();
    }
    let name: String =
        rest.trim_start_matches('<').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
    rest.starts_with('<')
        && ROOTS.contains(&name.as_str())
        && (rest.contains("<title>") || rest.contains("info>"))
}

/// Parts kept in files of their own come in their place.
fn included(source: String, input: &Input, depth: usize) -> String {
    let Some(nearby) = input.nearby.as_ref().filter(|_| depth < 5) else { return source };
    let mut out = String::with_capacity(source.len());
    let mut rest = &source[..];
    while let Some(at) = rest.find("<xi:include") {
        out.push_str(&rest[..at]);
        let end = rest[at..].find('>').map_or(rest.len(), |e| at + e + 1);
        let tag = &rest[at..end];
        rest = &rest[end..];
        if !tag.ends_with("/>") {
            rest = rest.find("</xi:include>").map_or("", |e| &rest[e + 13..]);
        }
        let href = tag.split_once("href=").and_then(|(_, h)| h.get(1..)?.split(['"', '\'']).next());
        let Some(data) = href.and_then(|h| (nearby.open)(h)) else { continue };
        let text = encoding::decode(&data);
        if tag.contains("parse=\"text\"") {
            out.push_str(&escape(&text));
            continue;
        }
        // Without its declarations.
        let mut inner = text.trim_start_matches('\u{feff}').trim_start();
        while inner.starts_with("<?") || inner.starts_with("<!") {
            let close = if inner.starts_with("<!--") {
                "-->"
            } else if inner.starts_with("<!DOCTYPE")
                && inner.split('>').next().is_some_and(|d| d.contains('['))
            {
                "]>"
            } else {
                ">"
            };
            let Some(end) = inner.find(close) else { break };
            inner = inner[end + close.len()..].trim_start();
        }
        out.push_str(&included(inner.to_owned(), input, depth + 1));
    }
    out.push_str(rest);
    out
}

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let source = included(encoding::decode(input.bytes()), input, 0);
    let doc = parse_xml(&source).map_err(|_| Error::Damaged("the DocBook file is not well-formed"))?;
    let root = 0;
    let mut metadata = Metadata::default();
    facts(&doc, root, &mut metadata);
    let titles = doc
        .descendants(root)
        .filter_map(|(i, e)| {
            let id = doc.attribute(e, "xml:id").or(doc.attribute(e, "id"))?;
            Some((id, title_of(&doc, i)?))
        })
        .collect();
    let mut walker =
        Walker { doc: &doc, out: String::new(), notes: String::new(), count: 0, titles, unknown: 0 };
    walker.node(root, 1, 0);
    if !walker.notes.is_empty() {
        walker.out.push_str("<hr/>");
        walker.out.push_str(&walker.notes);
    }
    if walker.unknown > 0 {
        warnings.push(Warning::Unsupported {
            what: "elements unknown to this reader".into(),
            count: walker.unknown,
        });
    }
    let language = metadata.languages.first().cloned();
    let mut builder = Builder::new(metadata);
    builder.resource("styles/docbook.css", STYLE.as_bytes().to_vec());
    builder.generated(
        "text/book.xhtml",
        page("", language.as_deref(), Some("../styles/docbook.css"), &walker.out),
        warnings,
    );
    if let Some(nearby) = &input.nearby {
        builder.gather("text/", &*nearby.open, warnings);
    }
    builder.finish(Contents::FromTitles, warnings)
}

fn title_of(doc: &Document, index: usize) -> Option<String> {
    let title = doc.child(index, "title").or_else(|| {
        let info = doc.children(index).find(|(_, e)| doc.name(e).ends_with("info"))?.0;
        doc.child(info, "title")
    })?;
    Some(collapse(&doc.text_content(title))).filter(|t| !t.is_empty())
}

fn facts(doc: &Document, root: usize, metadata: &mut Metadata) {
    if let Some(title) = title_of(doc, root) {
        metadata.set("title", &title);
    }
    if let Some(language) =
        doc.element(root).and_then(|e| doc.attribute(e, "xml:lang").or(doc.attribute(e, "lang")))
    {
        metadata.set("language", language);
    }
    let Some((info, _)) = doc.children(root).find(|(_, e)| doc.name(e).ends_with("info")) else { return };
    let mut authors = Vec::new();
    for (index, element) in doc.descendants(info) {
        let text = || collapse(&doc.text_content(index));
        match doc.name(element) {
            "author" => {
                let within = |names: &[&str]| {
                    let found = doc.descendants(index).filter(|(_, e)| names.contains(&doc.name(e)));
                    found.map(|(i, _)| collapse(&doc.text_content(i))).collect::<Vec<_>>().join(" ")
                };
                let name = within(&["firstname", "givenname", "othername", "surname"]);
                let name = if name.is_empty() { within(&["personname", "orgname"]) } else { name };
                authors.push(if name.is_empty() { text() } else { name });
            }
            "publishername" => {
                metadata.set("publisher", &text());
            }
            "pubdate" | "date" if metadata.published.is_none() => {
                metadata.set("published", &text());
            }
            "isbn" => {
                metadata.set("isbn", &text());
            }
            "biblioid" if doc.attribute(element, "class") == Some("isbn") => {
                metadata.set("isbn", &text());
            }
            "abstract" => {
                metadata.set("description", &text());
            }
            "keyword" | "subjectterm" => metadata.subjects.push(text()),
            _ => {}
        }
    }
    if !authors.is_empty() {
        metadata.set("author", &authors.join(" & "));
    }
}

struct Walker<'d> {
    doc: &'d Document,
    out: String,
    notes: String,
    count: usize,
    titles: FxHashMap<&'d str, String>,
    unknown: usize,
}

const DEEPEST: usize = 200;

impl Walker<'_> {
    fn id(&self, element: &Element) -> String {
        let id = self.doc.attribute(element, "xml:id").or(self.doc.attribute(element, "id"));
        id.map_or(String::new(), |id| format!(" id=\"{}\"", escape_attribute(id)))
    }

    fn inside(&mut self, index: usize, level: usize, depth: usize) {
        let Some(end) = self.doc.element(index).map(|e| e.close as usize) else { return };
        let mut at = index + 1;
        while at < end {
            match &self.doc.nodes()[at] {
                Node::Text(text) => {
                    let text = escape(self.doc.text(text));
                    self.out.push_str(&text);
                    at += 1;
                }
                Node::Open(element) => {
                    self.node(at, level, depth + 1);
                    at = element.close as usize + 1;
                }
                _ => at += 1,
            }
        }
    }

    fn around(&mut self, tag: &str, index: usize, level: usize, depth: usize) {
        let id = self.doc.element(index).map_or(String::new(), |e| self.id(e));
        self.out.push_str(&format!("<{tag}{id}>"));
        self.inside(index, level, depth);
        self.out.push_str(&format!("</{}>", tag.split(' ').next().unwrap_or(tag)));
    }

    /// The parts of something with a title, without the title.
    fn untitled(&mut self, index: usize, level: usize, depth: usize) {
        let doc = self.doc;
        for (i, element) in doc.children(index) {
            if !matches!(doc.name(element), "title" | "titleabbrev") {
                self.node(i, level, depth + 1);
            }
        }
    }

    fn titled(&mut self, tag: &str, index: usize, level: usize, depth: usize) {
        if let Some(title) = self.doc.child(index, "title") {
            self.around(tag, title, level, depth);
        }
    }

    fn node(&mut self, index: usize, level: usize, depth: usize) {
        let doc = self.doc;
        let Some(element) = doc.element(index) else { return };
        if depth > DEEPEST {
            let text = escape(&doc.text_content(index));
            return self.out.push_str(&text);
        }
        let attribute = |name: &str| doc.attribute(element, name);
        let name = doc.name(element);
        match name {
            "set" | "book" | "part" | "article" | "chapter" | "preface" | "appendix" | "section"
            | "sect1" | "sect2" | "sect3" | "sect4" | "sect5" | "simplesect" | "reference" | "refentry"
            | "refsection" | "refsect1" | "refsect2" | "refsect3" | "refsynopsisdiv" | "glossary"
            | "bibliography" | "dedication" | "acknowledgements" | "acknowledgments" | "colophon"
            | "partintro" | "topic" | "glossdiv" | "bibliodiv" | "qandadiv" => {
                let id = self.id(element);
                self.out.push_str(&format!("<div{id}>"));
                let mut title = title_of(doc, index).map(|t| escape(&t));
                if let Some(own) = doc.child(index, "title") {
                    let start = self.out.len();
                    self.inside(own, level, depth);
                    title = Some(self.out.split_off(start));
                }
                if title.is_none() {
                    title = match name {
                        "refentry" => doc
                            .descendants(index)
                            .find(|(_, e)| doc.name(e) == "refname")
                            .map(|(i, _)| escape(&doc.text_content(i))),
                        "refsynopsisdiv" => Some("Synopsis".into()),
                        "glossary" | "bibliography" | "dedication" | "preface" | "colophon"
                        | "acknowledgements" => Some(format!("{}{}", name[..1].to_uppercase(), &name[1..])),
                        _ => None,
                    };
                }
                let shown = level.min(6);
                if let Some(title) = title {
                    self.out.push_str(&format!("<h{shown}>{}</h{shown}>\n", title.trim()));
                }
                self.untitled(index, level + usize::from(name != "partintro"), depth);
                self.out.push_str("</div>\n");
            }
            "info" | "indexterm" | "index" | "toc" | "lot" | "remark" | "titleabbrev" | "refmeta"
            | "xi:include" | "colspec" | "spanspec" | "textobject" | "beginpage" | "co" | "area"
            | "areaspec" | "alt" => {}
            n if n.ends_with("info") => {}
            "subtitle" => self.around("p class=\"subtitle\"", index, level, depth),
            "para" | "simpara" => {
                // A paragraph here may hold blocks; a book's may not.
                let blocks = doc.children(index).any(|(_, e)| {
                    let n = doc.name(e);
                    n.ends_with("list")
                        || n.ends_with("table")
                        || matches!(
                            n,
                            "programlisting"
                                | "screen"
                                | "figure"
                                | "example"
                                | "note"
                                | "warning"
                                | "tip"
                                | "blockquote"
                                | "literallayout"
                                | "mediaobject"
                                | "equation"
                                | "informalequation"
                                | "simplelist"
                        )
                });
                self.around(if blocks { "div" } else { "p" }, index, level, depth);
                self.out.push('\n');
            }
            "formalpara" => {
                self.titled("p class=\"subtitle\"", index, level, depth);
                self.untitled(index, level, depth);
            }
            "title" | "bridgehead" => self.around("p class=\"subtitle\"", index, level, depth),
            "itemizedlist" | "orderedlist" | "procedure" | "substeps" | "stepalternatives"
            | "calloutlist" | "simplelist" => {
                self.titled("p class=\"subtitle\"", index, level, depth);
                let ordered = matches!(name, "orderedlist" | "procedure" | "substeps");
                let kind = match attribute("numeration") {
                    Some("loweralpha") => " type=\"a\"",
                    Some("upperalpha") => " type=\"A\"",
                    Some("lowerroman") => " type=\"i\"",
                    Some("upperroman") => " type=\"I\"",
                    _ => "",
                };
                self.out.push_str(&if ordered { format!("<ol{kind}>") } else { "<ul>".to_owned() });
                for (i, item) in doc
                    .children(index)
                    .filter(|(_, e)| matches!(doc.name(e), "listitem" | "step" | "callout" | "member"))
                {
                    let _ = item;
                    self.around("li", i, level, depth);
                }
                self.out.push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
            }
            "variablelist" | "glosslist" | "segmentedlist" => {
                self.titled("p class=\"subtitle\"", index, level, depth);
                self.out.push_str("<dl>");
                self.untitled(index, level, depth);
                self.out.push_str("</dl>\n");
            }
            "varlistentry" | "glossentry" => {
                let id = self.id(element);
                // Entries of a glossary may stand outside a list.
                let loose = !doc.descendants(0).any(|(i, e)| {
                    matches!(doc.name(e), "variablelist" | "glosslist")
                        && i < index
                        && (e.close as usize) > index
                });
                self.out.push_str(if loose { "<dl>" } else { "" });
                for (n, (i, e)) in doc.children(index).enumerate() {
                    match doc.name(e) {
                        "term" | "glossterm" => {
                            self.out.push_str(&format!("<dt{}>", if n == 0 { id.as_str() } else { "" }));
                            self.inside(i, level, depth);
                            self.out.push_str("</dt>");
                        }
                        "listitem" | "glossdef" => self.around("dd", i, level, depth),
                        "glosssee" | "glossseealso" => {
                            self.out.push_str("<dd>→ ");
                            self.inside(i, level, depth);
                            self.out.push_str("</dd>");
                        }
                        _ => {}
                    }
                }
                self.out.push_str(if loose { "</dl>\n" } else { "" });
            }
            "programlisting" | "screen" | "literallayout" | "synopsis" | "cmdsynopsis" | "funcsynopsis"
            | "address" | "classsynopsis" => {
                self.around("pre", index, level, depth);
                self.out.push('\n');
            }
            "note" | "warning" | "tip" | "caution" | "important" | "sidebar" | "danger" => {
                let id = self.id(element);
                self.out.push_str(&format!("<div class=\"box\"{id}>"));
                if doc.child(index, "title").is_some() {
                    self.titled("p class=\"subtitle\"", index, level, depth);
                } else if name != "sidebar" {
                    self.out.push_str(&format!(
                        "<p><strong>{}{}</strong></p>",
                        name[..1].to_uppercase(),
                        &name[1..]
                    ));
                }
                self.untitled(index, level, depth);
                self.out.push_str("</div>\n");
            }
            "blockquote" | "epigraph" => {
                self.out.push_str("<blockquote>");
                self.untitled(index, level, depth);
                self.out.push_str("</blockquote>\n");
            }
            "attribution" => {
                self.out.push_str("<p>— ");
                self.inside(index, level, depth);
                self.out.push_str("</p>");
            }
            "figure" | "informalfigure" | "example" | "informalexample" | "equation" | "informalequation" => {
                let id = self.id(element);
                let tag = if name.ends_with("figure") { "figure" } else { "div" };
                self.out.push_str(&format!("<{tag}{id}>"));
                if tag == "div" {
                    self.titled("p class=\"subtitle\"", index, level, depth);
                }
                self.untitled(index, level, depth);
                if tag == "figure" {
                    self.titled("figcaption", index, level, depth);
                }
                self.out.push_str(&format!("</{tag}>\n"));
            }
            "mediaobject" | "inlinemediaobject" | "graphic" | "inlinegraphic" => {
                // Several forms of the same picture: the one a book can show.
                let files: Vec<&str> = doc
                    .descendants(index)
                    .filter_map(|(_, e)| doc.attribute(e, "fileref"))
                    .chain(attribute("fileref"))
                    .collect();
                let known =
                    |f: &&&str| crate::util::media::by_extension(f).is_some_and(|t| t.starts_with("image/"));
                let alt = doc
                    .descendants(index)
                    .find(|(_, e)| matches!(doc.name(e), "textobject" | "alt"))
                    .map(|(i, _)| collapse(&doc.text_content(i)));
                if let Some(file) = files.iter().find(known).or(files.first()) {
                    let shown = format!(
                        "<img src=\"{}\" alt=\"{}\"/>",
                        escape_attribute(file),
                        escape_attribute(&alt.unwrap_or_default())
                    );
                    let block = !name.starts_with("inline");
                    self.out.push_str(&if block { format!("<div>{shown}</div>") } else { shown });
                }
                if let Some(caption) = doc.child(index, "caption") {
                    self.around("div", caption, level, depth);
                }
            }
            "table" | "informaltable" => {
                let id = self.id(element);
                self.out.push_str(&format!("<table{id}>"));
                self.titled("caption", index, level, depth);
                let mut spans: FxHashMap<&str, usize> = FxHashMap::default();
                for (n, (_, e)) in
                    doc.descendants(index).filter(|(_, e)| doc.name(e) == "colspec").enumerate()
                {
                    spans.insert(doc.attribute(e, "colname").unwrap_or(""), n);
                }
                for (row, e) in doc.descendants(index).filter(|(_, e)| matches!(doc.name(e), "row" | "tr")) {
                    let head = doc
                        .descendants(index)
                        .any(|(i, h)| doc.name(h) == "thead" && i < row && h.close > e.close);
                    self.out.push_str("<tr>");
                    for (i, cell) in
                        doc.children(row).filter(|(_, e)| matches!(doc.name(e), "entry" | "td" | "th"))
                    {
                        let tag = if head || doc.name(cell) == "th" { "th" } else { "td" };
                        self.out.push_str(&format!("<{tag}"));
                        let place = |name| doc.attribute(cell, name).and_then(|n| spans.get(n));
                        let across = match (place("namest"), place("nameend")) {
                            (Some(a), Some(b)) if b > a => Some((b - a + 1).to_string()),
                            _ => doc.attribute(cell, "colspan").map(str::to_owned),
                        };
                        let down = doc
                            .attribute(cell, "morerows")
                            .and_then(|m| m.parse::<usize>().ok())
                            .map(|m| (m + 1).to_string());
                        for (name, value) in [
                            ("colspan", across),
                            ("rowspan", down.or(doc.attribute(cell, "rowspan").map(str::to_owned))),
                        ] {
                            if let Some(value) = value {
                                self.out.push_str(&format!(" {name}=\"{}\"", escape_attribute(&value)));
                            }
                        }
                        self.out.push('>');
                        self.inside(i, level, depth);
                        self.out.push_str(&format!("</{tag}>"));
                    }
                    self.out.push_str("</tr>");
                }
                self.out.push_str("</table>\n");
            }
            "footnote" => {
                self.count += 1;
                let n = self.count;
                self.out.push_str(&format!("<sup><a epub:type=\"noteref\" href=\"#note-{n}\">{n}</a></sup>"));
                let kept = std::mem::take(&mut self.out);
                self.inside(index, level, depth);
                let note = std::mem::replace(&mut self.out, kept);
                let id = self.id(element);
                self.notes.push_str(&format!(
                    "<aside epub:type=\"footnote\" id=\"note-{n}\"><p{id}>{n}</p>{note}</aside>\n"
                ));
            }
            "xref" | "link" | "ulink" | "olink" => {
                let href =
                    attribute("url").or(attribute("xlink:href")).or(attribute("href")).map(str::to_owned);
                let href = href.or_else(|| attribute("linkend").map(|l| format!("#{l}"))).unwrap_or_default();
                self.out.push_str(&format!("<a href=\"{}\">", escape_attribute(&href)));
                let start = self.out.len();
                self.inside(index, level, depth);
                if self.out[start..].trim().is_empty() {
                    let named = attribute("linkend").and_then(|l| self.titles.get(l).cloned());
                    self.out.push_str(&escape(&named.unwrap_or(href)));
                }
                self.out.push_str("</a>");
            }
            "anchor" => {
                let id = self.id(element);
                self.out.push_str(&format!("<span{id}></span>"));
            }
            "emphasis" => {
                let strong = attribute("role").is_some_and(|r| r.contains("bold") || r.contains("strong"));
                self.around(if strong { "strong" } else { "em" }, index, level, depth);
            }
            "quote" => {
                self.out.push('“');
                self.inside(index, level, depth);
                self.out.push('”');
            }
            "citetitle" | "firstterm" | "replaceable" | "foreignphrase" | "wordasword" => {
                self.around("em", index, level, depth)
            }
            "literal" | "code" | "command" | "filename" | "option" | "varname" | "function" | "constant"
            | "type" | "classname" | "methodname" | "computeroutput" | "userinput" | "parameter"
            | "systemitem" | "envar" | "sgmltag" | "tag" | "property" | "returnvalue" | "structname"
            | "structfield" | "prompt" | "token" | "symbol" | "uri" | "interfacename" | "markup"
            | "exceptionname" | "errorcode" | "errorname" | "initializer" | "modifier" => {
                self.around("code", index, level, depth)
            }
            "guibutton" | "guimenu" | "guimenuitem" | "guisubmenu" | "guilabel" | "guiicon" | "keycap" => {
                self.around("b", index, level, depth)
            }
            "menuchoice" | "keycombo" => {
                for (n, (i, _)) in doc.children(index).enumerate() {
                    self.out.push_str(if n == 0 {
                        ""
                    } else if name == "keycombo" {
                        "+"
                    } else {
                        " › "
                    });
                    self.node(i, level, depth + 1);
                }
            }
            "subscript" => self.around("sub", index, level, depth),
            "superscript" => self.around("sup", index, level, depth),
            "sbr" => self.out.push_str("<br/>"),
            "email" => {
                let address = collapse(&doc.text_content(index));
                self.out.push_str(&format!(
                    "<a href=\"mailto:{}\">{}</a>",
                    escape_attribute(&address),
                    escape(&address)
                ));
            }
            "refnamediv" => {
                self.out.push_str("<p>");
                self.inside(index, level, depth);
                self.out.push_str("</p>\n");
            }
            "refpurpose" => {
                self.out.push_str(" — ");
                self.inside(index, level, depth);
            }
            "question" | "biblioentry" | "bibliomixed" | "funcprototype" | "abstract" | "bibliolist" => {
                self.around("div", index, level, depth)
            }
            "arg" => {
                let needed = matches!(attribute("choice"), Some("plain" | "req"));
                self.out.push_str(if needed { " " } else { " [" });
                self.inside(index, level, depth);
                self.out.push_str(if attribute("rep") == Some("repeat") { "..." } else { "" });
                self.out.push_str(if needed { "" } else { "]" });
            }
            "answer" | "qandaentry" | "qandaset" | "caption" | "legalnotice" | "revhistory" | "listitem"
            | "glossdef" | "msgset" => {
                self.around("div", index, level, depth);
            }
            // What only names what is inside.
            "phrase" | "application" | "productname" | "trademark" | "acronym" | "abbrev" | "personname"
            | "firstname" | "surname" | "givenname" | "author" | "editor" | "authorgroup" | "publisher"
            | "publishername" | "pubdate" | "year" | "holder" | "copyright" | "orgname" | "refname"
            | "date" | "productnumber" | "optional" | "group" | "glossterm" | "releaseinfo" | "biblioset"
            | "citation" | "hardware" | "database" | "medialabel" | "corpauthor" | "affiliation"
            | "jobtitle" | "city" | "country" | "street" | "postcode" | "state" | "phone" | "fax"
            | "otheraddr" | "isbn" | "issn" | "edition" | "volumenum" | "issuenum" | "pagenums"
            | "artpagenums" | "othername" | "honorific" | "lineage" | "funcdef" | "paramdef" | "void"
            | "varargs" | "funcparams" | "screenshot" | "caution-text" | "imageobject" | "imagedata"
            | "seg" | "seglistitem" | "segtitle" | "keysym" | "keycode" | "mathphrase" | "lineannotation"
            | "shortcut" | "accel" | "citerefentry" | "refentrytitle" | "manvolnum" | "personblurb"
            | "authorblurb" | "contrib" | "collab" => {
                self.inside(index, level, depth);
            }
            _ => {
                self.unknown += 1;
                self.inside(index, level, depth);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_book() {
        let source = "<?xml version='1.0'?><book xmlns='http://docbook.org/ns/docbook' xmlns:xlink='http://www.w3.org/1999/xlink' version='5.0' xml:lang='en'>\
            <info><title>The Book</title><author><personname><firstname>Ana</firstname> <surname>Lima</surname></personname></author></info>\
            <chapter xml:id='one'><title>One <literal>x</literal></title><para>Some <emphasis>soft</emphasis> <xref linkend='two'/><footnote><para>A note</para></footnote></para>\
            <itemizedlist><listitem><para>first</para></listitem></itemizedlist></chapter>\
            <chapter xml:id='two'><title>Two</title><section><title>Inner</title><programlisting>int x;</programlisting></section></chapter></book>";
        assert!(is_docbook(source));
        let mut warnings = Vec::new();
        let book = read(&Input::memory(source.as_bytes()), &mut warnings).unwrap();
        assert_eq!(book.metadata.title, "The Book");
        assert_eq!(book.metadata.contributors[0].name, "Ana Lima");
        let titles: Vec<&str> = book.toc.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.ends_with(&["One x", "Two", "Inner"]), "{titles:?}");
        assert!(
            !warnings.iter().any(|w| matches!(w, Warning::BrokenLinks { .. } | Warning::Unsupported { .. })),
            "{warnings:?}"
        );
    }
}
