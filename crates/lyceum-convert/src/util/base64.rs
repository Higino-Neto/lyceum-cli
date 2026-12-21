//! Base64, as in data URLs and FictionBook pictures: spaces and line ends
//! inside are ignored, and so is missing padding.

/// The bytes, or `None` for a letter outside the alphabet.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buffer = buffer << 6 | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// Bytes written as pairs of hexadecimal digits; a lone last digit is dropped.
pub fn decode_hex(digits: &[u8]) -> Option<Vec<u8>> {
    let value = |d: u8| (d as char).to_digit(16).map(|v| v as u8);
    digits.as_chunks::<2>().0.iter().map(|pair| Some(value(pair[0])? << 4 | value(pair[1])?)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes() {
        assert_eq!(super::decode("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert_eq!(super::decode("aGVs\nbG8").unwrap(), b"hello");
        assert_eq!(super::decode("a*b"), None);
    }
}
