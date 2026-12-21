//! The package document (OPF): metadata, list of files and reading order.
use crate::book::{Contributor, Direction, Document, Element, Identifier, Metadata, Series};
use crate::error::Error;
use crate::markup::parse_xml;
use crate::util::path;
use crate::util::text::{collapse, plain};
use rustc_hash::FxHashMap;

pub(super) struct Package {
    pub metadata: Metadata,
    /// Identifiers as written: font obfuscation depends on them.
    pub raw_identifiers: Vec<String>,
    pub items: Vec<Item>,
    /// In reading order: index in `items`, and whether it is off the main order.
    pub spine: Vec<SpineItem>,
    /// Path of the cover picture, or of a page that shows it.
    pub cover: Option<String>,
    /// Where the text starts, from the EPUB 2 guide.
    pub start: Option<String>,
}

pub(super) struct Item {
    pub path: String,
    pub media_type: String,
    properties: String,
    /// Index of the item to use when this one is of no use.
    pub fallback: Option<usize>,
}

pub(super) struct SpineItem {
    pub item: usize,
    pub auxiliary: bool,
    pub layout: Vec<String>,
}

impl Item {
    pub fn has(&self, property: &str) -> bool {
        self.properties.split_whitespace().any(|p| p == property)
    }

    pub fn is_content(&self) -> bool {
        let kind = self.media_type.to_ascii_lowercase();
        kind.contains("html") || kind == "text/x-oeb1-document"
    }

    pub fn is_ncx(&self) -> bool {
        self.media_type.eq_ignore_ascii_case("application/x-dtbncx+xml")
            || self.path.to_ascii_lowercase().ends_with(".ncx")
    }
}

pub(super) fn parse(xml: &str, package_path: &str) -> Result<Package, Error> {
    let doc = parse_xml(xml).map_err(|_| Error::Damaged("the package document is not readable"))?;
    let section = |name: &str| doc.child(0, name);

    let mut items = Vec::new();
    let mut by_id: FxHashMap<&str, usize> = FxHashMap::default();
    let mut fallbacks = Vec::new();
    for (_, e) in doc.children(section("manifest").unwrap_or(0)).filter(|(_, e)| doc.name(e) == "item") {
        let (Some(id), Some(href)) = (doc.attribute(e, "id"), doc.attribute(e, "href")) else { continue };
        if path::scheme(href).is_some() {
            continue;
        }
        by_id.insert(id, items.len());
        fallbacks.push(doc.attribute(e, "fallback"));
        items.push(Item {
            path: path::resolve(package_path, href.trim()).0,
            media_type: doc.attribute(e, "media-type").unwrap_or("").trim().to_owned(),
            properties: doc.attribute(e, "properties").unwrap_or("").to_owned(),
            fallback: None,
        });
    }
    for (item, fallback) in items.iter_mut().zip(fallbacks) {
        item.fallback = fallback.and_then(|id| by_id.get(id)).copied();
    }

    let spine_element = section("spine");
    let mut spine: Vec<SpineItem> = Vec::new();
    for (_, e) in doc.children(spine_element.unwrap_or(0)).filter(|(_, e)| doc.name(e) == "itemref") {
        let Some(&item) = doc.attribute(e, "idref").and_then(|id| by_id.get(id)) else { continue };
        let properties = doc.attribute(e, "properties").unwrap_or("");
        spine.push(SpineItem {
            item,
            auxiliary: doc.attribute(e, "linear").is_some_and(|l| l.trim().eq_ignore_ascii_case("no")),
            layout: properties.split_whitespace().map(str::to_owned).collect(),
        });
    }

    let facts = Facts::new(&doc, section("metadata").unwrap_or(0));
    let (mut metadata, raw_identifiers) =
        facts.metadata(doc.element(0).and_then(|e| doc.attribute(e, "unique-identifier")));
    let direction = spine_element.and_then(|i| doc.attribute(doc.element(i)?, "page-progression-direction"));
    metadata.direction = match direction {
        Some("rtl") => Some(Direction::RightToLeft),
        Some("ltr") => Some(Direction::LeftToRight),
        _ => None,
    };

    let declared = items.iter().find(|i| i.has("cover-image")).map(|i| i.path.clone());
    let named = || {
        let value = facts.named("cover")?;
        // Some books put a path where the id should be.
        let by_path =
            || Some(path::resolve(package_path, value).0).filter(|p| items.iter().any(|i| i.path == *p));
        by_id.get(value).map(|&i| items[i].path.clone()).or_else(by_path)
    };
    let guided = || {
        let (_, e) =
            doc.children(section("guide")?).find(|(_, e)| doc.attribute(e, "type") == Some("cover"))?;
        Some(path::resolve(package_path, doc.attribute(e, "href")?).0)
    };
    let cover = declared.or_else(named).or_else(guided);
    let start = section("guide").and_then(|guide| {
        let (_, e) = doc.children(guide).find(|(_, e)| {
            matches!(
                doc.attribute(e, "type").map(str::to_ascii_lowercase).as_deref(),
                Some("text" | "start" | "bodymatter")
            )
        })?;
        Some(super::reference(package_path, doc.attribute(e, "href")?))
    });
    drop(by_id);
    Ok(Package { metadata, raw_identifiers, items, spine, cover, start })
}

/// The `<metadata>` element.
struct Facts<'a> {
    doc: &'a Document,
    /// Each child with its plain text.
    entries: Vec<(&'a Element, String)>,
}

/// Vocabularies EPUB 3 knows without a declaration, whose facts are kept.
pub(super) const KEPT_PREFIXES: [&str; 4] = ["a11y:", "dcterms:", "rendition:", "schema:"];

impl<'a> Facts<'a> {
    fn new(doc: &'a Document, metadata: usize) -> Self {
        let mut entries = Vec::new();
        for (i, e) in doc.children(metadata) {
            // EPUB 2 allowed these two groups inside.
            if matches!(doc.name(e), "dc-metadata" | "x-metadata") {
                entries.extend(doc.children(i).map(|(i, e)| (e, plain(&doc.text_content(i)))));
            } else {
                entries.push((e, plain(&doc.text_content(i))));
            }
        }
        Facts { doc, entries }
    }

    fn attribute(&self, element: &'a Element, name: &str) -> &'a str {
        self.doc.attribute(element, name).unwrap_or("").trim()
    }

    /// Values of a Dublin Core element.
    fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = (&'a Element, &'s str)> + 's {
        let named =
            self.entries.iter().filter(move |(e, value)| self.doc.name(e) == name && !value.is_empty());
        named.map(|(e, value)| (*e, value.as_str()))
    }

    fn first(&self, name: &str) -> Option<String> {
        self.all(name).next().map(|v| v.1.to_owned())
    }

    /// `<meta name="..." content="..."/>`, as EPUB 2 has it.
    fn named(&self, name: &str) -> Option<&'a str> {
        self.metas().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|m| m.1)
    }

    fn metas(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        let metas = self.entries.iter().filter(|(e, _)| self.doc.name(e) == "meta");
        metas
            .map(|(e, _)| (self.attribute(e, "name"), self.attribute(e, "content")))
            .filter(|m| !m.0.is_empty() && !m.1.is_empty())
    }

    /// `<meta property="...">value</meta>` about the book itself.
    fn properties(&self) -> impl Iterator<Item = (&'a Element, &'a str, &str)> + '_ {
        let metas = self.entries.iter().filter(|(e, value)| {
            self.doc.name(e) == "meta" && self.doc.attribute(e, "refines").is_none() && !value.is_empty()
        });
        metas
            .map(|(e, value)| (*e, self.attribute(e, "property"), value.as_str()))
            .filter(|p| !p.1.is_empty())
    }

    /// A property of one entry: EPUB 3 refines it, EPUB 2 used `opf:` attributes.
    fn detail(&self, element: &'a Element, property: &str) -> Option<&str> {
        let id = self.attribute(element, "id");
        let refined = self.entries.iter().find(|(e, _)| {
            !id.is_empty()
                && self.attribute(e, "refines").strip_prefix('#') == Some(id)
                && self.attribute(e, "property") == property
        });
        refined
            .map(|r| r.1.as_str())
            .or_else(|| self.doc.attribute(element, property))
            .filter(|v| !v.is_empty())
    }

    fn metadata(&self, unique_id: Option<&str>) -> (Metadata, Vec<String>) {
        let mut titles: Vec<_> = self.all("title").collect();
        if let Some(main) = titles.iter().position(|(e, _)| self.detail(e, "title-type") == Some("main")) {
            titles[..=main].rotate_right(1);
        }
        // Library programs write `<name>:series` and the like, whatever their name.
        let suffixed = |suffix: &str| self.metas().find(|m| m.0.ends_with(suffix)).map(|m| m.1.to_owned());
        let title_sort = titles.first().and_then(|(e, _)| self.detail(e, "file-as")).map(str::to_owned);

        let mut identifiers = Vec::new();
        let mut raw = Vec::new();
        for (e, value) in self.all("identifier") {
            let identifier = self.identifier(e, value);
            let unique = unique_id.is_some() && self.doc.attribute(e, "id") == unique_id;
            let at = if unique { 0 } else { identifiers.len() };
            identifiers.insert(at, identifier);
            raw.insert(at, value.to_owned());
        }
        if !identifiers.iter().any(|i: &Identifier| i.scheme == "asin") {
            let asin = self.metas().find(|m| m.0.to_ascii_lowercase().ends_with("asin"));
            identifiers.extend(asin.map(|m| Identifier { scheme: "asin".into(), value: m.1.to_owned() }));
        }

        let mut languages: Vec<String> = Vec::new();
        for (_, value) in self.all("language") {
            let tag = value.replace('_', "-");
            let valid =
                tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && (2..=35).contains(&tag.len());
            if valid && !tag.eq_ignore_ascii_case("und") && !languages.contains(&tag) {
                languages.push(tag);
            }
        }
        // EPUB 2 marks what each date is.
        let dates: Vec<_> =
            self.all("date").map(|(e, v)| (self.attribute(e, "event").to_ascii_lowercase(), v)).collect();
        let date = |event: &str| dates.iter().find(|d| d.0 == event).map(|d| d.1.to_owned());
        let split = |value: &str| {
            value.split(';').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect::<Vec<_>>()
        };

        let metadata = Metadata {
            title: titles.first().map_or(String::new(), |t| t.1.to_owned()),
            other_titles: titles.iter().skip(1).map(|t| t.1.to_owned()).collect(),
            title_sort: title_sort.or_else(|| suffixed(":title_sort")),
            contributors: self.contributors(),
            languages,
            identifiers,
            series: self
                .series()
                .or_else(|| Some(Series { name: suffixed(":series")?, position: suffixed(":series_index") })),
            publisher: self.first("publisher"),
            description: self.first("description"),
            published: date("publication").or_else(|| date("")).or_else(|| date("original-publication")),
            subjects: self.all("subject").flat_map(|(_, v)| split(v)).collect(),
            rights: self.first("rights"),
            direction: None,
            fixed_layout: self.properties().any(|p| p.1 == "rendition:layout" && p.2 == "pre-paginated")
                || self.named("fixed-layout") == Some("true"),
            other: self.other(),
        };
        (metadata, raw)
    }

    fn contributors(&self) -> Vec<Contributor> {
        let read = |tag, default: &str| -> Vec<Contributor> {
            let one = |(e, name): (&'a Element, &str)| {
                let role = self.detail(e, "role").map(str::to_ascii_lowercase).filter(|r| r.len() == 3);
                let sort = self.detail(e, "file-as").map(str::to_owned);
                Contributor { name: name.to_owned(), sort, role: role.unwrap_or_else(|| default.to_owned()) }
            };
            self.all(tag).map(one).collect()
        };
        let mut creators = read("creator", "aut");
        if !creators.iter().any(|c| c.role == "aut") {
            creators.iter_mut().for_each(|c| c.role = "aut".into());
        }
        creators.extend(read("contributor", "ctb"));
        creators
    }

    fn identifier(&self, element: &'a Element, value: &str) -> Identifier {
        let lower = value.to_ascii_lowercase();
        let bare = lower.strip_prefix("urn:").unwrap_or(&lower);
        let kind = self.detail(element, "identifier-type");
        // ONIX code list 5: 02 and 15 are ISBNs. The other codes say little.
        let onix = matches!(kind, Some("02" | "15"));
        let kind = kind.filter(|k| !k.bytes().all(|b| b.is_ascii_digit()));
        let declared = self.doc.attribute(element, "scheme").or(kind).unwrap_or("").to_ascii_lowercase();
        let scheme = match bare.split_once(':') {
            Some((prefix @ ("isbn" | "uuid" | "asin" | "doi"), _)) => prefix,
            Some(("amazon", _)) => "asin",
            _ if onix || isbn(bare).is_some() => "isbn",
            _ if declared.ends_with("asin") || declared == "amazon" => "asin",
            _ => &declared,
        };
        let own = ["isbn:", "uuid:", "asin:", "amazon:", "doi:"].iter().find(|p| bare.starts_with(*p));
        let rest = value[own.map_or(0, |p| lower.len() - bare.len() + p.len())..].trim();
        let value = if scheme == "isbn" { isbn(rest) } else { None };
        Identifier { scheme: scheme.to_owned(), value: value.unwrap_or_else(|| rest.to_owned()) }
    }

    fn series(&self) -> Option<Series> {
        let mut collections = self.properties().filter(|p| p.1 == "belongs-to-collection");
        let (e, _, name) =
            collections.find(|p| self.detail(p.0, "collection-type").is_none_or(|t| t == "series"))?;
        Some(Series { name: name.to_owned(), position: self.detail(e, "group-position").map(str::to_owned) })
    }

    /// What the model has no field for.
    fn other(&self) -> Vec<(String, String)> {
        let mut other: Vec<(String, String)> = Vec::new();
        for name in ["source", "relation", "coverage", "type", "format"] {
            other.extend(self.all(name).map(|(_, value)| (format!("dc:{name}"), value.to_owned())));
        }
        let kept =
            |name: &str| KEPT_PREFIXES.iter().any(|p| name.starts_with(p)) && name != "dcterms:modified";
        other.extend(
            self.properties()
                .filter(|p| kept(p.1))
                .map(|(_, name, value)| (name.to_owned(), value.to_owned())),
        );
        let modelled = |name: &str| {
            let name = name.to_ascii_lowercase();
            matches!(name.as_str(), "cover" | "generator" | "fixed-layout")
                || [":series", ":series_index", ":title_sort", "asin"].iter().any(|s| name.ends_with(s))
        };
        other.extend(self.metas().filter(|m| !modelled(m.0)).map(|(n, v)| (n.to_owned(), collapse(v))));
        other
    }
}

/// The digits of an ISBN whose check digit is right.
fn isbn(value: &str) -> Option<String> {
    let value = value.trim_start_matches(|c: char| c.is_ascii_alphabetic() || ": ".contains(c));
    let digits: String = value.chars().filter(|c| !matches!(c, '-' | ' ')).collect::<String>().to_uppercase();
    let number = |(i, c): (usize, char)| c.to_digit(10).or((c == 'X' && i == 9).then_some(10));
    let values = digits.chars().enumerate().map(number).collect::<Option<Vec<u32>>>()?;
    let valid = match values.len() {
        10 => values.iter().enumerate().map(|(i, v)| (10 - i as u32) * v).sum::<u32>() % 11 == 0,
        13 => {
            values.iter().enumerate().map(|(i, v)| if i % 2 == 0 { *v } else { 3 * v }).sum::<u32>() % 10 == 0
        }
        _ => false,
    };
    valid.then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_metadata(inner: &str) -> Metadata {
        let xml = format!("<package unique-identifier='u' xmlns:opf='o' xmlns:dc='d'><metadata>{inner}</metadata></package>");
        parse(&xml, "a.opf").unwrap().metadata
    }

    #[test]
    fn reads_epub_2_and_3_the_same() {
        let old = parse_metadata(
            "<dc:title>T</dc:title><dc:creator opf:role='aut' opf:file-as='B, A'>A B</dc:creator>\
             <dc:identifier>x</dc:identifier><dc:identifier id='u' opf:scheme='ISBN'>978-0-306-40615-7</dc:identifier>\
             <meta name='some:series' content='S'/><meta name='some:series_index' content='2'/>",
        );
        let new = parse_metadata(
            "<dc:title>T</dc:title><dc:creator id='c'>A B</dc:creator><meta refines='#c' property='file-as'>B, A</meta>\
             <dc:identifier>x</dc:identifier><dc:identifier id='u'>urn:isbn:9780306406157</dc:identifier>\
             <meta property='belongs-to-collection' id='s'>S</meta><meta refines='#s' property='group-position'>2</meta>",
        );
        assert_eq!(old, new);
        assert_eq!(old.identifiers[0], Identifier { scheme: "isbn".into(), value: "9780306406157".into() });
        assert_eq!(old.series, Some(Series { name: "S".into(), position: Some("2".into()) }));
    }

    #[test]
    fn forgives_ampersands_and_odd_values() {
        let m = parse_metadata("<dc:title>Q & A</dc:title><dc:language>pt_BR</dc:language><dc:language>und</dc:language><dc:subject>a; b</dc:subject>");
        assert_eq!((m.title.as_str(), m.languages, m.subjects.len()), ("Q & A", vec!["pt-BR".to_owned()], 2));
    }

    #[test]
    fn checks_isbns() {
        assert_eq!(isbn("ISBN: 0-306-40615-2").as_deref(), Some("0306406152"));
        assert_eq!(isbn("9780306406158"), None);
        assert_eq!(isbn("é"), None);
    }
}
