//! Paths inside a book and the hrefs that point at them.
use std::borrow::Cow;

/// `http:`, `mailto:`, `data:`... A one-letter scheme is a Windows drive.
pub fn scheme(href: &str) -> Option<&str> {
    let (scheme, _) = href.split_once(':')?;
    let valid = scheme.len() > 1
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b));
    valid.then_some(scheme)
}

/// Percent-decoded text; the input itself when it is not valid percent-encoding.
pub fn decode(s: &str) -> Cow<'_, str> {
    if !s.contains('%') {
        return Cow::Borrowed(s);
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(value) = s.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok()) else {
                return Cow::Borrowed(s);
            };
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_or(Cow::Borrowed(s), Cow::Owned)
}

/// Percent-encodes what a URL path cannot hold. Letters of any script stay.
pub fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_ascii_control() || " \"#%<>?[\\]^`{|}".contains(c) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Folder of a path with its final slash, or "".
pub fn folder(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

/// Drops `.`, `..` and doubled slashes. A path never leaves the root.
pub fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Path and fragment an href found in `from` points at, both decoded.
pub fn resolve(from: &str, href: &str) -> (String, String) {
    let (target, fragment) = href.split_once('#').unwrap_or((href, ""));
    let target = decode(target.split('?').next().unwrap_or(""));
    let path = match target.as_ref() {
        "" => from.to_owned(),
        absolute if absolute.starts_with('/') => normalize(absolute),
        relative => normalize(&format!("{}{relative}", folder(from))),
    };
    (path, decode(fragment).into_owned())
}

/// Encoded href that leads from the file `from` to the file `to`.
pub fn relative(from: &str, to: &str) -> String {
    let mut base: Vec<&str> = folder(from).split_terminator('/').collect();
    let mut parts: Vec<&str> = to.split('/').collect();
    while parts.len() > 1 && base.first() == parts.first() {
        base.remove(0);
        parts.remove(0);
    }
    let mut href = "../".repeat(base.len());
    let rest = encode(&parts.join("/"));
    // "a:b.xhtml" would read as a URL.
    if href.is_empty() && scheme(&rest).is_some() {
        href.push_str("./");
    }
    href + &rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_hrefs() {
        let resolve = |href| resolve("text/one.xhtml", href);
        assert_eq!(resolve("../img/a%20b.png"), ("img/a b.png".into(), "".into()));
        assert_eq!(resolve("#n%C3%A3o"), ("text/one.xhtml".into(), "não".into()));
        assert_eq!(resolve("../../../x?y#z"), ("x".into(), "z".into()));
        assert_eq!(resolve("100%.html"), ("text/100%.html".into(), "".into()));
    }

    #[test]
    fn relative_undoes_resolve() {
        for (from, to) in [
            ("a/b.x", "a/c d.x"),
            ("a/b/c.x", "d.x"),
            ("b.x", "a/b.x"),
            ("b.x", "x:y"),
            ("a/b.x", "a/b/c#?.x"),
        ] {
            assert_eq!(resolve(from, &relative(from, to)).0, to);
        }
    }

    #[test]
    fn tells_schemes_from_paths() {
        assert_eq!(scheme("HTTPS://a"), Some("HTTPS"));
        assert_eq!(scheme("c:/a"), None);
        assert_eq!(scheme("a/b:c"), None);
    }
}
