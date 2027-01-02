use std::ops::Range;

use eoc::Credential;
use eoc::desk::form::{self, Misfit, Places, Sheet, Step, TextPlace, TextUse, Value};
use eoc::desk::{self, Cause, Operation, Refused, Site};
use eoc::model::{CellAddress, ChangeSet, CommentId, EditTarget, ObjectId, SlideId, StyleId};

use crate::abi::*;
use crate::document::{DocumentCell, revision};
use crate::failure::{Failure, guard};
use crate::raw::{Place, bytes, check_array, fill, inputs, text, value, values};
use crate::registry;

/// Lists and records inside each other. The deepest operation needs five.
const DEPTH: usize = 8;

/// The caller's numbers are those of the document.
struct Numbers;

impl Places for Numbers {
    type Error = Misfit;

    fn object(&mut self, number: u64, path: &[Step]) -> Result<ObjectId, Misfit> {
        if !path.is_empty() {
            return Err(Misfit::Field("path"));
        }
        Ok(ObjectId::from_value(number))
    }

    fn sheet(&mut self, sheet: Sheet<'_>) -> Result<ObjectId, Misfit> {
        match sheet {
            Sheet::Number(number) => Ok(ObjectId::from_value(number)),
            Sheet::Name(_) => Err(Misfit::Field("sheet")),
        }
    }

    fn slide(&mut self, number: u64) -> Result<SlideId, Misfit> {
        Ok(SlideId::from_value(number))
    }

    fn style(&mut self, number: u64) -> Result<StyleId, Misfit> {
        Ok(StyleId::from_value(number))
    }

    fn comment(&mut self, number: u64) -> Result<CommentId, Misfit> {
        Ok(CommentId::from_value(number))
    }

    /// The document may live in another process, so what depends on its text is not looked up.
    fn text(
        &mut self,
        place: TextPlace<'_>,
        purpose: TextUse<'_>,
    ) -> Result<(EditTarget, Range<usize>), Misfit> {
        if let TextUse::Replace { from: Some(_), .. } = purpose {
            return Err(Misfit::Field("from"));
        }
        let (target, bytes) = match place {
            TextPlace::Bookmark(_) => return Err(Misfit::Field("bookmark")),
            TextPlace::Object(id, bytes) => (EditTarget::Object(id), bytes),
            TextPlace::Cell {
                sheet,
                row,
                column,
                bytes,
            } => {
                let table = self.sheet(sheet)?;
                let cell = CellAddress { table, row, column };
                // A comment belongs to the whole cell.
                let bytes = match purpose {
                    TextUse::Keep => bytes.or(Some(0..0)),
                    TextUse::Replace { .. } => bytes,
                };
                (EditTarget::Cell(cell), bytes)
            }
        };
        Ok((target, bytes.ok_or(Misfit::Field("bytes"))?))
    }
}

impl From<Misfit> for Failure {
    fn from(misfit: Misfit) -> Self {
        let argument = Self::argument;
        match misfit {
            Misfit::Name => argument("operation.name"),
            Misfit::Extra => argument("operation.unknown_field"),
            Misfit::Field(name) => argument(&format!("operation.field.{name}")),
            Misfit::Path => argument("operation.path"),
            Misfit::Range => argument("operation.range"),
            Misfit::RangeSize { rows, columns } => {
                argument("operation.range_size").versions(u64::from(rows) * u64::from(columns), 0)
            }
            Misfit::Format => argument("operation.format"),
            Misfit::CellFormat => Self::new(EOC_UNSUPPORTED, "operation.cell_format"),
            Misfit::Position => argument("operation.position"),
        }
    }
}

impl From<Refused> for Failure {
    fn from(Refused { cause, step, site }: Refused) -> Self {
        let failure = match cause {
            Cause::Model(error) => Self::from(error),
            Cause::File(error) => error.into(),
            Cause::Render(error) => error.into(),
            Cause::Pivot(error) => error.into(),
            // These belong to views, clips and calculations, which no operation has.
            Cause::InvalidPattern
            | Cause::MissingView
            | Cause::ViewInUse
            | Cause::MissingClip
            | Cause::Calculation => Self::internal("operation.cause"),
        };
        let failure = match site {
            Some(Site::Object(id)) => failure.near(id, 0, 0),
            Some(Site::Cell(at)) => failure.near(at.table, at.row, at.column),
            Some(Site::Slide(_)) | None => failure,
        };
        match step {
            Some(step) => failure.edit(step),
            None => failure,
        }
    }
}

fn nothing_else(field: &eoc_field, integer: bool, number: bool, data: bool) -> bool {
    field.reserved == 0
        && (integer || field.integer == 0)
        && (number || field.number.to_bits() == 0)
        && (data || field.data.is_null() && field.length == 0)
}

/// # Safety
/// `field` and everything it points to must satisfy the contract of `eoc_field` in eoc.h.
unsafe fn content(field: &eoc_field, depth: usize) -> Result<Value, Failure> {
    let wrong = || Failure::argument("operation.field_kind");
    if depth == 0 {
        return Err(Failure::argument("operation.depth"));
    }
    let (integer, number, data) = match field.kind {
        EOC_FIELD_BOOLEAN | EOC_FIELD_INTEGER => (true, false, false),
        EOC_FIELD_NUMBER => (false, true, false),
        EOC_FIELD_NOTHING => (false, false, false),
        _ => (false, false, true),
    };
    if !nothing_else(field, integer, number, data) {
        return Err(wrong());
    }
    // SAFETY: eoc.h requires `length` readable bytes of text or data, or as many readable fields.
    unsafe {
        Ok(match field.kind {
            EOC_FIELD_NOTHING => Value::Nothing,
            EOC_FIELD_BOOLEAN if matches!(field.integer, 0 | 1) => {
                Value::Boolean(field.integer == 1)
            }
            EOC_FIELD_INTEGER => Value::Whole(field.integer.into()),
            EOC_FIELD_NUMBER => Value::Number(field.number),
            EOC_FIELD_TEXT => Value::Text(text(field.data.cast(), field.length)?.to_owned()),
            EOC_FIELD_BYTES => Value::Bytes(bytes(field.data.cast(), field.length)?.to_vec()),
            EOC_FIELD_LIST => {
                let items = values(field.data.cast::<eoc_field>(), field.length)?;
                let mut list = Vec::new();
                list.try_reserve_exact(items.len())
                    .map_err(Failure::memory)?;
                for item in &items {
                    if item.name_length != 0 {
                        return Err(wrong());
                    }
                    list.push(content(item, depth - 1)?);
                }
                Value::List(list)
            }
            EOC_FIELD_RECORD => Value::Record(named(field.data.cast(), field.length, depth - 1)?),
            _ => return Err(wrong()),
        })
    }
}

/// # Safety
/// `count` fields must be readable and satisfy the contract of `eoc_field` in eoc.h.
unsafe fn named(
    fields: *const eoc_field,
    count: u64,
    depth: usize,
) -> Result<Vec<(String, Value)>, Failure> {
    let mut record = Vec::new();
    // SAFETY: The caller guarantees the fields, and eoc.h their names and contents.
    unsafe {
        for field in values(fields, count)? {
            let name = text(field.name, field.name_length)?.to_owned();
            record.try_reserve(1).map_err(Failure::memory)?;
            let secret = depth == DEPTH
                && name == "key"
                && matches!(field.kind, EOC_FIELD_TEXT | EOC_FIELD_BYTES)
                && nothing_else(&field, false, false, true);
            let value = if secret {
                let key = bytes(field.data.cast(), field.length)?;
                Value::Secret(Credential::new(key.to_vec()))
            } else {
                content(&field, depth)?
            };
            record.push((name, value));
        }
    }
    Ok(record)
}

/// # Safety
/// `count` operations must be readable and satisfy the contract of `eoc_operation` in eoc.h.
pub(crate) unsafe fn operations(
    pointer: *const eoc_operation,
    count: u64,
) -> Result<Vec<Operation>, Failure> {
    // SAFETY: The caller guarantees the operations.
    let given = unsafe { inputs(pointer, count)? };
    if given.is_empty() {
        return Err(Failure::argument("document.edits"));
    }
    let read = |operation: &eoc_operation| {
        // SAFETY: The caller guarantees the name and the fields.
        let (name, fields) = unsafe {
            (
                text(operation.name, operation.name_length)?,
                named(operation.fields, operation.count, DEPTH)?,
            )
        };
        Ok(form::read(name, &fields, &mut Numbers)?)
    };
    let mut list = Vec::new();
    list.try_reserve_exact(given.len())
        .map_err(Failure::memory)?;
    for (index, operation) in given.iter().enumerate() {
        list.push(read(operation).map_err(|error: Failure| error.edit(index))?);
    }
    Ok(list)
}

/// Numbers for the caller's array, which takes the first `capacity` of them.
pub(crate) struct Numbered {
    ids: *mut u64,
    capacity: u64,
    count: Place<u64>,
}

impl Numbered {
    /// # Safety
    /// `ids` must have room for `capacity` numbers and `count` be writable until the call returns.
    pub(crate) unsafe fn new(
        ids: *mut u64,
        capacity: u64,
        count: *mut u64,
    ) -> Result<Self, Failure> {
        check_array(ids)?;
        if ids.is_null() && capacity != 0 {
            return Err(Failure::argument("abi.null_pointer"));
        }
        // SAFETY: The caller guarantees the number.
        let count = unsafe { Place::new(count)? };
        Ok(Self {
            ids,
            capacity,
            count,
        })
    }

    pub(crate) fn write(self, found: &[u64]) {
        let room = usize::try_from(self.capacity).unwrap_or(usize::MAX);
        // SAFETY: `new` checked the array, whose caller has room for `capacity` numbers.
        unsafe { fill(self.ids, &found[..found.len().min(room)]) };
        self.count.write(found.len() as u64);
    }
}

pub(crate) fn unknown_items() -> Failure {
    Failure::argument("document.items")
}

pub(crate) fn changed(kind: u32, changes: &ChangeSet) -> Result<Vec<u64>, Failure> {
    Ok(match kind {
        EOC_ITEMS_NEW_OBJECTS => changes.inserted.iter().map(|id| id.value()).collect(),
        EOC_ITEMS_CHANGED_SLIDES => changes.slides.iter().map(|id| id.value()).collect(),
        EOC_ITEMS_CHANGED_STYLES => changes.styles.iter().map(|id| id.value()).collect(),
        EOC_ITEMS_CHANGED_COMMENTS => changes.comments.iter().map(|id| id.value()).collect(),
        _ => return Err(unknown_items()),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_apply(
    document: eoc_document,
    expected: *const eoc_revision,
    operations: *const eoc_operation,
    count: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, `count` operations and a writable revision.
        let (expected, operations, output) = unsafe {
            (
                value(expected)?,
                self::operations(operations, count)?,
                Place::new(result)?,
            )
        };
        let cell = registry::get::<DocumentCell>(document)?;
        let expected = cell.version(expected);
        let (version, ()) = cell.write(expected, |session| {
            cell.with_loaded_fonts(|fonts| {
                let at = (session, fonts);
                let snapshot = desk::apply(at, expected, &operations, &|| false)?;
                Ok((snapshot.version(), ()))
            })
        })?;
        output.write(revision(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_items(
    document: eoc_document,
    expected: *const eoc_revision,
    kind: u32,
    ids: *mut u64,
    capacity: u64,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, room for `capacity` numbers and a writable number.
        let (expected, output) =
            unsafe { (value(expected)?, Numbered::new(ids, capacity, count)?) };
        let cell = registry::get::<DocumentCell>(document)?;
        let expected = cell.version(expected);
        let found: Vec<u64> = cell.read(|session| {
            let snapshot = session.document(cell.id)?.checked_snapshot(expected)?;
            let model = snapshot.model();
            match kind {
                EOC_ITEMS_SLIDES => Ok(model.slides().iter().map(|id| id.value()).collect()),
                EOC_ITEMS_COMMENTS => {
                    let mut comments: Vec<_> = model.comments().map(|(id, _)| id.value()).collect();
                    comments.sort_unstable();
                    Ok(comments)
                }
                _ => changed(kind, snapshot.changes()),
            }
        })?;
        output.write(&found);
        Ok(())
    })
}
