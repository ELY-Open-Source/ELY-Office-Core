use msoffice_crypto::{decrypt_ooxml_with_policy, encrypt_ooxml_standard};

use super::*;
use crate::{Conformance, DocumentApp, opc};

const CREDENTIAL: &str = "test-only-文件🔏";

fn document() -> Vec<u8> {
    opc::blank(DocumentApp::Doc, Conformance::Transitional)
        .unwrap()
        .encode()
        .unwrap()
}

fn encrypted() -> Vec<u8> {
    let params = EncryptParams {
        spin_count: 1000,
        ..EncryptParams::default()
    };
    encrypt_ooxml_with_params(&document(), CREDENTIAL, params).unwrap()
}

fn replace_stream(data: &[u8], name: &str, change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut file = CompoundFile::open(Cursor::new(data.to_vec())).unwrap();
    let mut bytes = Vec::new();
    if file.is_stream(name) {
        file.open_stream(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
    }
    change(&mut bytes);
    file.create_stream(name).unwrap().write_all(&bytes).unwrap();
    file.flush().unwrap();
    file.into_inner().into_inner()
}

fn replace_xml(data: &[u8], from: &str, to: &str) -> Vec<u8> {
    replace_stream(data, INFO, |bytes| {
        let xml = str::from_utf8(&bytes[8..]).unwrap();
        let changed = xml.replacen(from, to, 1);
        assert!(changed != xml);
        bytes.truncate(8);
        bytes.extend(changed.as_bytes());
    })
}

fn refused(data: &[u8], error: Error) {
    assert_eq!(open(data, CREDENTIAL).err(), Some(error));
    assert_eq!(seal(data, &document(), CREDENTIAL).err(), Some(error));
}

#[test]
fn real_agile_round_trip_keeps_both_key_profiles_and_refreshes_salts() {
    let plain = document();
    let mut updated = opc::blank(DocumentApp::Doc, Conformance::Transitional).unwrap();
    updated.set_comment(vec![b'x'; 8192]).unwrap();
    let edited = updated.encode().unwrap();
    for params in [
        EncryptParams {
            spin_count: 1001,
            ..EncryptParams::default()
        },
        EncryptParams {
            spin_count: 1337,
            hash: HashAlgorithm::Sha384,
            key_data_key_bits: 192,
            password_key_bits: 256,
            key_data_salt_size: 32,
            password_salt_size: 16,
        },
        EncryptParams {
            spin_count: 2017,
            hash: HashAlgorithm::Sha256,
            key_data_key_bits: 256,
            password_key_bits: 128,
            key_data_salt_size: 16,
            password_salt_size: 32,
        },
    ] {
        let original = encrypt_ooxml_with_params(&plain, CREDENTIAL, params).unwrap();
        let saved = original.clone();
        assert!(open(&original, CREDENTIAL).unwrap() == plain);
        let first = seal(&original, &edited, CREDENTIAL).unwrap();
        let second = seal(&original, &edited, CREDENTIAL).unwrap();
        assert!(original == saved);
        assert!(first != second);
        assert!(open(&second, CREDENTIAL).unwrap() == edited);
        let checked =
            decrypt_ooxml_with_policy(&first, CREDENTIAL, IntegrityPolicy::Require).unwrap();
        assert_eq!(checked.integrity, IntegrityOutcome::Verified);
        assert!(checked.package == edited);
        let before = profile(&original).unwrap();
        let after = profile(&first).unwrap();
        assert_eq!(after.params, params);
        assert!(before.salts.iter().all(|salt| !after.salts.contains(salt)));
    }
}

#[test]
fn both_operations_authenticate_the_original() {
    let data = encrypted();
    let plain = document();
    for bad in ["", "test-only-unrelated"] {
        assert_eq!(open(&data, bad).err(), Some(Error::InvalidCredential));
        assert_eq!(
            seal(&data, &plain, bad).err(),
            Some(Error::InvalidCredential)
        );
    }
    let damaged = replace_stream(&data, PACKAGE, |bytes| bytes[8] ^= 1);
    refused(&damaged, Error::Integrity);
    let absent = replace_xml(&data, "<dataIntegrity ", "<missing ");
    refused(&absent, Error::Integrity);
    let incomplete = replace_xml(&data, "encryptedHmacValue=", "other=");
    refused(&incomplete, Error::Integrity);
    assert!(open(&data, CREDENTIAL).unwrap() == plain);
    assert!(seal(&data, &data, CREDENTIAL).is_err());
}

#[test]
fn refuses_unauthenticated_and_unrepresentable_profiles() {
    let standard = encrypt_ooxml_standard(&document(), CREDENTIAL).unwrap();
    refused(&standard, Error::Unsupported);
    let data = encrypted();
    for (from, to) in [
        ("ChainingModeCBC", "ChainingModeCFB"),
        ("spinCount=\"1000\"", "spinCount=\"0\""),
        ("SHA512", "SHA256"),
        ("SHA512", "SHA1"),
        ("saltSize=\"16\"", "saltSize=\"8\""),
        ("<keyData ", "<keyData extra=\"policy\" "),
        ("<keyEncryptors>", "<keyEncryptors><keyEncryptor/>"),
        ("<p:encryptedKey ", "<c:encryptedKey "),
        (
            "</keyEncryptors>",
            concat!(
                "<keyEncryptor uri=\"http://schemas.microsoft.com/office/2006/",
                "keyEncryptor/certificate\"><c:encryptedKey/></keyEncryptor></keyEncryptors>",
            ),
        ),
    ] {
        refused(&replace_xml(&data, from, to), Error::Unsupported);
    }
    let excessive = replace_xml(&data, "spinCount=\"1000\"", "spinCount=\"10000001\"");
    refused(&excessive, Error::Limit);
    let with_dtd = replace_xml(
        &data,
        "<encryption ",
        "<!DOCTYPE encryption [<!ELEMENT encryption ANY>]><encryption ",
    );
    assert!(open(&with_dtd, CREDENTIAL).is_err());
    assert!(seal(&with_dtd, &document(), CREDENTIAL).is_err());
}

#[test]
fn refuses_unrecognized_data_spaces_and_oversize_packages() {
    let data = encrypted();
    let extra = replace_stream(&data, "/ExtraPolicy", |bytes| bytes.push(1));
    refused(&extra, Error::Unsupported);
    for stream in [MAP, DEFINITION, PRIMARY] {
        let changed = replace_stream(&data, stream, |bytes| bytes[0] ^= 1);
        refused(&changed, Error::Unsupported);
    }
    let oversized = replace_stream(&data, PACKAGE, |bytes| {
        bytes[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    });
    refused(&oversized, Error::Limit);
    let truncated = replace_stream(&data, PACKAGE, |bytes| bytes.truncate(7));
    refused(&truncated, Error::InvalidPackage);
}
