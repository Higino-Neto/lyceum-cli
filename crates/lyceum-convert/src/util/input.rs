//! The file being read, and pieces of it that stay where they are until needed.
//!
//! Pictures are most of a book's bytes and most conversions leave them alone, so
//! a [`Blob`] can point into the source file instead of holding a copy.
use flate2::{Decompress, FlushDecompress, Status};
use std::borrow::Cow;
use std::fmt;
use std::fs::File;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Where a book comes from: memory, or an open file read as it is needed.
pub(crate) struct Input<'a> {
    kind: Kind<'a>,
    whole: OnceLock<Arc<Vec<u8>>>,
    /// The files next to it, when there is a way to them.
    pub nearby: Option<Nearby>,
}

/// The way to the files a page or a package names: pictures, styles, other pages.
#[derive(Clone)]
pub struct Nearby {
    /// The name of the file being read, without its folder.
    pub name: String,
    /// Gives a file by its path from the folder of the one being read. It
    /// decides what may be read: a page can name any path at all.
    pub open: Arc<Opener>,
}

/// Gives a file by its path.
pub type Opener = dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync;

impl fmt::Debug for Nearby {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Nearby({:?})", self.name)
    }
}

enum Kind<'a> {
    Memory(&'a [u8]),
    File(Arc<OpenFile>),
}

pub(crate) struct OpenFile {
    file: File,
    len: usize,
    /// A read failed after the file was opened: a drive taken out, say.
    failed: AtomicBool,
}

impl OpenFile {
    fn read(&self, range: Range<usize>) -> Option<Vec<u8>> {
        if range.start > range.end || range.end > self.len {
            return None;
        }
        let mut data = vec![0; range.len()];
        if read_at(&self.file, &mut data, range.start as u64).is_err() {
            self.failed.store(true, Ordering::Relaxed);
            return None;
        }
        Some(data)
    }
}

#[cfg(unix)]
fn read_at(file: &File, data: &mut [u8], at: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, data, at)
}

#[cfg(windows)]
fn read_at(file: &File, mut data: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !data.is_empty() {
        let count = std::os::windows::fs::FileExt::seek_read(file, data, at)?;
        if count == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        data = &mut data[count..];
        at += count as u64;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn read_at(_: &File, _: &mut [u8], _: u64) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

impl<'a> Input<'a> {
    pub fn memory(data: &'a [u8]) -> Self {
        Input { kind: Kind::Memory(data), whole: OnceLock::new(), nearby: None }
    }

    pub fn file(file: File) -> std::io::Result<Input<'static>> {
        let len = usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX);
        let open = OpenFile { file, len, failed: AtomicBool::new(false) };
        Ok(Input { kind: Kind::File(Arc::new(open)), whole: OnceLock::new(), nearby: None })
    }

    /// The first bytes, enough to recognise a format.
    pub fn head(&self) -> Cow<'_, [u8]> {
        const HEAD: usize = 64 * 1024;
        match &self.kind {
            Kind::Memory(data) => Cow::Borrowed(&data[..data.len().min(HEAD)]),
            Kind::File(file) => Cow::Owned(file.read(0..file.len.min(HEAD)).unwrap_or_default()),
        }
    }

    /// All of it, read once.
    pub fn bytes(&self) -> &[u8] {
        match &self.kind {
            Kind::Memory(data) => data,
            Kind::File(_) => self.shared(),
        }
    }

    fn shared(&self) -> &Arc<Vec<u8>> {
        self.whole.get_or_init(|| {
            Arc::new(match &self.kind {
                Kind::Memory(data) => data.to_vec(),
                Kind::File(file) => file.read(0..file.len).unwrap_or_default(),
            })
        })
    }

    /// Something that gives pieces of it, and outlives it.
    pub fn origin(&self) -> Origin {
        match &self.kind {
            Kind::Memory(_) => Origin::Memory(self.shared().clone()),
            Kind::File(file) => Origin::File(file.clone()),
        }
    }

    /// All of it, for those who keep it.
    pub fn keep(&self) -> Arc<Vec<u8>> {
        self.shared().clone()
    }

    /// Lets go of what was read whole.
    pub fn close(self) -> Self {
        Input { whole: OnceLock::new(), ..self }
    }

    /// Whether some piece could not be read, which leaves holes in the book.
    pub fn failed(&self) -> bool {
        matches!(&self.kind, Kind::File(file) if file.failed.load(Ordering::Relaxed))
    }
}

#[derive(Clone)]
pub(crate) enum Origin {
    Memory(Arc<Vec<u8>>),
    File(Arc<OpenFile>),
}

impl Origin {
    pub fn len(&self) -> usize {
        match self {
            Origin::Memory(data) => data.len(),
            Origin::File(file) => file.len,
        }
    }

    pub fn piece(&self, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        match self {
            Origin::Memory(data) => data.get(range).map(Cow::Borrowed),
            Origin::File(file) => file.read(range).map(Cow::Owned),
        }
    }
}

/// A file inside a ZIP archive, as it lies there.
#[derive(Clone)]
pub(crate) struct Zipped {
    pub origin: Origin,
    /// Where its packed bytes start.
    pub start: usize,
    pub packed: usize,
    pub size: usize,
    pub crc: u32,
    /// 0 as it is, 8 deflated.
    pub method: u16,
}

impl Zipped {
    pub fn raw(&self) -> Option<Cow<'_, [u8]>> {
        self.origin.piece(self.start..self.start.checked_add(self.packed)?)
    }

    /// Unpacked, as far as it goes; `None` for nothing.
    pub fn unpack(&self) -> Option<Cow<'_, [u8]>> {
        let raw = self.raw()?;
        if self.method == 0 {
            return Some(raw);
        }
        let mut out = Vec::with_capacity(self.size + 1);
        // An error leaves in `out` what came before it, and the checksum reports it.
        let _ = Decompress::new(false).decompress_vec(&raw, &mut out, FlushDecompress::Finish);
        (!out.is_empty() || self.size == 0).then_some(Cow::Owned(out))
    }

    /// Goes through it without keeping it: its first bytes when it is whole.
    pub fn check(&self) -> Option<Vec<u8>> {
        const HEAD: usize = 4096;
        const STEP: usize = 64 * 1024;
        let mut crc = crc32fast::Hasher::new();
        let mut head = Vec::new();
        let mut size = 0;
        let mut take = |data: &[u8]| {
            crc.update(data);
            size += data.len();
            if head.len() < HEAD {
                head.extend_from_slice(&data[..data.len().min(HEAD - head.len())]);
            }
        };
        let end = self.start.checked_add(self.packed)?;
        let mut unpacker = Decompress::new(false);
        let mut out = Vec::with_capacity(if self.method == 0 { 0 } else { STEP });
        let mut at = self.start;
        let mut done = self.method == 0;
        while at < end {
            let piece = self.origin.piece(at..end.min(at + STEP))?;
            at += piece.len();
            if self.method == 0 {
                take(&piece);
                continue;
            }
            let mut rest = &piece[..];
            loop {
                out.clear();
                let before = unpacker.total_in();
                let status = unpacker.decompress_vec(rest, &mut out, FlushDecompress::None).ok()?;
                let read = (unpacker.total_in() - before) as usize;
                rest = &rest[read..];
                take(&out);
                if status == Status::StreamEnd {
                    done = true;
                    break;
                }
                if read == 0 && out.is_empty() || rest.is_empty() && out.len() < out.capacity() {
                    break;
                }
            }
            if done {
                break;
            }
        }
        (done && size == self.size && crc.finalize() == self.crc).then_some(head)
    }
}

/// The bytes of a file in a book. Copies share them.
#[derive(Clone)]
pub struct Blob(Bytes);

#[derive(Clone)]
enum Bytes {
    Held(Arc<Vec<u8>>),
    /// Still in the archive the book came from, and known to be whole there.
    Zipped(Box<Zipped>),
}

impl Blob {
    pub(crate) fn zipped(file: Zipped) -> Self {
        Blob(Bytes::Zipped(Box::new(file)))
    }

    pub(crate) fn as_zipped(&self) -> Option<&Zipped> {
        match &self.0 {
            Bytes::Held(_) => None,
            Bytes::Zipped(file) => Some(file),
        }
    }

    /// The bytes, unpacked if they are still in the source file. Keep the
    /// result rather than calling this twice.
    pub fn bytes(&self) -> Cow<'_, [u8]> {
        match &self.0 {
            Bytes::Held(data) => Cow::Borrowed(data),
            Bytes::Zipped(file) => file.unpack().unwrap_or_default(),
        }
    }

    /// The bytes as one shared piece, for those who keep them.
    pub(crate) fn shared(&self) -> Arc<Vec<u8>> {
        match &self.0 {
            Bytes::Held(data) => data.clone(),
            Bytes::Zipped(_) => Arc::new(self.bytes().into_owned()),
        }
    }

    /// As text, bad letters replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes()).into_owned()
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Bytes::Held(data) => data.len(),
            Bytes::Zipped(file) => file.size,
        }
    }

    /// About how much memory it takes to go through it once: nothing to speak
    /// of when it can be copied packed as it is.
    pub(crate) fn weight(&self) -> usize {
        if self.as_zipped().is_some() {
            0
        } else {
            self.len()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for Blob {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl From<Vec<u8>> for Blob {
    fn from(data: Vec<u8>) -> Self {
        Blob(Bytes::Held(Arc::new(data)))
    }
}

impl From<String> for Blob {
    fn from(text: String) -> Self {
        text.into_bytes().into()
    }
}

impl From<&[u8]> for Blob {
    fn from(data: &[u8]) -> Self {
        data.to_vec().into()
    }
}

impl PartialEq for Blob {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.bytes() == other.bytes()
    }
}

impl fmt::Debug for Blob {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} bytes", self.len())
    }
}
