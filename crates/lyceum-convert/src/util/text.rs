//! Character references, escaping and whitespace.
use html5ever::data::NAMED_ENTITIES;
use memchr::{memchr, memchr3_iter, memrchr};
use std::borrow::Cow;

/// Whitespace runs become one space and the ends are trimmed.
pub fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn numeric(body: &str) -> Option<char> {
    let code = match body.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => body.parse().ok()?,
    };
    // Windows-1252 codes are a common mistake, and HTML reads them as meant.
    if (0x80..0xa0).contains(&code) {
        return encoding_rs::WINDOWS_1252.decode(&[code as u8]).0.chars().next();
    }
    char::from_u32(code).filter(|&c| is_xml_char(c))
}

pub fn is_xml_char(c: char) -> bool {
    !matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

fn named(name: &str) -> Option<(char, Option<char>)> {
    let &(first, second) = NAMED_ENTITIES.get(&format!("{name};"))?;
    Some((char::from_u32(first).filter(|&c| c != '\0')?, char::from_u32(second).filter(|&c| c != '\0')))
}

/// Decodes character references; `None` where XML forbids the text (a bare `&`).
/// References to unknown names are kept as they are written.
pub fn decode_references(s: &str) -> Option<Cow<'_, str>> {
    let Some(first) = memchr(b'&', s.as_bytes()) else { return Some(Cow::Borrowed(s)) };
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..first]);
    let mut rest = &s[first..];
    while let Some(after) = rest.strip_prefix('&') {
        let end = after.bytes().take(40).position(|b| !(b.is_ascii_alphanumeric() || b == b'#'))?;
        if end == 0 || after.as_bytes()[end] != b';' {
            return None;
        }
        let name = &after[..end];
        if let Some(body) = name.strip_prefix('#') {
            // A carriage return would not survive the next XML parser.
            out.push(Some(numeric(body)?).map(|c| if c == '\r' { '\n' } else { c })?);
        } else if let Some((first, second)) = named(name) {
            out.push(first);
            out.extend(second);
        } else {
            out.push_str(&rest[..end + 2]);
        }
        rest = &after[end + 1..];
        let next = memchr(b'&', rest.as_bytes()).unwrap_or(rest.len());
        out.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    Some(Cow::Owned(out))
}

/// One line of plain text from a value that may hold HTML, escaped or not.
pub fn plain(s: &str) -> String {
    let mut text = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        let tag = &rest[open + 1..];
        let is_tag = tag.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        match tag.find('>').filter(|_| is_tag) {
            Some(close) => {
                text.push_str(&rest[..open]);
                text.push(' ');
                rest = &tag[close + 1..];
            }
            None => {
                text.push_str(&rest[..=open]);
                rest = tag;
            }
        }
    }
    text.push_str(rest);
    collapse(decode_references(&text).as_deref().unwrap_or(&text))
}

pub fn push_text(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let mut from = 0;
    for i in memchr3_iter(b'&', b'<', b'>', bytes) {
        out.extend_from_slice(&bytes[from..i]);
        out.extend_from_slice(match bytes[i] {
            b'&' => b"&amp;",
            b'<' => b"&lt;",
            _ => b"&gt;",
        });
        from = i + 1;
    }
    out.extend_from_slice(&bytes[from..]);
}

/// Appends ` name="value"`.
pub fn push_attribute(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(b' ');
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b"=\"");
    let bytes = value.as_bytes();
    let mut from = 0;
    for (i, b) in bytes.iter().enumerate() {
        let escaped: &[u8] = match b {
            b'&' => b"&amp;",
            b'"' => b"&quot;",
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'\t' => b"&#x9;",
            b'\n' => b"&#xA;",
            _ => continue,
        };
        out.extend_from_slice(&bytes[from..i]);
        out.extend_from_slice(escaped);
        from = i + 1;
    }
    out.extend_from_slice(&bytes[from..]);
    out.push(b'"');
}

/// End of a piece of at most `max` bytes from `start` that cuts no character.
pub fn piece_end(bytes: &[u8], start: usize, max: usize) -> usize {
    let mut end = start + max;
    if end >= bytes.len() {
        return bytes.len();
    }
    while bytes[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    end
}

/// Like [`piece_end`], but ends right before a tag, unless the piece holds none.
pub fn markup_piece_end(bytes: &[u8], start: usize, max: usize) -> usize {
    let end = piece_end(bytes, start, max);
    if end == bytes.len() || bytes[end] == b'<' {
        return end;
    }
    let Some(tag) = memrchr(b'<', &bytes[start..end]).map(|n| start + n) else { return end };
    if tag > start {
        return tag;
    }
    // One tag longer than a whole piece, or one tag and a long text.
    let closed = memchr(b'>', &bytes[tag..]).map_or(bytes.len(), |n| tag + n + 1);
    closed.max(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_references() {
        let decode = |s| decode_references(s).map(Cow::into_owned);
        assert_eq!(decode("a&nbsp;&amp;&#233;&#xe9;&#146;").as_deref(), Some("a\u{a0}&éé\u{2019}"));
        assert_eq!(decode("&unknown; &lt;").as_deref(), Some("&unknown; <"));
        assert_eq!(decode("&NotEqualTilde;").as_deref(), Some("\u{2242}\u{338}"));
        for broken in ["a & b", "&", "&amp", "&;", "&#0;", "&#xd800;"] {
            assert_eq!(decode(broken), None, "{broken}");
        }
    }

    #[test]
    fn strips_markup_but_not_comparisons() {
        assert_eq!(plain("<p>One</p>\n<b>two</b> 1 < 2"), "One two 1 < 2");
        assert_eq!(plain("R&amp;D"), "R&D");
    }

    #[test]
    fn cuts_markup_between_tags() {
        let cut = |s: &str, max| markup_piece_end(s.as_bytes(), 0, max);
        assert_eq!(cut("<p>one</p><p>two</p>", 12), 10);
        assert_eq!(cut("<p class='long'>text", 6), 16);
        assert_eq!(cut("éé", 3), 2);
        assert_eq!(cut("<p>one", 99), 6);
    }
}
