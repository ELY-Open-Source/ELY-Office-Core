mod drawing;
mod office;
pub(crate) use office::{decode_image_data, encode_image_data};
mod sheet;
pub(crate) use sheet::{WorkbookSource, reset_workbook_cache, workbook_sources};
mod word;

use std::sync::Arc;

use eoc_model::{Document, ExternalId, ExternalKey, Model, ModelError, Snapshot, Version};

use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Package, Parts, Result, odf, opc::Opc};

/// Whether a workbook can store this address of another one: an encoded relative or absolute URI
/// without credentials.
pub fn check_workbook_address(address: &str) -> Result<()> {
    crate::sheet::links::check_target(address)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalKind {
    Image,
    Workbook,
    LinkedObject,
    Field,
}

pub struct ExternalLink<'a> {
    pub id: ExternalId,
    pub source: &'a str,
    pub part: &'a str,
    pub kind: ExternalKind,
    pub cache: Option<&'a [u8]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExternalNotice {
    pub id: ExternalId,
    pub version: Version,
}

pub struct ExternalGrant<'a> {
    package: &'a Package,
    document: &'a Document,
    binding: &'a Binding,
}

pub(super) struct Binding {
    key: ExternalKey,
    link: Candidate,
}

struct Candidate {
    source: String,
    part: String,
    kind: ExternalKind,
    cache: Option<Arc<[u8]>>,
    target: Target,
}

#[derive(PartialEq, Eq)]
enum Target {
    Drawing(drawing::Anchor),
    Office(office::Anchor),
    Sheet(sheet::Anchor),
    Word(word::Anchor),
}

impl Candidate {
    fn source_at<'a>(&'a self, snapshot: &'a Snapshot) -> Option<&'a str> {
        match &self.target {
            Target::Sheet(anchor) => snapshot.model().workbook_link(&anchor.index),
            _ => Some(&self.source),
        }
    }

    fn current(&self, snapshot: &Snapshot) -> bool {
        self.source_at(snapshot) == Some(self.source.as_str())
    }

    fn reserve(out: &mut Vec<Self>, remaining: &mut usize, sizes: &[usize]) -> Result<()> {
        let slot = remaining
            .checked_sub(size_of::<Self>())
            .ok_or(Error::Limit)?;
        *remaining = sizes.iter().try_fold(slot, |left, &size| {
            left.checked_sub(size).ok_or(Error::Limit)
        })?;
        out.try_reserve(1).map_err(|_| Error::Limit)
    }

    fn same_link(&self, other: &Self) -> bool {
        self.source == other.source
            && self.part == other.part
            && self.kind == other.kind
            && self.target == other.target
    }

    fn write(&self, parts: &mut Parts, value: &[u8]) -> Result<()> {
        match &self.target {
            Target::Drawing(anchor) => drawing::write(parts, &self.part, anchor, value),
            Target::Office(anchor) => office::write(parts, &self.part, anchor, value),
            Target::Sheet(anchor) => sheet::write(parts, &self.part, anchor, value),
            Target::Word(anchor) => word::write(parts, &self.part, anchor, value),
        }
    }
}

fn scan(parts: &Parts, book: Option<&Opc<'_>>) -> Result<Vec<Candidate>> {
    let mut found = Vec::new();
    if let Some(book) = book {
        drawing::read(parts, book, &mut found)?;
        match book.input.app() {
            DocumentApp::Doc => word::read(parts, book, &mut found)?,
            DocumentApp::Table => sheet::read(parts, book, &mut found)?,
            DocumentApp::Show => {}
        }
    } else {
        office::read(parts, &mut found)?;
    }
    let mut budget = MAX_EXPANDED_BYTES;
    for link in &found {
        if link.source.is_empty() || link.source.contains('\0') {
            return Err(Error::InvalidPackage);
        }
        for size in [
            link.source.len(),
            link.part.len(),
            link.cache.as_ref().map_or(0, |v| v.len()),
        ] {
            budget = budget.checked_sub(size).ok_or(Error::Limit)?;
        }
    }
    Ok(found)
}

/// `book` is the opened OOXML package, absent for ODF.
pub(super) fn bind(
    parts: &Parts,
    book: Option<&Opc<'_>>,
    model: &mut Model,
) -> Result<Vec<Binding>> {
    let candidates = scan(parts, book)?;
    let mut links = Vec::with_capacity(candidates.len());
    for link in candidates {
        let key = model.record_external(link.cache.clone())?;
        links.push(Binding { key, link });
    }
    if !links.is_empty() {
        let missing = links
            .iter()
            .filter(|item| item.link.cache.is_none())
            .count();
        eprintln!(
            "stage=external_index count={} unresolved={missing}",
            links.len()
        );
    }
    Ok(links)
}

impl Package {
    pub fn external_links<'a>(&'a self, snapshot: &'a Snapshot) -> Result<Vec<ExternalLink<'a>>> {
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if self.loader.is_some() || snapshot.version().external < self.base.version().external {
            return Err(Error::Incomplete);
        }
        let mut visible = Vec::with_capacity(self.links.len());
        for item in &self.links {
            let Some(source) = item.link.source_at(snapshot) else {
                continue;
            };
            let id = item.key.id();
            visible.push(ExternalLink {
                id,
                source,
                part: &item.link.part,
                kind: item.link.kind,
                cache: if source == item.link.source {
                    snapshot.model().external(id)?
                } else {
                    None
                },
            });
        }
        Ok(visible)
    }

    pub fn authorize_external<'a>(
        &'a self,
        document: &'a Document,
        id: ExternalId,
    ) -> Result<ExternalGrant<'a>> {
        let snapshot = document.snapshot()?;
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if self.loader.is_some() {
            return Err(Error::Incomplete);
        }
        let binding = self
            .links
            .iter()
            .find(|binding| binding.key.id() == id)
            .ok_or(ModelError::WrongDocument)?;
        if !binding.link.current(&snapshot) {
            return Err(Error::SourceChanged);
        }
        crate::opc::clean::check_external(&binding.link.source)?;
        eprintln!("stage=external_authorize kind={:?}", binding.link.kind);
        Ok(ExternalGrant {
            package: self,
            document,
            binding,
        })
    }

    pub(super) fn has_external_updates(&self, snapshot: &Snapshot) -> Result<bool> {
        for binding in &self.links {
            if !binding.link.current(snapshot) {
                continue;
            }
            if snapshot.model().external(binding.key.id())? != binding.link.cache.as_deref() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn write_links(&self, snapshot: &Snapshot, out: &mut Parts) -> Result<()> {
        let mut updated = false;
        for binding in &self.links {
            if !binding.link.current(snapshot) {
                continue;
            }
            let cache = snapshot.model().external(binding.key.id())?;
            if cache != binding.link.cache.as_deref() {
                if !updated {
                    self.verify_links(snapshot, out, None, true)?;
                }
                binding
                    .link
                    .write(out, cache.ok_or(Error::Unrepresentable)?)?;
                updated = true;
            }
        }
        if updated {
            self.verify_links(snapshot, out, None, false)?;
        }
        Ok(())
    }

    fn verify_links(
        &self,
        snapshot: &Snapshot,
        parts: &Parts,
        pending: Option<(ExternalId, &[u8])>,
        base_cache: bool,
    ) -> Result<()> {
        let book = (!parts.contains(odf::MIME))
            .then(|| Opc::open(parts))
            .transpose()?;
        let mut actual = scan(parts, book.as_ref())?.into_iter();
        for binding in &self.links {
            let Some(source) = binding.link.source_at(snapshot) else {
                continue;
            };
            let current = actual.next().ok_or(Error::Unrepresentable)?;
            if source != binding.link.source {
                if current.source != source
                    || current.target != binding.link.target
                    || current.part != binding.link.part
                    || current.kind != ExternalKind::Workbook
                    || current.cache.is_some()
                {
                    return Err(Error::Unrepresentable);
                }
                continue;
            }
            let id = binding.key.id();
            let expected = match pending {
                Some((key, bytes)) if key == id => Some(bytes),
                _ if base_cache => binding.link.cache.as_deref(),
                _ => snapshot.model().external(id)?,
            };
            if !binding.link.same_link(&current) || current.cache.as_deref() != expected {
                return Err(Error::Unrepresentable);
            }
        }
        for link in actual {
            let Target::Sheet(anchor) = &link.target else {
                return Err(Error::Unrepresentable);
            };
            if self.base.model().workbook_link(&anchor.index).is_some()
                || !link.current(snapshot)
                || link.cache.is_some()
            {
                return Err(Error::Unrepresentable);
            }
        }
        Ok(())
    }
}

impl ExternalGrant<'_> {
    pub fn notify_changed(&self) -> Result<ExternalNotice> {
        let snapshot = self.document.snapshot()?;
        if !self.binding.link.current(&snapshot) {
            return Err(Error::SourceChanged);
        }
        let version = snapshot.version();
        eprintln!(
            "stage=external_changed revision={} external={}",
            version.revision, version.external
        );
        Ok(ExternalNotice {
            id: self.binding.key.id(),
            version,
        })
    }

    pub fn update(&self, expected: Version, bytes: &[u8]) -> Result<Snapshot> {
        self.apply(expected, bytes).inspect_err(|code| {
            eprintln!(
                "stage=external_update revision={} code={code:?}",
                expected.revision
            );
        })
    }

    fn apply(&self, expected: Version, bytes: &[u8]) -> Result<Snapshot> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let before = self.document.snapshot()?;
        let actual = before.version();
        if expected.document != actual.document {
            return Err(ModelError::WrongDocument.into());
        }
        if expected != actual || !self.binding.link.current(&before) {
            return Err(Error::SourceChanged);
        }
        let id = self.binding.key.id();
        self.package.check_output(&before)?;
        before.model().check_external_input()?;
        if before.model().external(id)? != Some(bytes) {
            let mut candidate = self.package.output(&before)?;
            self.package
                .verify_links(&before, &candidate, None, false)?;
            self.binding.link.write(&mut candidate, bytes)?;
            candidate.check_size()?;
            self.package
                .verify_links(&before, &candidate, Some((id, bytes)), false)?;
        }
        let link = &self.binding.link;
        let next = if let Target::Sheet(anchor) = &link.target {
            let sheets = sheet::inputs(
                &self.package.parts,
                &link.part,
                anchor,
                bytes,
                before.model().calculation_settings().date_system,
            )?;
            self.document.update_workbook(
                expected,
                &self.binding.key,
                Arc::from(bytes),
                &anchor.index,
                sheets,
            )?
        } else {
            self.document
                .update_external(expected, &self.binding.key, Arc::from(bytes))?
        };
        eprintln!(
            "stage=external_update revision={} external={}",
            next.version().revision,
            next.version().external
        );
        Ok(next)
    }
}
