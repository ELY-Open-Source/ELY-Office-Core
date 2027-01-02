//! The content of one recovery point, as named byte streams that need no other file.

mod calculation;
mod vault;
mod wire;

use std::sync::Arc;

use calculation::Calculation;
use eoc_model::memory::{self, Category, Charge};
use eoc_model::{Document, Snapshot};
pub use vault::{KeyWrap, RecoverySecret, Vault, VaultError};

use crate::conversion::ConversionDifference;
use crate::encryption::Protection;
use crate::{Conformance, DocumentApp, Error, FileFormat, Input, Package, Parts, Result};

const PART: &str = "part:";
const COMMENT: &str = "comment";
const ENVELOPE: &str = "envelope";
const CELLS: &str = "cells";
const CALCULATION: &str = "calculation";
const CACHES: &str = "caches";
const STATES: &str = "states";
const MAX_DELTA_CELLS: usize = 64 * 1024;

/// One captured version. Later captures of the same document reuse whatever has not changed.
pub struct RecoveryContent {
    anchor: Snapshot,
    parts: Parts,
    envelope: Option<Arc<Protection>>,
    converted: Vec<ConversionDifference>,
    cells: Vec<u8>,
    calculation: Option<Calculation>,
    _room: Charge,
}

pub struct RecoveryStream<'a> {
    pub name: String,
    pub bytes: &'a [u8],
}

fn room(cells: &[u8], calculation: Option<&Calculation>) -> Result<Charge> {
    let listed = calculation.map_or(0, |c| c.settings.len() + c.caches.len() + c.states.len());
    let bytes = (cells.len() + listed) as u64;
    Ok(memory::reserve(Category::Snapshot, bytes)?)
}

impl RecoveryContent {
    pub fn streams(&self) -> Result<Vec<RecoveryStream<'_>>> {
        let mut out = Vec::new();
        // What stands in for a missing part is made anew when the point is opened.
        for part in self.parts.entries() {
            out.push(RecoveryStream {
                name: format!("{PART}{}", part.name),
                bytes: self.parts.stored_bytes(part.name)?,
            });
        }
        let calculation = self.calculation.as_ref();
        for (name, bytes) in [
            (COMMENT, self.parts.comment()),
            (
                ENVELOPE,
                self.envelope.as_ref().map_or(&[][..], |p| p.original()),
            ),
            (CELLS, &self.cells),
            (CALCULATION, calculation.map_or(&[][..], |c| &c.settings)),
            (CACHES, calculation.map_or(&[][..], |c| &c.caches)),
            (STATES, calculation.map_or(&[][..], |c| &c.states)),
        ] {
            if !bytes.is_empty() {
                out.push(RecoveryStream {
                    name: name.to_owned(),
                    bytes,
                });
            }
        }
        Ok(out)
    }

    /// Whether a stream is the very same data as in `earlier`, so that it need not be read again.
    pub fn shares(&self, earlier: &Self, name: &str) -> bool {
        match name.strip_prefix(PART) {
            Some(part) => self.parts.unchanged(&earlier.parts, part),
            None => {
                name == ENVELOPE
                    && matches!((&self.envelope, &earlier.envelope), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
            }
        }
    }

    /// Whether this content came out of an encrypted file.
    pub fn is_protected(&self) -> bool {
        self.envelope.is_some()
    }

    /// What an imported file lost when its content was written in a current format.
    pub fn conversion(&self) -> &[ConversionDifference] {
        &self.converted
    }
}

pub struct Recovered {
    pub package: Package,
    pub document: Document,
    /// Stored results whose cell no longer holds a formula.
    pub skipped_results: usize,
}

fn delta(anchor: &Snapshot, snapshot: &Snapshot) -> Result<Option<Vec<u8>>> {
    if !calculation::fits(anchor, snapshot)? {
        return Ok(None);
    }
    snapshot
        .cells_since(anchor, MAX_DELTA_CELLS)?
        .map(|cells| {
            if cells.is_empty() {
                Ok(Vec::new())
            } else {
                calculation::write_cells(snapshot, &cells)
            }
        })
        .transpose()
}

impl Package {
    /// Capture a snapshot. With an earlier capture of this document only changed cells are encoded.
    pub fn capture_recovery(
        &self,
        snapshot: &Snapshot,
        earlier: Option<&RecoveryContent>,
    ) -> Result<RecoveryContent> {
        self.check_output(snapshot)?;
        let table = self.input.app() == DocumentApp::Table;
        if table
            && let Some(earlier) = earlier
            && earlier.anchor.version().document == snapshot.version().document
            && let Some(cells) = delta(&earlier.anchor, snapshot)?
        {
            let calculation = Some(Calculation::capture(&earlier.anchor, snapshot)?);
            return Ok(RecoveryContent {
                _room: room(&cells, calculation.as_ref())?,
                anchor: earlier.anchor.clone(),
                parts: earlier.parts.clone(),
                envelope: self.protection.clone(),
                converted: earlier.converted.clone(),
                cells,
                calculation,
            });
        }
        let mut converted = Vec::new();
        let parts = if matches!(self.input, Input::Import(_)) {
            let plan = self.plan_conversion(snapshot, self.input.app().default_format())?;
            converted = plan.differences().to_vec();
            Parts::index(plan.encode_confirmed()?.into())?
        } else {
            // The calculation streams keep what ODS has no field for, as in a conversion to XLSX.
            let keep = matches!(
                self.input,
                Input::Document(FileFormat::Ods(_)) | Input::Template(FileFormat::Ods(_))
            )
            .then_some(FileFormat::Xlsx(Conformance::Transitional));
            self.output_for(snapshot, keep)?
        };
        parts.check_size()?;
        let calculation = table
            .then(|| Calculation::capture(snapshot, snapshot))
            .transpose()?;
        Ok(RecoveryContent {
            _room: room(&[], calculation.as_ref())?,
            anchor: snapshot.clone(),
            parts,
            envelope: self.protection.clone(),
            converted,
            cells: Vec::new(),
            calculation,
        })
    }

    /// Rebuild a document from the streams alone. It has no source file and counts as unsaved.
    pub fn restore_recovery<E: From<Error>>(
        streams: impl IntoIterator<Item = std::result::Result<(String, Vec<u8>), E>>,
        credential: Option<&[u8]>,
    ) -> std::result::Result<Recovered, E> {
        let mut found = Streams::default();
        for stream in streams {
            let (name, bytes) = stream?;
            found.take(&name, bytes)?;
        }
        Ok(found.rebuild(credential)?)
    }
}

#[derive(Default)]
struct Streams {
    parts: Parts,
    envelope: Option<Vec<u8>>,
    cells: Vec<u8>,
    calculation: Vec<u8>,
    caches: Vec<u8>,
    states: Vec<u8>,
}

impl Streams {
    fn take(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        match name {
            COMMENT => self.parts.set_comment(bytes)?,
            ENVELOPE => self.envelope = Some(bytes),
            CELLS => self.cells = bytes,
            CALCULATION => self.calculation = bytes,
            CACHES => self.caches = bytes,
            STATES => self.states = bytes,
            _ => {
                let part = name.strip_prefix(PART).ok_or(Error::Integrity)?;
                self.parts.add_bytes(part, bytes)?;
            }
        }
        Ok(())
    }

    fn rebuild(self, credential: Option<&[u8]>) -> Result<Recovered> {
        let Self {
            parts,
            envelope,
            cells,
            calculation: head,
            caches,
            states,
        } = self;
        parts.check_size()?;
        let protection = envelope
            .map(|original| {
                Protection::restore(
                    original.into(),
                    credential.ok_or(Error::CredentialRequired)?,
                )
            })
            .transpose()?;
        let mut skipped_results = 0;
        let mut prepare = |model: &mut eoc_model::Model| {
            if !head.is_empty() {
                skipped_results = calculation::prepare(model, &head, &caches, &states)?;
            }
            Ok(())
        };
        let (mut package, document) =
            Package::decode_with(parts, None, None, Some(&mut prepare))
                .inspect_err(|code| eprintln!("stage=recovery_decode code={code:?}"))?;
        package.protection = protection.map(Arc::new);
        if !cells.is_empty() {
            let base = document.snapshot()?;
            let cells = calculation::read_cells(base.model(), &cells)?;
            document.replay_cells(&base, cells)?;
        }
        if !head.is_empty() {
            calculation::finish(&document, &head)?;
        }
        document.mark_recovered()?;
        Ok(Recovered {
            package,
            document,
            skipped_results,
        })
    }
}
