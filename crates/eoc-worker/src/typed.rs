//! The byte form of the SDK's requests and answers. A new field or variant fails to compile here.

use std::collections::BTreeSet;
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;

use eoc::desk::{
    Answer, Availability, Basis, Command, Composing, Edit, Info, Inputs, ObjectInfo, ObjectKind,
    Operation, Query, Question, Request, Revision, SearchFor, SlideInfo, Update, ViewReport,
};
use eoc::model::{
    BLOCK_ROWS, CalculatedValue, CalculationState, Capability, CellAddress, CellRange, CellSet,
    CellValue, ChangeSet, CommentId, ExternalId, Format, ObjectId, Script, SlideId, StyleId,
};
use eoc::render::{DevicePoint, Point, Rect, Viewport};
use eoc::{
    Action, Boundary, CompositionId, Conformance, DeleteDirection, Direction, DisabledReason,
    DocumentApp, DropAction, EditTarget, FileFormat, FindScope, ImportFormat, Input, Layout, Mixed,
    Movement, OdfVersion, Position, Region, RegionCell, SearchOptions, SelectMode, SelectionFormat,
    TextRange,
};

use crate::Error;
use crate::codec::{Body, Fields};

/// Every value takes at least this many bytes, which bounds the lists a frame can announce.
const LEAST: usize = 8;

type Result<T> = std::result::Result<T, Error>;

pub(super) trait Wire: Sized {
    fn put(&self, body: &mut Body);
    fn take(fields: &mut Fields<'_>) -> Result<Self>;
}

pub(super) fn encode(value: &impl Wire) -> Vec<u8> {
    let mut body = Body::default();
    value.put(&mut body);
    body.finish()
}

pub(super) fn decode<T: Wire>(bytes: &[u8]) -> Result<T> {
    let mut fields = Fields(bytes);
    let value = T::take(&mut fields)?;
    fields.end()?;
    Ok(value)
}

macro_rules! numbers {
    ($($type:ty: $wide:ty),+) => {$(
        impl Wire for $type {
            fn put(&self, body: &mut Body) {
                body.push(<$wide>::from(*self) as u64);
            }

            fn take(fields: &mut Fields<'_>) -> Result<Self> {
                Self::try_from(fields.u64()? as $wide).map_err(|_| Error::Corrupt)
            }
        }
    )+};
}

macro_rules! ids {
    ($($type:ty),+) => {$(
        impl Wire for $type {
            fn put(&self, body: &mut Body) {
                body.push(self.value());
            }

            fn take(fields: &mut Fields<'_>) -> Result<Self> {
                fields.u64().map(Self::from_value)
            }
        }
    )+};
}

macro_rules! records {
    ($($type:ty { $($field:ident),+ })+) => {$(
        impl Wire for $type {
            fn put(&self, body: &mut Body) {
                let Self { $($field),+ } = self;
                $($field.put(body);)+
            }

            fn take(fields: &mut Fields<'_>) -> Result<Self> {
                $(let $field = Wire::take(fields)?;)+
                Ok(Self { $($field),+ })
            }
        }
    )+};
}

macro_rules! choices {
    ($($type:ty { $($code:literal => $variant:ident $({ $($field:tt: $name:ident),+ })?),+ })+) => {$(
        impl Wire for $type {
            fn put(&self, body: &mut Body) {
                match self {
                    $(Self::$variant { $($($field: $name),+)? } => {
                        body.push($code);
                        $($($name.put(body);)+)?
                    })+
                }
            }

            fn take(fields: &mut Fields<'_>) -> Result<Self> {
                Ok(match fields.u64()? {
                    $($code => {
                        $($(let $name = Wire::take(fields)?;)+)?
                        Self::$variant { $($($field: $name),+)? }
                    })+
                    _ => return Err(Error::Corrupt),
                })
            }
        }
    )+};
}

impl Wire for u64 {
    fn put(&self, body: &mut Body) {
        body.push(*self);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        fields.u64()
    }
}

impl Wire for usize {
    fn put(&self, body: &mut Body) {
        body.push(*self as u64);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Self::try_from(fields.u64()?).map_err(|_| Error::Corrupt)
    }
}

numbers!(u8: u64, u16: u64, u32: u64, i32: i64);
ids!(
    ObjectId,
    SlideId,
    StyleId,
    CommentId,
    ExternalId,
    CompositionId
);

impl Wire for bool {
    fn put(&self, body: &mut Body) {
        body.push(u64::from(*self));
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        fields.flag()
    }
}

impl Wire for f64 {
    fn put(&self, body: &mut Body) {
        body.push(self.to_bits());
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        fields.u64().map(Self::from_bits)
    }
}

impl Wire for NonZeroU32 {
    fn put(&self, body: &mut Body) {
        self.get().put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Self::new(u32::take(fields)?).ok_or(Error::Corrupt)
    }
}

impl Wire for NonZeroU64 {
    fn put(&self, body: &mut Body) {
        self.get().put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Self::new(fields.u64()?).ok_or(Error::Corrupt)
    }
}

impl Wire for String {
    fn put(&self, body: &mut Body) {
        self.len().put(body);
        body.push_bytes(self.as_bytes());
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let size = usize::take(fields)?;
        let (bytes, rest) = fields.0.split_at_checked(size).ok_or(Error::Corrupt)?;
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Corrupt)?;
        let mut value = Self::new();
        value
            .try_reserve_exact(size)
            .map_err(|_| Error::ResourceLimit)?;
        value.push_str(text);
        fields.0 = rest;
        Ok(value)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn put(&self, body: &mut Body) {
        self.is_some().put(body);
        if let Some(value) = self {
            value.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        fields.flag()?.then(|| T::take(fields)).transpose()
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn put(&self, body: &mut Body) {
        self.len().put(body);
        for value in self {
            value.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let count = fields.count(fields.0.len() / LEAST)?;
        let mut values = Self::new();
        for _ in 0..count {
            values.try_reserve(1).map_err(|_| Error::ResourceLimit)?;
            values.push(T::take(fields)?);
        }
        Ok(values)
    }
}

impl<T: Wire + Ord> Wire for BTreeSet<T> {
    fn put(&self, body: &mut Body) {
        self.len().put(body);
        for value in self {
            value.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let mut values = Self::new();
        for _ in 0..fields.count(fields.0.len() / LEAST)? {
            if !values.insert(T::take(fields)?) {
                return Err(Error::Corrupt);
            }
        }
        Ok(values)
    }
}

impl Wire for CellSet {
    fn put(&self, body: &mut Body) {
        self.strips().count().put(body);
        for strip in self.strips() {
            strip.table.put(body);
            strip.first_row.put(body);
            strip.column.put(body);
            strip.rows.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let mut cells = Self::new();
        for _ in 0..fields.count(fields.0.len() / LEAST)? {
            let (table, first_row) = Wire::take(fields)?;
            let (column, rows) = Wire::take(fields)?;
            if first_row % BLOCK_ROWS != 0
                || rows == 0
                || cells.insert_rows(table, first_row, column, rows) != rows
            {
                return Err(Error::Corrupt);
            }
        }
        Ok(cells)
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn put(&self, body: &mut Body) {
        self.0.put(body);
        self.1.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok((A::take(fields)?, B::take(fields)?))
    }
}

impl<T: Wire> Wire for Range<T> {
    fn put(&self, body: &mut Body) {
        self.start.put(body);
        self.end.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(T::take(fields)?..T::take(fields)?)
    }
}

impl Wire for [u8; 3] {
    fn put(&self, body: &mut Body) {
        for value in self {
            value.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok([u8::take(fields)?, u8::take(fields)?, u8::take(fields)?])
    }
}

impl Wire for Viewport {
    fn put(&self, body: &mut Body) {
        self.width().put(body);
        self.height().put(body);
        self.zoom().put(body);
        self.system_scale().put(body);
        self.scroll().put(body);
        self.frozen().put(body);
        self.is_rtl().put(body);
        self.angle().put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let (width, height) = Wire::take(fields)?;
        let (zoom, scale) = Wire::take(fields)?;
        let (scroll, frozen) = Wire::take(fields)?;
        let (rtl, angle) = Wire::take(fields)?;
        Self::new(width, height, zoom, scale)
            .and_then(|view| view.with_frozen(frozen)?.with_scroll(scroll))
            .map(|view| view.with_rtl(rtl).with_rotation(angle))
            .map_err(|_| Error::Corrupt)
    }
}

impl<T: Wire> Wire for Mixed<T> {
    fn put(&self, body: &mut Body) {
        match self {
            Self::Uniform(value) => {
                body.push(0);
                value.put(body);
            }
            Self::Mixed => body.push(1),
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        match fields.u64()? {
            0 => Ok(Self::Uniform(Wire::take(fields)?)),
            1 => Ok(Self::Mixed),
            _ => Err(Error::Corrupt),
        }
    }
}

records! {
    CellAddress { table, row, column }
    CellRange { table, first_row, first_column, row_count, column_count }
    Boundary { utf8, utf16, grapheme }
    TextRange { target, anchor, focus }
    Layout { content_width_emu, content_height_emu }
    Point { x, y }
    DevicePoint { x, y }
    Rect { left, top, right, bottom }
    SearchOptions { regex, case_sensitive, whole_word, direction }
    SearchFor { pattern, options, scope }
    Format {
        spacing, width_percent, position, kern, snap_to_grid, bold, italic, hidden, language,
        font_family, font_size_hundredths_pt, color_rgb, script, highlight_rgb
    }
    Inputs { calculation, external }
    Basis { revision, inputs }
    Revision { revision, calculation, external }
    Request { basis, view, command }
    Question { basis, query }
    Composing { id, preedit }
    ViewReport {
        view, version, layout, viewport, focused, targets, ranges, composition, can_go_back
    }
    ChangeSet {
        inserted, updated, removed, reordered, invalidated, styles, theme, workbook, slides,
        comments, external, cells
    }
    Update { version, changes, actions, view, replaced }
    Info { version, input, saved_revision, modified, read_only, loaded, objects, slides }
    ObjectInfo { id, slide, kind }
    SlideInfo { id, hidden, notes }
    SelectionFormat {
        bold, italic, hidden, font_family, font_size_hundredths_pt, color_rgb, highlight_rgb, script
    }
    RegionCell { address, value, result, state, style, capability }
    Region { range, cells }
}

choices! {
    EditTarget { 0 => Object { 0: id }, 1 => Cell { 0: at } }
    Position { 0 => Utf8 { 0: at }, 1 => Utf16 { 0: at }, 2 => Grapheme { 0: at } }
    SelectMode { 0 => Replace, 1 => Extend, 2 => Add }
    Movement {
        0 => Previous, 1 => Next, 2 => PreviousWord, 3 => NextWord, 4 => Start, 5 => End
    }
    DropAction { 0 => Copy, 1 => Move }
    DeleteDirection { 0 => Backward, 1 => Forward }
    Direction { 0 => Forward, 1 => Backward }
    FindScope {
        0 => Document,
        1 => Target { 0: target },
        2 => Range { target: target, positions: positions }
    }
    Script { 0 => Baseline, 1 => Subscript, 2 => Superscript }
    CellValue {
        0 => Blank,
        1 => Text { 0: text },
        2 => Number { 0: number },
        3 => Boolean { 0: value },
        4 => Error { 0: text },
        5 => Formula { 0: text }
    }
    CalculatedValue {
        0 => Blank,
        1 => Text { 0: text },
        2 => Number { 0: number },
        3 => Boolean { 0: value },
        4 => Error { 0: text }
    }
    CalculationState {
        0 => Calculated, 1 => FileCache, 2 => Stale, 3 => Computing, 4 => Uncomputed, 5 => Failed
    }
    Capability { 0 => Editable, 1 => Preserve, 2 => ReadOnly, 3 => Reject }
    Edit {
        0 => Text { target: target, bytes: bytes, value: value },
        1 => Style { target: target, style: style }
    }
    Operation {
        0 => ReplaceText { target: target, bytes: bytes, text: text },
        1 => FormatText { object: object, bytes: bytes, format: format },
        2 => InsertParagraph { before: before, text: text },
        3 => RemoveObject { 0: object },
        4 => SetCell { cell: cell, value: value },
        5 => SetRange { range: range, values: values },
        6 => SetNumberFormat { range: range, code: code },
        7 => AddSheet { name: name },
        8 => RenameSheet { sheet: sheet, name: name },
        9 => MoveSheet { sheet: sheet, to: to },
        10 => SetNotes { slide: slide, text: text },
        11 => HideSlide { slide: slide, hidden: hidden },
        12 => MoveSlide { slide: slide, to: to },
        13 => RemoveSlide { 0: slide }
    }
    Command {
        0 => AttachView { 0: layout },
        1 => DetachView,
        2 => SetLayout { 0: layout },
        3 => SetViewport { 0: viewport },
        4 => ZoomAt { zoom: zoom, anchor: anchor },
        5 => Reveal { 0: rect },
        6 => SetFocused { 0: focused },
        7 => SelectTargets { 0: targets },
        8 => SelectTarget { target: target, mode: mode },
        9 => SelectText { target: target, at: at, mode: mode },
        10 => MoveCaret { movement: movement, extend: extend },
        11 => GoBack,
        12 => BeginComposition,
        13 => UpdateComposition { id: id, preedit: preedit },
        14 => CancelComposition { 0: id },
        15 => CommitComposition { id: id, text: text },
        16 => Type { 0: text },
        17 => Paste { 0: values },
        18 => Delete { 0: direction },
        19 => DropText { to: to, at: at, action: action },
        20 => Batch { 0: edits },
        21 => Transaction { 0: operations },
        22 => Undo,
        23 => Redo,
        24 => ReplaceAll { search: search, replacement: replacement },
        25 => PaintFormat { source: source, targets: targets },
        26 => ApplyStyle { style: style, targets: targets }
    }
    Action {
        0 => Undo, 1 => Redo, 2 => Copy, 3 => Cut, 4 => Paste, 5 => DeleteBackward,
        6 => DeleteForward, 7 => ApplyStyle, 8 => Bold, 9 => Italic
    }
    DisabledReason {
        0 => NothingToUndo, 1 => NothingToRedo, 2 => NoSelection, 3 => EmptySelection,
        4 => AtBoundary, 5 => Composing
    }
    Availability {
        0 => Available, 1 => Disabled { 0: reason }, 2 => Mixed, 3 => ReadOnly, 4 => Failed
    }
    Query {
        0 => Info,
        1 => Changes,
        2 => Objects { first: first, count: count },
        3 => Text { 0: target },
        4 => Slides,
        5 => View { 0: view },
        6 => Actions { 0: view },
        7 => SelectedText { 0: view },
        8 => SelectionFormat { 0: targets },
        9 => Find { 0: search },
        10 => Region { 0: range },
        11 => ImeAnchor { view: view, id: id }
    }
    Answer {
        0 => Info { 0: info },
        1 => Changes { 0: changes },
        2 => Objects { 0: objects },
        3 => Text { 0: text },
        4 => Slides { 0: slides },
        5 => View { 0: view },
        6 => Actions { 0: actions },
        7 => SelectedText { 0: texts },
        8 => SelectionFormat { 0: format },
        9 => Found { 0: ranges },
        10 => Region { 0: region },
        11 => ImeAnchor { target: target, at: at }
    }
    ObjectKind {
        0 => Paragraph { bytes: bytes },
        1 => Table { rows: rows, columns: columns, sheet: sheet },
        2 => Chart,
        3 => Equation,
        4 => Drawing { text: text }
    }
    DocumentApp { 0 => Doc, 1 => Table, 2 => Show }
    Conformance { 0 => Transitional, 1 => Strict }
    OdfVersion { 0 => V1_2, 1 => V1_3, 2 => V1_4, 3 => V1_4Extended }
    FileFormat {
        0 => Docx { 0: class },
        1 => Xlsx { 0: class },
        2 => Pptx { 0: class },
        3 => Odt { 0: version },
        4 => Ods { 0: version },
        5 => Odp { 0: version }
    }
    ImportFormat { 0 => Doc, 1 => Xls, 2 => Ppt, 3 => Rtf, 4 => Txt, 5 => Csv, 6 => Tsv }
    Input {
        0 => Import { 0: format },
        1 => Document { 0: format },
        2 => Template { 0: format },
        3 => Slideshow { 0: class },
        4 => MacroEnabled { 0: app }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{CONTROL_BYTES, MAX_FRAME_BYTES};
    use eoc::desk::UPDATE_ITEMS;

    fn id(value: u64) -> ObjectId {
        ObjectId::from_value(value)
    }

    fn cell(row: u32) -> CellAddress {
        CellAddress {
            table: id(1),
            row,
            column: u32::MAX,
        }
    }

    fn request(command: Command) -> Request {
        Request {
            basis: Revision {
                revision: 1,
                calculation: 2,
                external: 3,
            }
            .into(),
            view: Some(4),
            command,
        }
    }

    #[test]
    fn damaged_requests_are_refused_at_every_length() {
        let request = request(Command::Transaction(vec![
            Operation::SetRange {
                range: CellRange {
                    table: id(1),
                    first_row: 2,
                    first_column: 3,
                    row_count: 4,
                    column_count: 5,
                },
                values: vec![CellValue::Number(-0.0), CellValue::Error("#N/A".into())],
            },
            Operation::FormatText {
                object: id(9),
                bytes: 1..7,
                format: Format {
                    position: Some(-3),
                    width_percent: Some(u16::MAX),
                    font_size_hundredths_pt: NonZeroU32::new(1050),
                    color_rgb: Some([0, 128, 255]),
                    script: Some(Script::Superscript),
                    ..Format::default()
                },
            },
        ]));
        let bytes = encode(&request);
        assert_eq!(decode::<Request>(&bytes).unwrap(), request);
        for size in 0..bytes.len() {
            assert!(decode::<Request>(&bytes[..size]).is_err(), "{size}");
        }
        assert!(decode::<Request>(&[bytes, vec![0]].concat()).is_err());
    }

    #[test]
    fn values_outside_their_type_are_refused() {
        for bytes in [[2_u64, 0], [1, 0], [0, 1]] {
            let bytes: Vec<_> = bytes.iter().flat_map(|n| n.to_le_bytes()).collect();
            assert!(decode::<bool>(&bytes).is_err());
        }
        assert!(decode::<u32>(&encode(&(u64::from(u32::MAX) + 1))).is_err());
        assert_eq!(decode::<i32>(&encode(&i32::MIN)).unwrap(), i32::MIN);
        assert!(decode::<NonZeroU64>(&encode(&0_u64)).is_err());
        assert!(decode::<String>(&encode(&vec![0xff_u64])).is_err());
        assert!(decode::<Vec<u64>>(&encode(&u64::MAX)).is_err());
        assert!(decode::<BTreeSet<ObjectId>>(&encode(&vec![id(1), id(1)])).is_err());
        assert!(decode::<SelectMode>(&encode(&3_u64)).is_err());
        let flat = ((0_u32, 600_u32), (1.0, 1.0));
        let still = (Point::default(), Point::default());
        assert!(decode::<Viewport>(&encode(&((flat, still), (false, 0_i32)))).is_err());
    }

    #[test]
    fn the_largest_update_fits_in_one_frame() {
        let version = Revision::default();
        let at = Boundary {
            utf8: 1,
            utf16: 1,
            grapheme: 1,
        };
        let rows = 0..UPDATE_ITEMS as u32;
        let layout = Layout {
            content_width_emu: NonZeroU64::MIN,
            content_height_emu: NonZeroU64::MIN,
        };
        // Cells far apart share no strip, which is the longest form of a cell set.
        let mut cells = CellSet::new();
        for row in rows.clone() {
            assert!(cells.insert(cell(row * BLOCK_ROWS + row % BLOCK_ROWS)));
        }
        let update = Update {
            version,
            changes: Some(ChangeSet {
                cells,
                ..ChangeSet::default()
            }),
            actions: vec![
                (
                    Action::Bold,
                    Availability::Disabled(DisabledReason::Composing)
                );
                10
            ],
            view: Some(ViewReport {
                view: 1,
                version,
                layout,
                viewport: Viewport::new(800, 600, 1.0, 2.0).ok(),
                focused: true,
                targets: Vec::new(),
                ranges: rows
                    .map(|row| TextRange {
                        target: EditTarget::Cell(cell(row)),
                        anchor: at,
                        focus: at,
                    })
                    .collect(),
                composition: Some(Composing {
                    id: CompositionId::from_value(1),
                    preedit: "x".repeat(4096),
                }),
                can_go_back: true,
            }),
            replaced: 0,
        };
        let bytes = encode(&update);
        assert_eq!(decode::<Update>(&bytes).unwrap(), update);
        assert!(
            bytes.len() + CONTROL_BYTES <= MAX_FRAME_BYTES,
            "{}",
            bytes.len()
        );
    }
}
