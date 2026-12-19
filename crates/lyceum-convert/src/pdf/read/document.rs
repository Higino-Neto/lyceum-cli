//! What a PDF says about itself besides its pages: metadata, contents, page
//! labels and links.
use super::extract::Area;
use crate::book::{Contributor, Identifier, Metadata};
use crate::markup::parse_xml;
use crate::util::text::collapse;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream, String as PdfString,
};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::Point;
use rustc_hash::FxHashMap;

/// A place in the document: page index and distance from its top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub page: usize,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub title: String,
    pub place: Place,
    pub level: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Inside(Place),
    Web(String),
}

pub struct Link {
    pub area: Area,
    pub target: Target,
}

/// A text string: UTF-16, UTF-8 or the encoding of PDF itself.
pub fn text(string: &[u8]) -> String {
    let wide = |bytes: &[u8], big: bool| {
        let units = bytes.chunks_exact(2).map(|b| {
            let pair = [b[0], b[1]];
            if big {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            }
        });
        char::decode_utf16(units).filter_map(Result::ok).collect::<String>()
    };
    let decoded = match string {
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        // Not what the standard says, but what many programs write.
        _ if std::str::from_utf8(string).is_ok_and(|s| !s.is_ascii()) => {
            String::from_utf8_lossy(string).into_owned()
        }
        _ => string.iter().map(|&b| pdf_encoding(b)).collect(),
    };
    decoded.chars().filter(|c| !c.is_control() || c.is_whitespace()).collect()
}

fn pdf_encoding(byte: u8) -> char {
    const SPECIAL: [char; 33] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™', 'ﬁ',
        'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', ' ', '€',
    ];
    const ACCENTS: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    match byte {
        0x18..=0x1F => ACCENTS[byte as usize - 0x18],
        0x80..=0xA0 => SPECIAL[byte as usize - 0x80],
        _ => byte as char,
    }
}

pub struct Directory<'a> {
    pdf: &'a Pdf,
    root: Dict<'a>,
    pages: FxHashMap<ObjectIdentifier, usize>,
    names: FxHashMap<Vec<u8>, Place>,
}

impl<'a> Directory<'a> {
    pub fn new(pdf: &'a Pdf) -> Self {
        let root = pdf.xref().get::<Dict>(pdf.xref().root_id()).unwrap_or_else(Dict::empty);
        let ids = pdf.pages().iter().enumerate().filter_map(|(i, p)| Some((p.raw().obj_id()?, i)));
        let mut directory = Directory { pdf, root, pages: ids.collect(), names: FxHashMap::default() };
        directory.names = directory.named_places();
        directory
    }

    fn named_places(&self) -> FxHashMap<Vec<u8>, Place> {
        let mut found = FxHashMap::default();
        if let Some(old) = self.root.get::<Dict>(b"Dests") {
            for name in old.keys() {
                let place = old.get::<Object>(&*name).and_then(|o| self.place(o));
                found.extend(place.map(|p| (name.to_vec(), p)));
            }
        }
        let tree = self.root.get::<Dict>(b"Names").and_then(|n| n.get::<Dict>(b"Dests"));
        walk_tree(tree, b"Names", &mut |pair| {
            let mut items = pair.flex_iter();
            while let Some(name) = items.next::<PdfString>() {
                let Some(value) = items.next::<Object>() else { break };
                found.extend(self.place(value).map(|p| (name.to_vec(), p)));
            }
        });
        found
    }

    /// The place an explicit destination describes, or a dictionary that holds one.
    fn place(&self, object: Object) -> Option<Place> {
        let array = match object {
            Object::Array(array) => array,
            Object::Dict(dict) => dict.get::<Array>(b"D")?,
            Object::String(name) => return self.names.get(name.as_bytes()).copied(),
            Object::Name(name) => return self.names.get(&*name).copied(),
            _ => return None,
        };
        let page = match array.raw_iter().next()? {
            MaybeRef::Ref(r) => *self.pages.get(&ObjectIdentifier::new(r.obj_number, r.gen_number))?,
            MaybeRef::NotRef(object) => usize::try_from(object.into_i32()?).ok()?,
        };
        let at = self.pdf.pages().get(page)?;
        let mut rest = array.iter::<Object>().skip(1);
        let kind = rest.next().and_then(Object::into_name);
        let numbers: Vec<Option<f32>> = rest.map(Object::into_f32).collect();
        let top = match kind.as_ref().map(|k| &**k) {
            Some(b"XYZ") => numbers.get(1).copied().flatten(),
            Some(b"FitH" | b"FitBH") => numbers.first().copied().flatten(),
            Some(b"FitR") => numbers.get(3).copied().flatten(),
            _ => None,
        };
        let y = top.map_or(0.0, |top| {
            let point = at.initial_transform(true).to_kurbo() * Point::new(at.crop_box().x0, top as f64);
            (point.y as f32).clamp(0.0, at.render_dimensions().1)
        });
        Some(Place { page, y })
    }

    fn target(&self, dict: &Dict<'a>) -> Option<Target> {
        if let Some(object) = dict.get::<Object>(b"Dest") {
            return self.place(object).map(Target::Inside);
        }
        let action = dict.get::<Dict>(b"A")?;
        match &*action.get::<Name>(b"S")? {
            b"GoTo" => self.place(action.get::<Object>(b"D")?).map(Target::Inside),
            b"URI" => {
                let uri = text(action.get::<PdfString>(b"URI")?.as_bytes()).trim().to_owned();
                let known = ["http://", "https://", "mailto:", "doi:", "tel:"];
                if known.iter().any(|k| uri.to_ascii_lowercase().starts_with(k)) {
                    Some(Target::Web(uri))
                } else if uri.starts_with("www.") {
                    Some(Target::Web(format!("http://{uri}")))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn outline(&self) -> Vec<OutlineItem> {
        let mut found = Vec::new();
        let first = self.root.get::<Dict>(b"Outlines").and_then(|o| o.get::<Dict>(b"First"));
        let mut stack = vec![(first, 1)];
        let mut budget = 50_000;
        while let Some((item, level)) = stack.pop() {
            let Some(item) = item else { continue };
            budget -= 1;
            if budget == 0 {
                break;
            }
            stack.push((item.get::<Dict>(b"Next"), level));
            let title = item.get::<PdfString>(b"Title").map(|t| collapse(&text(t.as_bytes())));
            let place = match self.target(&item) {
                Some(Target::Inside(place)) => Some(place),
                _ => None,
            };
            let mut below = level;
            if let (Some(title), Some(place)) = (title.filter(|t| !t.is_empty()), place) {
                found.push(OutlineItem { title, place, level });
                below += 1;
            }
            if below <= 8 {
                stack.push((item.get::<Dict>(b"First"), below));
            }
        }
        found
    }

    pub fn links(&self, page: &Page<'a>) -> Vec<Link> {
        let transform = page.initial_transform(true).to_kurbo();
        let list = page.raw().get::<Array>(b"Annots");
        let links = list.iter().flat_map(|l| l.iter::<Dict>()).filter_map(|dict| {
            dict.get::<Name>(b"Subtype").filter(|s| &**s == b"Link")?;
            let target = self.target(&dict)?;
            let rect = dict.get::<hayro::hayro_syntax::object::Rect>(b"Rect")?;
            let a = transform * Point::new(rect.x0, rect.y0);
            let b = transform * Point::new(rect.x1, rect.y1);
            let area =
                Area::new(a.x.min(b.x) as f32, a.y.min(b.y) as f32, a.x.max(b.x) as f32, a.y.max(b.y) as f32);
            Some(Link { area, target })
        });
        links.take(5000).collect()
    }

    /// The label of every page, when the document has them.
    pub fn labels(&self) -> Option<Vec<String>> {
        let count = self.pdf.pages().len();
        let mut ranges: Vec<(usize, Option<u8>, String, usize)> = Vec::new();
        walk_tree(self.root.get::<Dict>(b"PageLabels"), b"Nums", &mut |pairs| {
            let mut items = pairs.flex_iter();
            while let Some(start) = items.next::<i32>() {
                let Some(dict) = items.next::<Dict>() else { break };
                let style = dict.get::<Name>(b"S").and_then(|s| s.first().copied());
                let prefix = dict.get::<PdfString>(b"P").map_or(String::new(), |p| text(p.as_bytes()));
                let first = dict.get::<i32>(b"St").unwrap_or(1).max(1) as usize;
                ranges.push((start.max(0) as usize, style, prefix, first));
            }
        });
        ranges.sort_by_key(|r| r.0);
        // One range of plain numbers from 1 adds nothing to the position of the page.
        let plain = matches!(ranges.as_slice(), [] | [(_, Some(b'D'), _, 1)] | [(_, None, _, _)]);
        if plain && ranges.first().is_none_or(|r| r.2.is_empty()) {
            return None;
        }
        let label = |page: usize| {
            let Some((start, style, prefix, first)) = ranges.iter().rev().find(|r| r.0 <= page) else {
                return (page + 1).to_string();
            };
            let number = first + page - start;
            let number = match style {
                Some(b'D') => number.to_string(),
                Some(b'r') => roman(number),
                Some(b'R') => roman(number).to_uppercase(),
                Some(b'a') => letters(number),
                Some(b'A') => letters(number).to_uppercase(),
                _ => String::new(),
            };
            let label = collapse(&format!("{prefix}{number}"));
            if label.is_empty() {
                (page + 1).to_string()
            } else {
                label
            }
        };
        Some((0..count).map(label).collect())
    }

    pub fn metadata(&self) -> Metadata {
        let info = self.pdf.metadata();
        let field =
            |value: &Option<Box<[u8]>>| value.as_ref().map(|v| collapse(&text(v))).filter(|v| !v.is_empty());
        let mut metadata = Metadata { title: field(&info.title).unwrap_or_default(), ..Metadata::default() };
        let packet = self.root.get::<Stream>(b"Metadata").and_then(|s| Some(s.decoded().ok()?.into_owned()));
        let mut authors = Vec::new();
        if let Some(packet) = packet {
            read_xmp(&String::from_utf8_lossy(&packet), &mut metadata, &mut authors);
        }
        if authors.is_empty() {
            authors = field(&info.author).map(|a| split_authors(&a)).unwrap_or_default();
        }
        let person = |name: String| Contributor { name, role: "aut".into(), ..Contributor::default() };
        metadata.contributors = authors.into_iter().map(person).collect();
        if metadata.languages.is_empty() {
            let language = self.root.get::<PdfString>(b"Lang").map(|l| text(l.as_bytes()).trim().to_owned());
            metadata.languages.extend(language.filter(|l| is_language(l)));
        }
        if metadata.description.is_none() {
            metadata.description = field(&info.subject).filter(|s| s.len() > 3);
        }
        if metadata.subjects.is_empty() {
            let words = field(&info.keywords).unwrap_or_default();
            let words = words.split([',', ';']).map(|w| w.trim().to_owned());
            metadata.subjects = words.filter(|w| !w.is_empty()).take(40).collect();
        }
        if is_file_name(&metadata.title) {
            metadata.title.clear();
        }
        metadata
    }
}

/// Many programs write the name of the file they came from as the title.
fn is_file_name(title: &str) -> bool {
    const ENDS: [&str; 14] = [
        ".doc", ".docx", ".tex", ".dvi", ".qxd", ".indd", ".pdf", ".p65", ".rtf", ".odt", ".fm", ".ps",
        ".eps", ".cdr",
    ];
    let lower = title.to_lowercase();
    ENDS.iter().any(|e| lower.ends_with(e))
        || lower.starts_with("microsoft word - ")
        || matches!(lower.as_str(), "untitled" | "sem título" | "título")
}

fn split_authors(names: &str) -> Vec<String> {
    let separators = [";", " & ", " and "];
    let mut parts = vec![names.to_owned()];
    for separator in separators {
        parts = parts.iter().flat_map(|p| p.split(separator)).map(|p| p.trim().to_owned()).collect();
    }
    parts.retain(|p| p.chars().any(char::is_alphabetic));
    parts
}

fn is_language(tag: &str) -> bool {
    let first = tag.split('-').next().unwrap_or("");
    (2..=3).contains(&first.len())
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && first != "und"
}

/// The metadata packet (XMP) wins over the older dictionary: it is richer.
fn read_xmp(packet: &str, metadata: &mut Metadata, authors: &mut Vec<String>) {
    let packet = match (packet.find("<x:xmpmeta"), packet.find("<rdf:RDF")) {
        (Some(a), _) | (None, Some(a)) => &packet[a..],
        _ => return,
    };
    let end = ["</x:xmpmeta>", "</rdf:RDF>"].iter().find_map(|t| packet.rfind(t).map(|i| i + t.len()));
    let Ok(doc) = parse_xml(&packet[..end.unwrap_or(packet.len())]) else { return };
    for (index, element) in doc.descendants(0) {
        let items: Vec<String> = doc
            .descendants(index)
            .filter(|(_, e)| doc.name(e) == "li")
            .map(|(i, _)| collapse(&doc.text_content(i)))
            .filter(|v| !v.is_empty())
            .collect();
        let one =
            || items.first().cloned().or(Some(collapse(&doc.text_content(index)))).filter(|v| !v.is_empty());
        match doc.name(element) {
            "title" if metadata.title.is_empty() => metadata.title = one().unwrap_or_default(),
            "creator" if authors.is_empty() => {
                *authors = items.iter().flat_map(|a| split_authors(a)).collect();
            }
            "language" if metadata.languages.is_empty() => {
                metadata.languages = items.into_iter().filter(|l| is_language(l)).collect();
            }
            "publisher" if metadata.publisher.is_none() => metadata.publisher = one(),
            "description" if metadata.description.is_none() => metadata.description = one(),
            "rights" if metadata.rights.is_none() => metadata.rights = one(),
            "subject" if metadata.subjects.is_empty() => metadata.subjects = items,
            "isbn" if metadata.identifiers.is_empty() => {
                let value = one().unwrap_or_default();
                metadata.identifiers.push(Identifier { scheme: "isbn".into(), value });
            }
            _ => {}
        }
    }
}

/// Visits the leaves of a name tree or number tree.
fn walk_tree(root: Option<Dict>, leaf: &[u8], visit: &mut dyn FnMut(Array)) {
    let mut stack: Vec<(Dict, usize)> = root.into_iter().map(|r| (r, 0)).collect();
    let mut budget = 100_000;
    while let Some((node, depth)) = stack.pop() {
        budget -= 1;
        if budget == 0 {
            return;
        }
        if let Some(pairs) = node.get::<Array>(leaf) {
            visit(pairs);
        }
        if let Some(kids) = node.get::<Array>(b"Kids").filter(|_| depth < 32) {
            stack.extend(kids.iter::<Dict>().map(|k| (k, depth + 1)));
        }
    }
}

pub fn roman(mut number: usize) -> String {
    const STEPS: [(usize, &str); 13] = [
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
    let mut out = String::new();
    number = number.min(9999);
    for (value, digits) in STEPS {
        while number >= value {
            out.push_str(digits);
            number -= value;
        }
    }
    out
}

/// a to z, then aa to zz.
fn letters(number: usize) -> String {
    let letter = (b'a' + ((number - 1) % 26) as u8) as char;
    std::iter::repeat_n(letter, ((number - 1) / 26 + 1).min(20)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_three_encodings() {
        assert_eq!(text(b"\xFE\xFF\x00A\x00\xE7"), "Aç");
        assert_eq!(text(b"\xEF\xBB\xBFa\xC3\xA7"), "aç");
        assert_eq!(text(b"caf\xE9 \x97"), "café Š");
    }

    #[test]
    fn counts_like_printers() {
        assert_eq!(roman(1994), "mcmxciv");
        assert_eq!((letters(1), letters(27)), ("a".into(), "aa".into()));
    }
}
