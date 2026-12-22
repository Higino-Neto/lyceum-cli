//! `lyceum-cli convert`: one book, or many at once. `lyceum-cli polish`: the
//! same, with what nothing uses taken out and pictures packed tighter.
use lexopt::prelude::*;
use lyceum_convert::{
    convert_file, convert_from, unzip, Finished, Format, Nearby, Options, Warning, CHOICES,
};
use rayon::prelude::*;
use std::fmt::Write as _;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const USAGE: &str = "\
Usage: lyceum-cli convert [options] INPUT OUTPUT
       lyceum-cli convert [options] --to FORMAT INPUT... [--output-dir DIR]
       lyceum-cli polish [options] INPUT OUTPUT

The format of an input is recognised by its content; that of OUTPUT, by its
extension. With --to, every INPUT is converted, folders included with all the
books inside them, and each new book goes next to its source or into DIR.
INPUT may be the folder of an unpacked book, and OUTPUT a folder (book/) for
one. A dash stands for standard input or output. polish converts as convert
does, and also takes out the files nothing uses and packs pictures tighter
without losing a pixel; with any option above it also changes the book, as
with --punctuation typographic.";

const GENERAL: &str = "\
Options:
      --to FORMAT        Format to write, for many books or for standard output
  -o, --output-dir DIR   Folder for the new books, keeping the inputs' folders
      --cover FILE       Picture to use as the cover
      --font FILE        Font for letters that the book's fonts lack (PDF)
      --no-clobber       Never replace a file that exists
      --json             One line of JSON for each book on standard output
  -j, --threads N        Threads to use (default: one per processor, 8 at most)
      --max-memory SIZE  Aim to use no more, as 300M or 2G: fewer books at once
                         and fewer threads. A book that needs more goes alone
  -q, --quiet            Print only errors
      --list-formats     Print the formats read and written
  -h, --help             Print this help
  -V, --version          Print the version

Exit status: 0 when every book was converted; 1 when one was not; 2 for wrong
usage; 3 when an input cannot be read; 4 for a format that cannot be read or
written; 6 when an output cannot be written. SOURCE_DATE_EPOCH sets the date
recorded in the files.";

/// Names the app's own command uses, for the same choices.
const ALIASES: [(&str, &str); 5] = [
    ("authors", "author"),
    ("tags", "subjects"),
    ("series-index", "series-position"),
    ("pubdate", "published"),
    ("comments", "description"),
];

/// Kinds of failure, each with its exit status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Convert = 1,
    Usage = 2,
    Input = 3,
    Format = 4,
    Output = 6,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Failure::Convert => "conversion",
            Failure::Usage => "usage",
            Failure::Input => "input",
            Failure::Format => "format",
            Failure::Output => "output",
        }
    }
}

struct Problem(Failure, String);

impl<E: std::error::Error> From<E> for Problem {
    fn from(e: E) -> Self {
        Problem(Failure::Usage, e.to_string())
    }
}

fn usage<T>(message: impl Into<String>) -> Result<T, Problem> {
    Err(Problem(Failure::Usage, message.into()))
}

#[derive(Default)]
struct Arguments {
    paths: Vec<PathBuf>,
    to: Option<Format>,
    output_dir: Option<PathBuf>,
    options: Options,
    no_clobber: bool,
    json: bool,
    quiet: bool,
    threads: Option<usize>,
    /// In megabytes.
    max_memory: Option<u64>,
}

/// One book to convert.
struct Job {
    input: PathBuf,
    output: PathBuf,
    format: Format,
}

fn help() -> String {
    let mut out = format!("Converts e-books.\n\n{USAGE}\n\n{}\n\n", formats());
    let mut current: Option<&[Format]> = None;
    for choice in CHOICES {
        if current != Some(choice.formats) {
            current = Some(choice.formats);
            let names: Vec<String> = choice.formats.iter().map(ToString::to_string).collect();
            let _ = match names.len() {
                0 => writeln!(out, "Options for every format:"),
                _ => writeln!(out, "\nOptions for {}:", names.join(" and ")),
            };
        }
        let flag = format!("--{} {}", choice.name, choice.value);
        let _ = writeln!(out, "{}", wrap(&flag, choice.help));
    }
    let _ = writeln!(out, "\n{GENERAL}");
    out
}

/// A flag and its help in two columns, the help wrapped at 80 characters.
fn wrap(flag: &str, help: &str) -> String {
    const INDENT: usize = 30;
    let mut out = format!("      {flag}");
    let mut column = out.len();
    if column >= INDENT - 1 {
        out.push('\n');
        column = 0;
    }
    out.push_str(&" ".repeat(INDENT - column));
    column = INDENT;
    for word in help.split_whitespace() {
        if column + word.len() >= 80 && column > INDENT {
            out.push('\n');
            out.push_str(&" ".repeat(INDENT));
            column = INDENT;
        } else if column > INDENT {
            out.push(' ');
            column += 1;
        }
        out.push_str(word);
        column += word.len();
    }
    out
}

fn formats() -> String {
    let list = |test: fn(Format) -> bool| {
        let names: Vec<String> =
            Format::ALL.into_iter().filter(|f| test(*f)).map(|f| f.to_string()).collect();
        names.join(", ")
    };
    let reads = wrap_words(&format!("Reads: {}.", list(Format::can_read)), 80);
    let writes = wrap_words(&format!("Writes: {}.", list(Format::can_write)), 80);
    format!("{reads}\n{writes}")
}

/// Words in lines of at most `width` columns, the later ones indented.
fn wrap_words(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut column = 0;
    for word in text.split(' ') {
        if column > 0 && column + 1 + word.chars().count() > width {
            out.push_str("\n       ");
            column = 7;
        } else if column > 0 {
            out.push(' ');
            column += 1;
        }
        out.push_str(word);
        column += word.chars().count();
    }
    out
}

/// `None` when there is nothing left to do.
fn arguments() -> Result<Option<Arguments>, Problem> {
    let mut parser = lexopt::Parser::from_env();
    let mut arguments = Arguments::default();
    let mut command = false;
    while let Some(argument) = parser.next()? {
        match argument {
            Value(word) if !command => {
                match word.to_str() {
                    Some("convert") => {}
                    Some("polish") => arguments.options.polish = true,
                    _ => return usage(format!("unknown command {word:?}\n\n{USAGE}")),
                }
                command = true;
            }
            Value(path) => arguments.paths.push(path.into()),
            Long("max-memory") => {
                let size = parser.value()?.string()?;
                arguments.max_memory = Some(megabytes(&size).ok_or_else(|| {
                    Problem(Failure::Usage, format!("--max-memory takes a size like 300M or 2G, not {size}"))
                })?);
            }
            Short('j') | Long("threads") => {
                arguments.threads = Some(parser.value()?.parse::<usize>()?.max(1))
            }
            Short('q') | Long("quiet") => arguments.quiet = true,
            Long("json") => arguments.json = true,
            Long("no-clobber") => arguments.no_clobber = true,
            Long("to") => {
                let name = parser.value()?.string()?;
                let known = if name.eq_ignore_ascii_case("zip") { Some(Format::Htmlz) } else { None };
                let format = known.or_else(|| Format::from_extension(&name)).filter(|f| f.can_write());
                arguments.to =
                    Some(format.ok_or_else(|| Problem(Failure::Format, format!("cannot write {name:?}")))?);
            }
            Short('o') | Long("output-dir") => arguments.output_dir = Some(parser.value()?.into()),
            Long("cover") => {
                let path = PathBuf::from(parser.value()?);
                arguments.options.cover = Some(Arc::new(read_file(&path)?));
            }
            Long("font") => {
                let path = PathBuf::from(parser.value()?);
                arguments.options.fonts.push(Arc::new(read_file(&path)?));
            }
            Long("list-formats") => {
                println!("{}", formats());
                return Ok(None);
            }
            Short('h') | Long("help") => {
                print!("{}", help());
                return Ok(None);
            }
            Short('V') | Long("version") => {
                println!("lyceum-cli {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Long(name) => {
                let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or(name, |(_, real)| *real);
                if !CHOICES.iter().any(|c| c.name == name) {
                    return usage(format!("unknown option --{name}; see --help"));
                }
                let name = name.to_owned();
                let value = parser.value()?.string()?;
                arguments
                    .options
                    .set(&name, &value)
                    .map_err(|e| Problem(Failure::Usage, format!("--{name}: {e}")))?;
            }
            _ => return Err(argument.unexpected().into()),
        }
    }
    if !command {
        return usage(format!("expected a command\n\n{USAGE}"));
    }
    Ok(Some(arguments))
}

fn read_file(path: &Path) -> Result<Vec<u8>, Problem> {
    std::fs::read(path).map_err(|e| Problem(Failure::Input, format!("{}: {e}", path.display())))
}

/// The format a file name asks for.
fn format_of(path: &Path) -> Option<Format> {
    // A folder to be, or one that is there: the files of a book, loose.
    if path.is_dir() || path.to_string_lossy().ends_with(['/', std::path::MAIN_SEPARATOR]) {
        return Some(Format::Oeb);
    }
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        return Some(Format::Htmlz);
    }
    Format::from_name(&path.file_name()?.to_string_lossy()).filter(|f| f.can_write())
}

/// Whether a file found in a folder looks like a book this can read.
fn is_book(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    Format::ALL.into_iter().any(|f| f.can_read() && f.extensions().contains(&extension.as_str()))
}

fn plan(arguments: &Arguments) -> Result<Vec<Job>, Problem> {
    let paths = &arguments.paths;
    let Some(to) = arguments.to else {
        // INPUT OUTPUT
        let [input, output] = &paths[..] else {
            return usage(format!("expected INPUT and OUTPUT, or --to FORMAT\n\n{USAGE}"));
        };
        let format = format_of(output).ok_or_else(|| {
            Problem(Failure::Format, format!("cannot tell the format to write from {output:?}"))
        })?;
        return Ok(vec![Job { input: input.clone(), output: output.clone(), format }]);
    };
    if paths.is_empty() {
        return usage("no input given");
    }
    let mut jobs = Vec::new();
    for path in paths {
        if path.as_os_str() == "-" {
            jobs.push(Job { input: path.clone(), output: path.clone(), format: to });
            continue;
        }
        if path.is_dir() {
            let mut found = Vec::new();
            books_in(path, &mut found)
                .map_err(|e| Problem(Failure::Input, format!("{}: {e}", path.display())))?;
            found.sort();
            for book in found {
                let inside = book.strip_prefix(path).unwrap_or(&book).to_path_buf();
                let output = target(&book, Some(&inside), arguments.output_dir.as_deref(), to);
                jobs.push(Job { input: book, output, format: to });
            }
        } else {
            let output = target(path, None, arguments.output_dir.as_deref(), to);
            jobs.push(Job { input: path.clone(), output, format: to });
        }
    }
    Ok(jobs)
}

fn books_in(folder: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            books_in(&path, out)?;
        } else if is_book(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// Where the new book goes: next to its source, or in the output folder under
/// the same folders as inside the folder given.
fn target(input: &Path, inside: Option<&Path>, folder: Option<&Path>, format: Format) -> PathBuf {
    let name = input.file_name().unwrap_or_default();
    let base = match (folder, inside) {
        (Some(folder), Some(inside)) => folder.join(inside),
        (Some(folder), None) => folder.join(name),
        (None, _) => input.to_path_buf(),
    };
    // `book.kepub.epub` replaces both extensions of a source that had them.
    let mut base = base;
    if base.to_string_lossy().to_ascii_lowercase().ends_with(".kepub.epub") {
        base.set_extension("");
    }
    base.with_extension(format.extension())
}

/// What became of one book.
struct Outcome {
    seconds: f64,
    result: Result<Vec<Warning>, Problem>,
}

fn convert_one(job: &Job, arguments: &Arguments, timestamp: u64) -> Outcome {
    let started = Instant::now();
    let result = (|| {
        let stdin = job.input.as_os_str() == "-";
        let stdout = job.output.as_os_str() == "-";
        if !stdout && job.output == job.input {
            return Err(Problem(
                Failure::Output,
                "the new book would replace its source; use --output-dir".into(),
            ));
        }
        if !stdout && arguments.no_clobber && job.output.exists() {
            return Err(Problem(Failure::Output, format!("{} exists", job.output.display())));
        }
        // A folder is read from its package document, or its first page.
        let source = if job.input.is_dir() { main_file(&job.input)? } else { job.input.clone() };
        let mut options = arguments.options.clone();
        options.timestamp = timestamp;
        if !stdin {
            options.title = job.input.file_stem().map(|s| s.to_string_lossy().into_owned());
            options.nearby = Some(nearby(&source));
        }
        let named = source.file_name().and_then(|n| Format::from_name(&n.to_string_lossy()));
        let explain = |e: lyceum_convert::Error| {
            use lyceum_convert::Error;
            let kind = match e {
                Error::UnknownFormat | Error::Unsupported { .. } => Failure::Format,
                Error::Output(_) => Failure::Output,
                _ => Failure::Convert,
            };
            Problem(kind, e.to_string())
        };
        if job.format == Format::Oeb && !stdout {
            let input = if stdin { read_input()? } else { read_file(&source)? };
            let result = convert_from(&input, named, job.format, &options).map_err(explain)?;
            for (name, data) in unzip(&result.data).map_err(explain)? {
                let path = job.output.join(&name);
                let folder = path.parent().unwrap_or(&job.output);
                std::fs::create_dir_all(folder).map_err(|e| describe(folder, e))?;
                put(&path, false, |out| out.write_all(&data).map_err(|e| describe(&path, e)))?;
            }
            return Ok(result.warnings);
        }
        if stdin || stdout {
            let input = if stdin { read_input()? } else { read_file(&source)? };
            let result = convert_from(&input, named, job.format, &options).map_err(explain)?;
            if stdout {
                let mut out = std::io::stdout().lock();
                out.write_all(&result.data)
                    .and_then(|()| out.flush())
                    .map_err(|e| Problem(Failure::Output, e.to_string()))?;
                return Ok(result.warnings);
            }
            save(job, arguments.no_clobber, |out| {
                out.write_all(&result.data).map_err(|e| describe(&job.output, e))?;
                Ok(Finished { sidecars: result.sidecars, warnings: result.warnings })
            })
        } else {
            let file = std::fs::File::open(&source).and_then(|file| match file.metadata()?.is_file() {
                true => Ok(file),
                false => Err(std::io::Error::other("this is not a file")),
            });
            let file = file.map_err(|e| Problem(Failure::Input, format!("{}: {e}", job.input.display())))?;
            save(job, arguments.no_clobber, |out| {
                convert_file(file, named, job.format, &options, out).map_err(explain)
            })
        }
    })();
    Outcome { seconds: started.elapsed().as_secs_f64(), result }
}

fn read_input() -> Result<Vec<u8>, Problem> {
    let mut data = Vec::new();
    std::io::stdin().read_to_end(&mut data).map_err(|e| Problem(Failure::Input, e.to_string()))?;
    Ok(data)
}

/// The file a folder is opened by: its package document, else `index.html`.
fn main_file(folder: &Path) -> Result<PathBuf, Problem> {
    let fail = |e: std::io::Error| Problem(Failure::Input, format!("{}: {e}", folder.display()));
    let mut files: Vec<PathBuf> =
        std::fs::read_dir(folder).map_err(fail)?.filter_map(|e| Some(e.ok()?.path())).collect();
    files.sort();
    let named = |names: &[&str], stem: bool| {
        files.iter().find(|f| {
            f.extension().is_some_and(|e| names.iter().any(|n| e.eq_ignore_ascii_case(n)))
                && (!stem || f.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("index")))
        })
    };
    let found = named(&["opf"], false).or_else(|| named(&["html", "htm", "xhtml"], true));
    found.cloned().ok_or_else(|| {
        Problem(
            Failure::Input,
            format!("{}: the folder has no .opf file and no index.html", folder.display()),
        )
    })
}

/// The way to the files a page names: only those in its folder, or below it.
fn nearby(source: &Path) -> Nearby {
    let folder = source.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let open = move |path: &str| {
        let path = Path::new(path);
        let inside = path.components().all(|c| matches!(c, std::path::Component::Normal(_)));
        inside.then(|| std::fs::read(folder.join(path)).ok()).flatten()
    };
    Nearby { name, open: Arc::new(open) }
}

fn describe(path: &Path, e: std::io::Error) -> Problem {
    Problem(Failure::Output, format!("{}: {e}", path.display()))
}

/// Writes the book, and the files that go with it.
fn save(
    job: &Job,
    no_clobber: bool,
    write: impl FnOnce(&mut dyn Write) -> Result<Finished, Problem>,
) -> Result<Vec<Warning>, Problem> {
    if let Some(folder) = job.output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|e| describe(folder, e))?;
    }
    let finished = put(&job.output, no_clobber, write)?;
    for (extension, data) in &finished.sidecars {
        let path = job.output.with_extension(extension);
        put(&path, false, |out| out.write_all(data).map_err(|e| describe(&path, e)))?;
    }
    Ok(finished.warnings)
}

/// Writes next to the destination and renames, so a failure leaves no half file.
fn put<T>(
    path: &Path,
    no_clobber: bool,
    write: impl FnOnce(&mut dyn Write) -> Result<T, Problem>,
) -> Result<T, Problem> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.part", std::process::id()));
    let partial = path.with_file_name(name);
    let result = (|| {
        let file = std::fs::File::create(&partial).map_err(|e| describe(path, e))?;
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, file);
        let made = write(&mut out)?;
        out.flush().map_err(|e| describe(path, e))?;
        drop(out);
        let named = if no_clobber {
            // A link fails when the name is taken, where a rename would replace.
            std::fs::hard_link(&partial, path).or_else(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => Err(e),
                _ => std::fs::rename(&partial, path),
            })
        } else {
            std::fs::rename(&partial, path)
        };
        named.map_err(|e| describe(path, e))?;
        Ok(made)
    })();
    let _ = std::fs::remove_file(&partial);
    result
}

fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_line(job: &Job, outcome: &Outcome) -> String {
    let mut out = String::from("{\"input\":");
    json_string(&mut out, &job.input.to_string_lossy());
    out.push_str(",\"output\":");
    json_string(&mut out, &job.output.to_string_lossy());
    let _ = write!(out, ",\"format\":\"{}\",\"seconds\":{:.3}", job.format.extension(), outcome.seconds);
    match &outcome.result {
        Ok(warnings) => {
            out.push_str(",\"ok\":true,\"warnings\":[");
            for (i, warning) in warnings.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_string(&mut out, &warning.to_string());
            }
            out.push(']');
        }
        Err(Problem(kind, message)) => {
            let _ = write!(
                out,
                ",\"ok\":false,\"error\":{{\"exitCode\":{},\"code\":\"{}\",\"message\":",
                *kind as u8,
                kind.code()
            );
            json_string(&mut out, message);
            out.push('}');
        }
    }
    out.push('}');
    out
}

/// A size like `300M`, `2G` or `300`, in megabytes.
fn megabytes(size: &str) -> Option<u64> {
    let size = size.trim().to_ascii_lowercase();
    let size = size.trim_end_matches('b').trim_end_matches('i');
    let (number, unit) = match size.strip_suffix('g') {
        Some(number) => (number, 1024),
        None => (size.strip_suffix('m').unwrap_or(size), 1),
    };
    number.trim().parse::<u64>().ok()?.checked_mul(unit).filter(|m| *m > 0)
}

/// Megabytes a book is likely to need, and how many more for each thread;
/// from measures of books of all kinds, rounded up.
fn need(job: &Job) -> (u64, u64) {
    let size = std::fs::metadata(&job.input).map_or(0, |m| m.len() >> 20);
    let from = job.input.extension().and_then(|e| e.to_str()).and_then(Format::from_extension);
    match (from, job.format) {
        (Some(Format::Pdf | Format::Djvu | Format::Azw4), _) => (90 + 3 * size, 25),
        (_, Format::Pdf) => (60 + (60 * size).min(200), 8),
        (Some(Format::Docx | Format::Doc | Format::Odt | Format::Rtf), _) => (30 + (40 * size).min(200), 5),
        (_, Format::Epub | Format::Kepub) => (20 + (10 * size).min(60), 3),
        _ => (30 + (20 * size).min(80), 3),
    }
}

/// Threads to use, and how many books to take at a time, one group after the
/// other, to stay in the memory there is.
fn fit(needs: &[(u64, u64)], memory: u64, threads: usize) -> (usize, Vec<usize>) {
    let fits = |threads: usize| needs.iter().all(|(book, each)| book + each * threads as u64 <= memory);
    let threads = (1..=threads).rev().find(|t| fits(*t)).unwrap_or(1);
    let mut groups = Vec::new();
    let (mut count, mut books, mut most) = (0, 0, 0);
    for (book, each) in needs {
        let all = books + book + most.max(*each) * threads as u64;
        if count > 0 && (all > memory || count == threads) {
            groups.push(count);
            (count, books, most) = (0, 0, 0);
        }
        count += 1;
        books += book;
        most = most.max(*each);
    }
    groups.push(count);
    (threads, groups)
}

fn run(arguments: &Arguments) -> Result<ExitCode, Problem> {
    let jobs = plan(arguments)?;
    if jobs.is_empty() {
        return Err(Problem(Failure::Input, "no book found to convert".into()));
    }
    let streams = jobs.iter().filter(|j| j.output.as_os_str() == "-").count();
    if streams > 0 && (jobs.len() > 1 || arguments.json) {
        return usage("standard output takes one book, without --json");
    }
    let threads = arguments
        .threads
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    let (threads, groups) = match arguments.max_memory {
        Some(memory) => fit(&jobs.iter().map(need).collect::<Vec<_>>(), memory, threads),
        None => (threads, vec![jobs.len()]),
    };
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .map_err(|e| Problem(Failure::Convert, e.to_string()))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let timestamp = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|t| t.parse().ok()).unwrap_or(now);

    let started = Instant::now();
    let many = jobs.len() > 1;
    let report = |job: &Job, outcome: &Outcome| {
        if arguments.json {
            let line = json_line(job, outcome);
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{line}");
            return;
        }
        let name = job.input.display();
        match &outcome.result {
            Ok(warnings) if !arguments.quiet => {
                if many {
                    eprintln!("ok      {name} ({:.2} s)", outcome.seconds);
                }
                for warning in warnings {
                    let label =
                        if matches!(warning, Warning::Polished { .. }) { "polished" } else { "warning" };
                    eprintln!("{label}: {}{warning}", if many { format!("{name}: ") } else { String::new() });
                }
            }
            Ok(_) => {}
            Err(Problem(_, message)) if many => eprintln!("failed  {name}: {message}"),
            Err(Problem(_, message)) => eprintln!("error: {message}"),
        }
    };
    // Books side by side; each one also uses the threads that are free.
    let mut failed: Vec<Failure> = Vec::new();
    let mut rest = &jobs[..];
    for group in groups {
        let (now, later) = rest.split_at(group);
        rest = later;
        let outcomes: Vec<Option<Failure>> = now
            .par_iter()
            .with_max_len(1)
            .map(|job| {
                let outcome = convert_one(job, arguments, timestamp);
                report(job, &outcome);
                outcome.result.err().map(|p| p.0)
            })
            .collect();
        failed.extend(outcomes.into_iter().flatten());
    }
    if many && !arguments.json && !arguments.quiet {
        let done = jobs.len() - failed.len();
        let failures = if failed.is_empty() { String::new() } else { format!(", {} failed", failed.len()) };
        let tty = std::io::stderr().is_terminal();
        let summary = format!("{done} converted{failures} in {:.2} s", started.elapsed().as_secs_f64());
        eprintln!("{}", if tty { format!("\x1b[1m{summary}\x1b[0m") } else { summary });
    }
    Ok(match failed[..] {
        [] => ExitCode::SUCCESS,
        [only] if !many => ExitCode::from(only as u8),
        _ => ExitCode::from(Failure::Convert as u8),
    })
}

fn main() -> ExitCode {
    let fail = |Problem(kind, message): Problem| {
        eprintln!("error: {message}");
        ExitCode::from(kind as u8)
    };
    match arguments() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(arguments)) => run(&arguments).unwrap_or_else(fail),
        Err(problem) => fail(problem),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn books_wait_for_memory() {
        assert_eq!([megabytes("300M"), megabytes("2 GiB"), megabytes("x")], [Some(300), Some(2048), None]);
        // A big one alone, with as many threads as fit; small ones together.
        let needs = [(150, 25), (30, 3), (30, 3), (30, 3), (30, 3)];
        assert_eq!(fit(&needs, 200, 8), (2, vec![1, 2, 2]));
        assert_eq!(fit(&needs[1..], 100, 8), (8, vec![2, 2]));
        assert_eq!(fit(&needs[..1], 50, 8), (1, vec![1]));
    }

    #[test]
    fn outputs_go_next_to_inputs_or_into_the_folder() {
        let epub = Path::new("books/a/b.pdf");
        assert_eq!(target(epub, None, None, Format::Epub), PathBuf::from("books/a/b.epub"));
        assert_eq!(target(epub, None, Some(Path::new("out")), Format::Azw3), PathBuf::from("out/b.azw3"));
        let inside = Path::new("a/b.pdf");
        assert_eq!(
            target(epub, Some(inside), Some(Path::new("out")), Format::Epub),
            PathBuf::from("out/a/b.epub")
        );
    }

    #[test]
    fn writes_json_strings() {
        let mut out = String::new();
        json_string(&mut out, "a \"b\"\n\u{1}é");
        assert_eq!(out, r#""a \"b\"\n\u0001é""#);
    }

    #[test]
    fn help_lists_every_choice() {
        let help = help();
        assert!(CHOICES.iter().all(|c| help.contains(&format!("--{} ", c.name))));
        assert!(help.lines().all(|l| l.chars().count() <= 80), "{help}");
    }
}
