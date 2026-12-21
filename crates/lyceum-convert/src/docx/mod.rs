//! Word documents (DOCX) in: styles become classes, headings the contents,
//! lists keep Word's markers, notes a file of notes.
mod body;
mod numbering;
mod styles;
mod xml;

use crate::book::build::{page, Builder};
use crate::book::{Book, Contents, Contributor, Document, Metadata};
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::text::collapse;
use crate::util::{encoding, zip::Archive};
use body::{Shared, Walker};
use rustc_hash::FxHashMap;
use std::fmt::Write;
use xml::Xml;

const STYLE_PATH: &str = "styles/docx.css";
const BASE_STYLE: &str = "\
p, h1, h2, h3, h4, h5, h6 { margin: 0; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; margin: 0.5em 0; }
td { vertical-align: top; padding: 0.1em 0.4em; }
table.grid td { border: 1px solid #888; }
.text-box { margin: 0.5em 0; padding: 0.3em 0.6em; border: 1px solid #aaa; }
.marker { display: inline-block; min-width: 1.2em; }
a.noteref { text-decoration: none; }
aside.note { margin: 0 0 0.6em; }
";

/// A part of the package: its folder, and its relationships by id
/// (target, whether it lies outside the package).
pub(super) struct Part {
    pub folder: String,
    pub rels: FxHashMap<String, (String, bool)>,
}

/// A path of the package from a part's folder and a relative target.
pub(super) fn resolve(folder: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or(target);
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        folder.split('/').filter(|p| !p.is_empty()).collect()
    };
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub(super) fn numbering_roman(value: u32) -> String {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let (mut value, mut out) = (value, String::new());
    for (amount, numeral) in NUMERALS {
        while value >= amount {
            out.push_str(numeral);
            value -= amount;
        }
    }
    out
}

fn folder_of(path: &str) -> String {
    path.rsplit_once('/').map_or(String::new(), |(f, _)| f.to_owned())
}

fn rels_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((folder, file)) => format!("{folder}/_rels/{file}.rels"),
        None => format!("_rels/{path}.rels"),
    }
}

/// Whether a ZIP is a Word document.
pub(crate) fn is_docx(names: &[String]) -> bool {
    names.iter().any(|n| n == "word/document.xml")
        || (names.iter().any(|n| n == "[content_types].xml") && names.iter().any(|n| n.starts_with("word/")))
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let archive = Archive::open(data)?;
    let read = |path: &str| -> Option<Vec<u8>> {
        let file = archive.read(path)?;
        Some(file.data)
    };
    let parse = |path: &str| -> Option<Document> { parse_xml(&encoding::decode(&read(path)?)).ok() };
    let relationships = |path: &str| -> FxHashMap<String, (String, bool, String)> {
        let Some(doc) = parse(&rels_path(path)) else { return FxHashMap::default() };
        let x = Xml { doc: &doc };
        x.children(0)
            .filter(|c| c.1 == "Relationship")
            .filter_map(|(r, _)| {
                let id = x.attribute(r, "Id")?.to_owned();
                let target = x.attribute(r, "Target")?.to_owned();
                let external = x.attribute(r, "TargetMode") == Some("External");
                let kind = x.attribute(r, "Type").unwrap_or("").rsplit('/').next().unwrap_or("").to_owned();
                Some((id, (target, external, kind)))
            })
            .collect()
    };

    // The main part, from the package's relationships.
    let package = relationships("");
    let main = package
        .values()
        .find(|r| r.2 == "officeDocument")
        .map(|r| resolve("", &r.0))
        .unwrap_or_else(|| "word/document.xml".to_owned());
    let document = parse(&main).ok_or(Error::Damaged("the text of the document is unreadable"))?;
    let main_rels = relationships(&main);
    let folder = folder_of(&main);
    let related = |kind: &str| main_rels.values().find(|r| r.2 == kind).map(|r| resolve(&folder, &r.0));

    let styles_doc = related("styles").and_then(|p| parse(&p));
    let styles = styles_doc.as_ref().map(|d| styles::Styles::read(&Xml { doc: d })).unwrap_or_default();
    let numbering_doc = related("numbering").and_then(|p| parse(&p));
    let numbering =
        numbering_doc.as_ref().map(|d| numbering::Numbering::read(&Xml { doc: d })).unwrap_or_default();

    let part_of = |path: &str| Part {
        folder: folder_of(path),
        rels: relationships(path).into_iter().map(|(id, (t, e, _))| (id, (t, e))).collect(),
    };
    let main_part = Part {
        folder: folder.clone(),
        rels: main_rels.iter().map(|(id, r)| (id.clone(), (r.0.clone(), r.1))).collect(),
    };

    let mut shared = Shared {
        styles: &styles,
        numbering,
        notes: body::Notes::default(),
        classes: FxHashMap::default(),
        pictures: FxHashMap::default(),
        picture_files: Vec::new(),
        unusable_pictures: 0,
        read: &read,
    };
    let x = Xml { doc: &document };
    let body_index = x.child(0, "body").ok_or(Error::Damaged("the document has no body"))?;
    let mut walker = Walker::new(Xml { doc: &document }, &main_part, &mut shared, "");
    walker.blocks(body_index);
    let main_html = std::mem::take(&mut walker.out);
    drop(walker);

    // Notes, in the order they are first referenced.
    let mut notes_html = String::new();
    let note_parts: Vec<(&'static str, Option<(Document, Part)>)> = ["footnote", "endnote"]
        .into_iter()
        .map(|kind| {
            let path = related(&format!("{kind}s"));
            (kind, path.and_then(|p| Some((parse(&p)?, part_of(&p)))))
        })
        .collect();
    let mut written = 0;
    while written < shared.notes.order.len() {
        let (kind, id, number) = shared.notes.order[written].clone();
        written += 1;
        let Some((doc, part)) = note_parts.iter().find(|n| n.0 == kind).and_then(|n| n.1.as_ref()) else {
            continue;
        };
        let nx = Xml { doc };
        let Some(note) = nx
            .children(0)
            .find(|(n, name)| *name == kind && nx.attribute(*n, "id") == Some(&id))
            .map(|n| n.0)
        else {
            continue;
        };
        let prefix = if kind == "footnote" { "fn" } else { "en" };
        let mut walker = Walker::new(Xml { doc }, part, &mut shared, "document.xhtml");
        walker.prefix = Some(format!("<a href=\"document.xhtml#ref-{prefix}{id}\">{number}</a> "));
        walker.blocks(note);
        let _ = writeln!(
            notes_html,
            "<aside class=\"note\" epub:type=\"{kind}\" id=\"{prefix}{id}\">{}</aside>",
            walker.out
        );
    }

    let core = parse("docProps/core.xml");
    let mut metadata = core.as_ref().map(|d| core_facts(&Xml { doc: d })).unwrap_or_default();
    if metadata.languages.is_empty() {
        if let Some(language) = styles.default_run.lang.clone() {
            metadata.languages.push(language);
        }
    }
    let language = metadata.languages.first().cloned();
    let title = metadata.title.clone();

    let mut css = String::from(BASE_STYLE);
    let mut classes: Vec<_> = shared.classes.iter().filter(|c| !c.1.is_empty()).collect();
    classes.sort();
    for (class, rule) in classes {
        let _ = writeln!(css, ".{class} {{ {} }}", rule.trim_end());
    }
    if shared.unusable_pictures > 0 {
        warnings.push(Warning::Unsupported {
            what: "pictures in Windows drawing formats".into(),
            count: shared.unusable_pictures,
        });
    }

    let mut builder = Builder::new(Metadata::default());
    builder.resource(STYLE_PATH, css.into_bytes());
    for (path, data) in shared.picture_files.drain(..) {
        builder.resource(&path, data);
    }
    let stylesheet = Some("../styles/docx.css");
    builder.generated(
        "text/document.xhtml",
        page(&title, language.as_deref(), stylesheet, &main_html),
        warnings,
    );
    if !notes_html.is_empty() {
        let source = page(&title, language.as_deref(), stylesheet, &notes_html);
        builder.chapter("text/notes.xhtml", source, true, warnings);
    }
    builder.book.metadata = metadata;
    builder.finish(Contents::FromTitles, warnings)
}

/// Facts of `docProps/core.xml`.
fn core_facts(x: &Xml) -> Metadata {
    let mut metadata = Metadata::default();
    let field = |name: &str| {
        x.children(0).find(|c| c.1 == name).map(|(i, _)| collapse(&x.text(i))).filter(|t| !t.is_empty())
    };
    metadata.title = field("title").unwrap_or_default();
    for name in
        field("creator").iter().flat_map(|c| c.split([';', '&'])).map(str::trim).filter(|n| !n.is_empty())
    {
        metadata.contributors.push(Contributor { name: name.to_owned(), sort: None, role: "aut".into() });
    }
    metadata.description = field("description");
    if let Some(subject) = field("subject") {
        metadata.subjects.push(subject);
    }
    if let Some(keywords) = field("keywords") {
        metadata
            .subjects
            .extend(keywords.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()).map(str::to_owned));
    }
    if let Some(language) = field("language") {
        metadata.languages.push(language);
    }
    metadata.published = field("created").map(|d| d.chars().take(10).collect());
    metadata
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::{write_nodes, Output};
    use crate::util::zip::{write, Packed};

    fn body_of(doc: &Document) -> String {
        let mut out = Output::default();
        let body = doc.body();
        write_nodes(
            doc,
            body + 1..doc.element(body).unwrap().close as usize,
            &mut out,
            &mut crate::markup::Plain,
        );
        String::from_utf8(out.bytes).unwrap()
    }

    const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
                     xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

    fn docx(body: &str, numbering: &str, footnotes: &str) -> Vec<u8> {
        let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
            <Relationship Id=\"n\" Type=\"http://x/numbering\" Target=\"numbering.xml\"/>\
            <Relationship Id=\"f\" Type=\"http://x/footnotes\" Target=\"footnotes.xml\"/>\
            <Relationship Id=\"l\" Type=\"http://x/hyperlink\" Target=\"https://example.org/\" TargetMode=\"External\"/>\
            </Relationships>";
        let files = [
            ("[Content_Types].xml", "<Types/>".to_owned()),
            ("word/document.xml", format!("<w:document {W}><w:body>{body}</w:body></w:document>")),
            ("word/_rels/document.xml.rels", rels.to_owned()),
            ("word/numbering.xml", format!("<w:numbering {W}>{numbering}</w:numbering>")),
            ("word/footnotes.xml", format!("<w:footnotes {W}>{footnotes}</w:footnotes>")),
            (
                "docProps/core.xml",
                "<cp:coreProperties xmlns:cp=\"c\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
                 <dc:title>Teste</dc:title><dc:creator>Ana</dc:creator><dc:language>pt-BR</dc:language></cp:coreProperties>"
                    .to_owned(),
            ),
        ];
        write(&files.map(|(n, d)| Packed::stored(n, d.into_bytes()))).unwrap()
    }

    #[test]
    fn reads_headings_lists_notes_links_and_tables() {
        let numbering = "<w:abstractNum w:abstractNumId=\"0\"><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/>\
            <w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl><w:lvl w:ilvl=\"1\"><w:start w:val=\"1\"/>\
            <w:numFmt w:val=\"lowerLetter\"/><w:lvlText w:val=\"%1.%2)\"/></w:lvl></w:abstractNum>\
            <w:num w:numId=\"5\"><w:abstractNumId w:val=\"0\"/></w:num>";
        let item = |level: u8, text: &str| {
            format!("<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
        };
        let body = format!(
            "<w:p><w:pPr><w:outlineLvl w:val=\"0\"/></w:pPr><w:r><w:t>Capítulo</w:t></w:r></w:p>\
             <w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Negrito </w:t></w:r><w:r><w:t>e nota</w:t></w:r>\
             <w:r><w:footnoteReference w:id=\"7\"/></w:r> <w:hyperlink r:id=\"l\"><w:r><w:t>sítio</w:t></w:r></w:hyperlink></w:p>\
             {}{}{}\
             <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr>\
             <w:tr><w:tc><w:tcPr><w:vMerge w:val=\"restart\"/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>\
             <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>",
            item(0, "um"),
            item(1, "sub"),
            item(0, "dois")
        );
        let notes = "<w:footnote w:id=\"7\"><w:p><w:r><w:t>A nota.</w:t></w:r></w:p></w:footnote>";
        let mut warnings = Vec::new();
        let book = read(&docx(&body, numbering, notes), &mut warnings).unwrap();
        assert_eq!(book.metadata.title, "Teste");
        assert_eq!(book.metadata.language(), "pt-BR");
        assert_eq!(book.toc.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Capítulo"]);
        let main = body_of(&book.chapters[0].document);
        for expected in [
            "<h1",
            "<b>Negrito </b>e nota",
            "<sup><a class=\"noteref\"",
            "<a href=\"https://example.org/\">sítio</a>",
            "<span class=\"marker\">1.</span> um",
            "<span class=\"marker\">1.a)</span> sub",
            "<span class=\"marker\">2.</span> dois",
            "<td colspan=\"2\">",
            "<td rowspan=\"2\">",
        ] {
            assert!(main.contains(expected), "{expected} in {main}");
        }
        let notes = body_of(&book.chapters[1].document);
        assert!(notes.contains("A nota.") && notes.contains("epub:type=\"footnote\""), "{notes}");
    }

    #[test]
    fn resolves_package_paths() {
        assert_eq!(resolve("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve("word", "../media/a.png"), "media/a.png");
        assert_eq!(resolve("word", "/word/media/a.png"), "word/media/a.png");
        assert_eq!(rels_path("word/document.xml"), "word/_rels/document.xml.rels");
        assert_eq!(rels_path(""), "_rels/.rels");
    }
}
