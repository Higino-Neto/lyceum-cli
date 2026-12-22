//! Ion, Amazon's binary notation, as its public specification has it. Books
//! use it with a table of names that is not in them: those stay numbers.
use crate::error::Error;

pub(super) const BAD: Error = Error::Damaged("a part of this KFX book cannot be read");

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value<'a> {
    Null,
    Bool(bool),
    Number(f64),
    /// A name by its number.
    Symbol(u32),
    Text(&'a str),
    List(Vec<Value<'a>>),
    Struct(Vec<(u32, Value<'a>)>),
}

static NOTHING: Value = Value::Null;

impl<'a> Value<'a> {
    pub fn get(&self, field: u32) -> &Value<'a> {
        match self {
            Value::Struct(fields) => fields.iter().find(|f| f.0 == field).map_or(&NOTHING, |f| &f.1),
            _ => &NOTHING,
        }
    }

    pub fn is_null(&self) -> bool {
        *self == Value::Null
    }

    pub fn list(&self) -> &[Value<'a>] {
        match self {
            Value::List(items) => items,
            _ => &[],
        }
    }

    pub fn number(&self) -> Option<f64> {
        if let Value::Number(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    pub fn symbol(&self) -> Option<u32> {
        if let Value::Symbol(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    pub fn text(&self) -> Option<&'a str> {
        if let Value::Text(t) = self {
            Some(t)
        } else {
            None
        }
    }

    /// What another part calls this one.
    pub fn name(&self) -> Option<String> {
        match self {
            Value::Text(t) => Some((*t).to_owned()),
            Value::Symbol(n) => Some(format!("${n}")),
            _ => None,
        }
    }
}

/// Names a container adds to the known ones.
#[derive(Default)]
pub(super) struct Names<'a> {
    pub first: u32,
    pub names: Vec<&'a str>,
}

struct Reader<'a, 'n> {
    data: &'a [u8],
    names: &'n Names<'a>,
}

impl<'a> Reader<'a, '_> {
    fn byte(&mut self) -> Result<u8, Error> {
        let (&first, rest) = self.data.split_first().ok_or(BAD)?;
        self.data = rest;
        Ok(first)
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (part, rest) = self.data.split_at_checked(count).ok_or(BAD)?;
        self.data = rest;
        Ok(part)
    }

    fn unsigned(&mut self) -> Result<u64, Error> {
        let mut value = 0u64;
        loop {
            let byte = self.byte()?;
            value = value.checked_mul(128).ok_or(BAD)? | u64::from(byte & 127);
            if byte > 127 {
                return Ok(value);
            }
        }
    }

    fn name(&self, number: u64) -> Value<'a> {
        let number = u32::try_from(number).unwrap_or(0);
        let own = number.checked_sub(self.names.first).and_then(|n| self.names.names.get(n as usize));
        own.map_or(Value::Symbol(number), |n| Value::Text(n))
    }

    fn value(&mut self, depth: usize) -> Result<Option<Value<'a>>, Error> {
        if depth > 200 {
            return Err(BAD);
        }
        let head = self.byte()?;
        let (kind, short) = (head >> 4, head & 15);
        if head == 0xe0 {
            self.take(3)?;
            return Ok(None);
        }
        if short == 15 {
            return Ok(Some(Value::Null));
        }
        if kind == 1 {
            return Ok(Some(Value::Bool(short == 1)));
        }
        let length = if short == 14 || kind == 13 && short == 1 {
            usize::try_from(self.unsigned()?).map_err(|_| BAD)?
        } else {
            short.into()
        };
        let body = self.take(length)?;
        let whole = |b: &[u8]| b.iter().fold(0.0, |n, &b| n * 256.0 + f64::from(b));
        let mut inner = Reader { data: body, names: self.names };
        Ok(Some(match kind {
            0 => return Ok(None),
            2 => Value::Number(whole(body)),
            3 => Value::Number(-whole(body)),
            4 => Value::Number(match length {
                4 => f32::from_be_bytes(body.try_into().map_err(|_| BAD)?).into(),
                8 => f64::from_be_bytes(body.try_into().map_err(|_| BAD)?),
                _ => 0.0,
            }),
            5 if length == 0 => Value::Number(0.0),
            5 => {
                // A power of ten, then the digits, each with its sign in the second or first bit.
                let first = inner.byte()?;
                let mut power = i32::from(first & 63);
                let mut last = first;
                while last < 128 {
                    last = inner.byte()?;
                    power = power.checked_mul(128).ok_or(BAD)? | i32::from(last & 127);
                }
                let power = if first & 64 != 0 { -power } else { power };
                let mut digits = inner.data.to_vec();
                let negative = digits.first().is_some_and(|d| d & 128 != 0);
                if let Some(first) = digits.first_mut() {
                    *first &= 127;
                }
                let value = whole(&digits) * 10f64.powi(power.clamp(-300, 300));
                Value::Number(if negative { -value } else { value })
            }
            7 => self.name(body.iter().fold(0u64, |n, &b| n << 8 | u64::from(b))),
            8 => Value::Text(std::str::from_utf8(body).map_err(|_| BAD)?),
            11 | 12 => {
                let mut list = Vec::new();
                while !inner.data.is_empty() {
                    list.extend(inner.value(depth + 1)?);
                }
                Value::List(list)
            }
            13 => {
                let mut fields = Vec::new();
                while !inner.data.is_empty() {
                    let field = u32::try_from(inner.unsigned()?).unwrap_or(0);
                    fields.extend(inner.value(depth + 1)?.map(|v| (field, v)));
                }
                Value::Struct(fields)
            }
            14 => {
                // What it is annotated with says nothing its place does not.
                let notes = inner.unsigned()?;
                inner.take(usize::try_from(notes).map_err(|_| BAD)?)?;
                return inner.value(depth + 1);
            }
            // Dates and raw bytes say nothing a book needs.
            _ => Value::Null,
        }))
    }
}

/// The first value of some bytes.
pub(super) fn read<'a>(data: &'a [u8], names: &Names<'a>) -> Result<Value<'a>, Error> {
    let mut reader = Reader { data, names };
    while !reader.data.is_empty() {
        if let Some(value) = reader.value(0)? {
            return Ok(value);
        }
    }
    Ok(Value::Null)
}

/// A value in writing: its bytes.
pub(super) type Written = Vec<u8>;

/// The mark every piece of Ion starts with.
pub(super) const START: [u8; 4] = [0xe0, 1, 0, 0xea];

fn push_unsigned(out: &mut Written, value: u64) {
    let groups = (64 - value.leading_zeros()).div_ceil(7).max(1);
    for group in (0..groups).rev() {
        let last = if group == 0 { 128 } else { 0 };
        out.push((value >> (7 * group)) as u8 & 127 | last);
    }
}

fn sized(kind: u8, parts: &[&[u8]]) -> Written {
    let length: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(length + 6);
    // A record of length one means something else.
    if length < 14 && !(kind == 13 && length == 1) {
        out.push(kind << 4 | length as u8);
    } else {
        out.push(kind << 4 | 14);
        push_unsigned(&mut out, length as u64);
    }
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

fn digits(value: u64) -> Vec<u8> {
    value.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect()
}

pub(super) fn int(value: usize) -> Written {
    sized(2, &[&digits(value as u64)])
}

pub(super) fn symbol(value: u32) -> Written {
    sized(7, &[&digits(value.into())])
}

pub(super) fn text(value: &str) -> Written {
    sized(8, &[value.as_bytes()])
}

pub(super) fn truth(value: bool) -> Written {
    vec![0x10 | u8::from(value)]
}

/// A decimal number of up to six places.
pub(super) fn decimal(value: f64) -> Written {
    let mut number = (value.abs() * 1e6).round() as u64;
    let mut places = 6u8;
    if number == 0 {
        return vec![0x50];
    }
    while places > 0 && number.is_multiple_of(10) {
        number /= 10;
        places -= 1;
    }
    let mut digits = digits(number);
    if digits[0] & 128 != 0 {
        digits.insert(0, 0);
    }
    digits[0] |= if value < 0.0 { 128 } else { 0 };
    let power = if places == 0 { 0x80 } else { 0xc0 | places };
    sized(5, &[&[power], &digits])
}

pub(super) fn list(items: &[Written]) -> Written {
    sized(11, &items.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

pub(super) fn fields(fields: &[(u32, Written)]) -> Written {
    let mut body = Vec::with_capacity(fields.iter().map(|f| f.1.len() + 2).sum());
    for (name, value) in fields {
        push_unsigned(&mut body, (*name).into());
        body.extend_from_slice(value);
    }
    sized(13, &[&body])
}

/// A value with the name of its kind before it.
pub(super) fn annotated(kind: u32, value: &Written) -> Written {
    let mut name = Vec::new();
    push_unsigned(&mut name, kind.into());
    let mut length = Vec::new();
    push_unsigned(&mut length, name.len() as u64);
    sized(14, &[&length, &name, value])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_what_it_reads() {
        let names = Names { first: 852, names: vec!["own"] };
        let written = fields(&[
            (4, text("a longer text than fourteen")),
            (5, list(&[int(0), int(70_000), decimal(-0.833333), decimal(128.0), symbol(852), truth(true)])),
            (6, annotated(393, &fields(&[(851, symbol(7))]))),
        ]);
        let value = read(&written, &names).unwrap();
        assert_eq!(value.get(4).text(), Some("a longer text than fourteen"));
        let list = value.get(5).list();
        for (item, number) in list.iter().zip([0.0, 70_000.0, -0.833333, 128.0]) {
            assert!((item.number().unwrap() - number).abs() < 1e-9);
        }
        assert_eq!((list[4].text(), &list[5]), (Some("own"), &Value::Bool(true)));
        assert_eq!(value.get(6).get(851).symbol(), Some(7));
    }

    #[test]
    fn reads_values() {
        // { name(4): "ab", 5: [1, -2, 1.5, own name, true] }
        let data = [
            0xe0, 1, 0, 0xea, 0xde, 0x90, 0x84, 0x82, b'a', b'b', 0x85, 0xba, 0x21, 1, 0x31, 2, 0x52, 0xc1,
            15, 0x71, 20, 0x11,
        ];
        let names = Names { first: 20, names: vec!["own"] };
        let value = read(&data, &names).unwrap();
        assert_eq!(value.get(4).text(), Some("ab"));
        let list = value.get(5).list();
        assert_eq!(list[..3].iter().map(|n| n.number().unwrap()).collect::<Vec<_>>(), [1.0, -2.0, 1.5]);
        assert_eq!((list[3].text(), &list[4]), (Some("own"), &Value::Bool(true)));
        for end in 5..data.len() {
            assert!(read(&data[..end], &names).is_err());
        }
    }
}
