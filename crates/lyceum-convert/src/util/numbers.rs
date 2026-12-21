//! Numbers as lists and notes show them.

/// a, b, ... z, aa, bb: the letter repeats, as word processors count.
pub fn letters(value: u32, upper: bool) -> String {
    if value == 0 {
        return String::new();
    }
    let first = if upper { b'A' } else { b'a' };
    let letter = (first + ((value - 1) % 26) as u8) as char;
    std::iter::repeat_n(letter, ((value - 1) / 26 + 1) as usize).collect()
}

/// Upper-case Roman numerals; empty for zero.
pub fn roman(mut value: u32) -> String {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (amount, numeral) in NUMERALS {
        while value >= amount {
            out.push_str(numeral);
            value -= amount;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_in_letters_and_numerals() {
        assert_eq!(letters(28, false), "bb");
        assert_eq!(letters(1, true), "A");
        assert_eq!(roman(1994), "MCMXCIV");
    }
}
