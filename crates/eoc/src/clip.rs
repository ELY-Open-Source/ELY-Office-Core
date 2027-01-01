//! Copying, cutting and pasting structured content. The system clipboard itself is the host's.

mod convert;
mod package;

pub use package::{ClipNotes, MAX_CLIP_BYTES, Unpacked};

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

use crate::doc::paste_body;
use crate::model::{
    CellAddress, CellRange, CellValue, Clip, ClipContent, ClipPart, DocumentId, FormatProperty,
    Model, ModelError, Object, ObjectId, Shape, SlideId, SlideThemeMode, Snapshot, Transaction,
    Version,
};
use crate::table::{edit, organize};
use crate::text::Fonts;
use crate::{
    EditTarget, FileError, FileFormat, Input, Position, SelectMode, Session, SlidePasteTarget,
    View, hold,
};

/// Cells one copy or paste may hold.
const MAX_CELLS: usize = 1_048_576;

/// Copied content with the places it came from, for a cut that waits for the host.
pub struct Copied {
    clip: Clip,
    version: Version,
    taken: Taken,
}

/// The document after a paste.
pub struct Pasted {
    pub snapshot: Snapshot,
    /// Pictures that came with the content and that the format of the target cannot store.
    pub left_out: usize,
}

impl From<Snapshot> for Pasted {
    fn from(snapshot: Snapshot) -> Self {
        Self {
            snapshot,
            left_out: 0,
        }
    }
}

enum Taken {
    Text(Vec<(EditTarget, Range<usize>)>),
    Objects(Vec<ObjectId>),
    Cells(CellRange),
}

impl Copied {
    pub fn clip(&self) -> &Clip {
        &self.clip
    }

    pub fn with_address(self, address: Option<String>) -> Self {
        let clip = self.clip.with_address(address);
        Self { clip, ..self }
    }

    pub fn into_clip(self) -> Clip {
        self.clip
    }

    pub fn version(&self) -> Version {
        self.version
    }
}

/// The smallest range with all cells, if the selection fills it.
fn cell_range(model: &Model, cells: &[CellAddress]) -> Result<CellRange, ModelError> {
    let first = *cells.first().ok_or(ModelError::InvalidLocation)?;
    let Object::Table(table) = model.object(first.table)? else {
        return Err(ModelError::InvalidCell(first));
    };
    let (mut top, mut left) = (first.row, first.column);
    let (mut bottom, mut right) = (first.row, first.column);
    let mut filled = 0;
    for &at in cells {
        if at.table != first.table {
            return Err(ModelError::InvalidCell(at));
        }
        let (rows, columns) = table
            .cell(at.row, at.column)
            .map_or((1, 1), |cell| (cell.row_span, cell.column_span));
        (top, left) = (top.min(at.row), left.min(at.column));
        bottom = bottom.max(at.row + rows - 1);
        right = right.max(at.column + columns - 1);
        filled += u64::from(rows) * u64::from(columns);
    }
    let range = CellRange {
        table: first.table,
        first_row: top,
        first_column: left,
        row_count: bottom - top + 1,
        column_count: right - left + 1,
    };
    if filled != u64::from(range.row_count) * u64::from(range.column_count) {
        return Err(ModelError::InvalidRange(range));
    }
    Ok(range)
}

/// Removes a slide object before the members that it holds together.
fn remove_object(tx: &mut Transaction<'_>, id: ObjectId) -> Result<(), ModelError> {
    let members = match tx.model().object(id)? {
        Object::Drawing(drawing) => match &drawing.shape {
            Shape::Group(members) => members.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    tx.remove(id)?;
    members.into_iter().try_for_each(|id| remove_object(tx, id))
}

impl Session<'_> {
    /// Copies what a view selects, without the system clipboard and without changing anything.
    pub fn copy_selection(&self, view: &View, expected: Version) -> Result<Copied, ModelError> {
        let snapshot = self.checked_snapshot(expected)?;
        let model = snapshot.model();
        let ranges = self.text_ranges(view)?;
        let mut texts: Vec<_> = ranges
            .iter()
            .map(|range| (range.target, range.bytes()))
            .filter(|(_, bytes)| !bytes.is_empty())
            .collect();
        let (content, taken) = if let [(target, bytes)] = &texts[..]
            && convert::is_inner(model, *target)?
        {
            let clip = convert::inner_text(model, *target, bytes.clone())?;
            return Ok(Copied {
                clip,
                version: expected,
                taken: Taken::Text(texts),
            });
        } else if !ranges.is_empty() {
            let order = model.order();
            let place = |id: ObjectId| order.iter().position(|&other| other == id);
            texts.sort_by_key(|(target, bytes)| (place(target.object()), bytes.start));
            let mut parts = Vec::new();
            for (target, bytes) in &texts {
                if convert::is_inner(model, *target)? {
                    return Err(ModelError::InvalidLocation);
                }
                let object = target.object();
                parts.push(ClipPart {
                    object,
                    bytes: Some(bytes.clone()),
                });
                let pictures = order.iter().copied().filter(|&id| {
                    let anchor = model.picture_anchor(id).ok().flatten();
                    anchor.is_some_and(|(owner, at)| owner == object && bytes.contains(&at))
                });
                let pictures = pictures.map(|object| ClipPart {
                    object,
                    bytes: None,
                });
                parts.extend(pictures);
            }
            (ClipContent::Body(parts), Taken::Text(texts))
        } else {
            let targets = view.selected_targets();
            let cells = targets.iter().filter_map(|target| match target {
                EditTarget::Cell(at) => Some(*at),
                EditTarget::Object(_) => None,
            });
            let cells: Vec<_> = cells.collect();
            if !cells.is_empty() {
                if cells.len() != targets.len() {
                    return Err(ModelError::InvalidLocation);
                }
                let range = cell_range(model, &cells)?;
                (ClipContent::Cells(range), Taken::Cells(range))
            } else {
                let order = model.order().iter().copied();
                let objects: Vec<_> = order
                    .filter(|&id| targets.contains(&EditTarget::Object(id)))
                    .collect();
                let first = *objects.first().ok_or(ModelError::InvalidLocation)?;
                let content = match model.slide_of(first)? {
                    Some(slide) => ClipContent::Objects {
                        slide,
                        objects: objects.clone(),
                    },
                    None => {
                        let parts = objects.iter().map(|&object| ClipPart {
                            object,
                            bytes: None,
                        });
                        ClipContent::Body(parts.collect())
                    }
                };
                (content, Taken::Objects(objects))
            }
        };
        Ok(Copied {
            clip: Clip::new(snapshot.clone(), content)?,
            version: expected,
            taken,
        })
    }

    /// Removes copied content once the host has stored it. Any change since the copy refuses it.
    pub fn finish_cut(&self, copied: &Copied) -> Result<Snapshot, ModelError> {
        let document = self.document(copied.version.document)?;
        document.edit(copied.version, |tx| match &copied.taken {
            Taken::Text(texts) => {
                // From the end, so that earlier ranges of one paragraph keep their place.
                texts.iter().rev().try_for_each(|(target, bytes)| {
                    tx.replace_utf8(*target, &[(bytes.clone(), "")])
                })
            }
            Taken::Objects(objects) => objects.iter().try_for_each(|&id| {
                if tx.model().slide_of(id)?.is_some() {
                    return remove_object(tx, id);
                }
                tx.remove(id).map(drop)
            }),
            Taken::Cells(range) => {
                let Object::Table(table) = tx.model().object(range.table)? else {
                    return Err(ModelError::InvalidRange(*range));
                };
                let rows = range.first_row..range.first_row + range.row_count;
                let columns = range.first_column..range.first_column + range.column_count;
                let stored = table
                    .cells_in(rows, columns)
                    .map(|((row, column), _)| CellAddress {
                        table: range.table,
                        row,
                        column,
                    });
                let stored: Vec<_> = stored.collect();
                stored
                    .into_iter()
                    .try_for_each(|at| edit::set_value(tx, at, CellValue::Blank))
            }
        })
    }

    /// The text properties that a paste of this clip into the document loses, because its file
    /// format does not hold them. `paste_slides` names its own losses.
    pub fn clip_losses(
        &self,
        document: DocumentId,
        clip: &Clip,
    ) -> Result<Vec<FormatProperty>, FileError> {
        Ok(self.held(document, clip)?.1.into_iter().collect())
    }

    /// Body text with the properties that the document's file format holds, and the others by name.
    fn held<'c>(
        &self,
        document: DocumentId,
        clip: &'c Clip,
    ) -> Result<(Cow<'c, Clip>, BTreeSet<FormatProperty>), FileError> {
        let mut lost = BTreeSet::new();
        let (Ok(Input::Document(format) | Input::Template(format)), ClipContent::Body(_)) =
            (self.input(document), clip.content())
        else {
            return Ok((Cow::Borrowed(clip), lost));
        };
        let mut changed = false;
        let source = clip.source().preview_edit(|tx| {
            tx.change_formats(|_, text| {
                let old = text.clone();
                lost.extend(hold(text, format));
                changed |= old != *text;
            })
        })?;
        if !changed {
            return Ok((Cow::Borrowed(clip), lost));
        }
        let clip = Clip::new(source, clip.content().clone())?;
        Ok((Cow::Owned(clip), lost))
    }

    /// Pastes a clip where a view stands, as one undo step, and moves the selection behind it.
    /// `slide` is the slide that the view shows. The fonts draw what the target can only hold as a
    /// picture, and `word` names pictures in the user's language.
    pub fn paste_clip(
        &self,
        view: &mut View,
        expected: Version,
        clip: &Clip,
        slide: Option<SlideId>,
        (fonts, word, cancelled): (&mut Fonts, &str, &dyn Fn() -> bool),
    ) -> Result<Pasted, FileError> {
        if view.preedit().is_some() {
            return Err(ModelError::InvalidLocation.into());
        }
        let snapshot = self.checked_snapshot(expected)?;
        let model = snapshot.model();
        let ranges = self.text_ranges(view)?;
        let caret = match &ranges[..] {
            [] => None,
            [range] => Some((range.target, range.bytes())),
            _ => return Err(ModelError::InvalidLocation.into()),
        };
        if let Some(slide) = slide {
            let next = self.paste_on_slide(view, expected, clip, (slide, caret))?;
            return Ok(next.into());
        }
        match caret {
            Some((EditTarget::Cell(_), _)) => {
                let text = self.clip_text(clip)?;
                Ok(self.paste_text(view, expected, &[&text])?.into())
            }
            Some((EditTarget::Object(id), bytes)) => {
                let local = clip.source().origin() == expected.document;
                let body;
                let clip = match clip.content() {
                    ClipContent::Body(_) => clip,
                    _ => {
                        let width = convert::text_width(model, id)?;
                        body = convert::as_body(clip, width, (fonts, cancelled))?;
                        &body
                    }
                };
                let (clip, _) = self.held(expected.document, clip)?;
                let mut end = None;
                let next = self.document(expected.document)?.edit(expected, |tx| {
                    end = Some(paste_body(tx, &clip, local, (id, bytes))?.end);
                    Ok(())
                })?;
                let (id, byte) = end.ok_or(ModelError::InternalError)?;
                let (target, at) = (EditTarget::Object(id), Position::Utf8(byte));
                self.select_text(view, next.version(), target, at, SelectMode::Replace)?;
                Ok(next.into())
            }
            None => {
                let targets = view.selected_targets();
                let cells = targets.iter().filter_map(|target| match target {
                    EditTarget::Cell(at) => Some(*at),
                    EditTarget::Object(_) => None,
                });
                let cells: Vec<_> = cells.collect();
                let corner = cells.iter().copied().min_by_key(|at| (at.row, at.column));
                let corner = corner.ok_or(ModelError::InvalidLocation)?;
                if model.sheet(corner.table).is_none() {
                    return Err(ModelError::InvalidCell(corner).into());
                }
                // Cells here and there only say where the paste begins.
                let selected =
                    cell_range(model, &cells).or_else(|_| cell_range(model, &[corner]))?;
                let (cells, pictures) = match clip.content() {
                    ClipContent::Cells(_) => (None, Vec::new()),
                    _ => convert::for_sheet(clip, (fonts, cancelled))?,
                };
                let workbook = matches!(
                    self.input(expected.document)?,
                    Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
                );
                let document = self.document(expected.document)?;
                let above = organize::Arriving {
                    pictures: if workbook { &pictures } else { &[] },
                    word,
                };
                let alone = cells.is_none() && !pictures.is_empty();
                if alone && !workbook {
                    return Err(FileError::Unrepresentable);
                }
                if alone {
                    return Ok(Pasted {
                        snapshot: organize::paste_pictures(document, expected, corner, above)?,
                        left_out: 0,
                    });
                }
                let left_out = if workbook { 0 } else { pictures.len() };
                let clip = cells.as_ref().unwrap_or(clip);
                let ClipContent::Cells(range) = *clip.content() else {
                    return Err(ModelError::InternalError.into());
                };
                let copied = organize::CopiedCells {
                    source: clip.source(),
                    range,
                    address: clip.address(),
                    above,
                };
                let limits = organize::PasteLimits {
                    cells: MAX_CELLS,
                    links: workbook,
                };
                let (next, area) =
                    organize::paste_cells(document, expected, copied, selected, limits)?;
                let corner = CellAddress {
                    row: area.first_row,
                    column: area.first_column,
                    ..corner
                };
                let last = CellAddress {
                    row: area.first_row + area.row_count - 1,
                    column: area.first_column + area.column_count - 1,
                    ..corner
                };
                let version = next.version();
                let (first, last) = (EditTarget::Cell(corner), EditTarget::Cell(last));
                self.select_target(view, version, first, SelectMode::Replace)?;
                if last.check(next.model()).is_ok() {
                    self.select_target(view, version, last, SelectMode::Extend)?;
                }
                Ok(Pasted {
                    snapshot: next,
                    left_out,
                })
            }
        }
    }

    fn paste_on_slide(
        &self,
        view: &mut View,
        expected: Version,
        clip: &Clip,
        (slide, caret): (SlideId, Option<(EditTarget, Range<usize>)>),
    ) -> Result<Snapshot, FileError> {
        let source = clip.source();
        let target = match clip.content() {
            ClipContent::Objects {
                slide: page,
                objects,
            } => SlidePasteTarget::Objects {
                selection: source.model().select_objects(*page, objects)?,
                slide,
            },
            ClipContent::Slides(slides) => {
                let current = self.checked_snapshot(expected)?;
                let mut order = current.model().slides().iter();
                let at = order.position(|&id| id == slide);
                SlidePasteTarget::Slides {
                    slides: slides.clone(),
                    at: at.ok_or(ModelError::MissingSlide(slide))? + 1,
                }
            }
            ClipContent::Body(_) | ClipContent::Cells(_) => {
                let body;
                let clip = match clip.content() {
                    ClipContent::Body(_) => clip,
                    _ => {
                        body = convert::cells_as_body(clip)?;
                        &body
                    }
                };
                let (clip, _) = self.held(expected.document, clip)?;
                let mut done = None;
                let next = self.document(expected.document)?.edit(expected, |tx| {
                    done = Some(convert::body_on_slide(tx, &clip, slide, caret)?);
                    Ok(())
                })?;
                let (objects, end) = done.ok_or(ModelError::InternalError)?;
                if let Some((id, byte)) = end {
                    let (target, at) = (EditTarget::Object(id), Position::Utf8(byte));
                    self.select_text(view, next.version(), target, at, SelectMode::Replace)?;
                } else {
                    let targets: Vec<_> = objects.into_iter().map(EditTarget::Object).collect();
                    self.select_targets(view, next.version(), &targets)?;
                }
                return Ok(next);
            }
        };
        let (next, paste) =
            self.paste_slides(expected, source, &target, SlideThemeMode::UseDestination)?;
        if let SlidePasteTarget::Objects { selection, .. } = &target {
            let copies = selection.objects().iter();
            let copies = copies.filter_map(|id| paste.objects.get(id));
            let copies: Vec<_> = copies.copied().map(EditTarget::Object).collect();
            self.select_targets(view, next.version(), &copies)?;
        }
        Ok(next)
    }

    /// The plain text of a clip: paragraphs as lines, and cells between tabs as they are shown.
    pub fn clip_text(&self, clip: &Clip) -> Result<String, ModelError> {
        convert::plain_text(clip)
    }

    /// The pictures of a clip with their original bytes.
    pub fn clip_pictures<'c>(&self, clip: &'c Clip) -> Result<Vec<&'c [u8]>, ModelError> {
        convert::pictures(clip)
    }
}
