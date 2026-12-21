//! What is known about a book. Each fact has one place.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub title: String,
    /// Subtitles and alternative titles.
    pub other_titles: Vec<String>,
    pub title_sort: Option<String>,
    pub contributors: Vec<Contributor>,
    /// BCP 47 tags, the main one first.
    pub languages: Vec<String>,
    /// The one that names the publication first.
    pub identifiers: Vec<Identifier>,
    pub series: Option<Series>,
    pub publisher: Option<String>,
    pub description: Option<String>,
    pub published: Option<String>,
    pub subjects: Vec<String>,
    pub rights: Option<String>,
    /// Page turning direction, when the book states one.
    pub direction: Option<Direction>,
    pub fixed_layout: bool,
    /// Other facts kept as they are: name (`schema:accessMode`, `dc:source`) and value.
    pub other: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contributor {
    pub name: String,
    pub sort: Option<String>,
    /// MARC relator code; `aut` for an author.
    pub role: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identifier {
    /// Lower case: `isbn`, `uuid`, `asin`... Empty when unknown.
    pub scheme: String,
    /// Without any `urn:` prefix of its scheme.
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub position: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

impl Metadata {
    /// The main language, `und` when unknown.
    pub fn language(&self) -> &str {
        self.languages.first().map_or("und", String::as_str)
    }

    pub fn authors(&self) -> impl Iterator<Item = &Contributor> {
        self.contributors.iter().filter(|c| c.role == "aut")
    }

    pub fn identifier(&self, scheme: &str) -> Option<&str> {
        self.identifiers.iter().find(|i| i.scheme == scheme).map(|i| i.value.as_str())
    }

    /// Replaces one field by its name: `title`, `title-sort`, `author` (several
    /// with `;` or `&` between them), `author-sort`, `language`, `publisher`,
    /// `description`, `published`, `subjects` (with `,` or `;`), `series`,
    /// `series-position`, `isbn`, `asin` or `identifier`. False when there is no
    /// such field. An empty value changes nothing.
    pub fn set(&mut self, field: &str, value: &str) -> bool {
        let value = value.trim();
        let some = || Some(value.to_owned());
        if value.is_empty() {
            return FIELDS.contains(&field);
        }
        match field {
            "title" => value.clone_into(&mut self.title),
            "title-sort" => self.title_sort = some(),
            "author" => self.set_authors(value),
            "author-sort" => {
                if let Some(first) = self.contributors.iter_mut().find(|c| c.role == "aut") {
                    first.sort = some();
                }
            }
            "language" => {
                self.languages.retain(|l| !l.eq_ignore_ascii_case(value));
                self.languages.insert(0, value.to_owned());
            }
            "publisher" => self.publisher = some(),
            "description" => self.description = some(),
            "published" => self.published = some(),
            "subjects" => self.subjects = split(value, &[',', ';']),
            "series" => {
                let position = self.series.take().filter(|s| s.name == value).and_then(|s| s.position);
                self.series = Some(Series { name: value.to_owned(), position });
            }
            "series-position" => {
                if let Some(series) = &mut self.series {
                    series.position = some();
                }
            }
            "isbn" | "asin" => {
                self.identifiers.retain(|i| i.scheme != field);
                self.identifiers.push(Identifier { scheme: field.to_owned(), value: value.to_owned() });
            }
            "identifier" => {
                let known = self.identifiers.iter().position(|i| i.value == value);
                let identifier = known.map_or_else(
                    || Identifier { scheme: String::new(), value: value.to_owned() },
                    |at| self.identifiers.remove(at),
                );
                self.identifiers.insert(0, identifier);
            }
            _ => return false,
        }
        true
    }

    fn set_authors(&mut self, value: &str) {
        let names = split(value, &[';', '&']);
        let known: Vec<Contributor> = self.authors().cloned().collect();
        let authors = names.into_iter().map(|name| {
            let same = known.iter().find(|c| c.name == name).cloned();
            same.unwrap_or_else(|| Contributor { name, sort: None, role: "aut".to_owned() })
        });
        let others = self.contributors.iter().filter(|c| c.role != "aut").cloned();
        self.contributors = authors.chain(others).collect();
    }
}

pub(crate) const FIELDS: [&str; 14] = [
    "title",
    "title-sort",
    "author",
    "author-sort",
    "language",
    "publisher",
    "description",
    "published",
    "subjects",
    "series",
    "series-position",
    "isbn",
    "asin",
    "identifier",
];

fn split(value: &str, at: &[char]) -> Vec<String> {
    value.split(at).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_replaced_by_name() {
        let person = |name: &str, role: &str| Contributor {
            name: name.into(),
            sort: Some("kept".into()),
            role: role.into(),
        };
        let mut metadata = Metadata {
            contributors: vec![person("Ana", "aut"), person("Rui", "trl")],
            languages: vec!["en".into(), "pt".into()],
            ..Metadata::default()
        };
        for field in FIELDS {
            assert!(metadata.set(field, ""));
        }
        assert!(!metadata.set("colour", "red"));
        metadata.set("author", "Ana; Bia & Caio");
        metadata.set("language", "pt");
        metadata.set("series-position", "3");
        metadata.set("series", "Saga");
        metadata.set("series-position", "3");
        metadata.set("asin", "B1");
        metadata.set("identifier", "id");
        let names: Vec<_> = metadata.contributors.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ana", "Bia", "Caio", "Rui"]);
        assert_eq!(metadata.contributors[0].sort.as_deref(), Some("kept"));
        assert_eq!(metadata.languages, ["pt", "en"]);
        assert_eq!(metadata.series, Some(Series { name: "Saga".into(), position: Some("3".into()) }));
        assert_eq!((metadata.identifiers[0].value.as_str(), metadata.identifier("asin")), ("id", Some("B1")));
    }
}
