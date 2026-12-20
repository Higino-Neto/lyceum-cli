//! `lyceum-cli convert INPUT OUTPUT`
use lexopt::prelude::*;
use lyceum_convert::{convert, Format, Options, Paper};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = "\
Converts e-books.

Usage: lyceum-cli convert [options] INPUT OUTPUT

Reads EPUB and PDF. Writes EPUB, PDF and AZW3. The format of INPUT is recognised
by its content; that of OUTPUT, by its extension.

Options for PDF:
      --page SIZE     a4, a5, a6, b5, letter, legal, or WIDTHxHEIGHT with mm,
                      cm, in or pt, like 6x9in (default: a5)
      --font-size N   Size of the main text in points (default: 10.5)
      --margin N      Margins, with a unit like 15mm. One for all sides, or four:
                      top,right,bottom,left

Options for AZW3:
      --pages N       Pages of the printed edition, for the page numbers of the
                      Kindle. Used when the book does not mark its pages itself;
                      without it they are estimated

Options:
  -j, --threads N   Threads to use (default: one per processor, 8 at most)
  -q, --quiet       Do not print warnings
  -h, --help        Print this help
  -V, --version     Print the version

Exit status: 0 when the book was converted, 1 when it was not, 2 for wrong usage.
SOURCE_DATE_EPOCH sets the date recorded in the file.
";

struct Arguments {
    input: PathBuf,
    output: PathBuf,
    format: Format,
    paper: Paper,
    pages: Option<u32>,
    threads: usize,
    quiet: bool,
}

/// A length with its unit, in points.
fn length(text: &str) -> Option<f32> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(text.len());
    let unit = match &text[split..] {
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        "pt" | "" => 1.0,
        _ => return None,
    };
    text[..split].trim().parse::<f32>().ok().map(|n| n * unit).filter(|n| (0.0..=14_400.0).contains(n))
}

fn page(text: &str) -> Option<(f32, f32)> {
    let text = text.to_ascii_lowercase();
    let (width, height) = match text.as_str() {
        "a4" => (595.28, 841.89),
        "a5" => (419.53, 595.28),
        "a6" => (297.64, 419.53),
        "b5" => (498.9, 708.66),
        "letter" => (612.0, 792.0),
        "legal" => (612.0, 1008.0),
        _ => {
            let (width, height) = text.split_once('x')?;
            let unit = &height[height.find(|c: char| c.is_ascii_alphabetic())?..];
            let has_unit = width.ends_with(|c: char| c.is_ascii_alphabetic());
            let width = if has_unit { width.to_owned() } else { format!("{width}{unit}") };
            (length(&width)?, length(height)?)
        }
    };
    (width >= 72.0 && height >= 72.0).then_some((width, height))
}

fn margins(text: &str) -> Option<[f32; 4]> {
    let sides: Vec<f32> = text.split(',').map(length).collect::<Option<_>>()?;
    match sides[..] {
        [all] => Some([all; 4]),
        [top, right, bottom, left] => Some([top, right, bottom, left]),
        _ => None,
    }
}

/// `None` when there is nothing left to do.
fn arguments() -> Result<Option<Arguments>, Box<dyn Error>> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let mut quiet = false;
    let mut paper = Paper::default();
    let mut pages = None;
    let mut command = false;
    let mut parser = lexopt::Parser::from_env();
    while let Some(argument) = parser.next()? {
        match argument {
            Short('j') | Long("threads") => threads = parser.value()?.parse::<usize>()?.max(1),
            Short('q') | Long("quiet") => quiet = true,
            Long("page") => {
                let value = parser.value()?.string()?;
                (paper.width, paper.height) =
                    page(&value).ok_or_else(|| format!("unknown page size {value:?}"))?;
            }
            Long("pages") => pages = Some(parser.value()?.parse::<u32>()?).filter(|n| *n > 0),
            Long("font-size") => {
                let value = parser.value()?.string()?;
                let size = length(&value).filter(|n| (4.0..=72.0).contains(n));
                paper.font_size = size.ok_or_else(|| format!("{value:?} is not a font size from 4 to 72"))?;
            }
            Long("margin") => {
                let value = parser.value()?.string()?;
                paper.margins = margins(&value).ok_or_else(|| format!("{value:?} is not a margin"))?;
            }
            Short('h') | Long("help") => {
                print!("{HELP}");
                return Ok(None);
            }
            Short('V') | Long("version") => {
                println!("lyceum-cli {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Value(word) if !command && word == "convert" => command = true,
            Value(word) if !command => {
                return Err(format!("unknown command {word:?}; try: lyceum-cli convert INPUT OUTPUT").into())
            }
            Value(path) if paths.len() < 2 => paths.push(path.into()),
            _ => return Err(argument.unexpected().into()),
        }
    }
    if !command {
        return Err("expected a command; try: lyceum-cli convert INPUT OUTPUT".into());
    }
    let [input, output] = <[PathBuf; 2]>::try_from(paths).map_err(|_| "expected INPUT and OUTPUT")?;
    let extension = output.extension().unwrap_or_default().to_string_lossy();
    let format = Format::from_extension(&extension).filter(|f| f.can_write());
    let format = format.ok_or_else(|| format!("cannot tell the output format from {output:?}"))?;
    Ok(Some(Arguments { input, output, format, paper, pages, threads, quiet }))
}

/// Writes next to the destination and renames, so a failure leaves no half file.
fn save(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.part", std::process::id()));
    let partial = path.with_file_name(name);
    let result = std::fs::write(&partial, data).and_then(|()| std::fs::rename(&partial, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

fn run(arguments: &Arguments) -> Result<(), Box<dyn Error>> {
    rayon::ThreadPoolBuilder::new().num_threads(arguments.threads).build_global()?;
    let describe = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    let input = std::fs::read(&arguments.input).map_err(|e| describe(&arguments.input, e))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let timestamp = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|t| t.parse().ok()).unwrap_or(now);
    let mut options = Options::with_timestamp(timestamp);
    options.paper = arguments.paper;
    options.page_count = arguments.pages;
    options.title = arguments.input.file_stem().map(|s| s.to_string_lossy().into_owned());
    let result = convert(&input, arguments.format, &options)?;
    save(&arguments.output, &result.data).map_err(|e| describe(&arguments.output, e))?;
    for (extension, data) in &result.sidecars {
        let path = arguments.output.with_extension(extension);
        save(&path, data).map_err(|e| describe(&path, e))?;
    }
    if !arguments.quiet {
        result.warnings.iter().for_each(|w| eprintln!("warning: {w}"));
    }
    Ok(())
}

fn main() -> ExitCode {
    let fail = |e: Box<dyn Error>, code: u8| {
        eprintln!("error: {e}");
        ExitCode::from(code)
    };
    match arguments() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(arguments)) => run(&arguments).map_or_else(|e| fail(e, 1), |()| ExitCode::SUCCESS),
        Err(e) => fail(e, 2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_page_sizes() {
        assert_eq!(page("A5"), Some((419.53, 595.28)));
        assert_eq!(page("6x9in"), Some((432.0, 648.0)));
        assert_eq!(page("432ptx9in"), Some((432.0, 648.0)));
        assert_eq!(page("0x9in"), None);
        assert_eq!(page("6x9"), None);
        assert_eq!(page("big"), None);
    }

    #[test]
    fn reads_margins() {
        assert_eq!(margins("1in"), Some([72.0; 4]));
        assert_eq!(margins("1in,2in,3in,4in"), Some([72.0, 144.0, 216.0, 288.0]));
        assert_eq!(margins("1in,2in"), None);
        assert_eq!(margins("-3mm"), None);
    }
}
