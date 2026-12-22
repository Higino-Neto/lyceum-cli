//! The formats, and how to tell them apart.
//!
//! To add a format: give it a variant here, a module with `read` and/or
//! `write`, and an arm in [`read`] or [`write`]. Nothing else knows about it.
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::archives;
use crate::util::input::Input;
use crate::util::zip::{self, Archive, Packed};
use crate::{
    chm, comic, doc, docbook, docx, epub, fb2, html, kf8, kfx, mobi, odt, pdf, rtf, text, Conversion,
    Finished, Options,
};
use std::fmt;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Epub,
    /// Kindle's KF8.
    Azw3,
    Pdf,
    /// One web page.
    Html,
    /// A ZIP of a web page with its pictures and metadata.
    Htmlz,
    /// Plain text.
    Txt,
    Markdown,
    /// FictionBook.
    Fb2,
    /// FictionBook in a ZIP.
    Fbz,
    /// EPUB for Kobo readers.
    Kepub,
    /// The older Kindle format, and PalmDoc text.
    Mobi,
    /// A comic: a ZIP of pictures.
    Cbz,
    /// A Word document.
    Docx,
    /// A Word document of before 2007.
    Doc,
    /// An OpenDocument text.
    Odt,
    /// Rich Text Format.
    Rtf,
    /// A comic in a RAR archive.
    Cbr,
    /// A comic in a 7z archive.
    Cb7,
    /// Several comics in a ZIP.
    Cbc,
    /// A PDF in a Kindle file.
    Azw4,
    /// A package document (OPF) with its files around it, outside any
    /// archive. Written as a ZIP of the folder, to be unpacked.
    Oeb,
    /// Text in a ZIP, with its pictures and metadata.
    Txtz,
    Textile,
    /// reStructuredText.
    Rst,
    Asciidoc,
    Org,
    /// A Jupyter notebook.
    Ipynb,
    Docbook,
    /// A web page saved with its files in one.
    Mhtml,
    /// Microsoft's compiled help.
    Chm,
    /// Scanned pages, with the text recognised on them.
    Djvu,
    /// The newer Kindle format.
    Kfx,
    /// The Psion's packed text.
    Tcr,
    /// Palm databases: eReader, zTXT and PalmDoc.
    Pdb,
    /// The markup of eReader.
    Pml,
    /// PML and its pictures in a ZIP.
    Pmlz,
    /// The Rocket eBook's.
    Rb,
    /// The Shanda Bambook's.
    Snb,
    /// Sony's, before EPUB.
    Lrf,
    /// Microsoft Reader's.
    Lit,
}

impl Format {
    pub const ALL: [Format; 40] = [
        Format::Epub,
        Format::Kepub,
        Format::Azw3,
        Format::Mobi,
        Format::Pdf,
        Format::Html,
        Format::Htmlz,
        Format::Txt,
        Format::Markdown,
        Format::Fb2,
        Format::Fbz,
        Format::Cbz,
        Format::Docx,
        Format::Doc,
        Format::Odt,
        Format::Rtf,
        Format::Cbr,
        Format::Cb7,
        Format::Cbc,
        Format::Azw4,
        Format::Oeb,
        Format::Txtz,
        Format::Textile,
        Format::Rst,
        Format::Asciidoc,
        Format::Org,
        Format::Ipynb,
        Format::Docbook,
        Format::Mhtml,
        Format::Chm,
        Format::Djvu,
        Format::Kfx,
        Format::Tcr,
        Format::Pdb,
        Format::Pml,
        Format::Pmlz,
        Format::Rb,
        Format::Snb,
        Format::Lrf,
        Format::Lit,
    ];

    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        self.extensions()[0]
    }

    /// Every extension files of this format have, the usual one first.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Epub => &["epub"],
            Format::Azw3 => &["azw3"],
            Format::Mobi => &["mobi", "azw", "prc"],
            Format::Cbz => &["cbz"],
            Format::Docx => &["docx", "docm", "dotx"],
            Format::Doc => &["doc", "dot"],
            Format::Odt => &["odt", "ott"],
            Format::Rtf => &["rtf"],
            Format::Pdf => &["pdf"],
            Format::Html => &["html", "htm", "xhtml"],
            Format::Htmlz => &["htmlz"],
            Format::Txt => &["txt", "text"],
            Format::Markdown => &["md", "markdown"],
            Format::Fb2 => &["fb2"],
            Format::Fbz => &["fbz", "fb2.zip"],
            Format::Kepub => &["kepub.epub", "kepub"],
            Format::Cbr => &["cbr"],
            Format::Cb7 => &["cb7"],
            Format::Cbc => &["cbc"],
            Format::Azw4 => &["azw4"],
            Format::Oeb => &["oeb", "opf"],
            Format::Txtz => &["txtz"],
            Format::Textile => &["textile"],
            Format::Rst => &["rst", "rest"],
            Format::Asciidoc => &["adoc", "asciidoc", "asc"],
            Format::Org => &["org"],
            Format::Ipynb => &["ipynb"],
            Format::Docbook => &["docbook", "dbk"],
            Format::Mhtml => &["mhtml", "mht"],
            Format::Chm => &["chm"],
            Format::Djvu => &["djvu", "djv"],
            Format::Kfx => &["kfx", "kfx-zip", "azw8"],
            Format::Tcr => &["tcr"],
            Format::Pdb => &["pdb"],
            Format::Pml => &["pml"],
            Format::Pmlz => &["pmlz"],
            Format::Rb => &["rb"],
            Format::Snb => &["snb"],
            Format::Lrf => &["lrf", "lrx"],
            Format::Lit => &["lit"],
        }
    }

    pub fn from_extension(extension: &str) -> Option<Format> {
        let extension = extension.trim_start_matches('.');
        Format::ALL.into_iter().find(|f| f.extensions().iter().any(|e| e.eq_ignore_ascii_case(extension)))
    }

    /// The format a file's name says, double extensions like `.kepub.epub`
    /// included.
    pub fn from_name(name: &str) -> Option<Format> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".kepub.epub") {
            return Some(Format::Kepub);
        }
        if lower.ends_with(".fb2.zip") {
            return Some(Format::Fb2);
        }
        Format::from_extension(lower.rsplit_once('.')?.1)
    }

    /// Text that nothing marks as something else: any words pass for it.
    pub(crate) fn is_text(self) -> bool {
        self.text_kind().is_some()
    }

    fn text_kind(self) -> Option<text::Kind> {
        Some(match self {
            Format::Txt | Format::Txtz => text::Kind::Plain,
            Format::Markdown => text::Kind::Markdown,
            Format::Textile => text::Kind::Textile,
            Format::Rst => text::Kind::Rst,
            Format::Asciidoc => text::Kind::Asciidoc,
            Format::Org => text::Kind::Org,
            Format::Ipynb => text::Kind::Notebook,
            _ => return None,
        })
    }

    /// Whether its files are text that a person could have written or cut by hand.
    pub(crate) fn is_markup(self) -> bool {
        matches!(self, Format::Fb2 | Format::Rtf | Format::Docbook | Format::Oeb | Format::Pml)
    }

    /// Recognises a file by its bytes; names lie.
    pub fn detect(data: &[u8]) -> Option<Format> {
        Format::detect_input(&Input::memory(data))
    }

    pub(crate) fn detect_input(input: &Input) -> Option<Format> {
        let data = &input.head()[..];
        if archives::is_rar(data) {
            return Some(Format::Cbr);
        }
        if archives::is_seven_zip(data) {
            return Some(Format::Cb7);
        }
        if mobi::is_palm_book(data) {
            if mobi::replica(input.bytes()).is_some() {
                return Some(Format::Azw4);
            }
            return Some(if mobi::has_kf8(input.bytes()) { Format::Azw3 } else { Format::Mobi });
        }
        if data.starts_with(b"ITSF") {
            return Some(Format::Chm);
        }
        if data.starts_with(doc::cfb::MAGIC) {
            if doc::is_locked_docx(input.bytes()) {
                return Some(Format::Docx);
            }
            return doc::is_doc(input.bytes()).then_some(Format::Doc);
        }
        if pdf::djvu::is_djvu(data) {
            return Some(Format::Djvu);
        }
        #[cfg(feature = "old-formats")]
        if let Some(format) = crate::old::detect(data) {
            return Some(format);
        }
        if kfx::is_kfx(data) {
            return Some(Format::Kfx);
        }
        if rtf::is_rtf(data) {
            return Some(Format::Rtf);
        }
        // Some programs write a few bytes before the header.
        if memchr::memmem::find(&data[..data.len().min(1024)], b"%PDF-").is_some() {
            return Some(Format::Pdf);
        }
        if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
            return match Archive::open(input) {
                Ok(archive) => zipped(&archive),
                // A broken archive: reading it will tell what is wrong.
                Err(_) => Some(Format::Epub),
            };
        }
        let head = text::head(data);
        if head.is_empty() && !data.is_empty() {
            return None;
        }
        let lower = head.trim_start().to_ascii_lowercase();
        if lower.starts_with("<?xml") && lower.contains("<fictionbook") {
            return Some(Format::Fb2);
        }
        let markup =
            lower.starts_with("<!doctype html") || lower.starts_with("<html") || lower.starts_with("<?xml");
        if markup && (lower.contains("<html") || lower.contains("<body")) {
            return Some(Format::Html);
        }
        if html::mhtml::is_mhtml(&head) {
            return Some(Format::Mhtml);
        }
        if lower.starts_with('<') {
            if docbook::is_docbook(&head) {
                return Some(Format::Docbook);
            }
            if lower.contains("<package") && lower.contains("idpf.org/2007/opf") {
                return Some(Format::Oeb);
            }
        }
        if lower.starts_with('{') && (head.contains("\"cell_type\"") || head.contains("\"nbformat\"")) {
            return Some(Format::Ipynb);
        }
        Some(match text::Kind::guess(&head) {
            text::Kind::Plain | text::Kind::Notebook => Format::Txt,
            text::Kind::Markdown => Format::Markdown,
            text::Kind::Textile => Format::Textile,
            text::Kind::Rst => Format::Rst,
            text::Kind::Asciidoc => Format::Asciidoc,
            text::Kind::Org => Format::Org,
        })
    }

    pub fn can_read(self) -> bool {
        !matches!(self, Format::Kepub) && (cfg!(feature = "old-formats") || !self.is_old())
    }

    /// Of devices and programs no longer made.
    fn is_old(self) -> bool {
        matches!(
            self,
            Format::Tcr
                | Format::Pdb
                | Format::Pml
                | Format::Pmlz
                | Format::Rb
                | Format::Snb
                | Format::Lrf
                | Format::Lit
        )
    }

    pub fn can_write(self) -> bool {
        matches!(
            self,
            Format::Epub
                | Format::Kepub
                | Format::Azw3
                | Format::Pdf
                | Format::Html
                | Format::Htmlz
                | Format::Txt
                | Format::Markdown
                | Format::Fb2
                | Format::Fbz
                | Format::Docx
                | Format::Mobi
                | Format::Kfx
                | Format::Odt
                | Format::Rtf
                | Format::Cbz
                | Format::Oeb
                | Format::Txtz
        ) || self.is_old() && cfg!(feature = "old-formats")
    }
}

/// What a ZIP holds.
fn zipped(archive: &Archive) -> Option<Format> {
    if archive.find("META-INF/container.xml").is_some() {
        return Some(Format::Epub);
    }
    if odt::is_odt(archive) {
        return Some(Format::Odt);
    }
    let names: Vec<String> = archive.names().map(str::to_ascii_lowercase).collect();
    if names.iter().any(|n| n.ends_with(".fb2")) {
        return Some(Format::Fbz);
    }
    if docx::is_docx(&names) {
        return Some(Format::Docx);
    }
    if comic::is_collection(&names) {
        return Some(Format::Cbc);
    }
    if kfx::is_bundle(&names) {
        return Some(Format::Kfx);
    }
    let named = |name: &str| names.iter().any(|n| n == name);
    if named("index.txt") || named("index.md") || named("index.textile") {
        return Some(Format::Txtz);
    }
    if names.iter().any(|n| n.ends_with(".pml")) {
        return Some(Format::Pmlz);
    }
    if comic::is_comic(&names) {
        return Some(Format::Cbz);
    }
    if names.iter().any(|n| n.ends_with(".html") || n.ends_with(".htm") || n.ends_with(".xhtml")) {
        return Some(Format::Htmlz);
    }
    // An EPUB that lost its container file.
    if names.iter().any(|n| n.ends_with(".opf")) {
        return Some(Format::Epub);
    }
    // Plain text, as many libraries of old books hand it out.
    let text = |n: &String| n.ends_with(".txt") || n.ends_with(".md") || n.ends_with(".markdown");
    names.iter().any(text).then_some(Format::Txt)
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Format::Epub => "EPUB",
            Format::Azw3 => "AZW3",
            Format::Pdf => "PDF",
            Format::Html => "HTML",
            Format::Htmlz => "HTMLZ",
            Format::Txt => "TXT",
            Format::Markdown => "Markdown",
            Format::Fb2 => "FB2",
            Format::Fbz => "FBZ",
            Format::Kepub => "KEPUB",
            Format::Mobi => "MOBI",
            Format::Cbz => "CBZ",
            Format::Docx => "DOCX",
            Format::Doc => "DOC",
            Format::Odt => "ODT",
            Format::Rtf => "RTF",
            Format::Cbr => "CBR",
            Format::Cb7 => "CB7",
            Format::Cbc => "CBC",
            Format::Azw4 => "AZW4",
            Format::Oeb => "OEB folder",
            Format::Txtz => "TXTZ",
            Format::Textile => "Textile",
            Format::Rst => "reStructuredText",
            Format::Asciidoc => "AsciiDoc",
            Format::Org => "Org",
            Format::Ipynb => "Jupyter",
            Format::Docbook => "DocBook",
            Format::Mhtml => "MHTML",
            Format::Chm => "CHM",
            Format::Djvu => "DjVu",
            Format::Kfx => "KFX",
            Format::Tcr => "TCR",
            Format::Pdb => "PDB",
            Format::Pml => "PML",
            Format::Pmlz => "PMLZ",
            Format::Rb => "RB",
            Format::Snb => "SNB",
            Format::Lrf => "LRF",
            Format::Lit => "LIT",
        })
    }
}

/// The pages of a book that is a print already, as a PDF.
pub(crate) fn printed(input: &Input) -> Result<Option<Vec<u8>>, Error> {
    match Format::detect_input(input) {
        Some(Format::Azw4) => Ok(mobi::replica(input.bytes()).map(<[u8]>::to_vec)),
        Some(Format::Djvu) => pdf::djvu::printed(input.bytes()).map(Some),
        _ => Ok(None),
    }
}

pub(crate) fn read(format: Format, input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    if let Some(kind) = format.text_kind() {
        return text::read(input, kind, warnings);
    }
    match format {
        Format::Epub | Format::Oeb => epub::read(input, warnings),
        Format::Pdf => pdf::read(input, warnings),
        Format::Html | Format::Htmlz => html::read(input, warnings),
        Format::Mhtml => html::mhtml::read(input.bytes(), warnings),
        Format::Chm => chm::read(input.bytes(), warnings),
        Format::Djvu => pdf::djvu::read(input.bytes(), warnings),
        Format::Kfx => kfx::read(input, warnings),
        #[cfg(feature = "old-formats")]
        old if old.is_old() => crate::old::read(old, input, warnings),
        Format::Docbook => docbook::read(input, warnings),
        Format::Azw4 => {
            let pdf = mobi::replica(input.bytes()).ok_or(Error::Damaged("the file holds no PDF"))?;
            pdf::read(&Input::memory(pdf), warnings)
        }
        Format::Fb2 | Format::Fbz => fb2::read(input, warnings),
        // A KEPUB is an EPUB; the detection says so.
        Format::Kepub => epub::read(input, warnings),
        Format::Azw3 | Format::Mobi => mobi::read(input.bytes(), warnings),
        Format::Cbz | Format::Cbr | Format::Cb7 => comic::read(input, warnings),
        Format::Cbc => comic::read_collection(input, warnings),
        Format::Docx => docx::read(input, warnings),
        Format::Doc => doc::read(input.bytes(), warnings),
        Format::Odt => odt::read(input, warnings),
        Format::Rtf => rtf::read(input.bytes(), warnings),
        _ => Err(Error::Unsupported { format, writing: false }),
    }
}

pub(crate) fn write(
    format: Format,
    book: &Book,
    options: &Options,
    out: &mut dyn Write,
) -> Result<Finished, Error> {
    let time = options.timestamp;
    match format {
        Format::Azw3 => return kf8::write(book, options, out),
        Format::Mobi => kf8::mobi6::write(book, time, out)?,
        Format::Pdf => {
            let Conversion { data, sidecars, warnings } = pdf::write(book, options)?;
            out.write_all(&data).map_err(Error::output)?;
            return Ok(Finished { sidecars, warnings });
        }
        Format::Epub if options.epub_2 => epub::write_old(book, time, out)?,
        Format::Epub => epub::write(book, time, epub::Flavour::Standard, out)?,
        Format::Oeb => epub::write(book, time, epub::Flavour::Loose, out)?,
        Format::Cbz => {
            let mut warnings = Vec::new();
            comic::write::write(book, out, &mut warnings)?;
            return Ok(Finished { warnings, ..Finished::default() });
        }
        Format::Txtz => {
            let mut files = vec![
                Packed::deflated("index.txt", text::write::write(book, text::write::Flavour::Plain)),
                Packed::deflated("metadata.opf", epub::metadata_opf(book, time)),
            ];
            let cover = book.cover.as_deref().and_then(|c| book.resources.iter().find(|r| r.path == c));
            files.extend(cover.map(|c| Packed::stored(&c.path, c.data.clone())));
            zip::write(&files, out)?;
        }
        Format::Kepub => epub::write(book, time, epub::Flavour::Kobo, out)?,
        Format::Html => html::write::write(book, html::write::Packing::Single, time, out)?,
        Format::Htmlz => html::write::write(book, html::write::Packing::Zipped, time, out)?,
        Format::Kfx => kfx::write::write(book, out)?,
        Format::Docx => docx::write::write(book, time, out)?,
        Format::Odt => odt::write::write(book, time, out)?,
        Format::Rtf => rtf::write::write(book, out)?,
        Format::Txt => plain(&text::write::write(book, text::write::Flavour::Plain), out)?,
        Format::Markdown => plain(&text::write::write(book, text::write::Flavour::Markdown), out)?,
        Format::Fb2 => plain(&fb2::write::write(book), out)?,
        Format::Fbz => {
            let file = Packed::deflated(format!("{}.fb2", file_stem(book)), fb2::write::write(book));
            zip::write(&[file], out)?;
        }
        #[cfg(feature = "old-formats")]
        old if old.is_old() => crate::old::write(old, book, time, out)?,
        _ => return Err(Error::Unsupported { format, writing: true }),
    }
    Ok(Finished::default())
}

fn plain(data: &[u8], out: &mut dyn Write) -> Result<(), Error> {
    out.write_all(data).map_err(Error::output)
}

/// The title, in letters any system takes in a name.
fn file_stem(book: &Book) -> String {
    let title = &book.metadata.title;
    let stem: String = title.chars().filter(|c| c.is_alphanumeric() || *c == ' ').take(60).collect();
    let stem = stem.trim();
    if stem.is_empty() {
        "book".into()
    } else {
        stem.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_text_formats_apart() {
        assert_eq!(Format::detect(b"<!DOCTYPE html><html><body>x</body></html>"), Some(Format::Html));
        assert_eq!(Format::detect(b"\xef\xbb\xbf  <html lang=en>"), Some(Format::Html));
        let fb2 =
            b"<?xml version=\"1.0\"?><FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\">";
        assert_eq!(Format::detect(fb2), Some(Format::Fb2));
        assert_eq!(
            Format::detect(b"# Title\n\nSome *text* and a [link](x.html).\n\n## Two\n"),
            Some(Format::Markdown)
        );
        assert_eq!(Format::detect(b"CHAPTER I\n\nIt was a dark and stormy night."), Some(Format::Txt));
        assert_eq!(Format::detect(b"\x00\x01\x02\x03binary\x00\x00"), None);
        assert_eq!(Format::from_extension("HTM"), Some(Format::Html));
    }
}
