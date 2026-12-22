//! What the properties of KFX are in CSS.
use super::ion::Value;
use std::fmt::Write;

fn round(n: f64) -> f64 {
    (n * 1000.0).round() / 1000.0
}

/// A length, or a bare number.
fn length(value: &Value) -> Option<String> {
    if let Some(n) = value.number() {
        return Some(if n == 0.0 { "0".into() } else { format!("{}px", round(n)) });
    }
    let n = value.get(307).number().filter(|n| n.is_finite())?;
    let unit = match value.get(306).symbol()? {
        // Lines of the usual height.
        310 => return Some(format!("{}em", round(n * 1.2))),
        308 => "em",
        314 => "%",
        505 => "rem",
        318 => "pt",
        319 => "px",
        _ => return None,
    };
    Some(format!("{}{unit}", round(n)))
}

fn color(value: &Value) -> Option<String> {
    let n = value.number().filter(|n| (0.0..=f64::from(u32::MAX)).contains(n))? as u32;
    let (alpha, rgb) = (n >> 24, n & 0xff_ffff);
    Some(match alpha {
        0 | 255 => format!("#{rgb:06x}"),
        _ => format!(
            "rgba({}, {}, {}, {})",
            rgb >> 16,
            rgb >> 8 & 255,
            rgb & 255,
            round(f64::from(alpha) / 255.0)
        ),
    })
}

fn line(value: &Value) -> Option<&'static str> {
    Some(match value.symbol()? {
        328 => "solid",
        329 => "double",
        330 => "dashed",
        331 => "dotted",
        349 => "none",
        _ => return None,
    })
}

fn families(names: &str) -> Option<String> {
    let family = |name: &str| {
        let name = name.trim().trim_matches(['"', '\'']);
        let generic = matches!(name, "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy");
        (!name.is_empty() && name != "default").then(|| match generic {
            true => name.to_owned(),
            false => format!("\"{}\"", name.replace(['"', '\\', '\n', '<'], "")),
        })
    };
    let names: Vec<String> = names.split(',').filter_map(family).collect();
    // With nothing but the kind of letter of the reader, there is nothing to say.
    (!names.is_empty() && names != ["serif"]).then(|| names.join(", "))
}

const SIDES: [&str; 4] = ["-top", "-left", "-bottom", "-right"];

fn one(property: u32, value: &Value) -> Option<(String, String)> {
    let symbol = value.symbol();
    let side = |first: u32| if property == first { "" } else { SIDES[(property - first - 1) as usize] };
    let word = |name: &str, value: &str| Some((name.to_owned(), value.to_owned()));
    let long = |name: &str| Some((name.to_owned(), length(value)?));
    match property {
        11 => Some(("font-family".into(), families(value.text()?)?)),
        12 => word("font-style", if matches!(symbol?, 381 | 382) { "italic" } else { "normal" }),
        13 => {
            let weights =
                [(350, "normal"), (357, "300"), (359, "500"), (360, "600"), (361, "bold"), (363, "900")];
            word("font-weight", weights.iter().find(|w| Some(w.0) == symbol)?.1)
        }
        16 => long("font-size"),
        19 => Some(("color".into(), color(value)?)),
        21 | 70 => Some(("background-color".into(), color(value)?)),
        23 if line(value) != Some("none") => word("text-decoration", "underline"),
        27 if line(value) != Some("none") => word("text-decoration", "line-through"),
        31 => long("vertical-align"),
        32 => long("letter-spacing"),
        33 => long("word-spacing"),
        34 => {
            let sides = [(59, "left"), (61, "right"), (320, "center"), (321, "justify")];
            word("text-align", sides.iter().find(|s| Some(s.0) == symbol)?.1)
        }
        36 => long("text-indent"),
        41 => {
            let cases = [(372, "uppercase"), (373, "lowercase"), (374, "capitalize")];
            word("text-transform", cases.iter().find(|c| Some(c.0) == symbol)?.1)
        }
        42 => {
            let n = value.get(307).number()?;
            // The usual height is no wish of the book.
            if value.get(306).symbol() != Some(310) || (n - 1.0).abs() < 0.001 {
                return None;
            }
            Some(("line-height".into(), round(n * 1.2).to_string()))
        }
        44 => word(
            "vertical-align",
            if symbol? == 370 {
                "super"
            } else if symbol? == 371 {
                "sub"
            } else {
                return None;
            },
        ),
        45 if *value == Value::Bool(true) => word("white-space", "nowrap"),
        46..=50 => long(&format!("margin{}", side(46))),
        51..=55 => long(&format!("padding{}", side(51))),
        56 => long("width"),
        57 => long("height"),
        83..=87 => Some((format!("border{}-color", side(83)), color(value)?)),
        88..=92 => Some((format!("border{}-style", side(88)), line(value)?.into())),
        93..=97 => long(&format!("border{}-width", side(93))),
        100 => word("list-style-type", marker(value)?),
        127 => word("hyphens", if symbol? == 349 { "none" } else { return None }),
        133..=135 => {
            let name =
                ["page-break-after", "page-break-before", "page-break-inside"][property as usize - 133];
            word(
                name,
                if symbol? == 352 {
                    "always"
                } else if symbol? == 353 {
                    "avoid"
                } else {
                    return None;
                },
            )
        }
        140 => word(
            "float",
            if symbol? == 59 {
                "left"
            } else if symbol? == 61 {
                "right"
            } else {
                return None;
            },
        ),
        192 => word("direction", if symbol? == 375 { "rtl" } else { return None }),
        560 => word("writing-mode", if symbol? == 559 { "vertical-rl" } else { return None }),
        583 => word("font-variant", if symbol? == 369 { "small-caps" } else { return None }),
        _ => None,
    }
}

pub(super) fn marker(value: &Value) -> Option<&'static str> {
    Some(match value.symbol()? {
        340 => "disc",
        341 => "square",
        342 => "circle",
        343 => "decimal",
        344 => "lower-roman",
        345 => "upper-roman",
        346 => "lower-alpha",
        347 => "upper-alpha",
        349 => "none",
        _ => return None,
    })
}

/// The declarations of a style, or of what stands on an element itself.
pub(super) fn declarations(style: &Value) -> String {
    let mut out = String::new();
    let Value::Struct(fields) = style else { return out };
    for (property, value) in fields {
        if let Some((name, value)) = one(*property, value) {
            let _ = write!(out, "{}{name}: {value}", if out.is_empty() { "" } else { "; " });
        }
    }
    out
}

/// A large first letter, over some lines.
pub(super) fn initial(style: &Value) -> Option<String> {
    let lines = style.get(125).number().filter(|n| (2.0..10.0).contains(n))?;
    Some(format!("float: left; font-size: {}em; line-height: 0.9; padding-right: 0.08em", round(lines * 1.1)))
}

pub(super) fn is_centred(style: &Value) -> bool {
    style.get(580).symbol() == Some(320)
}
