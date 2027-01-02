//! A clip as bytes that another process can read: a header and an ordinary file with the content.

use eoc_io::{Conformance, FileFormat, Input};

use super::MAX_CELLS;
use crate::doc::paste_body;
use crate::model::{
    CellAddress, CellRange, Clip, ClipContent, ClipPart, Document, Model, ModelError, Object,
    ObjectId, SlideId, SlideThemeMode, Snapshot,
};
use crate::table::organize::{self, Arriving, CopiedCells, PasteLimits};
use crate::{FileError, SaveTarget, Session, SlidePasteTarget};

/// The largest package. The rest of 64 MiB is left for the request that carries it.
pub const MAX_CLIP_BYTES: usize = 64 * 1024 * 1024 - 4096;

const MAGIC: [u8; 8] = *b"ELYCLIP\0";
const VERSION: u16 = 1;
/// Objects one package may name.
const MAX_ITEMS: usize = 1 << 20;

const BODY: u8 = 0;
const CELLS: u8 = 1;
const OBJECTS: u8 = 2;
const SLIDES: u8 = 3;

type Result<T> = std::result::Result<T, FileError>;

fn format(kind: u8) -> Result<FileFormat> {
    Ok(match kind {
        BODY => FileFormat::Docx(Conformance::Transitional),
        CELLS => FileFormat::Xlsx(Conformance::Transitional),
        OBJECTS | SLIDES => FileFormat::Pptx(Conformance::Transitional),
        _ => return Err(FileError::InvalidPackage),
    })
}

/// Whether an object stands in the text itself and not beside a paragraph.
fn flows(model: &Model, id: ObjectId) -> std::result::Result<bool, ModelError> {
    Ok(model.picture_anchor(id)?.is_none())
}

fn flowing(model: &Model) -> std::result::Result<Vec<ObjectId>, ModelError> {
    let order = model.order().iter().copied();
    let found = order.map(|id| Ok(flows(model, id)?.then_some(id)));
    found.filter_map(std::result::Result::transpose).collect()
}

/// What the header says about the file behind it.
struct Header {
    kind: u8,
    notes: ClipNotes,
    items: Vec<u32>,
}

impl Header {
    fn write(&self, document: &[u8]) -> Result<Vec<u8>> {
        let size = 28 + self.items.len() * 4 + document.len();
        if size > MAX_CLIP_BYTES || self.items.len() > MAX_ITEMS {
            return Err(FileError::Limit);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|_| FileError::Limit)?;
        data.extend(MAGIC);
        data.extend(VERSION.to_le_bytes());
        data.extend([self.kind, u8::from(self.notes.confidential)]);
        data.extend(self.notes.lost_changes.to_le_bytes());
        data.extend(self.notes.lost_rules.to_le_bytes());
        data.extend((self.items.len() as u32).to_le_bytes());
        data.extend((document.len() as u64).to_le_bytes());
        for item in &self.items {
            data.extend(item.to_le_bytes());
        }
        data.extend_from_slice(document);
        Ok(data)
    }

    fn read(data: &[u8]) -> Result<(Self, &[u8])> {
        let damaged = FileError::InvalidPackage;
        if data.len() > MAX_CLIP_BYTES {
            return Err(FileError::Limit);
        }
        let (magic, rest) = data.split_first_chunk().ok_or(damaged)?;
        let (version, rest) = rest.split_first_chunk().ok_or(damaged)?;
        if *magic != MAGIC {
            return Err(damaged);
        }
        if u16::from_le_bytes(*version) != VERSION {
            return Err(FileError::Unsupported);
        }
        let ([kind, flags], rest) = rest.split_first_chunk().ok_or(damaged)?;
        let (changes, rest) = rest.split_first_chunk().ok_or(damaged)?;
        let (rules, rest) = rest.split_first_chunk().ok_or(damaged)?;
        let (count, rest) = rest.split_first_chunk().ok_or(damaged)?;
        let (length, rest) = rest.split_first_chunk().ok_or(damaged)?;
        let count = u32::from_le_bytes(*count) as usize;
        if *flags > 1 || count > MAX_ITEMS {
            return Err(damaged);
        }
        let (items, document) = rest.split_at_checked(count * 4).ok_or(damaged)?;
        if document.len() as u64 != u64::from_le_bytes(*length) {
            return Err(damaged);
        }
        let items = items.as_chunks().0.iter();
        let header = Self {
            kind: *kind,
            notes: ClipNotes {
                confidential: *flags == 1,
                lost_changes: u32::from_le_bytes(*changes),
                lost_rules: u32::from_le_bytes(*rules),
            },
            items: items.map(|item| u32::from_le_bytes(*item)).collect(),
        };
        Ok((header, document))
    }
}

/// What a clip itself does not say about its source.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClipNotes {
    /// The source was encrypted.
    pub confidential: bool,
    /// Tracked changes of the source that the clip has no longer.
    pub lost_changes: u32,
    /// Conditional formats and validations that stayed in their workbook.
    pub lost_rules: u32,
}

/// A clip from another process, with what its sender knew about it.
pub struct Unpacked {
    pub clip: Clip,
    pub notes: ClipNotes,
}

fn index(at: usize) -> Result<u32> {
    u32::try_from(at).map_err(|_| FileError::Limit)
}

/// Puts the parts into an empty text document. The items are one flag for each object that stands in
/// the text: a part of a paragraph, a whole object, or a paragraph that only ends the document.
fn pack_body(document: &Document, clip: &Clip, parts: &[ClipPart]) -> Result<Vec<u32>> {
    let source = clip.source().model();
    let start = document.snapshot()?;
    let blank = *start
        .model()
        .order()
        .first()
        .ok_or(ModelError::InvalidLocation)?;
    let next = document.edit(start.version(), |tx| {
        paste_body(tx, clip, false, (blank, 0..0)).map(drop)
    })?;
    let mut items = Vec::new();
    for part in parts {
        if flows(source, part.object)? {
            items.push(u32::from(part.bytes.is_some()));
        }
    }
    // Parts of a line at the start or the end went into the empty paragraph itself.
    let used = items.first() == Some(&1) || items.len() > 1 && items.last() == Some(&1);
    if !used {
        items.push(2);
    }
    if flowing(next.model())?.len() != items.len() {
        return Err(FileError::Unrepresentable);
    }
    Ok(items)
}

fn unpack_body(source: Snapshot, items: &[u32]) -> Result<Clip> {
    let model = source.model();
    let flow = flowing(model)?;
    if flow.len() != items.len() {
        return Err(FileError::InvalidPackage);
    }
    let mut parts = Vec::new();
    for &object in model.order() {
        let item = flow.iter().position(|&id| id == object).map(|at| items[at]);
        let bytes = match (item, model.object(object)?) {
            (Some(2), Object::Paragraph(text)) if text.is_empty() => continue,
            (None | Some(0), _) => None,
            (Some(1), Object::Paragraph(text)) => Some(0..text.len()),
            _ => return Err(FileError::InvalidPackage),
        };
        parts.push(ClipPart { object, bytes });
    }
    Ok(Clip::new(source, ClipContent::Body(parts))?)
}

/// Puts the cells at their old addresses, so that their formulas still read the same places. What
/// they read on other sheets becomes a link, as in any other workbook.
fn pack_cells(
    document: &Document,
    clip: &Clip,
    range: CellRange,
    lost: &mut u32,
) -> Result<Vec<u32>> {
    let source = clip.source();
    let start = document.snapshot()?;
    let table = *start
        .model()
        .order()
        .first()
        .ok_or(ModelError::InvalidLocation)?;
    let copied = CopiedCells {
        source,
        range,
        address: clip.address(),
        above: Arriving::default(),
    };
    let limits = PasteLimits {
        cells: MAX_CELLS,
        excel: true,
    };
    let place = CellRange { table, ..range };
    let pasted = organize::paste_cells(document, start.version(), copied, place, limits)?;
    *lost = lost.saturating_add(index(pasted.left_out)?);
    let next = pasted.snapshot;
    // A hidden formula has arrived as a value and needs no result.
    let Object::Table(cells) = next.model().object(table)? else {
        return Err(ModelError::InvalidRange(range).into());
    };
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let results = cells
        .cells_in(rows, columns)
        .filter_map(|((row, column), _)| {
            let at = |table| CellAddress { table, row, column };
            cells.formula_kind(row, column)?;
            let value = source.known_result(at(range.table))?;
            Some((at(table), value.clone()))
        });
    let round = document.begin_calculation(next.version())?;
    document.publish_calculation(round, results.collect::<Vec<_>>())?;
    Ok(vec![
        range.first_row,
        range.first_column,
        range.row_count,
        range.column_count,
    ])
}

fn unpack_cells(source: Snapshot, items: &[u32]) -> Result<Clip> {
    let &[first_row, first_column, row_count, column_count] = items else {
        return Err(FileError::InvalidPackage);
    };
    let [table] = *source.model().order() else {
        return Err(FileError::InvalidPackage);
    };
    let range = CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count,
    };
    Ok(Clip::new(source, ClipContent::Cells(range))?)
}

fn unpack_objects(source: Snapshot, items: &[u32]) -> Result<Clip> {
    let model = source.model();
    let [slide] = *model.slides() else {
        return Err(FileError::InvalidPackage);
    };
    let layers = model.slide_layers(slide)?;
    let object = |&at: &u32| layers.get(at as usize).map(|layer| layer.id);
    let objects: Option<Vec<_>> = items.iter().map(object).collect();
    let objects = objects.ok_or(FileError::InvalidPackage)?;
    Ok(Clip::new(source, ClipContent::Objects { slide, objects })?)
}

impl Session<'_> {
    /// Adds slides or slide objects to an empty presentation and drops what it had before.
    fn pack_slides(
        &self,
        room: &Session<'_>,
        document: &Document,
        clip: &Clip,
    ) -> Result<Vec<u32>> {
        let source = clip.source();
        let start = document.snapshot()?;
        let blank = start.model().slides()[0];
        let size = source.model().slide_size();
        let size = size.ok_or(ModelError::InvalidLocation)?;
        let start = document.edit(start.version(), |tx| {
            let old: Vec<_> = tx.model().slide_layers(blank)?;
            for layer in old.iter().filter(|layer| layer.parent.is_none()) {
                tx.remove(layer.id)?;
            }
            tx.set_slide_size(size)
        })?;
        let target = match clip.content() {
            ClipContent::Objects { slide, objects } => SlidePasteTarget::Objects {
                selection: source.model().select_objects(*slide, objects)?,
                slide: blank,
            },
            ClipContent::Slides(slides) => SlidePasteTarget::Slides {
                slides: slides.clone(),
                at: 1,
            },
            _ => return Err(ModelError::InvalidLocation.into()),
        };
        let donor = self.documents.get(&source.version().document);
        let donor = donor.and_then(|donor| donor.package.as_deref());
        let package = room.package(start.version().document)?;
        let theme = SlideThemeMode::KeepSource;
        let (next, paste) =
            package.paste_slides(document, start.version(), donor, source, &target, theme)?;
        let ClipContent::Objects { objects, .. } = clip.content() else {
            document.edit(next.version(), |tx| tx.remove_slide(blank))?;
            return Ok(Vec::new());
        };
        let layers = next.model().slide_layers(blank)?;
        let items = objects.iter().map(|id| {
            let copy = paste.objects.get(id);
            let at = copy.and_then(|copy| layers.iter().position(|layer| layer.id == *copy));
            index(at.ok_or(FileError::Unrepresentable)?)
        });
        items.collect()
    }

    /// Writes a clip with nothing else of its source.
    pub fn pack_clip(&self, clip: &Clip, mut notes: ClipNotes) -> Result<Vec<u8>> {
        let kind = match clip.content() {
            ClipContent::Body(_) => BODY,
            ClipContent::Cells(_) => CELLS,
            ClipContent::Objects { .. } => OBJECTS,
            ClipContent::Slides(_) => SLIDES,
        };
        let mut room = Session::default();
        let id = room.create(format(kind)?)?;
        let document = room.document(id)?;
        let items = match clip.content() {
            ClipContent::Body(parts) => pack_body(document, clip, parts)?,
            ClipContent::Cells(range) => pack_cells(document, clip, *range, &mut notes.lost_rules)?,
            ClipContent::Objects { .. } | ClipContent::Slides(_) => {
                self.pack_slides(&room, document, clip)?
            }
        };
        let header = Header { kind, notes, items };
        header.write(&room.encode(&document.snapshot()?, SaveTarget::NewFile)?)
    }

    /// Reads a package that any program may have written.
    pub fn unpack_clip(data: &[u8]) -> Result<Unpacked> {
        let (header, document) = Header::read(data)?;
        let expected = Input::Document(format(header.kind)?);
        let mut room = Session::default();
        let id = room.open_bytes(document).map_err(|error| match error {
            FileError::CredentialRequired => FileError::InvalidPackage,
            error => error,
        })?;
        if room.input(id)? != expected {
            return Err(FileError::InvalidPackage);
        }
        let source = room.document(id)?.snapshot()?;
        let clip = match header.kind {
            BODY => unpack_body(source, &header.items),
            CELLS => unpack_cells(source, &header.items),
            OBJECTS => unpack_objects(source, &header.items),
            _ if header.items.is_empty() => {
                let slides: Vec<SlideId> = source.model().slides().to_vec();
                Ok(Clip::new(source, ClipContent::Slides(slides))?)
            }
            _ => Err(FileError::InvalidPackage),
        };
        let clip = clip.map_err(|error| match error {
            FileError::Model(_) => FileError::InvalidPackage,
            error => error,
        })?;
        Ok(Unpacked {
            clip,
            notes: header.notes,
        })
    }
}
