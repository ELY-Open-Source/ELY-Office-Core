use std::collections::BTreeSet;

use crate::{
    Error, MAX_EXPANDED_BYTES, Package, Parts, Probe, Result, encryption, odf, opc, probe,
};

type Defects = BTreeSet<(String, String)>;

fn defects(parts: &Parts) -> Result<Defects> {
    if parts.contains(odf::MIME) {
        odf::manifest_defects(parts)
    } else {
        opc::relationship::broken(parts)
    }
}

impl Package {
    pub fn check_written(&self, bytes: &[u8]) -> Result<Probe> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let parts = match &self.protection {
            Some(protection) => protection.open_sealed(bytes)?,
            None => encryption::unprotected(bytes.into())?,
        };
        let (found, _) = probe::inspect(&parts, None)?;
        for name in parts.names() {
            parts.bytes(name)?;
        }
        if found.read_only && !self.read_only {
            return Err(Error::Integrity);
        }
        // Defects that the source already had are preserved content, not damage from this write.
        if !defects(&parts)?.is_subset(&defects(&self.parts)?) {
            return Err(Error::InvalidPackage);
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests;
