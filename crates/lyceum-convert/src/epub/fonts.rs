//! `META-INF/encryption.xml`: obfuscated fonts are plain again after this;
//! anything else encrypted is DRM.
use crate::error::Error;
use crate::markup::parse_xml;
use crate::util::{encoding, media, path, zip::Archive};
use rustc_hash::FxHashMap;
use sha1::{Digest, Sha1};

#[derive(Clone, Copy)]
pub(super) enum Scheme {
    Idpf,
    Adobe,
}

/// Obfuscated files, by lower-case path.
pub(super) fn obfuscated(archive: &Archive) -> Result<FxHashMap<String, Scheme>, Error> {
    let mut found = FxHashMap::default();
    let Some(file) = archive.read("META-INF/encryption.xml") else { return Ok(found) };
    let Ok(doc) = parse_xml(&encoding::decode(&file.data)) else { return Ok(found) };
    for (block, _) in doc.descendants(0).filter(|(_, e)| doc.name(e) == "EncryptedData") {
        let inner = |name: &str, attribute: &str| {
            let (_, element) = doc.descendants(block).find(|(_, e)| doc.name(e) == name)?;
            doc.attribute(element, attribute)
        };
        let (Some(method), Some(uri)) =
            (inner("EncryptionMethod", "Algorithm"), inner("CipherReference", "URI"))
        else {
            continue;
        };
        let target = path::resolve("", uri).0.to_lowercase();
        let scheme = match method {
            "http://www.idpf.org/2008/embedding" => Scheme::Idpf,
            "http://ns.adobe.com/pdf/enc#RC" => Scheme::Adobe,
            _ if archive.find(&target).is_some() => return Err(Error::Protected),
            _ => continue,
        };
        found.insert(target, scheme);
    }
    Ok(found)
}

/// Undoes the obfuscation with whichever identifier yields a font.
pub(super) fn reveal(data: &mut [u8], scheme: Scheme, identifiers: &[String]) {
    if media::sniff(data).is_some() {
        return;
    }
    for identifier in identifiers {
        let (key, length) = match scheme {
            Scheme::Idpf => {
                let compact: String = identifier.split_ascii_whitespace().collect();
                (Sha1::digest(compact.as_bytes()).to_vec(), 1040)
            }
            Scheme::Adobe => {
                let hex = identifier.trim().trim_start_matches("urn:uuid:").replace('-', "");
                let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
                let Some(key) = (0..32).step_by(2).map(byte).collect::<Option<Vec<u8>>>() else { continue };
                (key, 1024)
            }
        };
        let mix =
            |data: &mut [u8]| data.iter_mut().take(length).zip(key.iter().cycle()).for_each(|(b, k)| *b ^= k);
        mix(data);
        if media::sniff(data).is_some() {
            return;
        }
        mix(data);
    }
}
