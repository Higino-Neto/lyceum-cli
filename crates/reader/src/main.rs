//! Sets the pages of one book for an application that shows it, which may end
//! the program as soon as it has them: the lines tell it all it asks later. A line of JSON on
//! standard input is a request, a line on standard output its answer:
//!
//! ```text
//! {"id":1,"op":"open","path":"book.epub"}
//! {"id":2,"op":"set","out":"pages.pdf","lines":"pages.lines","look":{"fontSize":12},"at":{"place":"3:1200"}}
//! ```
//!
//! `set` lays the pages out and writes them as a PDF. `at` is the place to keep,
//! and the answer says where it is now. Pages count from 0, lengths are points.
//! `lines` is a file for every line in reading order, five little-endian numbers
//! of 32 bits each: chapter, letters before it, page, and as floats top and bottom.
//! The program ends when its input does.
use lyceum_convert::reading::{Family, Look, Reading, Rgb, Typeface};
use lyceum_convert::{Format, Paper};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

macro_rules! family {
    ($name:literal, $extension:literal) => {
        [
            include_bytes!(concat!("../fonts/", $name, "-Regular.", $extension)),
            include_bytes!(concat!("../fonts/", $name, "-Italic.", $extension)),
            include_bytes!(concat!("../fonts/", $name, "-Bold.", $extension)),
            include_bytes!(concat!("../fonts/", $name, "-BoldItalic.", $extension)),
        ]
    };
}

const FAMILIES: [Family; 3] =
    [family!("Literata", "ttf"), family!("AtkinsonHyperlegible", "ttf"), family!("OpenDyslexic", "otf")];

/// The names an application uses for the fonts.
fn typeface(name: &str) -> Typeface {
    match name {
        "serif" => Typeface::Serif,
        "sans" => Typeface::Sans,
        "literata" => Typeface::Given(0),
        "atkinson" => Typeface::Given(1),
        "dyslexic" => Typeface::Given(2),
        _ => Typeface::Own,
    }
}

fn main() {
    // Pages should come at once, but the machine is not ours alone.
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8));
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global();
    let mut open: Option<Reading> = None;
    let mut output = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let mut answer = match answer(&mut open, &request) {
            Ok(answer) => answer,
            Err(message) => json!({ "error": message }),
        };
        answer["id"] = request["id"].clone();
        if writeln!(output, "{answer}").and_then(|()| output.flush()).is_err() {
            break;
        }
    }
}

fn answer(open: &mut Option<Reading>, request: &Value) -> Result<Value, String> {
    match request["op"].as_str().unwrap_or("") {
        "open" => {
            let path = request["path"].as_str().ok_or("no path")?;
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("");
            let reading =
                Reading::open(&data, Format::from_name(name), &FAMILIES).map_err(|e| e.to_string())?;
            let warnings: Vec<String> = reading.warnings().iter().map(|w| w.to_string()).collect();
            let title = reading.book().metadata.title.clone();
            *open = Some(reading);
            Ok(json!({ "title": title, "warnings": warnings }))
        }
        "set" => {
            let reading = open.as_mut().ok_or("no book is open")?;
            let out = request["out"].as_str().ok_or("no output")?;
            let place = request["at"]["place"].as_str().and_then(|p| p.parse().ok()).unwrap_or_default();
            let start = Instant::now();
            let pages = reading.set(&look(&request["look"])).map_err(|e| e.to_string())?;
            std::fs::write(out, &pages).map_err(|e| e.to_string())?;
            if let Some(path) = request["lines"].as_str() {
                std::fs::write(path, lines(reading)).map_err(|e| e.to_string())?;
            }
            let spot = reading.find(place);
            Ok(json!({
                "pages": reading.page_count(),
                "pictures": reading.is_pictures(),
                "printed": reading.printed_pages(),
                "place": place.to_string(),
                "spot": { "page": spot.page, "top": spot.top, "bottom": spot.bottom },
                "milliseconds": start.elapsed().as_millis() as u64,
            }))
        }
        other => Err(format!("unknown request: {other:?}")),
    }
}

fn lines(reading: &Reading) -> Vec<u8> {
    let lines = reading.lines();
    let mut out = Vec::with_capacity(lines.len() * 20);
    for line in lines {
        for number in [line.place.chapter, line.place.letters, line.spot.page] {
            out.extend_from_slice(&(number as u32).to_le_bytes());
        }
        out.extend_from_slice(&line.spot.top.to_le_bytes());
        out.extend_from_slice(&line.spot.bottom.to_le_bytes());
    }
    out
}

fn look(from: &Value) -> Look {
    let usual = Look::default();
    let number = |name: &str, or: f32| from[name].as_f64().map_or(or, |n| n as f32);
    let margin = number("margin", usual.sheet.margins[1]);
    // The foot has the page number under it.
    let margins = [margin, margin, margin.max(34.0) + 8.0, margin];
    Look {
        sheet: Paper {
            width: number("width", usual.sheet.width),
            height: number("height", usual.sheet.height),
            margins,
            font_size: number("fontSize", usual.sheet.font_size),
        },
        typeface: typeface(from["font"].as_str().unwrap_or("")),
        line_height: from["lineHeight"].as_f64().map(|n| n as f32),
        justify: from["justify"].as_bool(),
        paper: color(&from["paper"]).unwrap_or(usual.paper),
        ink: color(&from["ink"]).unwrap_or(usual.ink),
    }
}

/// `#rrggbb`.
fn color(value: &Value) -> Option<Rgb> {
    let digits = value.as_str()?.strip_prefix('#').filter(|d| d.len() == 6)?;
    let number = u32::from_str_radix(digits, 16).ok()?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}
