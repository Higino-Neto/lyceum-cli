//! Bytes of a text file to a string.
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

/// Decodes by byte order mark, then by XML declaration, then as UTF-8. Files
/// that claim UTF-8 and clearly are not are nearly always Western Latin.
pub fn decode(bytes: &[u8]) -> String {
    let marked = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    let encoding = marked.or_else(|| declared(bytes)).unwrap_or(UTF_8);
    if encoding != UTF_8 {
        return encoding.decode(bytes).0.into_owned();
    }
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            let lossy = String::from_utf8_lossy(body);
            let broken = lossy.matches('\u{fffd}').count();
            if broken > 2.max(lossy.len() / 1000) {
                WINDOWS_1252.decode(body).0.into_owned()
            } else {
                lossy.into_owned()
            }
        }
    }
}

/// Decodes text that may say nothing about itself: by byte order mark, by
/// declaration (XML or HTML), as UTF-8 if it is valid, else by what its bytes
/// look like.
pub fn decode_guessing(bytes: &[u8]) -> String {
    decode_or(bytes, None)
}

/// The same, with an encoding to use where nothing else is known.
pub fn decode_or(bytes: &[u8], usual: Option<&'static Encoding>) -> String {
    let marked = Encoding::for_bom(bytes).map(|(encoding, _)| encoding);
    let known = marked.or_else(|| declared(bytes)).or_else(|| html_charset(bytes));
    if let Some(encoding) = known {
        return encoding.decode(bytes).0.into_owned();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    if let Some(usual) = usual {
        return usual.decode(bytes).0.into_owned();
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    detector.guess(None, true).decode(bytes).0.into_owned()
}

/// `<meta charset="…">`, or the older `content="text/html; charset=…"`.
fn html_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let at = head.find("charset=")? + "charset=".len();
    let value = head[at..].trim_start_matches(['"', '\'', ' ']);
    let end = value
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':'))
        .unwrap_or(value.len());
    Encoding::for_label(&value.as_bytes()[..end])
}

fn declared(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    let declaration = &head[head.find("<?xml")?..];
    let declaration = &declaration[..declaration.find('>')?];
    let value = declaration.split_once("encoding")?.1.trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    Encoding::for_label(value[1..].split(quote).next()?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{decode, decode_guessing};

    #[test]
    fn guesses_what_text_does_not_say() {
        assert_eq!(decode_guessing("plain".as_bytes()), "plain");
        assert_eq!(
            decode_guessing(b"<meta charset=\"windows-1252\"><p>caf\xe9</p>"),
            "<meta charset=\"windows-1252\"><p>café</p>"
        );
        // Shift_JIS for "日本語のテキストです。" repeated.
        let sjis =
            b"\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x83\x65\x83\x4c\x83\x58\x83\x67\x82\xc5\x82\xb7\x81\x42"
                .repeat(4);
        assert!(decode_guessing(&sjis).starts_with("日本語"));
    }

    #[test]
    fn follows_the_declaration_and_distrusts_false_utf8() {
        assert_eq!(
            decode(b"<?xml version='1.0' encoding='iso-8859-1'?><p>caf\xe9</p>").chars().rev().nth(4),
            Some('é')
        );
        assert_eq!(decode(b"\xe9t\xe9 \xe0 la m\xeame"), "été à la même");
        assert_eq!(decode(b"\xef\xbb\xbfa"), "a");
        assert_eq!(decode(b"\xff\xfea\0b\0"), "ab");
    }
}
