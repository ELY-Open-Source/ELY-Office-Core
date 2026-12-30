use eoc_io::{FileFormat, Input, Package, Result, StreamProgress};
use eoc_model::{DocumentId, Snapshot};

use crate::{FileError, LoadBatch, LoadProgress, PartInfo, Session, Source};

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

impl<'a> Session<'a> {
    pub fn create(&mut self, format: FileFormat) -> Result<DocumentId> {
        let (package, document) = Package::create(format)?;
        Ok(self.attach(document, None, Some(package))?)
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
        let (chart, document, id) =
            self.package(parent)?
                .open_word_chart(index)
                .inspect_err(|code| {
                    eprintln!("stage=word_chart_open parent={parent:?} index={index} code={code:?}")
                })?;
        let child = self.attach(document, None, None)?;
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
        package
            .encode_with_word_charts(snapshot, &pairs)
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
        let (package, document, id) = eoc_io::chart::read_embedded(chart, workbook, relation)?;
        Ok((self.attach(document, None, Some(package))?, id))
    }

    pub fn encode_embedded_chart(
        &self,
        snapshot: &Snapshot,
        id: eoc_model::ObjectId,
        relation: &str,
    ) -> Result<(String, Vec<u8>)> {
        let (_, book) = self.save_source(snapshot, SaveTarget::NewFile)?;
        eoc_io::chart::write_embedded(book, snapshot, id, relation)
    }

    pub fn import_delimited(&mut self, preview: crate::delimited::Preview) -> Result<DocumentId> {
        let (package, document) = preview.open()?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open_bytes(&mut self, data: &[u8]) -> Result<DocumentId> {
        let (package, document) = Package::open(data)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open_workbook_bytes(
        &mut self,
        data: &[u8],
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<DocumentId> {
        let (package, document) = Package::open_workbook(data, first, observe)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open_workbook(
        &mut self,
        source: Source<'a>,
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<DocumentId> {
        let opened = Package::open_workbook_file(source.file, source.credential, first, observe)?;
        self.attach_source(source, opened)
    }

    pub fn open_encrypted_bytes(&mut self, data: &[u8], credential: &[u8]) -> Result<DocumentId> {
        let (package, document) = Package::open_bytes(data, Some(credential), None)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open(&mut self, source: Source<'a>) -> Result<DocumentId> {
        let opened = Package::open_source(source.file, source.credential, None)?;
        self.attach_source(source, opened)
    }

    pub fn open_first(&mut self, source: Source<'a>, units: usize) -> Result<DocumentId> {
        let opened = Package::open_source(source.file, source.credential, Some(units))?;
        self.attach_source(source, opened)
    }

    fn attach_source(
        &mut self,
        source: Source<'a>,
        (package, document): (Package, eoc_model::Document),
    ) -> Result<DocumentId> {
        let owner =
            (!matches!(package.input(), Input::Template(_) | Input::Import(_))).then_some(source);
        Ok(self.attach(document, owner, Some(package))?)
    }

    pub fn open_first_bytes(&mut self, data: &[u8], units: usize) -> Result<DocumentId> {
        let (package, document) = Package::open_first_bytes(data, units)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    fn package(&self, id: DocumentId) -> Result<&Package> {
        self.lookup(id)?
            .package
            .as_ref()
            .ok_or(FileError::Unsupported)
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
        self.package(id)?.part(name)
    }

    pub fn check_show_comment(&self, id: DocumentId) -> Result<()> {
        self.package(id)?.check_show_comment()
    }

    pub fn check_source(&self, id: DocumentId, current: &std::fs::File) -> Result<()> {
        let doc = self.lookup(id)?;
        if doc.source.is_none() {
            return Err(FileError::NeedsNewFile);
        }
        self.package(id)?.check_source(current)
    }

    pub fn load_progress(&self, id: DocumentId) -> Result<LoadProgress> {
        Ok(self.package(id)?.load_progress())
    }

    pub fn prepare_load(&self, id: DocumentId, units: usize) -> Result<Option<LoadBatch>> {
        self.package(id)?.prepare_load(units)
    }

    pub fn prepare_workbook_load(
        &self,
        id: DocumentId,
        units: usize,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Option<LoadBatch>> {
        self.package(id)?.prepare_workbook_load(units, observe)
    }

    pub fn publish_load(&mut self, id: DocumentId, batch: LoadBatch) -> Result<()> {
        let doc = self
            .documents
            .get_mut(&id)
            .ok_or(eoc_model::ModelError::WrongDocument)?;
        doc.package
            .as_mut()
            .ok_or(FileError::Unsupported)?
            .publish_load(&doc.document, batch)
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
        let (copy, document) = package.open_unsigned_copy(impact, confirmed)?;
        Ok(self.attach(document, None, Some(copy))?)
    }

    pub fn plan_conversion(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
    ) -> Result<crate::Conversion<'_>> {
        self.package(snapshot.version().document)?
            .plan_conversion(snapshot, target)
    }

    pub fn prepare_save(&self, snapshot: &Snapshot, target: SaveTarget) -> Result<SavePlan> {
        let (document, package) = self.save_source(snapshot, target)?;
        if target == SaveTarget::Original && !document.needs_write(snapshot)? {
            package.check_output(snapshot)?;
            return Ok(SavePlan::Unchanged);
        }
        package.encode(snapshot).map(SavePlan::Write)
    }

    pub fn encode(&self, snapshot: &Snapshot, target: SaveTarget) -> Result<Vec<u8>> {
        self.save_source(snapshot, target)?.1.encode(snapshot)
    }

    pub fn encode_workbook(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Vec<u8>> {
        self.save_source(snapshot, target)?
            .1
            .encode_workbook(snapshot, observe)
    }

    fn save_source(
        &self,
        snapshot: &Snapshot,
        target: SaveTarget,
    ) -> Result<(&eoc_model::Document, &Package)> {
        let doc = self.lookup(snapshot.version().document)?;
        let package = doc.package.as_ref().ok_or(FileError::Unsupported)?;
        if doc.document.is_read_only() {
            return Err(FileError::ReadOnly);
        }
        if target == SaveTarget::Original {
            let source = doc.source.as_ref().ok_or(FileError::NeedsNewFile)?;
            package.check_source(source.file)?;
        }
        Ok((&doc.document, package))
    }
}
