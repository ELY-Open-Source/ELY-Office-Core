//! Keys that guard a part of a file against changes, as ECMA-376-1 §§18.2.29 and 18.3.1.85 store
//! them. They hide nothing: the content can be read without them.
use encoding_rs::Encoding;
use eoc_model::{KeyMethod, StoredKey};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::{Error, Result, base64};

/// The bound of our own. Excel writes 100,000 rounds, and its format allows no more than this.
const MOST_ROUNDS: u32 = 10_000_000;
/// What Excel 16.0.20625 writes for a new key.
const NEW_ROUNDS: u32 = 100_000;
/// Excel takes no longer one in its dialog.
const LONGEST: usize = 255;
const SALT: usize = 16;
const STEP: u32 = 4096;
pub(crate) const SHA1: &str = "http://www.w3.org/2000/09/xmldsig#sha1";

fn hash<D: Digest>(
    key: &[u8],
    salt: &[u8],
    rounds: u32,
    cancelled: &dyn Fn() -> bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let first = D::new().chain_update(salt).chain_update(key).finalize();
    let mut hash = Zeroizing::new(first.to_vec());
    for round in 0..rounds {
        if round % STEP == 0 && cancelled() {
            return Err(Error::Cancelled);
        }
        let mut next = D::new()
            .chain_update(hash.as_slice())
            .chain_update(round.to_le_bytes())
            .finalize();
        hash.copy_from_slice(&next);
        next.as_mut_slice().zeroize();
    }
    Ok(hash)
}

fn derive(
    method: KeyMethod,
    key: &str,
    salt: &[u8],
    rounds: u32,
    cancelled: &dyn Fn() -> bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut text = Zeroizing::new(Vec::with_capacity(key.len() * 2));
    for unit in key.encode_utf16() {
        text.extend_from_slice(&unit.to_le_bytes());
    }
    match method {
        KeyMethod::Sha1 => hash::<Sha1>(&text, salt, rounds, cancelled),
        KeyMethod::Sha256 => hash::<Sha256>(&text, salt, rounds, cancelled),
        KeyMethod::Sha384 => hash::<Sha384>(&text, salt, rounds, cancelled),
        KeyMethod::Sha512 => hash::<Sha512>(&text, salt, rounds, cancelled),
    }
}

/// The short hash over the bytes of a key in the code page of the computer that set it. LibreOffice
/// counts bytes from 128 on as negative numbers, and Excel does not.
fn short(bytes: &[u8], negative: bool) -> u16 {
    let turn = |hash: u16| (hash >> 14 & 1) | (hash << 1 & 0x7fff);
    let hash = bytes
        .iter()
        .rev()
        .map(|byte| match negative {
            true => i16::from(byte.cast_signed()).cast_unsigned(),
            false => u16::from(*byte),
        })
        .fold(0, |hash, byte| turn(hash) ^ byte);
    turn(hash) ^ bytes.len() as u16 ^ 0xCE4B
}

/// The file does not say which code page its computer had.
fn pages() -> [&'static Encoding; 15] {
    use encoding_rs::*;
    [
        UTF_8,
        WINDOWS_1252,
        GBK,
        SHIFT_JIS,
        BIG5,
        EUC_KR,
        WINDOWS_1250,
        WINDOWS_1251,
        WINDOWS_1253,
        WINDOWS_1254,
        WINDOWS_1255,
        WINDOWS_1256,
        WINDOWS_1257,
        WINDOWS_1258,
        WINDOWS_874,
    ]
}

/// A key with a salt. The values are those of the attributes, hash and salt in base64.
pub(crate) fn salted(algorithm: &str, hash: &str, salt: &str, rounds: u32) -> Result<StoredKey> {
    let (method, length) = match algorithm {
        "SHA-256" => (KeyMethod::Sha256, 32),
        "SHA-384" => (KeyMethod::Sha384, 48),
        "SHA-512" => (KeyMethod::Sha512, 64),
        _ => return Err(Error::Unsupported),
    };
    let bytes = |text| base64::decode(text).ok_or(Error::InvalidXml);
    let (hash, salt) = (bytes(hash)?, bytes(salt)?);
    if hash.len() != length {
        return Err(Error::InvalidXml);
    }
    Ok(StoredKey::Salted {
        method,
        hash: hash.into(),
        salt: salt.into(),
        rounds,
    })
}

/// The short hash of older files, as four hexadecimal digits.
pub(crate) fn short_key(value: &str) -> Result<StoredKey> {
    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_hexdigit());
    u16::from_str_radix(value, 16)
        .ok()
        .filter(|_| digits)
        .map(StoredKey::Short)
        .ok_or(Error::InvalidXml)
}

/// A new key by the method that Excel writes today, with a salt of its own.
pub fn new_key(key: &str, cancelled: &dyn Fn() -> bool) -> Result<StoredKey> {
    if key.is_empty() || key.encode_utf16().count() > LONGEST {
        return Err(Error::InvalidCredential);
    }
    let mut salt = [0; SALT];
    getrandom::fill(&mut salt).map_err(|_| Error::Io(std::io::ErrorKind::Other))?;
    let hash = derive(KeyMethod::Sha512, key, &salt, NEW_ROUNDS, cancelled)?;
    Ok(StoredKey::Salted {
        method: KeyMethod::Sha512,
        hash: hash.as_slice().into(),
        salt: salt.into(),
        rounds: NEW_ROUNDS,
    })
}

/// A key that ODF stores (ODF 1.4 Part 3 §§19.700 and 19.701). Without a method it is SHA-1, and two
/// names are in use for SHA-256.
pub(crate) fn digest(algorithm: Option<&str>, hash: &str) -> Result<StoredKey> {
    let (method, length) = match algorithm {
        None | Some(SHA1) => (KeyMethod::Sha1, 20),
        Some(
            "http://www.w3.org/2000/09/xmldsig#sha256" | "http://www.w3.org/2001/04/xmlenc#sha256",
        ) => (KeyMethod::Sha256, 32),
        Some(_) => return Err(Error::Unsupported),
    };
    let hash = base64::decode(hash).filter(|hash| hash.len() == length);
    Ok(StoredKey::Digest {
        method,
        hash: hash.ok_or(Error::InvalidXml)?.into(),
    })
}

/// A new key as LibreOffice 24.2 writes it for every version of ODF.
pub fn new_digest(key: &str) -> Result<StoredKey> {
    if key.is_empty() {
        return Err(Error::InvalidCredential);
    }
    let hash = derive(KeyMethod::Sha1, key, &[], 0, &|| false)?;
    Ok(StoredKey::Digest {
        method: KeyMethod::Sha1,
        hash: hash.as_slice().into(),
    })
}

/// Whether this key opens the part. The comparison takes the same time for every wrong key. A file
/// that asks for more rounds than a check may take is refused with `Limit`.
pub fn opens(stored: &StoredKey, key: &str, cancelled: &dyn Fn() -> bool) -> Result<bool> {
    match stored {
        StoredKey::Salted { rounds, .. } if *rounds > MOST_ROUNDS => Err(Error::Limit),
        StoredKey::Salted {
            method,
            hash,
            salt,
            rounds,
        } => {
            let found = derive(*method, key, salt, *rounds, cancelled)?;
            Ok(found.as_slice().ct_eq(hash).into())
        }
        // The standard names no encoding. LibreOffice takes two bytes for each unit.
        StoredKey::Digest { method, hash } => {
            let wide = derive(*method, key, &[], 0, cancelled)?;
            Ok(wide.as_slice().ct_eq(hash).into())
        }
        StoredKey::Short(hash) => {
            let mut same = subtle::Choice::from(0);
            for page in pages() {
                let (bytes, _, lost) = page.encode(key);
                let bytes = Zeroizing::new(bytes.into_owned());
                let fits = subtle::Choice::from(u8::from(!lost));
                for negative in [false, true] {
                    same |= short(&bytes, negative).ct_eq(hash) & fits;
                }
            }
            Ok(same.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUNDS: u32 = 100_000;
    /// Written by Excel 16.0.20625 for these invented keys: the salted hash with its salt, and the
    /// short one that it keeps from an older file, here with UTF-8 as the code page.
    const EXCEL: [(&str, &str, &str, &str); 3] = [
        (
            "Test-only 1",
            "McEvfxHwuz0XGnDBZWFEtZcP4K9FLR65wiQn+HM5u3lbfj1CHSnLn3tX+SlID/ddykc0pTHIlqi3I3yXGUrOfA==",
            "Eg+XJnt4SGjBd7Gcf5ivJQ==",
            "F4C7",
        ),
        (
            "Prüfung中文",
            "KUE2n+iMlDFC+esiqkIuyJtFTJOsTSZY+NCTE04j39YiJ6nDLMn08t2KHhXlHa1Sm1W+ZyMlTsmXUuFa3OOABA==",
            "waiWrYH5tleSEB49M4hwNw==",
            "A303",
        ),
        (
            "twenty-letters-long!",
            "8SzRSLrrt6WLiFxNbVmKIPVts4jNvRCbmvADNseukRWDCfZhU31tjsOwp6oh9prfhLTONYcA+9ahNjMeX4n8WA==",
            "qhPw/WLtIp1VeoX4YCZDaQ==",
            "CAA6",
        ),
    ];

    fn go() -> bool {
        false
    }

    #[test]
    fn keys_of_excel_open_with_the_right_word_only() {
        for (key, hash, salt, old) in EXCEL {
            let salted = salted("SHA-512", hash, salt, ROUNDS).unwrap();
            let short = short_key(old).unwrap();
            for stored in [&salted, &short] {
                assert_eq!(opens(stored, key, &go), Ok(true), "{key}");
                for wrong in [
                    "",
                    "wrong",
                    &key[1..],
                    &format!("{key} "),
                    &key.to_uppercase(),
                ] {
                    assert_eq!(opens(stored, wrong, &go), Ok(false), "{key} {wrong}");
                }
            }
        }
    }

    #[test]
    fn a_short_key_opens_in_the_code_page_of_another_computer() {
        let (bytes, ..) = encoding_rs::GBK.encode("中文");
        let stored = StoredKey::Short(short(&bytes, false));
        assert_eq!(opens(&stored, "中文", &go), Ok(true));
        assert_eq!(opens(&stored, "文中", &go), Ok(false));
    }

    #[test]
    fn short_keys_of_libreoffice_open() {
        // Written by LibreOffice 24.2.7.2 into XLSX files for these invented keys.
        for (key, hash) in [
            ("Prüfung中文", "815f"),
            ("é", "cf69"),
            ("Straße 7", "a9b4"),
            ("密码测试", "8b92"),
            ("Ключ-9", "8232"),
        ] {
            let stored = short_key(hash).unwrap();
            assert_eq!(opens(&stored, key, &go), Ok(true), "{key}");
            assert_eq!(opens(&stored, "wrong", &go), Ok(false), "{key}");
        }
    }

    #[test]
    fn a_new_key_has_its_own_salt_and_opens() {
        let keys = [0, 1].map(|_| new_key("Test-only 2", &go).unwrap());
        assert_ne!(keys[0], keys[1]);
        for stored in keys {
            assert_eq!(opens(&stored, "Test-only 2", &go), Ok(true));
            assert_eq!(opens(&stored, "Test-only 1", &go), Ok(false));
        }
    }

    #[test]
    fn keys_of_libreoffice_open_with_the_right_word_only() {
        // Written by LibreOffice 24.2.7.2 for these invented keys.
        let written = [
            ("Test-only 1", "nYJ26F+lvjaar0WxgqW/rFUchio="),
            ("Prüfung中文", "XsIUSpwEiADxawu5oULIOAiJo+U="),
        ];
        for (key, hash) in written {
            for method in [None, Some(SHA1)] {
                let stored = digest(method, hash).unwrap();
                assert_eq!(opens(&stored, key, &go), Ok(true), "{key}");
                assert_eq!(opens(&stored, "wrong", &go), Ok(false), "{key}");
                assert_eq!(new_digest(key), Ok(stored));
            }
        }
        let long = "t29JdmclA85l+n8hoJoHaVu9rlzeLOuGtJ1jIZOm3zs=";
        for method in [
            "http://www.w3.org/2000/09/xmldsig#sha256",
            "http://www.w3.org/2001/04/xmlenc#sha256",
        ] {
            let stored = digest(Some(method), long).unwrap();
            assert_eq!(opens(&stored, "Test-only 1", &go), Ok(true));
        }
        assert_eq!(digest(None, long), Err(Error::InvalidXml));
        assert_eq!(digest(Some("urn:other"), long), Err(Error::Unsupported));
        assert_eq!(new_digest(""), Err(Error::InvalidCredential));
    }

    #[test]
    fn hostile_and_unknown_values_are_refused_by_name() {
        let (key, hash, salt, _) = EXCEL[0];
        let read = |algorithm, hash, rounds| salted(algorithm, hash, salt, rounds);
        for rounds in [u32::MAX, MOST_ROUNDS + 1] {
            let stored = read("SHA-512", hash, rounds).unwrap();
            assert_eq!(opens(&stored, key, &go), Err(Error::Limit));
        }
        assert_eq!(read("WHIRLPOOL", hash, 1), Err(Error::Unsupported));
        assert_eq!(read("SHA-256", hash, 1), Err(Error::InvalidXml));
        assert_eq!(read("SHA-512", "?", 1), Err(Error::InvalidXml));
        for value in ["", "+1", "12345", "XY"] {
            assert_eq!(short_key(value), Err(Error::InvalidXml), "{value}");
        }
        for key in ["", &"x".repeat(LONGEST + 1)] {
            assert_eq!(new_key(key, &go), Err(Error::InvalidCredential));
        }
        // The longest check that is allowed still stops when the user gives up.
        let long = read("SHA-512", hash, MOST_ROUNDS).unwrap();
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        assert_eq!(opens(&long, key, &stop), Err(Error::Cancelled));
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn what_is_printed_holds_neither_hash_nor_salt() {
        let (_, hash, salt, old) = EXCEL[0];
        let salted = salted("SHA-512", hash, salt, ROUNDS).unwrap();
        for stored in [salted, short_key(old).unwrap()] {
            assert_eq!(format!("{stored:?}"), "StoredKey(..)");
        }
    }
}
