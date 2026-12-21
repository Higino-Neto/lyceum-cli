//! The notation of Aozora Bunko, where most Japanese books in the public
//! domain are: readings `漢字《かんじ》` with `｜` where the base starts, and
//! notes to the typesetter in `［＃…］`, titles among them.

/// Whether the text uses the notation, judged by its first part.
pub(super) fn uses_notation(text: &str) -> bool {
    let head: String = text.chars().take(20_000).collect();
    head.contains("【テキスト中に現れる記号について】")
        || head.matches('《').count() >= 3 && head.matches("［＃").count() >= 1
}

/// Level of a line that a note marks as a title: 大見出し 1, 中 2, 小 3.
pub(super) fn heading(line: &str) -> Option<usize> {
    let note = |size| line.contains(&format!("」は{size}見出し］"));
    (note("大") || line.contains("［＃大見出し］")).then_some(1).or_else(|| {
        (note("中") || line.contains("［＃中見出し］"))
            .then_some(2)
            .or_else(|| (note("小") || line.contains("［＃小見出し］")).then_some(3))
    })
}

fn is_base(c: char) -> bool {
    matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{f900}'..='\u{faff}' | '々' | '〆' | 'ヶ' | '〇' | '※')
}

/// Escaped text with readings as `<ruby>` and notes to the typesetter left out.
pub(super) fn inline(escaped: &str) -> String {
    let mut out = String::with_capacity(escaped.len() + 32);
    let mut rest = escaped;
    // Where a base marked by ｜ starts in `out`.
    let mut marked: Option<usize> = None;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("［＃") {
            if let Some(end) = rest.find('］') {
                rest = &rest[end + '］'.len_utf8()..];
                continue;
            }
        }
        match c {
            '｜' => marked = Some(out.len()),
            '《' => {
                let Some(end) = rest.find('》') else {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                    continue;
                };
                let reading = &rest[c.len_utf8()..end];
                let start = marked.take().unwrap_or_else(|| {
                    out.char_indices()
                        .rev()
                        .take_while(|(_, c)| is_base(*c))
                        .last()
                        .map_or(out.len(), |(i, _)| i)
                });
                if start == out.len() || reading.is_empty() {
                    // No base: keep the text as written.
                    out.push_str(&rest[..end + '》'.len_utf8()]);
                } else {
                    let base = out.split_off(start);
                    out.push_str(&format!("<ruby>{base}<rp>（</rp><rt>{reading}</rt><rp>）</rp></ruby>"));
                }
                rest = &rest[end + '》'.len_utf8()..];
                continue;
            }
            _ => out.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_and_notes() {
        assert_eq!(
            inline("吾輩《わがはい》は猫"),
            "<ruby>吾輩<rp>（</rp><rt>わがはい</rt><rp>）</rp></ruby>は猫"
        );
        assert_eq!(
            inline("一番｜獰悪《どうあく》な"),
            "一番<ruby>獰悪<rp>（</rp><rt>どうあく</rt><rp>）</rp></ruby>な"
        );
        assert_eq!(inline("［＃５字下げ］一［＃「一」は中見出し］"), "一");
        assert_eq!(heading("［＃５字下げ］一［＃「一」は中見出し］"), Some(2));
        assert_eq!(inline("《紅楼夢》"), "《紅楼夢》");
    }
}
