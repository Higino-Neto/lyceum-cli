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
}
