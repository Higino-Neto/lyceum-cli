//! Text helpers shared by the passes. Whitespace means JavaScript's `\s`.
use memchr::memchr;
use std::borrow::Cow;

#[inline]
pub fn is_space(c: char) -> bool {
    match c {
        ' ' | '\t'..='\r' => true,
        c if (c as u32) < 0x80 => false,
        '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}' => true,
        _ => false,
    }
}

pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Whitespace runs become one space; ends are trimmed.
pub fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_collapsed(&mut out, s);
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Appends `s` with whitespace collapsed, also against what `out` ends with.
fn push_collapsed(out: &mut String, s: &str) {
    for word in s.split(is_space) {
        if !word.is_empty() {
            out.push_str(word);
            out.push(' ');
        }
    }
}

fn named_entity(name: &str) -> Option<&'static str> {
    use std::sync::OnceLock;
    static TABLE: OnceLock<rustc_hash::FxHashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            entities::ENTITIES
                .iter()
                .filter_map(|e| Some((e.entity.strip_prefix('&')?.strip_suffix(';')?, e.characters)))
                .collect()
        })
        .get(name)
        .copied()
}

fn numeric(body: &str) -> Option<char> {
    let code = match body.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => body.parse().ok()?,
    };
    char::from_u32(code)
}

/// Decodes character references. With `strict`, a bare `&` is an error, as in XML.
pub fn decode_entities<'a>(s: &'a str, strict: bool) -> Result<Cow<'a, str>, String> {
    let Some(first) = memchr(b'&', s.as_bytes()) else { return Ok(Cow::Borrowed(s)) };
    let mut out = String::with_capacity(s.len());
    let (mut pos, mut amp) = (0, Some(first));
    while let Some(a) = amp {
        out.push_str(&s[pos..a]);
        let rest = &s[a + 1..];
        let end = rest.bytes().take(40).position(|b| !(b.is_ascii_alphanumeric() || b == b'#'));
        let name = match end {
            Some(e) if rest.as_bytes()[e] == b';' && e > 0 => &rest[..e],
            _ if strict => return Err("bare ampersand".into()),
            _ => {
                out.push('&');
                pos = a + 1;
                amp = memchr(b'&', &s.as_bytes()[pos..]).map(|i| i + pos);
                continue;
            }
        };
        pos = a + 2 + name.len();
        if let Some(body) = name.strip_prefix('#') {
            match numeric(body) {
                // A carriage return does not survive the next XML parse.
                Some('\r') => {
                    out.push('\n');
                    pos += s[pos..].starts_with('\n') as usize;
                }
                Some(c) => out.push(c),
                None if strict => return Err("bad character reference".into()),
                None => out.push_str(&s[a..pos]),
            }
        } else if let Some(text) = named_entity(name) {
            out.push_str(text);
        } else {
            out.push_str(&s[a..pos]);
        }
        amp = memchr(b'&', &s.as_bytes()[pos..]).map(|i| i + pos);
    }
    out.push_str(&s[pos..]);
    Ok(Cow::Owned(out))
}

fn drop_tags(s: &str) -> Cow<'_, str> {
    if memchr(b'<', s.as_bytes()).is_none() {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        match rest[open..].find('>') {
            Some(close) if close > 1 => {
                out.push_str(&rest[..open]);
                out.push(' ');
                rest = &rest[open + close + 1..];
            }
            Some(_) => {
                out.push_str(&rest[..open + 2]);
                rest = &rest[open + 2..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Plain one-line text of a string that may hold markup or escaped markup.
pub fn strip_html(s: &str) -> String {
    let decoded = decode_entities(s, false).unwrap();
    collapse(&drop_tags(&decoded))
}

/// Text of a metadata element, whose value is often escaped HTML.
pub fn metadata_text(s: &str) -> String {
    let once = drop_tags(s);
    collapse(&decode_entities(&once, false).unwrap())
}

pub fn is_placeholder(title: &str) -> bool {
    let t = trim(title).to_lowercase();
    matches!(t.as_str(), "" | "desconhecido" | "unknown" | "untitled")
}

/// Tokens with a letter or digit.
pub fn count_words(s: &str) -> usize {
    let (mut count, mut counted) = (0, false);
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            i += 1;
            if b == b' ' || (9..=13).contains(&b) {
                counted = false;
            } else if !counted && b.is_ascii_alphanumeric() {
                counted = true;
                count += 1;
            }
        } else {
            let c = s[i..].chars().next().unwrap();
            i += c.len_utf8();
            if is_space(c) {
                counted = false;
            } else if !counted && c.is_alphanumeric() {
                counted = true;
                count += 1;
            }
        }
    }
    count
}

/// Visible length: every non-space character plus one per whitespace run.
pub fn visible_length(s: &str) -> u32 {
    let (mut count, mut in_space) = (0u32, false);
    if s.is_ascii() {
        for &b in s.as_bytes() {
            let space = b == b' ' || b.wrapping_sub(9) < 5;
            count += (!(space & in_space)) as u32;
            in_space = space;
        }
        return count;
    }
    for c in s.chars() {
        let space = is_space(c);
        count += (!(space && in_space)) as u32;
        in_space = space;
    }
    count
}

/// Byte offset where visible character `target` begins, moved to the next word start.
pub fn offset_for_visible(s: &str, target: u32) -> usize {
    let (mut count, mut in_space, mut offset, mut last_space) = (0u32, false, 0, false);
    for c in s.chars() {
        if count >= target {
            break;
        }
        last_space = is_space(c);
        if last_space {
            count += !in_space as u32;
        } else {
            count += c.len_utf16() as u32;
        }
        in_space = last_space;
        offset += c.len_utf8();
    }
    if offset == 0 {
        return 0;
    }
    if !last_space {
        offset += s[offset..].find(is_space).unwrap_or(s.len() - offset);
    }
    offset + s[offset..].find(|c| !is_space(c)).unwrap_or(s.len() - offset)
}

pub fn push_text(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let mut pos = 0;
    for i in memchr::memchr3_iter(b'&', b'<', b'>', b) {
        out.extend_from_slice(&b[pos..i]);
        out.extend_from_slice(match b[i] {
            b'&' => b"&amp;",
            b'<' => b"&lt;",
            _ => b"&gt;",
        });
        pos = i + 1;
    }
    out.extend_from_slice(&b[pos..]);
}

pub fn push_attr(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let mut pos = 0;
    for (i, c) in b.iter().enumerate() {
        let e: &[u8] = match c {
            b'&' => b"&amp;",
            b'"' => b"&quot;",
            b'<' => b"&lt;",
            b'>' => b"&gt;",
            b'\t' => b"&#x9;",
            b'\n' => b"&#xA;",
            b'\r' => b"&#xD;",
            _ => continue,
        };
        out.extend_from_slice(&b[pos..i]);
        out.extend_from_slice(e);
        pos = i + 1;
    }
    out.extend_from_slice(&b[pos..]);
}

pub fn has_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    b.first().is_some_and(|c| c.is_ascii_alphabetic())
        && b.iter().position(|c| !(c.is_ascii_alphanumeric() || b"+.-".contains(c))).is_some_and(|i| b[i] == b':')
}

/// `decodeURIComponent`, keeping the input when it is malformed.
pub fn percent_decode(s: &str) -> Cow<'_, str> {
    if !s.contains('%') {
        return Cow::Borrowed(s);
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            match s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => out.push(v),
                None => return Cow::Borrowed(s),
            }
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_or(Cow::Borrowed(s), Cow::Owned)
}

/// Path part of an href: decoded, no `.`/`..`, no query or fragment.
pub fn normalize_path(href: &str) -> String {
    let raw = href.split(['#', '?']).next().unwrap().replace('\\', "/");
    let decoded = percent_decode(&raw);
    let mut parts: Vec<&str> = Vec::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// Directory of a path with its final slash, or "".
pub fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

pub fn resolve_href(base: &str, href: &str) -> String {
    if has_scheme(href) || href.starts_with('#') {
        return href.to_string();
    }
    normalize_path(&format!("{}{}", dir_of(base), href))
}

pub fn decode_bytes(bytes: &[u8]) -> String {
    let declared = || {
        let head: String = bytes.iter().take(256).map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { ' ' }).collect();
        let decl = &head[head.find("<?xml")?..];
        let decl = &decl[..decl.find('>')?];
        let value = decl[decl.find("encoding")? + 8..].trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next()?;
        encoding_rs::Encoding::for_label(value[1..].split(quote).next()?.as_bytes())
    };
    let bom = encoding_rs::Encoding::for_bom(bytes).map(|(e, _)| e);
    let encoding = bom.or_else(declared).unwrap_or(encoding_rs::UTF_8);
    if encoding == encoding_rs::UTF_8 {
        let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        return match std::str::from_utf8(body) {
            Ok(s) => s.to_string(),
            // Real books that are not UTF-8 are nearly always Latin.
            Err(_) => {
                let lossy = String::from_utf8_lossy(body);
                let bad = lossy.matches('\u{fffd}').count();
                if bad > 2.max(lossy.len() / 1000) { encoding_rs::WINDOWS_1252.decode(body).0.into_owned() } else { lossy.into_owned() }
            }
        };
    }
    encoding.decode(bytes).0.into_owned()
}
