#![forbid(unsafe_code)]

mod format;
mod odf;
mod opc;
mod parts;
mod sheet;
mod slides;
mod word;
mod xml;

use eoc_model::{Document, Model, ModelError, Object, ObjectId, Shape, Snapshot, TableError};
pub use format::{Conformance, DocumentApp, FileFormat, Input, OdfVersion};
use parts::Parts;

const MAX_EXPANDED_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidXml,
    InvalidPackage,
    Unsupported,
    Unrepresentable,
    Limit,
    ReadOnly,
    NeedsNewFile,
    SourceChanged,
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
        Self::decode(parts)
    }

    pub fn open_file(mut file: &std::fs::File) -> Result<(Self, Document)> {
        use std::io::{Read, Seek, SeekFrom};
        let before = file.metadata()?;
        let size = usize::try_from(before.len()).map_err(|_| Error::Limit)?;
        if size > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| Error::Limit)?;
        bytes.resize(size, 0);
        let pos = file.stream_position()?;
        file.rewind()?;
        let read = file
            .read_exact(&mut bytes)
            .inspect_err(|error| eprintln!("stage=package_read code={:?}", error.kind()));
        file.seek(SeekFrom::Start(pos))?;
        read?;
        let after = file.metadata()?;
        if before.len() != after.len() || before.modified()? != after.modified()? {
            return Err(Error::SourceChanged);
        }
        Self::open(&bytes)
    }

    pub fn open(bytes: &[u8]) -> Result<(Self, Document)> {
        Parts::read(bytes)
            .and_then(Self::decode)
            .inspect_err(|code| eprintln!("stage=package_open size={} code={code:?}", bytes.len()))
    }

    fn decode(parts: Parts) -> Result<(Self, Document)> {
        let mut model = Model::default();
        let (input, read_only) = match (
            parts.contains("mimetype"),
            parts.contains("[Content_Types].xml"),
        ) {
            (true, false) => odf::read(&parts, &mut model)?,
            (false, true) => {
                let book = opc::Opc::open(&parts)?;
                book.read(&mut model)?;
                (book.input, book.read_only)
            }
            _ => return Err(Error::InvalidPackage),
        };
        let document = if read_only {
            Document::new_read_only(model)?
        } else {
            Document::new(model)?
        };
        let base = document.snapshot()?;
        Ok((
            Self {
                input,
                read_only,
                base,
                parts,
            },
            document,
        ))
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
        let after = snapshot.model();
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
        Ok(out)
    }
}
