//! Letters of the fonts of signs that came with Windows, as Unicode has them.

const SYMBOL: [(u8, &str); 6] = [
    (0x41, "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ"),
    (0x61, "αβχδεφγηιϕκλμνοπθρστυϖωξψζ"),
    (0xa1, "ϒ′≤⁄∞ƒ♣♦♥♠↔←↑→↓°±″≥×∝∂•÷≠≡≈…"),
    (0xc0, "ℵℑℜ℘⊗⊕∅∩∪⊃⊇⊄⊂⊆∈∉∠∇®©™∏√⋅¬∧∨⇔⇐⇑⇒⇓◊"),
    (0xe5, "∑"),
    (0xf2, "∫"),
];

/// A letter of the font Symbol.
pub(crate) fn symbol(code: u8) -> char {
    let found = SYMBOL.iter().rev().find(|r| r.0 <= code);
    let letter = found.and_then(|(first, letters)| letters.chars().nth(usize::from(code - first)));
    letter.unwrap_or(if code.is_ascii_graphic() || code == b' ' { code.into() } else { '•' })
}

/// A letter of a font of signs: Symbol, or Wingdings and its like.
pub(crate) fn letter(font: &str, code: u8) -> char {
    if font.to_ascii_lowercase().contains("symbol") {
        return symbol(code);
    }
    match code {
        0x6c | 0xb7 | 0x9f => '•',
        0xa7 | 0x6e => '▪',
        0xa8 | 0x6f | 0x71 | 0x72 => '□',
        0xfe | 0x52 => '☑',
        0xd8 => '➢',
        0xe0 => '→',
        0xdf => '←',
        0xfc => '✓',
        0xfb => '✗',
        0x76 => '❖',
        0x4a => '☺',
        0x4c => '☹',
        0x28 | 0x29 => '☎',
        0x2a => '✉',
        _ => '•',
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn signs_have_their_letters() {
        let letters: String =
            [0x61, 0x6d, 0xb0, 0xb1, 0xb7, 0xb8, 0xd2, 0xd4, 0x33].map(super::symbol).iter().collect();
        assert_eq!(letters, "αμ°±•÷®™3");
    }
}
