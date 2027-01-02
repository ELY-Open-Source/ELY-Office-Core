use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use eoc_doc::{PrintOptions, ReferenceError, fill_merge_fields, merge_fields};
use eoc_export::image::PageError;
use eoc_export::{DocumentPdf, EmbeddingReport, OutputError, PageSelection, PdfError, PdfOptions};
use eoc_io::Package;
use eoc_model::{Snapshot, Version};
use eoc_text::Fonts;

use crate::{DocumentApp, FileError, FileFormat, Input, MergeData, SaveTarget, Session};

#[derive(Debug)]
pub enum MergeError {
    Source(FileError),
    Fields(ReferenceError),
    InvalidMapping,
    InvalidSelection,
    Output(OutputError),
    Pdf(PdfError),
    /// For example fonts that forbid embedding while no other font has their characters.
    Page(PageError),
    Record {
        number: u32,
        cause: Box<Self>,
    },
    Limit,
    Cancelled,
}

impl From<FileError> for MergeError {
    fn from(error: FileError) -> Self {
        Self::Source(error)
    }
}

impl From<ReferenceError> for MergeError {
    fn from(error: ReferenceError) -> Self {
        Self::Fields(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordSelection {
    All,
    Current(u32),
    Range(RangeInclusive<u32>),
}

#[derive(Debug)]
pub struct MergeFile {
    pub record: u32,
    pub bytes: Vec<u8>,
    /// Fonts replaced in a PDF because they forbid embedding. Empty for documents.
    pub embedding: EmbeddingReport,
}

pub struct MailMerge {
    source: Version,
    format: FileFormat,
    template: Vec<u8>,
    data: MergeData,
    columns: BTreeMap<String, usize>,
}

impl Session<'_> {
    /// Freeze a template at one revision. Column indices refer to MergeData::headers().
    pub fn mail_merge(
        &self,
        snapshot: &Snapshot,
        data: MergeData,
        mappings: &[(&str, usize)],
    ) -> Result<MailMerge, MergeError> {
        let source = snapshot.version();
        let format = match self.input(source.document)? {
            Input::Template(format) | Input::Document(format)
                if format.app() == DocumentApp::Doc =>
            {
                format
            }
            _ => return Err(FileError::Unsupported.into()),
        };
        if self.encryption(source.document)?.is_some() {
            return Err(FileError::ProtectionRequired.into());
        }
        let names = merge_fields(snapshot.model())?;
        if mappings.is_empty() || names.len() != mappings.len() {
            return Err(MergeError::InvalidMapping);
        }
        let mut columns = BTreeMap::new();
        for &(name, index) in mappings {
            if index >= data.headers().len() || columns.insert(name.to_owned(), index).is_some() {
                return Err(MergeError::InvalidMapping);
            }
        }
        if !names.into_iter().all(|name| columns.contains_key(name)) {
            return Err(MergeError::InvalidMapping);
        }
        let template = self.encode(snapshot, SaveTarget::NewFile)?;
        Ok(MailMerge {
            source,
            format,
            template,
            data,
            columns,
        })
    }
}

impl MailMerge {
    pub fn source(&self) -> Version {
        self.source
    }

    pub fn format(&self) -> FileFormat {
        self.format
    }

    pub fn record_count(&self) -> u32 {
        self.data.record_count()
    }

    fn render(&self, record: u32) -> Result<(Package, Snapshot), MergeError> {
        if !(1..=self.record_count()).contains(&record) {
            return Err(MergeError::InvalidSelection);
        }
        let mut values = BTreeMap::new();
        for (field, column) in &self.columns {
            values.insert(field.as_str(), self.data.value(record, *column)?);
        }
        let (package, document) = Package::open(&self.template)?;
        if package.input() != Input::Document(self.format) {
            return Err(FileError::Unrepresentable.into());
        }
        let initial = document.snapshot().map_err(FileError::from)?;
        let snapshot = fill_merge_fields(&document, &initial, &values)?;
        Ok((package, snapshot))
    }

    pub fn preview(&self, record: u32) -> Result<Snapshot, MergeError> {
        self.render(record).map(|(_, snapshot)| snapshot)
    }

    pub fn documents(
        &self,
        records: RecordSelection,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<MergeFile>, MergeError> {
        self.generate(records, cancelled, |package, snapshot, _| {
            Ok((package.encode(snapshot)?, EmbeddingReport::default()))
        })
    }

    pub fn pdfs(
        &self,
        records: RecordSelection,
        fonts: &mut Fonts,
        options: &PrintOptions,
        pdf: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<MergeFile>, MergeError> {
        self.generate(records, cancelled, |_, snapshot, cancelled| {
            let made = DocumentPdf::new(
                snapshot,
                fonts,
                options,
                &PageSelection::default(),
                pdf,
                &mut |_| {},
                cancelled,
            )
            .map_err(|error| match error {
                PageError::Cancelled => MergeError::Cancelled,
                PageError::Output(error) => MergeError::Output(error),
                PageError::Pdf(error) => MergeError::Pdf(error),
                PageError::Limit => MergeError::Limit,
                error => MergeError::Page(error),
            })?;
            Ok((made.file.bytes, made.embedding))
        })
    }

    fn generate(
        &self,
        records: RecordSelection,
        cancelled: &mut dyn FnMut() -> bool,
        mut encode: impl FnMut(
            &Package,
            &Snapshot,
            &mut dyn FnMut() -> bool,
        ) -> Result<(Vec<u8>, EmbeddingReport), MergeError>,
    ) -> Result<Vec<MergeFile>, MergeError> {
        let range = match records {
            RecordSelection::All => 1..=self.record_count(),
            RecordSelection::Current(number) => number..=number,
            RecordSelection::Range(range) => range,
        };
        if range.is_empty() || *range.start() == 0 || *range.end() > self.record_count() {
            return Err(MergeError::InvalidSelection);
        }
        let mut remaining = 256 * 1024 * 1024usize;
        let mut output = Vec::new();
        for record in range {
            if cancelled() {
                return Err(MergeError::Cancelled);
            }
            let result = self
                .render(record)
                .and_then(|(package, snapshot)| encode(&package, &snapshot, cancelled));
            let (bytes, embedding) = match result {
                Ok(value) => value,
                Err(cause) => {
                    let code = match &cause {
                        MergeError::Source(_) => "Source",
                        MergeError::Fields(_) => "Fields",
                        MergeError::Output(_) => "Output",
                        MergeError::Pdf(_) => "Pdf",
                        MergeError::Page(_) => "Page",
                        MergeError::InvalidMapping => "InvalidMapping",
                        MergeError::InvalidSelection => "InvalidSelection",
                        MergeError::Limit => "Limit",
                        MergeError::Record { .. } => "Record",
                        MergeError::Cancelled => return Err(MergeError::Cancelled),
                    };
                    eprintln!(
                        "stage=mail_merge revision={} record={record} code={code}",
                        self.source.revision
                    );
                    return Err(MergeError::Record {
                        number: record,
                        cause: Box::new(cause),
                    });
                }
            };
            remaining = remaining
                .checked_sub(bytes.len() + size_of::<MergeFile>())
                .ok_or(MergeError::Limit)?;
            output.try_reserve(1).map_err(|_| MergeError::Limit)?;
            output.push(MergeFile {
                record,
                bytes,
                embedding,
            });
        }
        if cancelled() {
            return Err(MergeError::Cancelled);
        }
        Ok(output)
    }
}
