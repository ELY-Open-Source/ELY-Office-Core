use std::io::{Cursor, Read, Write};

use cfb::CompoundFile;
use msoffice_crypto::{
    CipherAlgorithm, ContainerRead, Document, EncryptParam, EncryptParams, Error as CryptoError,
    Family, HashAlgorithm, IntegrityDeclaration, IntegrityOutcome, IntegrityPolicy, classify,
    decrypt_ooxml_to, encrypt_ooxml_with_params,
};
use roxmltree::{Node, ParsingOptions};
use zeroize::Zeroizing;

use crate::{Error, MAX_EXPANDED_BYTES, Result};

const ENCRYPTION: &str = "http://schemas.microsoft.com/office/2006/encryption";
const PASSWORD: &str = "http://schemas.microsoft.com/office/2006/keyEncryptor/password";
const INFO: &str = "/EncryptionInfo";
const PACKAGE: &str = "/EncryptedPackage";
const MAP: &str = "/\u{6}DataSpaces/DataSpaceMap";
const DEFINITION: &str = "/\u{6}DataSpaces/DataSpaceInfo/StrongEncryptionDataSpace";
const PRIMARY: &str = "/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform/\u{6}Primary";

type Container<'a> = CompoundFile<Cursor<&'a [u8]>>;

struct Profile {
    params: EncryptParams,
    salts: [String; 2],
    size: usize,
}

fn failure(error: CryptoError) -> Error {
    match error {
        CryptoError::WrongPassword => Error::InvalidCredential,
        CryptoError::IntegrityCheckFailed | CryptoError::IntegrityElementMissing => {
            Error::Integrity
        }
        CryptoError::PackageTooLarge { .. }
        | CryptoError::StreamTooLarge { .. }
        | CryptoError::EncryptParams {
            param: EncryptParam::SpinCount,
            ..
        } => Error::Limit,
        CryptoError::UnsupportedEncryptionVersion(..)
        | CryptoError::UnsupportedAlgorithm { .. }
        | CryptoError::IntegrityUnavailable(_)
        | CryptoError::EncryptParams { .. } => Error::Unsupported,
        CryptoError::RandomSource(_) | CryptoError::InvariantViolated(_) => Error::Unrepresentable,
        _ => Error::InvalidPackage,
    }
}

fn metadata(file: &mut Container<'_>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let mut stream = file.open_stream(name).map_err(|_| Error::InvalidPackage)?;
    if stream.len() > limit {
        return Err(Error::Limit);
    }
    let mut bytes = vec![0; stream.len() as usize];
    stream
        .read_exact(&mut bytes)
        .map_err(|_| Error::InvalidPackage)?;
    Ok(bytes)
}

// MS-OFFCRYPTO §2.3.4.1–3. Only the single StrongEncryptionTransform can be reissued.
fn data_spaces(file: &mut Container<'_>) -> Result<()> {
    if file.walk().take(12).count() != 11 {
        return Err(Error::Unsupported);
    }
    let mut check = |name: &str, header: &[u32], strings: &[&str], tail: &[u32]| {
        let mut expected: Vec<_> = header.iter().flat_map(|n| n.to_le_bytes()).collect();
        for text in strings {
            expected.extend((2 * text.encode_utf16().count() as u32).to_le_bytes());
            expected.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            expected.resize(expected.len().next_multiple_of(4), 0);
        }
        expected.extend(tail.iter().flat_map(|n| n.to_le_bytes()));
        if metadata(file, name, 1024)? != expected {
            return Err(Error::Unsupported);
        }
        Ok(())
    };
    check(
        "/\u{6}DataSpaces/Version",
        &[],
        &["Microsoft.Container.DataSpaces"],
        &[1, 1, 1],
    )?;
    check(
        MAP,
        &[8, 1, 104, 1, 0],
        &["EncryptedPackage", "StrongEncryptionDataSpace"],
        &[],
    )?;
    check(DEFINITION, &[8, 1], &["StrongEncryptionTransform"], &[])?;
    check(
        PRIMARY,
        &[88, 1],
        &[
            "{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}",
            "Microsoft.Container.EncryptionTransform",
        ],
        &[1, 1, 1, 0, 0, 0, 4],
    )
}

fn children<'a, 'b, const N: usize>(
    parent: Node<'a, 'b>,
    namespace: &str,
    names: [&str; N],
) -> Result<[Node<'a, 'b>; N]> {
    let mut result = [parent; N];
    let mut elements = parent.children().filter(Node::is_element);
    for (slot, name) in result.iter_mut().zip(names) {
        *slot = elements
            .next()
            .filter(|node| node.has_tag_name((namespace, name)))
            .ok_or(Error::Unsupported)?;
    }
    if elements.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(result)
}

fn fields(node: Node<'_, '_>, common: &[&str], extra: &[&str]) -> Result<()> {
    if node.attributes().len() != common.len() + extra.len()
        || common
            .iter()
            .chain(extra)
            .any(|name| node.attribute(*name).is_none_or(str::is_empty))
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn check_recipients(info: &[u8]) -> Result<[String; 2]> {
    let xml = info
        .strip_prefix(&[4, 0, 4, 0, 64, 0, 0, 0])
        .ok_or(Error::InvalidPackage)?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 64,
        ..ParsingOptions::default()
    };
    let text = str::from_utf8(xml).map_err(|_| Error::InvalidPackage)?;
    let doc = roxmltree::Document::parse_with_options(text, options)
        .map_err(|_| Error::InvalidPackage)?;
    let [root] = children(doc.root(), ENCRYPTION, ["encryption"])?;
    let [key, mac, recipients] = children(
        root,
        ENCRYPTION,
        ["keyData", "dataIntegrity", "keyEncryptors"],
    )?;
    let [recipient] = children(recipients, ENCRYPTION, ["keyEncryptor"])?;
    let [password] = children(recipient, PASSWORD, ["encryptedKey"])?;
    if recipient.attribute("uri") != Some(PASSWORD)
        || [key, mac, password]
            .iter()
            .any(|n| n.first_element_child().is_some())
        || doc
            .descendants()
            .any(|n| n.is_text() && !n.text().unwrap_or_default().trim().is_empty())
    {
        return Err(Error::Unsupported);
    }
    fields(root, &[], &[])?;
    fields(recipients, &[], &[])?;
    fields(recipient, &["uri"], &[])?;
    fields(mac, &["encryptedHmacKey", "encryptedHmacValue"], &[])?;
    let common = [
        "saltSize",
        "blockSize",
        "keyBits",
        "hashSize",
        "cipherAlgorithm",
        "cipherChaining",
        "hashAlgorithm",
        "saltValue",
    ];
    fields(key, &common, &[])?;
    fields(
        password,
        &common,
        &[
            "spinCount",
            "encryptedVerifierHashInput",
            "encryptedVerifierHashValue",
            "encryptedKeyValue",
        ],
    )?;
    let salt = |node: Node<'_, '_>| {
        if node.attribute("cipherChaining") != Some("ChainingModeCBC") {
            return Err(Error::Unsupported);
        }
        node.attribute("saltValue")
            .map(str::to_owned)
            .ok_or(Error::InvalidPackage)
    };
    Ok([salt(key)?, salt(password)?])
}

fn profile(data: &[u8]) -> Result<Profile> {
    if data.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let class = classify(data);
    if class.container_read != ContainerRead::Opened {
        return Err(Error::InvalidPackage);
    }
    if class.document != Document::OoxmlPackage
        || class.family != Family::Agile
        || class.version != Some((4, 4))
    {
        return Err(Error::Unsupported);
    }
    if class.data_integrity != IntegrityDeclaration::Declared {
        return Err(Error::Integrity);
    }
    let key = class.key_data.ok_or(Error::InvalidPackage)?;
    let password = class.password_key.ok_or(Error::Unsupported)?;
    let Some(hash @ (HashAlgorithm::Sha256 | HashAlgorithm::Sha384 | HashAlgorithm::Sha512)) =
        key.hash
    else {
        return Err(Error::Unsupported);
    };
    for field in [key, password] {
        if field.cipher != Some(CipherAlgorithm::Aes)
            || field.hash != Some(hash)
            || field.block_size != Some(16)
            || field.salt_size.is_none_or(|size| size < 16)
        {
            return Err(Error::Unsupported);
        }
    }
    let params = EncryptParams {
        spin_count: password.spin_count.ok_or(Error::InvalidPackage)?,
        hash,
        key_data_key_bits: key.key_bits.ok_or(Error::InvalidPackage)?,
        password_key_bits: password.key_bits.ok_or(Error::InvalidPackage)?,
        key_data_salt_size: key.salt_size.ok_or(Error::InvalidPackage)?,
        password_salt_size: password.salt_size.ok_or(Error::InvalidPackage)?,
    };
    if params.spin_count == 0 {
        return Err(Error::Unsupported);
    }
    params.validate().map_err(failure)?;
    let mut file = CompoundFile::open(Cursor::new(data)).map_err(|_| Error::InvalidPackage)?;
    data_spaces(&mut file)?;
    let salts = check_recipients(&metadata(&mut file, INFO, 1024 * 1024)?)?;
    let mut package = file
        .open_stream(PACKAGE)
        .map_err(|_| Error::InvalidPackage)?;
    let mut prefix = [0; 8];
    package
        .read_exact(&mut prefix)
        .map_err(|_| Error::InvalidPackage)?;
    let size = u64::from_le_bytes(prefix);
    if size > MAX_EXPANDED_BYTES as u64 || package.len() > data.len() as u64 {
        return Err(Error::Limit);
    }
    if size == 0 || package.len() != 8 + size.next_multiple_of(16) {
        return Err(Error::Integrity);
    }
    Ok(Profile {
        params,
        salts,
        size: size as usize,
    })
}

fn authenticate(data: &[u8], password: &str, output: impl Write) -> Result<()> {
    if password.is_empty() {
        return Err(Error::InvalidCredential);
    }
    let result = decrypt_ooxml_to(
        Cursor::new(data),
        output,
        password,
        IntegrityPolicy::Require,
    )
    .map_err(failure)?;
    if result.integrity != IntegrityOutcome::Verified {
        return Err(Error::Integrity);
    }
    Ok(())
}

pub(super) fn open(data: &[u8], password: &str) -> Result<Vec<u8>> {
    let size = profile(data)?.size;
    let mut plain = Zeroizing::new(Vec::new());
    plain.try_reserve_exact(size).map_err(|_| Error::Limit)?;
    plain.resize(size, 0);
    let mut remaining = plain.as_mut_slice();
    authenticate(data, password, &mut remaining)?;
    if !remaining.is_empty() {
        return Err(Error::Integrity);
    }
    Ok(std::mem::take(&mut *plain))
}

pub(super) fn seal(original: &[u8], plain: &[u8], password: &str) -> Result<Vec<u8>> {
    if plain.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let before = profile(original)?;
    authenticate(original, password, std::io::sink())?;
    let sealed = encrypt_ooxml_with_params(plain, password, before.params).map_err(failure)?;
    let after = profile(&sealed)?;
    if after.size != plain.len()
        || before.params != after.params
        || before.salts.iter().any(|salt| after.salts.contains(salt))
        || after.salts[0] == after.salts[1]
    {
        return Err(Error::Unrepresentable);
    }
    Ok(sealed)
}

#[cfg(test)]
mod tests;
