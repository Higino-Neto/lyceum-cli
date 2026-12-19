//! Pilot converter: `lyceum-convert-pilot convert BOOK.epub OUT.{azw3,txt}`.
mod cover;
mod css;
mod epub;
mod images;
mod kf8;
mod lcm;
mod text;
mod txt;
mod xml;
mod zip;

use std::path::Path;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [command, input, output] = args.as_slice() else { return Err("usage: lyceum-convert-pilot convert BOOK.epub OUT.{azw3,txt}".into()) };
    if command != "convert" {
        return Err(format!("unknown command {command}"));
    }
    let (input, output) = (Path::new(input), Path::new(output));
    let timing = std::env::var_os("LYCEUM_TIMING").is_some();
    let start = std::time::Instant::now();
    let step = |name: &str| {
        if timing {
            eprintln!("{:8.1} ms  {name}", start.elapsed().as_secs_f64() * 1000.0);
        }
    };
    if std::env::var_os("RAYON_NUM_THREADS").is_none() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().map_err(|e| e.to_string())?;
    }
    let data = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let stem = input.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
    let kind = output.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let route = std::env::var("ROUTE").unwrap_or_default();
    let is_lcm = input.extension().is_some_and(|e| e == "lcm");
    let mut book = if is_lcm { lcm::read(&data) } else { epub::read(&data, &stem, kind != "txt")? };
    drop(data);
    step("read");
    if kind == "lcm" {
        let level = std::env::var("LEVEL").ok().and_then(|l| l.parse().ok()).unwrap_or(3);
        std::fs::write(output, lcm::write(&book, level)).map_err(|e| e.to_string())?;
        step("lcm written");
        return Ok(());
    }
    if route == "memory" {
        use rayon::prelude::*;
        book.chapters = book.chapters.par_iter().map(|c| lcm::decode(&lcm::encode(c))).collect();
        step("model round trip");
    }
    if route == "file" {
        let tmp = output.with_extension("lcm");
        std::fs::write(&tmp, lcm::write(&book, 3)).map_err(|e| e.to_string())?;
        step("lcm written");
        book = lcm::read(&std::fs::read(&tmp).map_err(|e| e.to_string())?);
        step("lcm read");
    }
    let mut warnings = std::mem::take(&mut book.warnings);
    // Written next to the destination and renamed, so a failure leaves no half file.
    let write = |path: &Path, bytes: &[u8]| {
        let partial = path.with_extension("partial");
        std::fs::write(&partial, bytes).and_then(|_| std::fs::rename(&partial, path)).map_err(|e| format!("{}: {e}", path.display()))
    };
    match kind.as_str() {
        "txt" => write(output, &txt::build(&book))?,
        "azw3" => {
            images::prepare_all(&mut book);
            warnings.append(&mut book.warnings);
            step("images");
            let built = kf8::build(book)?;
            step("build");
            warnings.extend(built.warnings);
            write(output, &built.azw3)?;
            let sidecar = output.with_extension("apnx");
            match built.apnx {
                Some(apnx) => write(&sidecar, &apnx)?,
                None => drop(std::fs::remove_file(&sidecar)),
            }
        }
        other => return Err(format!("unsupported output format {other:?}")),
    }
    step("written");
    warnings.iter().for_each(|w| eprintln!("warning: {w}"));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
