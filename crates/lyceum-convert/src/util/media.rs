//! Media types, from the bytes first: names and declarations are often wrong.

pub fn sniff(data: &[u8]) -> Option<&'static str> {
    let starts = |magic: &[u8]| data.starts_with(magic);
    Some(match data {
        _ if starts(b"\xff\xd8\xff") => "image/jpeg",
        _ if starts(b"\x89PNG\r\n\x1a\n") => "image/png",
        _ if starts(b"GIF8") => "image/gif",
        _ if starts(b"RIFF") && data.get(8..12) == Some(b"WEBP") => "image/webp",
        _ if starts(b"wOFF") => "font/woff",
        _ if starts(b"wOF2") => "font/woff2",
        _ if starts(b"OTTO") => "font/otf",
        _ if starts(b"\0\x01\0\0") || starts(b"true") || starts(b"ttcf") => "font/ttf",
        _ => return None,
    })
}

/// The usual extension of a media type, without the dot.
pub fn extension(media_type: &str) -> &'static str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "text/css" => "css",
        "application/xhtml+xml" => "xhtml",
        "font/ttf" => "ttf",
        "font/otf" => "otf",
        "font/woff" => "woff",
        "font/woff2" => "woff2",
        _ => "bin",
    }
}

pub fn by_extension(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "xhtml" | "html" | "htm" | "xht" => "application/xhtml+xml",
        "css" => "text/css",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "mp4" | "m4v" => "video/mp4",
        _ => return None,
    })
}

/// The type of a file, given what was declared.
pub fn resolve(declared: &str, path: &str, data: &[u8]) -> String {
    let declared = declared.trim().to_ascii_lowercase();
    let known = sniff(data).or_else(|| match declared.as_str() {
        // Old and informal names.
        "image/jpg" => Some("image/jpeg"),
        "text/x-oeb1-css" => Some("text/css"),
        "" | "application/octet-stream" | "text/plain" => by_extension(path),
        other if other.contains("font") || other.contains("opentype") => by_extension(path),
        _ => None,
    });
    known
        .map_or(if declared.is_empty() { "application/octet-stream".into() } else { declared }, str::to_owned)
}
