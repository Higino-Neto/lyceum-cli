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
    use super::decode;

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
