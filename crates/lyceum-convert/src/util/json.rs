//! JSON, just enough to read what programs write.

#[derive(Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    /// In the order written.
    Map(Vec<(String, Json)>),
}

const DEEPEST: usize = 100;

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = Parser { text, at: 0 };
        let value = parser.value(0)?;
        parser.space();
        (parser.at == text.len()).then_some(value)
    }

    pub fn get(&self, name: &str) -> &Json {
        match self {
            Json::Map(fields) => fields.iter().find(|f| f.0 == name).map_or(&Json::Null, |f| &f.1),
            _ => &Json::Null,
        }
    }

    pub fn list(&self) -> &[Json] {
        match self {
            Json::List(items) => items,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }
}

struct Parser<'t> {
    text: &'t str,
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }

    fn take(&mut self, sign: &str) -> Option<()> {
        self.space();
        self.text[self.at..].starts_with(sign).then(|| self.at += sign.len())
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        self.space();
        if depth > DEEPEST {
            return None;
        }
        match self.text.as_bytes().get(self.at)? {
            b'"' => self.string().map(Json::Text),
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                if self.take("}").is_some() {
                    return Some(Json::Map(fields));
                }
                loop {
                    self.space();
                    let name = self.string()?;
                    self.take(":")?;
                    fields.push((name, self.value(depth + 1)?));
                    if self.take(",").is_none() {
                        self.take("}")?;
                        return Some(Json::Map(fields));
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                if self.take("]").is_some() {
                    return Some(Json::List(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.take(",").is_none() {
                        self.take("]")?;
                        return Some(Json::List(items));
                    }
                }
            }
            b't' => self.take("true").map(|()| Json::Bool(true)),
            b'f' => self.take("false").map(|()| Json::Bool(false)),
            b'n' => self.take("null").map(|()| Json::Null),
            _ => {
                let rest = &self.text[self.at..];
                let end = rest
                    .find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | '.' | 'e' | 'E'))
                    .unwrap_or(rest.len());
                self.at += end;
                rest[..end].parse().ok().map(Json::Number)
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.text[self.at..].starts_with('"').then_some(())?;
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let end = rest.find(['"', '\\'])?;
            out.push_str(&rest[..end]);
            self.at += end + 1;
            if rest.as_bytes()[end] == b'"' {
                return Some(out);
            }
            let sign = rest[end + 1..].chars().next()?;
            self.at += sign.len_utf8();
            out.push(match sign {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'u' => {
                    let first = self.code()?;
                    let code = if (0xd800..0xdc00).contains(&first) && self.text[self.at..].starts_with("\\u")
                    {
                        self.at += 2;
                        0x10000 + ((first - 0xd800) << 10) + self.code()?.wrapping_sub(0xdc00) % 0x400
                    } else {
                        first
                    };
                    char::from_u32(code).unwrap_or('\u{fffd}')
                }
                other => other,
            });
        }
    }

    fn code(&mut self) -> Option<u32> {
        let digits = self.text.get(self.at..self.at + 4)?;
        self.at += 4;
        u32::from_str_radix(digits, 16).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values() {
        let json =
            Json::parse(" {\"a\": [1, -2.5e1, true, null], \"b\\n\": \"x\\u00e9\\ud83d\\ude00\\\"\"} ")
                .unwrap();
        assert_eq!(json.get("a").list()[1], Json::Number(-25.0));
        assert_eq!(json.get("b\n").text(), Some("xé😀\""));
        assert_eq!(Json::parse("[1,]"), None);
        assert_eq!(Json::parse(&"[".repeat(5000)), None);
    }
}
