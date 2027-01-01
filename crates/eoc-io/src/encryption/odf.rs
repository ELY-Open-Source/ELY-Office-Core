use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::num::NonZeroUsize;

use odf_crypto::{
    Argon2Params, BadParameter, Checksum, Cipher, Classification, DecryptError, DecryptLimits,
    EncryptError, EntryEncryption, Kdf, Mode, StartKeyAlg,
};
use roxmltree::Node;
use zeroize::Zeroizing;
use zip::{CompressionMethod, ZipArchive};

use crate::odf::{CONTENT, INDEX, MANIFEST, MIME, manifest_entry};
use crate::parts::{tail, validate_entry};
use crate::{Error, MAX_EXPANDED_BYTES, MAX_PACKAGE_BYTES, Result, xml};

#[cfg(test)]
mod tests;

const PAYLOAD: &str = "encrypted-package";
const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const MAX_MANIFEST: usize = 8 * 1024 * 1024;
const MAX_ROWS: usize = 4096;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn limits() -> DecryptLimits {
    DecryptLimits::default()
        .with_max_output_bytes(MAX_PACKAGE_BYTES as u64)
        .with_argon2_max_m_kib((MAX_EXPANDED_BYTES / 1024) as u32)
}

struct Member {
    size: usize,
    stored: bool,
}

struct Package {
    files: BTreeMap<String, Member>,
    expanded: usize,
    mime: String,
    manifest: String,
}

fn text(zip: &mut Archive<'_>, path: &str, limit: usize) -> Result<String> {
    let file = zip.by_name(path)?;
    let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
    if size > limit {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size + 1)
        .map_err(|_| Error::Limit)?;
    file.take((size + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Integrity)?;
    if bytes.len() != size {
        return Err(Error::Integrity);
    }
    String::from_utf8(bytes).map_err(|_| Error::Unsupported)
}

fn package(data: &[u8], outer: bool) -> Result<Package> {
    if data.len() > MAX_PACKAGE_BYTES {
        return Err(Error::Limit);
    }
    let mut zip = ZipArchive::new(Cursor::new(data))?;
    if zip.len() > usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    zip.validate_header_consistency()?;
    tail::check_bytes(data, zip.comment(), zip.central_directory_start())
        .map_err(|_| Error::InvalidPackage)?;
    // The library regenerates the envelope. Only the inner ZIP preserves comments.
    if outer && !zip.comment().is_empty() {
        return Err(Error::Unsupported);
    }
    let mut files = BTreeMap::new();
    let mut remaining = MAX_PACKAGE_BYTES;
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index)?;
        let name = validate_entry(&file)?;
        if outer
            && (!file.comment_raw().is_empty()
                || file.extra_data().is_some_and(|bytes| !bytes.is_empty()))
        {
            return Err(Error::Unsupported);
        }
        let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
        remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
        let stored = file.compression() == CompressionMethod::Stored;
        if stored && file.compressed_size() != file.size() {
            return Err(Error::InvalidPackage);
        }
        if files.insert(name.into(), Member { size, stored }).is_some() {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(Package {
        files,
        expanded: MAX_PACKAGE_BYTES - remaining,
        mime: text(&mut zip, MIME, 1024)?,
        manifest: text(&mut zip, INDEX, MAX_MANIFEST)?,
    })
}

fn plain_mime(data: &[u8]) -> Result<String> {
    let plain = package(data, false)?;
    let doc = xml::parse(&plain.manifest)?;
    let root = doc.root_element();
    if !root.has_tag_name((MANIFEST, "manifest"))
        || !plain.files.contains_key(CONTENT)
        || plain.files.contains_key(PAYLOAD)
        || root.descendants().any(|node| {
            matches!(node.tag_name().name(), "encryption-data" | "encrypted-key")
                || node.attribute((MANIFEST, "full-path")) == Some(PAYLOAD)
        })
    {
        return Err(Error::Unsupported);
    }
    if manifest_entry(root, "/")?.attribute((MANIFEST, "media-type")) != Some(plain.mime.as_str()) {
        return Err(Error::Integrity);
    }
    Ok(plain.mime)
}

struct Whole {
    params: Argon2Params,
    size: usize,
    salt: Vec<u8>,
    iv: Vec<u8>,
}

struct Profile {
    mime: String,
    whole: Option<Whole>,
}

fn field<'a, 's>(parent: Node<'a, 's>, name: &str, attributes: usize) -> Result<Node<'a, 's>> {
    parent
        .children()
        .find(|node| node.has_tag_name((MANIFEST, name)) && node.attributes().len() == attributes)
        .ok_or(Error::Unsupported)
}

fn whole(root: Node<'_, '_>, package: &Package, row: &EntryEncryption) -> Result<Whole> {
    let Kdf::Argon2id { t, m, p, ref salt } = row.kdf else {
        return Err(Error::Unsupported);
    };
    let limits = limits();
    if t > limits.argon2_max_t as i32
        || m > limits.argon2_max_m_kib as i32
        || p > limits.argon2_max_p as i32
    {
        return Err(Error::Limit);
    }
    if row.path != PAYLOAD
        || row.cipher != Cipher::AesGcmW3c
        || row.start_key != StartKeyAlg::Sha256
        || row.derived_key_len != 32
        || row.checksum != Checksum::None
        || row.iv.len() != 12
        || salt.len() != 16
        || package.files.len() != 3
    {
        return Err(Error::Unsupported);
    }
    // Only the version and manifest fields reproduced by encrypt_with_params are writable.
    if root.attributes().len() != 1
        || root.attribute((MANIFEST, "version")) != Some("1.4")
        || root.descendants().filter(Node::is_element).count() != 6
        || root.document().descendants().any(|node| {
            node.is_comment()
                || node.is_pi()
                || (node.is_text() && node.text().is_some_and(|s| !s.trim().is_empty()))
                || (node.is_element()
                    && node
                        .namespaces()
                        .any(|ns| !matches!(ns.uri(), MANIFEST | LOEXT)))
        })
    {
        return Err(Error::Unsupported);
    }
    let entry = field(root, "file-entry", 3)?;
    let encryption = field(entry, "encryption-data", 0)?;
    let algorithm = field(encryption, "algorithm", 2)?;
    let start = field(encryption, "start-key-generation", 2)?;
    let kdf = field(encryption, "key-derivation", 6)?;
    let cost = |name| {
        kdf.attribute((LOEXT, name))
            .and_then(|v| v.parse::<i32>().ok())
    };
    if entry.attribute((MANIFEST, "media-type")) != Some(package.mime.as_str()) {
        return Err(Error::Integrity);
    }
    if algorithm.attribute((MANIFEST, "algorithm-name"))
        != Some("http://www.w3.org/2009/xmlenc11#aes256-gcm")
        || !algorithm.has_attribute((MANIFEST, "initialisation-vector"))
        || start.attribute((MANIFEST, "start-key-generation-name"))
            != Some("http://www.w3.org/2001/04/xmlenc#sha256")
        || start.attribute((MANIFEST, "key-size")) != Some("32")
        || kdf.attribute((MANIFEST, "key-derivation-name"))
            != Some("urn:org:documentfoundation:names:experimental:office:manifest:argon2id")
        || kdf.attribute((MANIFEST, "key-size")) != Some("32")
        || !kdf.has_attribute((MANIFEST, "salt"))
        || cost("argon2-iterations") != Some(t)
        || cost("argon2-memory") != Some(m)
        || cost("argon2-lanes") != Some(p)
    {
        return Err(Error::Unsupported);
    }
    Ok(Whole {
        params: Argon2Params::new(t, m, p).map_err(|_| Error::Unsupported)?,
        size: usize::try_from(row.size).map_err(|_| Error::InvalidPackage)?,
        salt: salt.clone(),
        iv: row.iv.clone(),
    })
}

fn classic(class: &Classification) -> Result<()> {
    if class.zip_has_encrypted_package || !class.encrypted_entries.iter().any(|r| r.path == CONTENT)
    {
        return Err(Error::Unsupported);
    }
    let mut budget = limits().pbkdf2_max_iter;
    for row in &class.encrypted_entries {
        let Kdf::Pbkdf2 {
            iterations,
            ref salt,
        } = row.kdf
        else {
            return Err(Error::Unsupported);
        };
        let valid_checksum = match &row.checksum {
            Checksum::Sha1_1K(bytes) => bytes.len() == 20,
            Checksum::Sha256_1K(bytes) => bytes.len() == 32,
            Checksum::None => false,
        };
        if !matches!(row.cipher, Cipher::AesCbcW3c | Cipher::BlowfishCfb8)
            || !valid_checksum
            || salt.is_empty()
            || iterations <= 0
        {
            return Err(Error::Unsupported);
        }
        budget = budget.checked_sub(iterations as u32).ok_or(Error::Limit)?;
    }
    Ok(())
}

fn profile(data: &[u8]) -> Result<Profile> {
    let package = package(data, true)?;
    let doc = xml::parse(&package.manifest)?;
    let root = doc.root_element();
    if !root.has_tag_name((MANIFEST, "manifest"))
        || root
            .descendants()
            .any(|n| n.tag_name().name() == "encrypted-key")
    {
        return Err(Error::Unsupported);
    }
    let mut paths = BTreeSet::new();
    let mut declared = Vec::new();
    for entry in root.children().filter(Node::is_element) {
        if !entry.has_tag_name((MANIFEST, "file-entry")) {
            return Err(Error::Unsupported);
        }
        let path = entry
            .attribute((MANIFEST, "full-path"))
            .ok_or(Error::InvalidPackage)?;
        if !paths.insert(path) || matches!(path, MIME | INDEX) {
            return Err(Error::InvalidPackage);
        }
        let mut children = entry.children().filter(Node::is_element);
        if let Some(child) = children.next() {
            if children.next().is_some() || !child.has_tag_name((MANIFEST, "encryption-data")) {
                return Err(Error::Unsupported);
            }
            let mut fields = BTreeSet::new();
            for field in child.children().filter(Node::is_element) {
                let tag = field.tag_name();
                if tag.namespace() != Some(MANIFEST)
                    || !matches!(
                        tag.name(),
                        "algorithm" | "key-derivation" | "start-key-generation"
                    )
                    || !fields.insert(tag.name())
                    || field.children().any(|n| n.is_element())
                {
                    return Err(Error::Unsupported);
                }
            }
            if declared.len() == MAX_ROWS {
                return Err(Error::Limit);
            }
            let size = entry
                .attribute((MANIFEST, "size"))
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(Error::InvalidPackage)?;
            if size > MAX_PACKAGE_BYTES {
                return Err(Error::Limit);
            }
            declared.push((path, size));
        }
    }
    let class = odf_crypto::classify(data).map_err(|_| Error::InvalidPackage)?;
    if !class.package_encrypted
        || class.has_unexpected_streams
        || !class.pgp_keys.is_empty()
        || declared.len() != class.encrypted_entries.len()
    {
        return Err(Error::Unsupported);
    }
    // Require a one-to-one correspondence even if the library resolves a path alias.
    let mut expanded = package.expanded;
    for ((path, size), row) in declared.into_iter().zip(&class.encrypted_entries) {
        let file = package.files.get(path).ok_or(Error::InvalidPackage)?;
        if !file.stored || row.path != path || row.size != size as i64 {
            return Err(Error::InvalidPackage);
        }
        expanded = expanded
            .checked_sub(file.size)
            .and_then(|n| n.checked_add(size))
            .ok_or(Error::Limit)?;
    }
    if class.mode == Mode::PerEntry && expanded > MAX_PACKAGE_BYTES {
        return Err(Error::Limit);
    }
    let whole = match class.mode {
        Mode::Plain => return Err(Error::Unsupported),
        Mode::PerEntry => {
            classic(&class)?;
            None
        }
        Mode::Wholesome => {
            let row = class.wholesome_row().ok_or(Error::Unsupported)?;
            Some(whole(root, &package, row)?)
        }
    };
    Ok(Profile {
        mime: package.mime,
        whole,
    })
}

fn decrypt_error(error: DecryptError) -> Error {
    match error {
        DecryptError::EmptyPassword | DecryptError::WrongPassword => Error::InvalidCredential,
        DecryptError::OutputLimit { .. } | DecryptError::HostCannotAllocate { .. } => Error::Limit,
        DecryptError::BadParameters(BadParameter::OutOfRange { got, max, .. }) if got > max => {
            Error::Limit
        }
        DecryptError::BadParameters(BadParameter::Member(_))
        | DecryptError::Zip(_)
        | DecryptError::Inflate(_)
        | DecryptError::Io(_) => Error::Integrity,
        DecryptError::NotEncrypted | DecryptError::UnsupportedPgp => Error::Unsupported,
        _ => Error::InvalidPackage,
    }
}

/// Argon2 fills its lanes on a pool of its own, sized like this inside the library.
fn on_lanes<R>(whole: Option<&Whole>, work: impl FnOnce() -> R) -> Result<R> {
    let available = eoc_model::tasks::available_compute().map_err(eoc_model::ModelError::from)?;
    let lanes = whole.map_or(1, |whole| usize::try_from(whole.params.p()).unwrap_or(1));
    let threads = NonZeroUsize::new(lanes.min(available.get())).unwrap_or(NonZeroUsize::MIN);
    Ok(eoc_model::tasks::charge(threads, work))
}

pub(super) fn open(data: &[u8], password: &str) -> Result<(Vec<u8>, bool)> {
    let source = profile(data)?;
    let mut plain = Zeroizing::new(
        on_lanes(source.whole.as_ref(), || {
            odf_crypto::decrypt_with_limits(data, password, limits())
        })?
        .map_err(decrypt_error)?,
    );
    if plain_mime(&plain)? != source.mime {
        return Err(Error::Integrity);
    }
    Ok((std::mem::take(&mut *plain), source.whole.is_some()))
}

pub(super) fn seal(original: &[u8], plain: &[u8], password: &str) -> Result<Vec<u8>> {
    let source = profile(original)?;
    let before = source.whole.ok_or(Error::ProtectionRequired)?;
    let mime = plain_mime(plain)?;
    if source.mime != mime && source.mime.strip_suffix("-template") != Some(mime.as_str()) {
        return Err(Error::Integrity);
    }
    let sealed = on_lanes(Some(&before), || {
        odf_crypto::encrypt_with_params(plain, password, before.params)
    })?
    .map_err(|error| match error {
        EncryptError::EmptyPassword => Error::InvalidCredential,
        EncryptError::HostCannotAllocate { .. } => Error::Limit,
        _ => Error::Unrepresentable,
    })?;
    let output = profile(&sealed)?;
    let after = output.whole.ok_or(Error::Integrity)?;
    if mime != output.mime
        || after.params != before.params
        || after.size != plain.len()
        || after.iv == before.iv
        || after.salt == before.salt
    {
        return Err(Error::Integrity);
    }
    Ok(sealed)
}
