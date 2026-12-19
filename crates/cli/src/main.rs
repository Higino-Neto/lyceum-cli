//! `lyceum-convert INPUT OUTPUT`
use lexopt::prelude::*;
use lyceum_convert::{convert, Format, Options};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = "\
Converts e-books.

Usage: lyceum-convert [options] INPUT OUTPUT

The format of INPUT is recognised by its content; that of OUTPUT, by its
extension: epub or azw3.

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
    threads: usize,
    quiet: bool,
}

/// `None` when there is nothing left to do.
fn arguments() -> Result<Option<Arguments>, Box<dyn Error>> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let mut quiet = false;
    let mut parser = lexopt::Parser::from_env();
    while let Some(argument) = parser.next()? {
        match argument {
            Short('j') | Long("threads") => threads = parser.value()?.parse::<usize>()?.max(1),
            Short('q') | Long("quiet") => quiet = true,
            Short('h') | Long("help") => {
                print!("{HELP}");
                return Ok(None);
            }
            Short('V') | Long("version") => {
                println!("lyceum-convert {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Value(path) if paths.len() < 2 => paths.push(path.into()),
            _ => return Err(argument.unexpected().into()),
        }
    }
    let [input, output] = <[PathBuf; 2]>::try_from(paths).map_err(|_| "expected INPUT and OUTPUT")?;
    let extension = output.extension().unwrap_or_default().to_string_lossy();
    let format = Format::from_extension(&extension).filter(|f| f.can_write());
    let format = format.ok_or_else(|| format!("cannot tell the output format from {output:?}"))?;
    Ok(Some(Arguments { input, output, format, threads, quiet }))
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
