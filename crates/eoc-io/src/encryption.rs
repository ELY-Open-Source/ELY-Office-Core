mod odf;
mod ooxml;

use std::fs::File;
use std::sync::Arc;

use eoc_model::Document;
use eoc_model::memory;
use zeroize::Zeroizing;

use crate::{Error, FileFormat, MAX_EXPANDED_BYTES, Package, Parts, Result, xml};

pub(super) const CFB: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encryption {
    OfficeAgile,
    OpenDocument { can_save: bool },
}

pub(super) struct Protection {
    original: Arc<[u8]>,
    password: Zeroizing<String>,
    encryption: Encryption,
    _held: Option<memory::Shared>,
}

fn odf_encrypted(parts: &Parts) -> Result<bool> {
    use crate::odf::{INDEX, MANIFEST};
    if !parts.contains(INDEX) {
        return Ok(false);
    }
    let doc = xml::parse(parts.text(INDEX)?)?;
    Ok(doc.descendants().any(|n| {
        n.has_tag_name((MANIFEST, "encryption-data"))
            || n.attribute((MANIFEST, "full-path")) == Some("encrypted-package")
    }) || parts.contains("encrypted-package"))
}

pub(super) fn unprotected(data: Arc<[u8]>) -> Result<Parts> {
    if data.starts_with(CFB) {
        return Err(Error::CredentialRequired);
    }
    let parts = Parts::index(data)?;
    if odf_encrypted(&parts)? {
        return Err(Error::CredentialRequired);
    }
    Ok(parts)
}

impl Protection {
    pub(super) fn restore(original: Arc<[u8]>, credential: &[u8]) -> Result<Self> {
        let text = str::from_utf8(credential).map_err(|_| Error::InvalidCredential)?;
        let encryption = if original.starts_with(CFB) {
            drop(Zeroizing::new(ooxml::open(&original, text)?));
            Encryption::OfficeAgile
        } else {
            let (plain, can_save) = odf::open(&original, text)?;
            drop(Zeroizing::new(plain));
            Encryption::OpenDocument { can_save }
        };
        let held = memory::hold(memory::Category::Package, &original)?;
        Ok(Self {
            _held: held,
            original,
            password: Zeroizing::new(text.to_owned()),
            encryption,
        })
    }

    pub(super) fn original(&self) -> &[u8] {
        &self.original
    }

    pub(super) fn credential(&self) -> &[u8] {
        self.password.as_bytes()
    }

    pub(super) fn writable(&self) -> bool {
        !matches!(
            self.encryption,
            Encryption::OpenDocument { can_save: false }
        )
    }

    pub(super) fn source_bytes(&self) -> Arc<[u8]> {
        self.original.clone()
    }

    pub(super) fn allows(&self, format: FileFormat) -> bool {
        self.writable()
            && (matches!(self.encryption, Encryption::OfficeAgile)
                == matches!(
                    format,
                    FileFormat::Docx(_) | FileFormat::Xlsx(_) | FileFormat::Pptx(_)
                ))
    }

    fn wrap(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let password = self.password.as_str();
        let sealed = match self.encryption {
            Encryption::OfficeAgile => ooxml::seal(&self.original, bytes, password)?,
            Encryption::OpenDocument { can_save: true } => {
                odf::seal(&self.original, bytes, password)?
            }
            Encryption::OpenDocument { can_save: false } => return Err(Error::ProtectionRequired),
        };
        if sealed.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        if self.unseal(&sealed)?.as_slice() != bytes {
            return Err(Error::Integrity);
        }
        Ok(sealed)
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let password = self.password.as_str();
        Ok(Zeroizing::new(match self.encryption {
            Encryption::OfficeAgile => ooxml::open(sealed, password)?,
            Encryption::OpenDocument { .. } => odf::open(sealed, password)?.0,
        }))
    }

    pub(super) fn open_sealed(&self, sealed: &[u8]) -> Result<Parts> {
        let office = sealed.starts_with(CFB);
        if office != matches!(self.encryption, Encryption::OfficeAgile)
            || (!office && !odf_encrypted(&Parts::index(sealed.into())?)?)
        {
            return Err(Error::ProtectionRequired);
        }
        unprotected(self.unseal(sealed)?.as_slice().into())
    }
}

pub(super) fn protect(protection: Option<&Protection>, bytes: Vec<u8>) -> Result<Vec<u8>> {
    let Some(protection) = protection else {
        return Ok(bytes);
    };
    let plain = Zeroizing::new(bytes);
    protection
        .wrap(&plain)
        .inspect_err(|error| eprintln!("stage=seal code={error:?}"))
}

impl Package {
    pub fn encryption(&self) -> Option<Encryption> {
        self.protection.as_ref().map(|p| p.encryption)
    }

    pub fn open_bytes(
        bytes: &[u8],
        credential: Option<&[u8]>,
        first: Option<usize>,
    ) -> Result<(Self, Document)> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Self::open_data(bytes.into(), credential, first)
    }

    pub fn open_source(
        file: &File,
        credential: Option<&[u8]>,
        first: Option<usize>,
    ) -> Result<(Self, Document)> {
        Self::open_data(Parts::read_file(file)?, credential, first)
    }

    fn open_data(
        data: Arc<[u8]>,
        credential: Option<&[u8]>,
        first: Option<usize>,
    ) -> Result<(Self, Document)> {
        if first == Some(0) {
            return Err(Error::InvalidRange);
        }
        let Some(credential) = credential else {
            if let Some(format) = crate::legacy::detect(&data)? {
                return Self::open_import(format, data, first);
            }
            return Self::decode(unprotected(data)?, first, None);
        };
        if credential.is_empty() {
            return Err(Error::CredentialRequired);
        }
        let password = str::from_utf8(credential).map_err(|_| Error::InvalidCredential)?;
        let (mut package, document, encryption) = Self::decrypt(&data, password, first)
            .inspect_err(|error| {
                eprintln!("stage=protected_open code={error:?}");
            })?;
        let held = memory::hold(memory::Category::Package, &data)?;
        package.protection = Some(Arc::new(Protection {
            _held: held,
            original: data,
            password: Zeroizing::new(password.to_owned()),
            encryption,
        }));
        Ok((package, document))
    }

    fn decrypt(
        data: &Arc<[u8]>,
        password: &str,
        first: Option<usize>,
    ) -> Result<(Self, Document, Encryption)> {
        let office = data.starts_with(CFB);
        let (plain, encryption) = if office {
            (ooxml::open(data, password)?, Encryption::OfficeAgile)
        } else {
            if !odf_encrypted(&Parts::index(data.clone())?)? {
                return Err(Error::ProtectionRequired);
            }
            let (plain, can_save) = odf::open(data, password)?;
            (plain, Encryption::OpenDocument { can_save })
        };
        if plain.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let parts = unprotected(plain.into())?;
        if office != parts.contains(crate::opc::TYPES) {
            return Err(Error::InvalidPackage);
        }
        let (package, document) = Self::decode(parts, first, None)?;
        Ok((package, document, encryption))
    }
}
