//! A web page saved by a browser with its files, as a mail message (MHTML).
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{base64, encoding, media, zip::Archive};
use memchr::memmem;

struct Part {
    kind: String,
    location: String,
    id: String,
    data: Vec<u8>,
}

/// The headers, by lower-case name, and what comes after them.
fn headers(data: &[u8]) -> (Vec<(String, String)>, &[u8]) {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = data;
    loop {
        let end = memchr::memchr(b'\n', rest).map_or(rest.len(), |e| e + 1);
        let line = String::from_utf8_lossy(&rest[..end]);
        rest = &rest[end..];
        let text = line.trim_end();
        if text.is_empty() {
            return (out, rest);
        }
        if text.starts_with([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(text.trim());
            }
        } else if let Some((name, value)) = text.split_once(':') {
            out.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
        if rest.is_empty() {
            return (out, rest);
        }
    }
}

fn header<'h>(headers: &'h [(String, String)], name: &str) -> &'h str {
    headers.iter().find(|h| h.0 == name).map_or("", |h| &h.1)
}

/// `name="value"` after the first part of a header.
fn parameter(header: &str, name: &str) -> Option<String> {
    header.split(';').skip(1).find_map(|p| {
        let (key, value) = p.split_once('=')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().trim_matches('"').to_owned())
    })
}

pub(crate) fn is_mhtml(head: &str) -> bool {
    let start =
        &head[..head.len().min(4096).min(head.find("\r\n\r\n").or(head.find("\n\n")).unwrap_or(head.len()))];
    let start = start.to_ascii_lowercase();
    start.contains("content-type:") && start.contains("multipart/related") && start.contains("boundary=")
}

/// `=C3=A9` and soft line ends.
fn quoted(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        if data[at] != b'=' {
            out.push(data[at]);
            at += 1;
        } else if data[at + 1..].starts_with(b"\r\n") {
            at += 3;
        } else if data[at + 1..].starts_with(b"\n") {
            at += 2;
        } else {
            let byte = data
                .get(at + 1..at + 3)
                .and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 16).ok());
            out.push(byte.unwrap_or(b'='));
            at += if byte.is_some() { 3 } else { 1 };
        }
    }
    out
}

fn parts(data: &[u8], boundary: &str, depth: usize, out: &mut Vec<Part>) {
    let sign = format!("--{boundary}").into_bytes();
    let starts: Vec<usize> =
        memmem::find_iter(data, &sign).filter(|&s| s == 0 || data[s - 1] == b'\n').collect();
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(data.len());
        let piece = &data[start + sign.len()..end];
        if piece.starts_with(b"--") {
            break;
        }
        let line = memchr::memchr(b'\n', piece).map_or(piece.len(), |l| l + 1);
        let (headers, body) = headers(&piece[line..]);
        let kind = header(&headers, "content-type");
        if let Some(inner) = parameter(kind, "boundary").filter(|_| depth < 4) {
            parts(body, &inner, depth + 1, out);
            continue;
        }
        let data = match header(&headers, "content-transfer-encoding").to_ascii_lowercase().as_str() {
            "base64" => base64::decode(&String::from_utf8_lossy(body)).unwrap_or_default(),
            "quoted-printable" => quoted(body),
            _ => body.to_vec(),
        };
        out.push(Part {
            kind: kind.split(';').next().unwrap_or("").trim().to_ascii_lowercase(),
            location: header(&headers, "content-location").to_owned(),
            id: header(&headers, "content-id").trim_matches(['<', '>']).to_owned(),
            data,
        });
    }
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let (top, body) = headers(data);
    let damaged = Error::Damaged("the saved page has no parts");
    let boundary = parameter(header(&top, "content-type"), "boundary").ok_or(damaged.clone())?;
    let mut found = Vec::new();
    parts(body, &boundary, 0, &mut found);
    let main = found.iter().position(|p| p.kind == "text/html" || p.kind.contains("xhtml")).ok_or(damaged)?;
    // Each part gets a short name, and what refers to it follows.
    let mut names: Vec<(String, String)> = Vec::new();
    let mut files: Vec<(String, Part)> = Vec::new();
    for (i, part) in found.into_iter().enumerate() {
        let extension = match part.kind.as_str() {
            "text/css" => "css",
            k if k.contains("html") => "html",
            k => media::extension(media::sniff(&part.data).unwrap_or(k)),
        };
        // Frames are mostly advertising; the page is the first part.
        if extension == "bin" || extension == "html" && i != main {
            continue;
        }
        let name = if i == main { "index.html".to_owned() } else { format!("files/{i}.{extension}") };
        if i != main {
            if !part.location.is_empty() {
                names.push((part.location.clone(), name.clone()));
            }
            if !part.id.is_empty() {
                names.push((format!("cid:{}", part.id), name.clone()));
            }
        }
        files.push((name, part));
    }
    // An address may be the start of another.
    names.sort_by_key(|n| std::cmp::Reverse(n.0.len()));
    let page_at = files.iter().find(|f| f.0 == "index.html").map_or(String::new(), |f| f.1.location.clone());
    let folder = page_at.rfind('/').map_or("", |f| &page_at[..=f]).to_owned();
    let files = files.into_iter().map(|(name, part)| {
        if !name.ends_with(".html") && !name.ends_with(".css") {
            return (name, part.data);
        }
        let mut text = encoding::decode_guessing(&part.data);
        for (from, to) in &names {
            // Sheets lie in the same folder as the files they name.
            let to = if name.ends_with(".css") { to.trim_start_matches("files/") } else { to };
            let mut forms = vec![from.clone(), from.replace('&', "&amp;")];
            forms.extend(
                from.strip_prefix(&folder).filter(|s| !folder.is_empty() && !s.is_empty()).map(str::to_owned),
            );
            forms.dedup();
            for form in forms {
                for (open, close) in [('"', '"'), ('\'', '\''), ('(', ')')] {
                    text = text.replace(&format!("{open}{form}{close}"), &format!("{open}{to}{close}"));
                }
            }
        }
        (name, text.into_bytes())
    });
    super::zipped(&Archive::held(files.collect()), warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_saved_page() {
        let gif = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
        let mail = format!(
            "From: <Saved by Blink>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related;\r\n\ttype=\"text/html\";\r\n\tboundary=\"----x\"\r\n\r\n\r\n\
             ------x\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: quoted-printable\r\nContent-Location: https://a.org/p/\r\n\r\n\
             <html><head><title>Caf=C3=A9</title></head><body><h1>Caf=C3=A9</h1><p>Long li=\r\nne</p><img src=3D\"https://a.org/i.gif?a&amp;b\"/></body></html>\r\n\
             ------x\r\nContent-Type: image/gif\r\nContent-Transfer-Encoding: base64\r\nContent-Location: https://a.org/i.gif?a&b\r\n\r\n{gif}\r\n------x--\r\n"
        );
        assert!(is_mhtml(&mail));
        let mut warnings = Vec::new();
        let book = read(mail.as_bytes(), &mut warnings).unwrap();
        assert_eq!(book.metadata.title, "Café");
        assert_eq!(book.resources.len(), 1);
        assert!(book.chapters[0].document.text_content(0).contains("Long line"));
        assert!(!warnings.iter().any(|w| matches!(w, Warning::MissingMedia { .. })));
    }
}
