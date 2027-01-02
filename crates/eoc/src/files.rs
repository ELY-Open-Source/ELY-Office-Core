use std::collections::BTreeMap;
use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_io::{DocumentApp, FileFormat, Input, Package, Result, StreamProgress};
use eoc_model::memory::Account;
use eoc_model::{CellAddress, CellKind, Document, DocumentId, ModelError, Snapshot, Version};
use eoc_table::calculation::{self, Calculator, Command, Failure, Mode, Report};
use eoc_table::eval::Context;

use crate::storage::Bound;
use crate::{FileError, FileTarget, LoadBatch, LoadProgress, PartInfo, Session, Source};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveTarget {
    Original,
    NewFile,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SavePlan {
    Unchanged,
    Write(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkbookSaveError {
    File(FileError),
    Calculation(calculation::Error),
    Failed(BTreeMap<CellAddress, Failure>),
    RecalculateOrSaveAs(CellAddress),
}

impl From<FileError> for WorkbookSaveError {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

impl From<ModelError> for WorkbookSaveError {
    fn from(error: ModelError) -> Self {
        Self::File(FileError::Model(error))
    }
}

/// A parsed file with the fingerprint of the bytes it came from.
pub(crate) struct Hashed(
    pub Package,
    pub eoc_model::Document,
    pub Option<crate::Fingerprint>,
);

pub(crate) fn hashed((package, document): (Package, eoc_model::Document)) -> Result<Hashed> {
    let content = package
        .source_bytes()
        .map(|bytes| crate::Fingerprint::of(&bytes));
    Ok(Hashed(package, document, content))
}

impl<'a> Session<'a> {
    pub fn create(&mut self, format: FileFormat) -> Result<DocumentId> {
        let (account, (package, document)) = self.admit(|| Package::create(format))?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    pub fn create_from_template(
        &mut self,
        format: FileFormat,
        template: eoc_doc::Template<'_>,
    ) -> Result<DocumentId> {
        if format.app() != eoc_io::DocumentApp::Doc {
            return Err(FileError::Unsupported);
        }
        let (package, document) = Package::create(format)?;
        let edited = document.edit(document.snapshot()?.version(), |tx| {
            eoc_doc::apply_template(tx, template)
        })?;
        self.open_bytes(&package.encode(&edited)?)
    }

    pub fn word_chart_count(&self, parent: DocumentId) -> Result<usize> {
        self.package(parent)?.word_chart_count()
    }

    pub fn open_word_chart(
        &mut self,
        parent: DocumentId,
        index: usize,
    ) -> Result<(DocumentId, eoc_model::ObjectId)> {
        let package = self.package(parent)?;
        let (account, (chart, document, id)) = self
            .admit(|| package.open_word_chart(index))
            .inspect_err(|code| {
                eprintln!("stage=word_chart_open parent={parent:?} index={index} code={code:?}")
            })?;
        let child = self.attach(account, document, None, None)?;
        self.documents
            .get_mut(&child)
            .ok_or(eoc_model::ModelError::WrongDocument)?
            .word_chart = Some(Box::new(chart));
        Ok((child, id))
    }

    pub fn encode_with_word_charts(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        charts: &[&Snapshot],
    ) -> Result<Vec<u8>> {
        let (_, package) = self.save_source(snapshot, target)?;
        let mut pairs = Vec::new();
        pairs
            .try_reserve_exact(charts.len())
            .map_err(|_| FileError::Limit)?;
        for &data in charts {
            let doc = self.lookup(data.version().document)?;
            let chart = doc
                .word_chart
                .as_deref()
                .ok_or(eoc_model::ModelError::WrongDocument)?;
            pairs.push((chart, data));
        }
        let id = snapshot.version().document;
        self.commit(id, || package.encode_with_word_charts(snapshot, &pairs))
            .inspect_err(|code| {
                eprintln!(
                    "stage=word_chart_save revision={} charts={} code={code:?}",
                    snapshot.version().revision,
                    charts.len()
                )
            })
    }

    pub fn open_embedded_chart(
        &mut self,
        chart: &str,
        workbook: &[u8],
        relation: &str,
    ) -> Result<(DocumentId, eoc_model::ObjectId)> {
        let (account, (package, document, id)) =
            self.admit(|| eoc_io::chart::read_embedded(chart, workbook, relation))?;
        Ok((self.attach(account, document, None, Some(package))?, id))
    }

    pub fn encode_embedded_chart(
        &self,
        snapshot: &Snapshot,
        id: eoc_model::ObjectId,
        relation: &str,
    ) -> Result<(String, Vec<u8>)> {
        let (_, book) = self.save_source(snapshot, SaveTarget::NewFile)?;
        self.commit(snapshot.version().document, || {
            eoc_io::chart::write_embedded(book, snapshot, id, relation)
        })
    }

    pub fn import_delimited(&mut self, preview: crate::delimited::Preview) -> Result<DocumentId> {
        let (account, (package, document)) = self.admit(|| preview.open())?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    pub fn open_bytes(&mut self, data: &[u8]) -> Result<DocumentId> {
        let (account, (package, document)) = self.admit(|| Package::open(data))?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    pub fn open_workbook_bytes(
        &mut self,
        data: &[u8],
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<DocumentId> {
        let (account, (package, document)) =
            self.admit(|| Package::open_workbook(data, first, observe))?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    pub fn open_workbook(
        &mut self,
        source: Source<'a>,
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<DocumentId> {
        if let Some(id) = self.find_opened(&source)? {
            return Ok(id);
        }
        let opened = self.admit(|| {
            hashed(Package::open_workbook_file(
                source.file,
                source.credential,
                first,
                observe,
            )?)
        })?;
        self.attach_source(source, opened)
    }

    pub fn open_encrypted_bytes(&mut self, data: &[u8], credential: &[u8]) -> Result<DocumentId> {
        let (account, (package, document)) =
            self.admit(|| Package::open_bytes(data, Some(credential), None))?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    /// Open a file, or return the document that already has it open for writing.
    pub fn open(&mut self, source: Source<'a>) -> Result<DocumentId> {
        if let Some(id) = self.find_opened(&source)? {
            return Ok(id);
        }
        self.open_again(source)
    }

    pub(crate) fn open_again(&mut self, source: Source<'a>) -> Result<DocumentId> {
        let opened =
            self.admit(|| hashed(Package::open_source(source.file, source.credential, None)?))?;
        self.attach_source(source, opened)
    }

    pub fn open_first(&mut self, source: Source<'a>, units: usize) -> Result<DocumentId> {
        if let Some(id) = self.find_opened(&source)? {
            return Ok(id);
        }
        let opened = self.admit(|| {
            hashed(Package::open_source(
                source.file,
                source.credential,
                Some(units),
            )?)
        })?;
        self.attach_source(source, opened)
    }

    pub(crate) fn attach_source(
        &mut self,
        source: Source<'a>,
        (account, Hashed(package, document, content)): (Account, Hashed),
    ) -> Result<DocumentId> {
        let owner =
            (!matches!(package.input(), Input::Template(_) | Input::Import(_))).then_some(source);
        let target = match &owner {
            Some(source) => {
                let content = content.ok_or(FileError::NeedsNewFile)?;
                Some(FileTarget::opened(source.file, content)?)
            }
            None => None,
        };
        let id = self.attach(account, document, owner, Some(package))?;
        if let Some(target) = target {
            self.set_file_target(id, target)?;
        }
        Ok(id)
    }

    pub fn open_first_bytes(&mut self, data: &[u8], units: usize) -> Result<DocumentId> {
        let (account, (package, document)) =
            self.admit(|| Package::open_first_bytes(data, units))?;
        Ok(self.attach(account, document, None, Some(package))?)
    }

    pub(crate) fn package(&self, id: DocumentId) -> Result<&Package> {
        self.lookup(id)?
            .package
            .as_deref()
            .ok_or(FileError::Unsupported)
    }

    pub fn edit_slideshow(&mut self, id: DocumentId) -> Result<DocumentId> {
        let package = self.package(id)?;
        if let Some(source) = &self.lookup(id)?.source {
            package.check_source(source.file)?;
        }
        let (account, (copy, document)) = self.admit(|| package.edit_slideshow())?;
        Ok(self.attach(account, document, None, Some(copy))?)
    }

    pub fn input(&self, id: DocumentId) -> Result<Input> {
        Ok(self.package(id)?.input())
    }

    pub fn encryption(&self, id: DocumentId) -> Result<Option<crate::Encryption>> {
        Ok(self.package(id)?.encryption())
    }

    pub fn parts(&self, id: DocumentId) -> Result<impl ExactSizeIterator<Item = PartInfo<'_>>> {
        Ok(self.package(id)?.parts())
    }

    pub fn part(&self, id: DocumentId, name: &str) -> Result<&[u8]> {
        let package = self.package(id)?;
        self.work(id, || package.part(name))
    }

    pub fn slide_media(
        &self,
        snapshot: &Snapshot,
        id: eoc_model::ObjectId,
    ) -> Result<Option<eoc_model::SlideMedia>> {
        let document = snapshot.version().document;
        let package = self.package(document)?;
        self.work(document, || package.slide_media(snapshot, id))
    }

    pub fn check_show_comment(&self, id: DocumentId) -> Result<()> {
        self.package(id)?.check_show_comment()
    }

    pub fn check_source(&self, id: DocumentId, current: &std::fs::File) -> Result<()> {
        let doc = self.lookup(id)?;
        if doc.source.is_none() && doc.bound.is_none() {
            return Err(FileError::NeedsNewFile);
        }
        let target = doc.file.target.ok_or(FileError::Unsupported)?;
        let read = || crate::Fingerprint::read(current);
        let found = match &doc.package {
            Some(package) => package.with_cursor(read)?,
            None => crate::tasks::disk(read),
        };
        if found? != target.fingerprint {
            return Err(FileError::SourceChanged);
        }
        Ok(())
    }

    pub fn load_progress(&self, id: DocumentId) -> Result<LoadProgress> {
        Ok(self.package(id)?.load_progress())
    }

    pub fn prepare_load(&self, id: DocumentId, units: usize) -> Result<Option<LoadBatch>> {
        let package = self.package(id)?;
        let units = self.lookup(id)?.account.ledger().batch(units);
        self.on_slot(Some(id), || self.work(id, || package.prepare_load(units)))?
    }

    pub fn prepare_workbook_load(
        &self,
        id: DocumentId,
        units: usize,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Option<LoadBatch>> {
        let package = self.package(id)?;
        let units = self.lookup(id)?.account.ledger().batch(units);
        self.on_slot(Some(id), || {
            self.work(id, || package.prepare_workbook_load(units, observe))
        })?
    }

    pub fn publish_load(&mut self, id: DocumentId, batch: LoadBatch) -> Result<()> {
        let doc = self
            .documents
            .get_mut(&id)
            .ok_or(eoc_model::ModelError::WrongDocument)?;
        // An output job shares only a fully loaded package, which has no batch left to publish.
        let result = Arc::get_mut(doc.package.as_mut().ok_or(FileError::Unsupported)?)
            .ok_or(FileError::StaleLoad)?
            .publish_load(&doc.document, batch);
        doc.file.record_load(result);
        result
    }

    pub fn external_links<'b>(
        &'b self,
        snapshot: &'b Snapshot,
    ) -> Result<Vec<crate::ExternalLink<'b>>> {
        self.package(snapshot.version().document)?
            .external_links(snapshot)
    }

    pub fn authorize_external(
        &self,
        document: DocumentId,
        id: eoc_model::ExternalId,
    ) -> Result<crate::ExternalGrant<'_>> {
        self.package(document)?
            .authorize_external(self.document(document)?, id)
    }

    pub fn plan_macro_free_copy(&self, snapshot: &Snapshot) -> Result<crate::MacroFreeCopy<'_>> {
        let doc = self.lookup(snapshot.version().document)?;
        let package = doc.package.as_ref().ok_or(FileError::Unsupported)?;
        if let Some(source) = &doc.source {
            package.check_source(source.file)?;
        }
        package.plan_macro_free_copy(snapshot)
    }

    pub fn plan_unsigned_copy(&self, snapshot: &Snapshot) -> Result<crate::SignatureImpact> {
        let id = snapshot.version().document;
        let package = self.package(id)?;
        if let Some(source) = &self.lookup(id)?.source {
            package.check_source(source.file)?;
        }
        package.plan_unsigned_copy(snapshot)
    }

    pub fn open_unsigned_copy(
        &mut self,
        impact: crate::SignatureImpact,
        confirmed: bool,
    ) -> Result<DocumentId> {
        let id = impact.source().document;
        let doc = self.lookup(id)?;
        if doc.document.snapshot()?.version() != impact.source() {
            return Err(FileError::SourceChanged);
        }
        let package = self.package(id)?;
        if let Some(source) = &doc.source {
            package.check_source(source.file)?;
        }
        let (account, (copy, document)) =
            self.admit(|| package.open_unsigned_copy(impact, confirmed))?;
        Ok(self.attach(account, document, None, Some(copy))?)
    }

    pub fn plan_slide_range(
        &self,
        snapshot: &Snapshot,
        slides: &[crate::model::SlideId],
        target: FileFormat,
        options: crate::SlideRangeOptions,
    ) -> Result<crate::SlideRange<'_>> {
        self.package(snapshot.version().document)?
            .plan_slide_range(snapshot, slides, target, options)
    }

    /// What `target` cannot store. Show this list before a conversion that would be refused.
    pub fn show_conflicts(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
    ) -> Result<Vec<crate::ShowConflict>> {
        self.package(snapshot.version().document)?
            .show_conflicts(snapshot, target)
    }

    pub fn plan_document_range(
        &self,
        snapshot: &Snapshot,
        selection: crate::DocumentSelection,
        target: FileFormat,
        options: crate::DocumentRangeOptions,
    ) -> Result<crate::DocumentRange<'_>> {
        self.package(snapshot.version().document)?
            .plan_document_range(snapshot, selection, target, options)
    }

    pub fn plan_sheet_range(
        &self,
        snapshot: &Snapshot,
        ranges: &[crate::model::CellRange],
        target: FileFormat,
        options: crate::SheetRangeOptions,
    ) -> Result<crate::SheetRange<'_>> {
        self.package(snapshot.version().document)?
            .plan_sheet_range(snapshot, ranges, target, options)
    }

    pub fn plan_conversion(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
    ) -> Result<crate::Conversion<'_>> {
        self.package(snapshot.version().document)?
            .plan_conversion(snapshot, target)
    }

    pub fn prepare_workbook_save(
        &self,
        expected: Version,
        target: SaveTarget,
        calculator: &mut Calculator,
        context: Context,
        cancel: Arc<AtomicBool>,
    ) -> std::result::Result<(Report, SavePlan), WorkbookSaveError> {
        self.on_slot(Some(expected.document), || {
            self.save_workbook(expected, target, calculator, context, cancel)
        })?
    }

    fn save_workbook(
        &self,
        expected: Version,
        target: SaveTarget,
        calculator: &mut Calculator,
        context: Context,
        cancel: Arc<AtomicBool>,
    ) -> std::result::Result<(Report, SavePlan), WorkbookSaveError> {
        let snapshot = self
            .document(expected.document)?
            .checked_snapshot(expected)?;
        let (document, package) = self.save_source(&snapshot, target)?;
        let format = match package.input() {
            Input::Document(f) | Input::Template(f)
                if matches!(f, FileFormat::Xlsx(_) | FileFormat::Ods(_)) =>
            {
                f
            }
            _ => return Err(FileError::Unsupported.into()),
        };
        package.check_output(&snapshot)?;
        let report = self
            .commit(expected.document, || {
                calculator.calculate_until(document, expected, Command::Save, context, &cancel)
            })
            .map_err(WorkbookSaveError::Calculation)?;
        // Only the original is protected from results that are missing. A new file says that it needs a calculation.
        let new = target == SaveTarget::NewFile;
        if !new && !report.failures.is_empty() {
            return Err(WorkbookSaveError::Failed(report.failures));
        }
        let current = &report.snapshot;
        let settings = current.model().calculation_settings();
        let failed = |cell: &_| new && report.failures.contains_key(cell);
        if let Some(cell) = current.pending_formulas().find(|cell| !failed(cell))
            && (settings.mode == Mode::Automatic
                || settings.calc_on_save
                || !current
                    .recalculate_on_load()
                    .unwrap_or(settings.full_calc_on_load)
                || !matches!(format, FileFormat::Xlsx(_)))
        {
            return Err(WorkbookSaveError::RecalculateOrSaveAs(cell));
        }
        let writing = new || document.needs_write(current)?;
        let plan = if writing {
            let stop = cancel.clone();
            let bytes = self.commit(expected.document, || {
                package.encode_workbook(current, move |_| stop.load(Ordering::Acquire))
            })?;
            SavePlan::Write(bytes)
        } else {
            SavePlan::Unchanged
        };
        self.save_source(current, target)?;
        document.checked_snapshot(current.version())?;
        if cancel.load(Ordering::Acquire) {
            return Err(FileError::Cancelled.into());
        }
        eprintln!(
            "stage=workbook_save revision={} round={} target={target:?} writing={writing} pending={}",
            current.version().revision,
            current.version().calculation,
            current.pending_formulas().count()
        );
        Ok((report, plan))
    }

    pub fn prepare_save(&self, snapshot: &Snapshot, target: SaveTarget) -> Result<SavePlan> {
        let (document, package) = self.save_source(snapshot, target)?;
        if target == SaveTarget::Original && !document.needs_write(snapshot)? {
            package.check_output(snapshot)?;
            return Ok(SavePlan::Unchanged);
        }
        self.encode_checked(snapshot, target, package, |book| book.encode(snapshot))
            .map(SavePlan::Write)
    }

    pub fn encode(&self, snapshot: &Snapshot, target: SaveTarget) -> Result<Vec<u8>> {
        let (_, package) = self.save_source(snapshot, target)?;
        self.encode_checked(snapshot, target, package, |book| book.encode(snapshot))
    }

    /// Encode and check a package that another process writes to its file.
    pub fn encode_for_host(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
    ) -> Result<(Vec<u8>, &'static str)> {
        let bytes = self.encode(snapshot, target)?;
        let id = snapshot.version().document;
        let package = self.package(id)?;
        let found = self.commit(id, || package.check_written(&bytes))?;
        Ok((bytes, found.input.extension()))
    }

    pub fn encode_workbook(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Vec<u8>> {
        let (_, package) = self.save_source(snapshot, target)?;
        self.encode_checked(snapshot, target, package, |book| {
            book.encode_workbook(snapshot, observe)
        })
    }

    fn encode_checked(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        package: &Package,
        encode: impl FnOnce(&Package) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        self.on_slot(Some(snapshot.version().document), || {
            self.encode_on_slot(snapshot, target, package, encode)
        })?
    }

    fn encode_on_slot(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        package: &Package,
        encode: impl FnOnce(&Package) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        if target == SaveTarget::Original {
            check_formulas(package, snapshot)?;
        }
        let bytes = self.commit(snapshot.version().document, || encode(package))?;
        if target == SaveTarget::Original && package.input().app() == DocumentApp::Table {
            self.save_source(snapshot, target)?;
        }
        Ok(bytes)
    }

    fn save_source(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
    ) -> Result<(&eoc_model::Document, &Package)> {
        let doc = self.lookup(snapshot.version().document)?;
        let package = doc.package.as_deref().ok_or(FileError::Unsupported)?;
        let file = doc.source.as_ref().map(|source| source.file);
        check_target(
            &doc.document,
            package,
            doc.bound.as_ref(),
            file,
            snapshot,
            target,
        )?;
        Ok((&doc.document, package))
    }
}

pub(crate) fn check_target(
    document: &Document,
    package: &Package,
    bound: Option<&Bound>,
    source: Option<&File>,
    snapshot: &Snapshot,
    target: SaveTarget,
) -> Result<()> {
    if document.is_read_only() {
        return Err(FileError::ReadOnly);
    }
    if target == SaveTarget::Original {
        // After a commit the document lives in the written file, not behind the handle it came from.
        match bound {
            Some(bound) => bound.check()?,
            None => package.check_source(source.ok_or(FileError::NeedsNewFile)?)?,
        }
        if package.input().app() == DocumentApp::Table {
            document.checked_snapshot(snapshot.version())?;
        }
    }
    Ok(())
}

pub(crate) fn check_formulas(package: &Package, snapshot: &Snapshot) -> Result<()> {
    if package.input().app() != DocumentApp::Table {
        return Ok(());
    }
    package.check_output(snapshot)?;
    let model = snapshot.model();
    for &table in model
        .order()
        .iter()
        .filter(|&&id| model.sheet(id).is_some())
    {
        let sheet = eoc_table::workbook::table(model, table)?;
        for (row, column) in sheet.indexed_cells(CellKind::Formula) {
            let cell = CellAddress { table, row, column };
            if snapshot.confirmed_result(cell).is_none() {
                return Err(ModelError::UnconfirmedCell(cell).into());
            }
        }
    }
    Ok(())
}
