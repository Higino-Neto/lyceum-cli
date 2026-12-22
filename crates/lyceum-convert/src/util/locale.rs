//! What Windows calls languages, and the encoding it wrote each in before
//! Unicode.
use encoding_rs::*;

/// Language tag and encoding of a Windows language number.
pub fn of(number: u32) -> Option<(&'static str, &'static Encoding)> {
    let number = number & 0xffff;
    Some(match number {
        0x416 => ("pt-BR", WINDOWS_1252),
        0x816 => ("pt-PT", WINDOWS_1252),
        0x404 | 0xc04 | 0x1404 => ("zh-TW", BIG5),
        0x81a | 0x241a => ("sr-Latn", WINDOWS_1250),
        0xc1a | 0x281a => ("sr", WINDOWS_1251),
        _ => match number & 0x3ff {
            0x01 => ("ar", WINDOWS_1256),
            0x02 => ("bg", WINDOWS_1251),
            0x03 => ("ca", WINDOWS_1252),
            0x04 => ("zh-CN", GBK),
            0x05 => ("cs", WINDOWS_1250),
            0x06 => ("da", WINDOWS_1252),
            0x07 => ("de", WINDOWS_1252),
            0x08 => ("el", WINDOWS_1253),
            0x09 => ("en", WINDOWS_1252),
            0x0a => ("es", WINDOWS_1252),
            0x0b => ("fi", WINDOWS_1252),
            0x0c => ("fr", WINDOWS_1252),
            0x0d => ("he", WINDOWS_1255),
            0x0e => ("hu", WINDOWS_1250),
            0x0f => ("is", WINDOWS_1252),
            0x10 => ("it", WINDOWS_1252),
            0x11 => ("ja", SHIFT_JIS),
            0x12 => ("ko", EUC_KR),
            0x13 => ("nl", WINDOWS_1252),
            0x14 => ("no", WINDOWS_1252),
            0x15 => ("pl", WINDOWS_1250),
            0x18 => ("ro", WINDOWS_1250),
            0x19 => ("ru", WINDOWS_1251),
            0x1a => ("hr", WINDOWS_1250),
            0x1b => ("sk", WINDOWS_1250),
            0x1d => ("sv", WINDOWS_1252),
            0x1e => ("th", WINDOWS_874),
            0x1f => ("tr", WINDOWS_1254),
            0x21 => ("id", WINDOWS_1252),
            0x22 => ("uk", WINDOWS_1251),
            0x23 => ("be", WINDOWS_1251),
            0x24 => ("sl", WINDOWS_1250),
            0x25 => ("et", WINDOWS_1257),
            0x26 => ("lv", WINDOWS_1257),
            0x27 => ("lt", WINDOWS_1257),
            0x29 => ("fa", WINDOWS_1256),
            0x2a => ("vi", WINDOWS_1258),
            0x2d => ("eu", WINDOWS_1252),
            _ => return None,
        },
    })
}
