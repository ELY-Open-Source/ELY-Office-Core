use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::Package;
use crate::encryption::Protection;

const NONCE: usize = 12;
const TAG: usize = 16;
const KEYS: usize = 64;
const MAX_MEMORY_KIB: u32 = 1024 * 1024;
const MAX_PASSES: u32 = 64;
const WRAP: &[u8] = b"eoc recovery key";
const STORED: u8 = 0;
const DEFLATED: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VaultError {
    RandomUnavailable,
    KeyDerivation,
    CredentialRequired,
    InvalidCredential,
    Damaged,
    Limit,
}

/// The document key, locked with the document's own credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyWrap {
    pub memory_kib: u32,
    pub passes: u32,
    pub salt: [u8; 16],
    pub locked: [u8; NONCE + KEYS + TAG],
}

/// What new recovery data of one document has to be protected with.
#[derive(Clone)]
pub struct RecoverySecret(Option<Source>);

#[derive(Clone)]
enum Source {
    Document(Arc<Protection>),
    /// A host that keeps the points of a document in another process holds only its credential.
    Host(Arc<Zeroizing<Vec<u8>>>),
}

impl Source {
    fn credential(&self) -> &[u8] {
        match self {
            Self::Document(protection) => protection.credential(),
            Self::Host(credential) => credential,
        }
    }
}

struct Keys {
    cipher: Aes256Gcm,
    names: Zeroizing<[u8; 32]>,
}

/// Compresses, names and, for a protected document, encrypts recovery data.
pub struct Vault(Option<Keys>);

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("protected", &self.0.is_some())
            .finish()
    }
}

fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| VaultError::RandomUnavailable)?;
    Ok(bytes)
}

fn encrypt(cipher: &Aes256Gcm, context: &[u8], plain: &[u8]) -> Result<Vec<u8>, VaultError> {
    let nonce = random::<NONCE>()?;
    let sealed = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plain,
                aad: context,
            },
        )
        .map_err(|_| VaultError::Limit)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&sealed);
    Ok(out)
}

fn decrypt(
    cipher: &Aes256Gcm,
    context: &[u8],
    data: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let (nonce, sealed) = data
        .split_first_chunk::<NONCE>()
        .ok_or(VaultError::Damaged)?;
    cipher
        .decrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: sealed,
                aad: context,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Damaged)
}

fn lock(credential: &[u8], wrap: &KeyWrap) -> Result<Aes256Gcm, VaultError> {
    if wrap.memory_kib > MAX_MEMORY_KIB || wrap.passes > MAX_PASSES {
        return Err(VaultError::Damaged);
    }
    let params =
        Params::new(wrap.memory_kib, wrap.passes, 1, Some(32)).map_err(|_| VaultError::Damaged)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(credential, &wrap.salt, key.as_mut_slice())
        .map_err(|_| VaultError::KeyDerivation)?;
    Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| VaultError::KeyDerivation)
}

impl Keys {
    fn new(bytes: &[u8]) -> Result<Self, VaultError> {
        let (cipher, names) = bytes.split_at_checked(32).ok_or(VaultError::Damaged)?;
        Ok(Self {
            cipher: Aes256Gcm::new_from_slice(cipher).map_err(|_| VaultError::Damaged)?,
            names: Zeroizing::new(names.try_into().map_err(|_| VaultError::Damaged)?),
        })
    }
}

impl RecoverySecret {
    /// For a document without a credential of its own.
    pub fn none() -> Self {
        Self(None)
    }

    pub fn of_host(credential: &[u8]) -> Self {
        let credential = Zeroizing::new(credential.to_vec());
        Self(Some(Source::Host(Arc::new(credential))))
    }

    pub fn is_protected(&self) -> bool {
        self.0.is_some()
    }

    /// Deriving the key is slow on purpose. Call this away from the input thread.
    pub fn create(&self) -> Result<(Vault, Option<KeyWrap>), VaultError> {
        let Some(source) = &self.0 else {
            return Ok((Vault(None), None));
        };
        let keys = Zeroizing::new(random::<KEYS>()?);
        let mut wrap = KeyWrap {
            memory_kib: Params::DEFAULT_M_COST,
            passes: Params::DEFAULT_T_COST,
            salt: random()?,
            locked: [0; NONCE + KEYS + TAG],
        };
        let locked = encrypt(&lock(source.credential(), &wrap)?, WRAP, keys.as_slice())?;
        wrap.locked = locked.try_into().map_err(|_| VaultError::KeyDerivation)?;
        Ok((Vault(Some(Keys::new(keys.as_slice())?)), Some(wrap)))
    }
}

impl Package {
    pub fn recovery_secret(&self) -> RecoverySecret {
        RecoverySecret(self.protection.clone().map(Source::Document))
    }
}

impl Vault {
    pub fn open(wrap: Option<&KeyWrap>, credential: Option<&[u8]>) -> Result<Self, VaultError> {
        let Some(wrap) = wrap else {
            return Ok(Self(None));
        };
        let credential = credential
            .filter(|c| !c.is_empty())
            .ok_or(VaultError::CredentialRequired)?;
        let keys = decrypt(&lock(credential, wrap)?, WRAP, &wrap.locked)
            .map_err(|_| VaultError::InvalidCredential)?;
        Ok(Self(Some(Keys::new(&keys)?)))
    }

    /// A content name. A protected document uses a keyed name, which reveals nothing about the text.
    pub fn name(&self, data: &[u8]) -> [u8; 32] {
        match &self.0 {
            None => Sha256::digest(data).into(),
            Some(keys) => {
                let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(keys.names.as_slice())
                    .expect("HMAC accepts every key length");
                mac.update(data);
                mac.finalize().into_bytes().into()
            }
        }
    }

    pub fn seal(&self, context: &[u8], data: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut body = Zeroizing::new(vec![DEFLATED]);
        let mut packed = DeflateEncoder::new(&mut *body, Compression::fast());
        packed
            .write_all(data)
            .and_then(|()| packed.finish().map(drop))
            .map_err(|_| VaultError::Limit)?;
        if body.len() > data.len() {
            body.clear();
            body.push(STORED);
            body.extend_from_slice(data);
        }
        match &self.0 {
            None => Ok(std::mem::take(&mut *body)),
            Some(keys) => encrypt(&keys.cipher, context, &body),
        }
    }

    pub fn unseal(&self, context: &[u8], data: &[u8], limit: usize) -> Result<Vec<u8>, VaultError> {
        let opened;
        let body = match &self.0 {
            None => data,
            Some(keys) => {
                opened = decrypt(&keys.cipher, context, data)?;
                opened.as_slice()
            }
        };
        let (&kind, body) = body.split_first().ok_or(VaultError::Damaged)?;
        let mut out = Vec::new();
        match kind {
            STORED => out.extend_from_slice(body),
            DEFLATED => {
                DeflateDecoder::new(body)
                    .take(limit as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|_| VaultError::Damaged)?;
            }
            _ => return Err(VaultError::Damaged),
        }
        if out.len() > limit {
            return Err(VaultError::Limit);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = b"the same words, the same words, the same words";

    fn protected() -> Vault {
        let keys = random::<KEYS>().unwrap();
        Vault(Some(Keys::new(&keys).unwrap()))
    }

    #[test]
    fn plain_data_is_compressed_and_named_by_its_content() {
        let vault = Vault(None);
        let sealed = vault.seal(b"", TEXT).unwrap();
        assert!(sealed.len() < TEXT.len());
        assert_eq!(vault.unseal(b"", &sealed, TEXT.len()).unwrap(), TEXT);
        assert_eq!(
            vault.unseal(b"", &sealed, TEXT.len() - 1),
            Err(VaultError::Limit)
        );
        assert_eq!(vault.name(TEXT), Vault(None).name(TEXT));
        let noise: [u8; 64] = random().unwrap();
        assert_eq!(vault.seal(b"", &noise).unwrap().len(), noise.len() + 1);
    }

    #[test]
    fn protected_data_opens_only_with_its_key_its_place_and_every_byte() {
        let vault = protected();
        let sealed = vault.seal(b"place", TEXT).unwrap();
        assert_ne!(sealed, vault.seal(b"place", TEXT).unwrap());
        assert_eq!(vault.unseal(b"place", &sealed, 1024).unwrap(), TEXT);
        assert_eq!(
            vault.unseal(b"other", &sealed, 1024),
            Err(VaultError::Damaged)
        );
        assert_eq!(
            protected().unseal(b"place", &sealed, 1024),
            Err(VaultError::Damaged)
        );
        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert_eq!(
                vault.unseal(b"place", &changed, 1024),
                Err(VaultError::Damaged)
            );
        }
        assert_ne!(vault.name(TEXT), Vault(None).name(TEXT));
        assert_ne!(vault.name(TEXT), protected().name(TEXT));
    }

    #[test]
    fn a_key_header_cannot_demand_unbounded_work() {
        let wrap = KeyWrap {
            memory_kib: u32::MAX,
            passes: 1,
            salt: [0; 16],
            locked: [0; NONCE + KEYS + TAG],
        };
        assert_eq!(
            Vault::open(Some(&wrap), Some(b"1")).err(),
            Some(VaultError::Damaged)
        );
    }
}
