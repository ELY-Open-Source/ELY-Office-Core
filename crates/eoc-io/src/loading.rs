use std::fs::File;
use std::sync::Arc;

use eoc_model::quota::{self, Quota};
use eoc_model::{DiagnosticKind, Document, DocumentId, Location, Model, ModelError, Snapshot};

use crate::{
    DocumentApp, Error, Input, MAX_EXPANDED_BYTES, Package, PartInfo, Parts, Result, odf, probe,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub loaded: usize,
    pub total: usize,
}

impl Progress {
    fn check(self) -> CheckProgress {
        if self.loaded < self.total {
            CheckProgress::Loading(self)
        } else {
            CheckProgress::Pending
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckProgress {
    Loading(Progress),
    Pending,
    Complete,
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoadProgress {
    pub body: Progress,
    pub parts: Progress,
    pub page_count: CheckProgress,
    pub search: CheckProgress,
    pub formulas: CheckProgress,
    pub compatibility: CheckProgress,
}

pub struct LoadBatch {
    document: DocumentId,
    start: usize,
    end: usize,
    pub(super) model: Model,
    pub(super) staged: Option<Parts>,
    navigation: Option<eoc_model::SlideNavigation>,
    settlement: Option<eoc_model::Settlement>,
    links: Vec<crate::external::Binding>,
    remaining: usize,
}

/// Completes a model that has been read in full, before it is published.
type Prepare<'a> = &'a mut dyn FnMut(&mut Model) -> Result<()>;

impl Package {
    pub fn open_first_bytes(bytes: &[u8], units: usize) -> Result<(Self, Document)> {
        Self::open_bytes(bytes, None, Some(units))
            .inspect_err(|code| eprintln!("stage=first_open size={} code={code:?}", bytes.len()))
    }

    pub fn open_first(file: &File, units: usize) -> Result<(Self, Document)> {
        Self::open_source(file, None, Some(units))
            .inspect_err(|code| eprintln!("stage=first_open code={code:?}"))
    }

    pub(super) fn decode(
        parts: Parts,
        first: Option<usize>,
        embedded: Option<crate::chart::Embedding<'_>>,
    ) -> Result<(Self, Document)> {
        Self::decode_with(parts, first, embedded, None)
    }

    pub(super) fn decode_with(
        mut parts: Parts,
        first: Option<usize>,
        embedded: Option<crate::chart::Embedding<'_>>,
        prepare: Option<Prepare<'_>>,
    ) -> Result<(Self, Document)> {
        if first == Some(0) {
            return Err(Error::InvalidRange);
        }
        crate::opc::missing::fill(&mut parts)?;
        odf::missing::fill(&mut parts)?;
        let mut model = Model::default();
        let end = first.unwrap_or(usize::MAX);
        let (probe, book) = probe::inspect(&parts, None)?;
        // Memory bounds an OOXML sheet, whose cells each have markup. An ODF repeat count has none.
        let mut remaining = if book.is_some() && probe.input.app() == DocumentApp::Table {
            quota::limit(Quota::MemoryBytes) as usize
        } else {
            MAX_EXPANDED_BYTES
        };
        let total = match &book {
            Some(book) => {
                crate::opc::missing::report_document(book, &mut model)?;
                let total = book.read_range(0..end, &mut model, &mut remaining)?;
                crate::opc::missing::report_pages(book, &mut model, 0)?;
                total
            }
            None => {
                odf::missing::report(&parts, &mut model)?;
                odf::read_range(
                    &parts,
                    probe.input.app(),
                    0..end,
                    &mut model,
                    &mut remaining,
                )?
            }
        };
        crate::opc::missing::report_boxes(&parts, &mut model)?;
        let show_settings = if probe.input.app() == DocumentApp::Show {
            let records = parts
                .check_show_comment()
                .and_then(|()| crate::keep::decode(parts.comment(), total))
                .inspect_err(|error| eprintln!("stage=show_comment_read code={error:?}"));
            crate::deck::bind(&mut model, 0, end.min(total), &records)?;
            crate::deck::properties(&parts, &mut model, 0, total, first.is_some())?;
            if end >= total {
                model.record_slide_navigation(&crate::deck::navigation(&parts, None, &model)?)?;
            }
            records
        } else {
            Ok(std::collections::BTreeMap::new())
        };
        if book.as_ref().is_some_and(|b| b.has_macros)
            || (book.is_none() && probe.read_only && odf::has_macros(&parts)?)
        {
            model.report(DiagnosticKind::MacroEnabled, Location::Document)?;
        }
        if book.as_ref().is_some_and(|b| b.write_protected) {
            model.report(DiagnosticKind::ReadOnlyDocument, Location::Document)?;
        }
        if probe.read_only && crate::signature::present(&parts)? {
            model.report(DiagnosticKind::SignedDocument, Location::Document)?;
        }
        if first.is_none() {
            for name in parts.names() {
                parts.bytes(name)?;
            }
        }
        let links = if end < total {
            model.report(DiagnosticKind::Loading, Location::Document)?;
            Vec::new()
        } else {
            crate::external::bind(&parts, book.as_ref(), &mut model)?
        };
        let embedded_chart = if let Some(source) = embedded {
            let book = book.as_ref().ok_or(Error::InvalidPackage)?;
            if !matches!(probe.input, Input::Document(crate::FileFormat::Xlsx(_)))
                || first.is_some()
            {
                return Err(Error::InvalidPackage);
            }
            Some(crate::chart::bind(book, &mut model, &source)?)
        } else {
            None
        };
        let body = Progress {
            loaded: end.min(total),
            total,
        };
        if let Some(prepare) = prepare {
            prepare(&mut model)?;
        }
        if let Some(rule) = crate::limits::rule(probe.input) {
            model.limit_format(rule);
        }
        let (document, loader) = Document::begin_load(model, probe.read_only)?;
        let base = document.snapshot()?;
        Ok((
            Self {
                input: probe.input,
                read_only: probe.read_only,
                base,
                links,
                parts,
                protection: None,
                imported: None,
                source_cursor: std::sync::Mutex::new(()),
                show_settings,
                embedded_chart,
                grafts: Default::default(),
                body,
                remaining,
                loader: (end < total).then_some(loader),
            },
            document,
        ))
    }

    pub fn parts(&self) -> impl ExactSizeIterator<Item = PartInfo<'_>> {
        self.parts.entries()
    }

    pub fn part(&self, name: &str) -> Result<&[u8]> {
        self.parts.bytes(name)
    }

    pub fn slide_media(
        &self,
        snapshot: &Snapshot,
        id: eoc_model::ObjectId,
    ) -> Result<Option<eoc_model::SlideMedia>> {
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        let mut resources = crate::slides::media::assets::Resources::new(&self.parts);
        Ok(resources
            .resolve(snapshot.model().slide_media(id)?)?
            .map(std::borrow::Cow::into_owned))
    }

    pub(super) fn materialize_media(&self, snapshot: &Snapshot) -> Result<Option<Snapshot>> {
        let mut resources = crate::slides::media::assets::Resources::new(&self.parts);
        let mut edits = Vec::new();
        for &id in snapshot.model().order() {
            if let Some(std::borrow::Cow::Owned(media)) =
                resources.resolve(snapshot.model().slide_media(id)?)?
            {
                edits.push((id, media));
            }
        }
        if edits.is_empty() {
            return Ok(None);
        }
        Ok(Some(snapshot.preview_edit(|tx| {
            for (id, media) in edits {
                tx.set_slide_media(id, Some(media))?;
            }
            Ok(())
        })?))
    }

    pub fn check_source(&self, file: &File) -> Result<()> {
        self.with_cursor(|| {
            Parts::check_bytes(file, &self.source_bytes().ok_or(Error::NeedsNewFile)?)
        })?
    }

    /// Run a read of the source file while nothing else moves its cursor.
    pub fn with_cursor<T>(&self, read: impl FnOnce() -> T) -> Result<T> {
        // Take the I/O slot before the cursor lock, never while holding it.
        crate::parts::blocking(|| {
            let _cursor = self
                .source_cursor
                .lock()
                .map_err(|_| Error::SourceLockPoisoned)?;
            Ok(read())
        })?
    }

    /// Refuse a credential that would not have opened this package.
    pub fn check_credential(&self, credential: Option<&[u8]>) -> Result<()> {
        let Some(protection) = &self.protection else {
            return Ok(());
        };
        let given = credential
            .filter(|given| !given.is_empty())
            .ok_or(Error::CredentialRequired)?;
        if given != protection.credential() {
            return Err(Error::InvalidCredential);
        }
        Ok(())
    }

    /// The exact bytes this package was opened from, still encrypted if the file was.
    pub fn source_bytes(&self) -> Option<Arc<[u8]>> {
        if let Some(imported) = &self.imported {
            return Some(imported.bytes.clone());
        }
        match &self.protection {
            Some(protection) => Some(protection.source_bytes()),
            None => self.parts.source_bytes(),
        }
    }

    pub fn load_progress(&self) -> LoadProgress {
        let parts = Progress {
            total: self.parts().len(),
            loaded: self.parts().filter(|p| p.loaded).count(),
        };
        let app = self.input.app();
        let body = self.body;
        LoadProgress {
            parts,
            body,
            page_count: if app == DocumentApp::Show {
                CheckProgress::Complete
            } else {
                body.check()
            },
            search: body.check(),
            formulas: if app == DocumentApp::Table {
                body.check()
            } else {
                CheckProgress::NotApplicable
            },
            compatibility: if body.loaded < body.total {
                body.check()
            } else {
                parts.check()
            },
        }
    }

    pub fn prepare_load(&self, units: usize) -> Result<Option<LoadBatch>> {
        self.prepare_from(units, &self.parts)
    }

    pub(super) fn prepare_from(&self, units: usize, parts: &Parts) -> Result<Option<LoadBatch>> {
        if units == 0 {
            return Err(Error::InvalidRange);
        }
        let Some(loader) = &self.loader else {
            return Ok(None);
        };
        let start = self.body.loaded;
        let end = start.saturating_add(units).min(self.body.total);
        let mut remaining = self.remaining;
        let mut model = Model::default();
        let imported = matches!(self.input, Input::Import(_));
        let book = if imported || parts.contains(odf::MIME) {
            None
        } else {
            Some(crate::opc::Opc::open(parts)?)
        };
        let total = if let Input::Import(format) = self.input {
            let imported = self.imported.as_ref().ok_or(Error::InvalidPackage)?;
            let (chunk, _, count) = crate::legacy::read(format, &imported.bytes, start..end)?;
            model = chunk;
            Ok(count)
        } else if let Some(book) = &book {
            book.read_range(start..end, &mut model, &mut remaining)
                .and_then(|total| {
                    crate::opc::missing::report_pages(book, &mut model, start)?;
                    Ok(total)
                })
        } else {
            odf::read_range(
                parts,
                self.input.app(),
                start..end,
                &mut model,
                &mut remaining,
            )
        }
        .inspect_err(|code| {
            eprintln!("stage=load_prepare start={start} end={end} code={code:?}")
        })?;
        if total != self.body.total {
            return Err(Error::SourceChanged);
        }
        crate::opc::missing::report_boxes(parts, &mut model)?;
        let mut navigation = None;
        if self.input.app() == DocumentApp::Show {
            crate::deck::bind(&mut model, start, end, &self.show_settings)?;
            if self.imported.is_none() {
                crate::deck::properties(parts, &mut model, start, total, true)?;
            }
            if end == total {
                let previous = Some(self.base.model());
                navigation = Some(if let Some(imported) = &self.imported {
                    crate::legacy::shows(&imported.bytes, previous, &model)?
                } else {
                    crate::deck::navigation(parts, previous, &model)?
                });
            }
        }
        let mut settlement = None;
        if end == total && self.input.app() == DocumentApp::Table && self.imported.is_none() {
            let mut whole = loader.combined(&model)?;
            settlement = Some(crate::settle::workbook(parts, &mut whole, &mut remaining)?);
        }
        let links = if end < total {
            model.report(DiagnosticKind::Loading, Location::Document)?;
            Vec::new()
        } else if self.imported.is_some() {
            Vec::new()
        } else {
            crate::external::bind(parts, book.as_ref(), &mut model)?
        };
        Ok(Some(LoadBatch {
            document: self.base.version().document,
            start,
            end,
            model,
            staged: None,
            navigation,
            settlement,
            links,
            remaining,
        }))
    }

    pub fn publish_load(&mut self, document: &Document, batch: LoadBatch) -> Result<()> {
        if batch.document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if batch.start != self.body.loaded {
            return Err(Error::StaleLoad);
        }
        let loader = self.loader.as_mut().ok_or(Error::StaleLoad)?;
        self.base = if let Some(navigation) = batch.navigation {
            loader.append_slides(document, batch.model, &navigation)?
        } else if let Some(settlement) = &batch.settlement {
            loader.append_settled(document, batch.model, settlement)?
        } else {
            loader.append(document, batch.model)?
        };
        if let Some(staged) = batch.staged {
            self.parts.publish(staged);
        } else {
            self.parts.workbook_bytes = None;
        }
        self.body.loaded = batch.end;
        self.remaining = batch.remaining;
        self.links = batch.links;
        if batch.end == self.body.total {
            self.loader = None;
        }
        eprintln!(
            "stage=load_publish start={} end={} total={} external={}",
            batch.start,
            batch.end,
            self.body.total,
            self.base.version().external
        );
        Ok(())
    }
}
