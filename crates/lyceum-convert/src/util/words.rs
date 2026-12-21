//! Words of a whole book, to mend those cut at the end of a line.
use rustc_hash::FxHashMap;

/// Words seen whole in the document, to tell a hyphen of the language from one
/// put there by the end of a line.
#[derive(Default)]
pub struct Words(FxHashMap<String, u32>);

impl Words {
    /// Counts the words of a line.
    pub fn add(&mut self, text: &str) {
        let mut words =
            text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).peekable();
        while let Some(word) = words.next() {
            // The last one may be cut, the first one may be a rest.
            if words.peek().is_some() && word.len() > 3 {
                *self.0.entry(word.to_lowercase()).or_default() += 1;
            }
        }
    }

    pub fn count(&self, word: &str) -> u32 {
        self.0.get(&word.to_lowercase()).copied().unwrap_or(0)
    }

    /// Whether `before-after` should lose its hyphen.
    pub fn closes(&self, before: &str, after: &str) -> bool {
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
