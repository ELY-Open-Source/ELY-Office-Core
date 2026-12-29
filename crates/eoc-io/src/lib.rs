#![forbid(unsafe_code)]

mod deck;
mod format;
mod keep;
mod loading;
mod odf;
mod opc;
mod parts;
mod probe;
mod repair;
mod sheet;
mod slides;
mod word;
mod xml;

use eoc_model::{Document, Model, ModelError, Object, ObjectId, Shape, Snapshot, TableError};
pub use format::{Conformance, DocumentApp, FileFormat, Input, OdfVersion};
pub use loading::{CheckProgress, LoadBatch, LoadProgress, Progress};
pub use parts::PartInfo;
use parts::Parts;
pub use probe::{Probe, probe, probe_file};
pub use repair::{Repair, RepairedCopy, repair_copy};

const MAX_EXPANDED_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidXml,
    InvalidShowComment,
    InvalidSlideIndex,
    ShowCommentConflict,
    ShowCommentLimit,
    InvalidPackage,
    Unsupported,
    Unrepresentable,
    Limit,
    ReadOnly,
    NeedsNewFile,
    SourceChanged,
    SourceLockPoisoned,
    InvalidRange,
    StaleLoad,
    Incomplete,
    Io(std::io::ErrorKind),
    Model(ModelError),
    Table(TableError),
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

impl From<TableError> for Error {
    fn from(value: TableError) -> Self {
        Self::Table(value)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

type Bounds = (i64, i64, u64, u64);

fn textbox(model: &Model, id: ObjectId) -> Result<(Bounds, &str)> {
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let Shape::TextBox(value) = &drawing.shape else {
        return Err(Error::Unrepresentable);
    };
    if model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok((
        (
            drawing.left_emu,
            drawing.top_emu,
            drawing.width_emu,
            drawing.height_emu,
        ),
        value,
    ))
}

pub struct Package {
    input: Input,
    read_only: bool,
    base: Snapshot,
    parts: Parts,
    source_cursor: std::sync::Mutex<()>,
    show_settings: Result<std::collections::BTreeMap<usize, eoc_model::SlideSettings>>,
    body: Progress,
    remaining: usize,
    loader: Option<eoc_model::Loader>,
}

impl Package {
    pub fn create(format: FileFormat) -> Result<(Self, Document)> {
        let parts = match format {
            FileFormat::Docx(class) | FileFormat::Xlsx(class) | FileFormat::Pptx(class) => {
                opc::blank(format.app(), class)?
            }
            FileFormat::Odt(v) | FileFormat::Ods(v) | FileFormat::Odp(v) => {
                odf::blank(format.app(), v)?
            }
        };
        Self::decode(parts, None)
    }

    pub fn open_file(file: &std::fs::File) -> Result<(Self, Document)> {
        Parts::from_file(file)
            .and_then(|parts| Self::decode(parts, None))
            .inspect_err(|code| eprintln!("stage=package_open code={code:?}"))
    }

    pub fn open(bytes: &[u8]) -> Result<(Self, Document)> {
        Parts::read(bytes)
            .and_then(|parts| Self::decode(parts, None))
            .inspect_err(|code| eprintln!("stage=package_open size={} code={code:?}", bytes.len()))
    }

    pub fn input(&self) -> Input {
        self.input
    }

    pub fn encode(&self, snapshot: &Snapshot) -> Result<Vec<u8>> {
        self.output(snapshot)
            .and_then(|parts| parts.encode())
            .inspect_err(|code| {
                eprintln!(
                    "stage=package_encode revision={} code={code:?}",
                    snapshot.version().revision
                )
            })
    }

    fn output(&self, snapshot: &Snapshot) -> Result<Parts> {
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if self.loader.is_some() || snapshot.version().external < self.base.version().external {
            return Err(Error::Incomplete);
        }
        if self.input.app() == DocumentApp::Show {
            self.check_show_comment()?;
        }
        let after = snapshot.model();
        after.check_save()?;
        let before = self.base.model();
        if after.has_styles() || snapshot.version().calculation != self.base.version().calculation {
            return Err(Error::Unrepresentable);
        }
        let mut out = self.parts.clone();
        if snapshot.content_id() == self.base.content_id()
            && matches!(self.input, Input::Document(_))
        {
            return Ok(out);
        }
        if self.parts.contains("mimetype") {
            odf::write(self.input, &self.parts, before, after, &mut out)?;
        } else {
            opc::Opc::open(&self.parts)?.write(before, after, &mut out)?;
        }
        self.write_deck(after, &mut out)?;
        Ok(out)
    }
}
