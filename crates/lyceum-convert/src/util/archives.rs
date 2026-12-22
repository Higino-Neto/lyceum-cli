//! RAR and 7z archives, unpacked into the same [`Archive`] a ZIP gives.
use super::input::Input;
use super::zip::Archive;
use crate::error::Error;
use std::io::{Cursor, Read};

/// Unpacked size of a whole archive.
const MAX_UNPACKED: u64 = 2 << 30;

pub(crate) fn is_rar(head: &[u8]) -> bool {
    head.starts_with(b"Rar!\x1a\x07")
}

pub(crate) fn is_seven_zip(head: &[u8]) -> bool {
    head.starts_with(b"7z\xbc\xaf\x27\x1c")
}

/// An archive of any of the kinds, and the names of the files in it that
/// could not be read.
pub(crate) fn open(input: &Input) -> Result<(Archive, Vec<String>), Error> {
    let head = input.head();
    if is_rar(&head) {
        return rar(input.bytes());
    }
    if is_seven_zip(&head) {
        return seven_zip(input.bytes());
    }
    Ok((Archive::open(input)?, Vec::new()))
}

fn rar(data: &[u8]) -> Result<(Archive, Vec<String>), Error> {
    use rar_reader::{Error as Rar, Limits, Unsupported};
    let mut limits = Limits::default();
    limits.max_total_size = MAX_UNPACKED;
    let mut archive = rar_reader::Archive::with_limits(Cursor::new(data), limits).map_err(|e| match e {
        Rar::Unsupported(Unsupported::EncryptedData | Unsupported::EncryptedHeaders) => Error::Locked,
        _ => Error::Damaged("the RAR archive is incomplete or corrupt"),
    })?;
    let mut files = Vec::new();
    let mut bad = Vec::new();
    let mut unknown = false;
    for index in 0..archive.entries().len() {
        let entry = &archive.entries()[index];
        if !entry.is_file() {
            continue;
        }
        let name = entry.name.replace('\\', "/");
        match archive.extract_to_vec(index) {
            Ok(data) => files.push((name, data)),
            Err(Rar::Unsupported(Unsupported::EncryptedData | Unsupported::EncryptedHeaders)) => {
                return Err(Error::Locked)
            }
            // Old ways of packing that nobody describes in the open.
            Err(Rar::Unsupported(_)) => unknown = true,
            Err(_) => bad.push(name),
        }
    }
    if unknown {
        return Err(Error::Damaged(
            "this RAR archive is packed in an old way that cannot be read; unpack it and make a ZIP (CBZ)",
        ));
    }
    if files.is_empty() {
        return Err(Error::Damaged("nothing in the RAR archive could be read"));
    }
    Ok((Archive::held(files), bad))
}

fn seven_zip(data: &[u8]) -> Result<(Archive, Vec<String>), Error> {
    let broken = |_| Error::Damaged("the 7z archive is incomplete, corrupt or packed in an unknown way");
    let mut reader = sevenz_rust2::ArchiveReader::new(Cursor::new(data), sevenz_rust2::Password::empty())
        .map_err(broken)?;
    let mut files = Vec::new();
    let mut total = 0;
    let result = reader.for_each_entries(|entry, stream| {
        if entry.is_directory() {
            return Ok(true);
        }
        let mut data = Vec::new();
        stream.take(MAX_UNPACKED - total + 1).read_to_end(&mut data)?;
        total += data.len() as u64;
        files.push((entry.name().replace('\\', "/"), data));
        Ok(total <= MAX_UNPACKED)
    });
    if total > MAX_UNPACKED {
        return Err(Error::TooLarge("the archive unpacks to more than 2 GiB"));
    }
    // What came before the damage is still there.
    match result {
        Err(e) if files.is_empty() => Err(broken(e)),
        Err(_) => Ok((Archive::held(files), vec!["the end of the archive".into()])),
        Ok(()) => Ok((Archive::held(files), Vec::new())),
    }
}
