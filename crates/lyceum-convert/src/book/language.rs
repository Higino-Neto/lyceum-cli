//! The language of a book that does not say it.
use super::{Book, Document, Node};
use crate::report::Warning;
use crate::util::text::collapse;
use rustc_hash::FxHashMap;

impl Book {
    /// Gives the book a language when its metadata has none.
    pub(crate) fn find_language(&mut self, warnings: &mut Vec<Warning>) {
        if !self.metadata.languages.is_empty() {
            return;
        }
        let (language, guessed) = language(self);
        if guessed {
            warnings.push(Warning::GuessedLanguage { language: language.clone() });
        }
        self.metadata.languages.extend(language);
    }
}

/// The language most chapters declare, or else the one the text is in; also
/// says whether it is only a guess.
fn language(book: &Book) -> (Option<String>, bool) {
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    for chapter in &book.chapters {
        let doc = &chapter.document;
        let declared = [0, doc.body()].into_iter().filter_map(|i| doc.element(i));
        let declared =
            declared.flat_map(|e| [doc.attribute(e, "lang"), doc.attribute(e, "xml:lang")]).flatten();
        if let Some(language) = declared.map(str::trim).find(|l| l.len() >= 2 && *l != "und") {
            *counts.entry(language).or_default() += 1;
        }
    }
    let declared = counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)));
    if let Some((language, _)) = declared {
        return (Some(language.to_owned()), false);
    }
    const SAMPLE: usize = 20_000;
    // Front matter is full of names and addresses: start in the middle.
    let (before, after) = book.chapters.split_at(book.chapters.len() / 2);
    let mut sample = String::new();
    for chapter in after.iter().chain(before) {
        push_sample(&chapter.document, &mut sample, SAMPLE);
        if sample.len() >= SAMPLE {
            break;
        }
    }
    let guess = whatlang::detect(&sample)
        .filter(|info| info.is_reliable())
        .map(|info| two_letters(info.lang().code()));
    (guess.map(str::to_owned), true)
}

fn push_sample(doc: &Document, sample: &mut String, limit: usize) {
    for node in doc.nodes() {
        if let Node::Text(t) = node {
            sample.push_str(&collapse(doc.text(t)));
            sample.push(' ');
            if sample.len() >= limit {
                return;
            }
        }
    }
}

/// BCP 47 wants the two-letter code where there is one.
fn two_letters(code: &'static str) -> &'static str {
    const CODES: &str = "afr af amh am arb ar aze az bel be ben bn bul bg cat ca ces cs cmn zh cym cy dan da deu de ell el eng en \
        epo eo est et fin fi fra fr guj gu heb he hin hi hrv hr hun hu hye hy ind id ita it jav jv jpn ja kan kn kat ka khm km \
        kor ko lat la lav lv lit lt mal ml mar mr mkd mk mya my nep ne nld nl nob nb ori or pan pa pes fa pol pl por pt ron ro \
        rus ru sin si slk sk slv sl sna sn spa es srp sr swe sv tam ta tel te tgl tl tha th tuk tk tur tr ukr uk urd ur uzb uz \
        vie vi yid yi zul zu";
    let mut words = CODES.split_whitespace();
    while let (Some(three), Some(two)) = (words.next(), words.next()) {
        if three == code {
            return two;
        }
    }
    code
}
