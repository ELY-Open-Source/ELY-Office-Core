//! The byte form of the SDK's requests and answers. A new field or variant fails to compile here.

use std::collections::BTreeSet;
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;
use std::sync::Arc;

use eoc::desk::{
    Answer, Availability, Basis, CalculationReport, ClipHtml, ClipRtf, Command, Composing,
    CopyReport, Edit, Figure, Geometry, Hit, Info, Inputs, LostFields, ObjectInfo, ObjectKind,
    Operation, PageCount, Quad, Query, Question, Request, Revision, Scope, SearchFor, Selected,
    SlideInfo, TrackedEdit, Update, ViewReport, Words,
};
use eoc::doc::ReviewView;
use eoc::model::{
    AlignTo, Alignment, AnchorAlign, AnimationDirection, BLOCK_ROWS, CalculatedValue,
    CalculationState, Capability, CellAddress, CellRange, CellSet, CellValue, ChangeSet,
    CharacterIndents, Comment, CommentId, CommentReply, CommentTarget, CommentThread, Crop,
    CustomShow, DropCap, Emphasis, ExternalId, Format, FrameHeight, FrameWrap, HorizontalOrigin,
    LayerOrder, Ligatures, LineSpacing, ListLevel, ListSuffix, Marker, MatchSize, MorphMode,
    NumberFormat, Numbering, ObjectId, PageMove, ParagraphBorder, ParagraphBorders, ParagraphFlow,
    ParagraphFormat, PriorParagraph, RemovedPart, RevealPattern, ReviewDecision,
    Revision as TextRevision, RevisionId, RevisionKind, RuleStyle, Script, Segment, ShadePattern,
    Shading, SheetVisibility, ShowAction, ShowKind, ShowPages, ShowSetup, SlideAlign, SlideAxis,
    SlideId, SlideRect, SlideResize, SlideSection, SlideSetup, SlideSize, SlideTransition, Strike,
    Style, StyleId, TabAlignment, TabLeader, TabStop, TextFormat, TextFrame, TransitionEffect,
    TransitionSpeed, Underline, VectorPath, VerticalOrigin,
};
use eoc::render::{DevicePoint, DeviceRect, Point, Rect, Viewport};
use eoc::table::edit::{Axis, Resize};
use eoc::table::format::Locale;
use eoc::table::remap::SortKey;
use eoc::{
    Action, Boundary, CompositionId, Conformance, Credential, DeleteDirection, Direction,
    DisabledReason, DocumentApp, DropAction, EditTarget, FileFormat, FindScope, ImportFormat,
    Input, Layout, Mixed, Movement, OdfVersion, Position, Region, RegionCell, ReviewItem,
    SearchOptions, SelectMode, SelectionFormat, TextRange,
};

use zeroize::Zeroizing;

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

/// As `encode`, for a value that may hold a key. No other copy of its bytes stays in memory.
pub(super) fn encode_cleared(value: &impl Wire) -> Zeroizing<Vec<u8>> {
    let mut body = Body::cleared();
    value.put(&mut body);
    Zeroizing::new(body.finish())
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

numbers!(u16: u64, u32: u64, i32: i64, i64: i64);
ids!(
    ObjectId,
    SlideId,
    StyleId,
    CommentId,
    ExternalId,
    CompositionId,
    RevisionId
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

impl<T: Wire> Wire for Box<T> {
    fn put(&self, body: &mut Body) {
        (**self).put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        T::take(fields).map(Self::new)
    }
}

impl<T: Wire> Wire for Arc<T> {
    fn put(&self, body: &mut Body) {
        (**self).put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        T::take(fields).map(Self::new)
    }
}

impl Wire for ParagraphBorder {
    fn put(&self, body: &mut Body) {
        let Self {
            style,
            width_eighth_pt,
            space_pt,
            color,
            shadow,
        } = self;
        style.put(body);
        width_eighth_pt.put(body);
        u16::from(*space_pt).put(body);
        color.put(body);
        shadow.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(Self {
            style: Wire::take(fields)?,
            width_eighth_pt: Wire::take(fields)?,
            space_pt: level(Wire::take(fields)?)?,
            color: Wire::take(fields)?,
            shadow: Wire::take(fields)?,
        })
    }
}

impl Wire for TextFrame {
    fn put(&self, body: &mut Body) {
        let Self {
            drop_cap,
            lines,
            width,
            height,
            horizontal_space,
            vertical_space,
            wrap,
            horizontal,
            vertical,
            x,
            y,
            align_x,
            align_y,
            locked,
        } = self;
        drop_cap.put(body);
        u16::from(*lines).put(body);
        width.put(body);
        height.put(body);
        horizontal_space.put(body);
        vertical_space.put(body);
        wrap.put(body);
        horizontal.put(body);
        vertical.put(body);
        x.put(body);
        y.put(body);
        align_x.put(body);
        align_y.put(body);
        locked.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(Self {
            drop_cap: Wire::take(fields)?,
            lines: level(Wire::take(fields)?)?,
            width: Wire::take(fields)?,
            height: Wire::take(fields)?,
            horizontal_space: Wire::take(fields)?,
            vertical_space: Wire::take(fields)?,
            wrap: Wire::take(fields)?,
            horizontal: Wire::take(fields)?,
            vertical: Wire::take(fields)?,
            x: Wire::take(fields)?,
            y: Wire::take(fields)?,
            align_x: Wire::take(fields)?,
            align_y: Wire::take(fields)?,
            locked: Wire::take(fields)?,
        })
    }
}

// A list of bytes has a form of its own, so levels travel as larger numbers.
fn level(number: u16) -> Result<u8> {
    u8::try_from(number).map_err(|_| Error::Corrupt)
}

impl Wire for ListLevel {
    fn put(&self, body: &mut Body) {
        let Self {
            marker,
            pattern,
            start,
            restart_after,
            suffix,
            alignment,
            tab,
            format,
            indent,
            first_line,
        } = self;
        marker.put(body);
        pattern.put(body);
        start.put(body);
        restart_after.map(u16::from).put(body);
        suffix.put(body);
        alignment.put(body);
        tab.put(body);
        format.put(body);
        indent.put(body);
        first_line.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(Self {
            marker: Wire::take(fields)?,
            pattern: Wire::take(fields)?,
            start: Wire::take(fields)?,
            restart_after: <Option<u16> as Wire>::take(fields)?
                .map(level)
                .transpose()?,
            suffix: Wire::take(fields)?,
            alignment: Wire::take(fields)?,
            tab: Wire::take(fields)?,
            format: Wire::take(fields)?,
            indent: Wire::take(fields)?,
            first_line: Wire::take(fields)?,
        })
    }
}

impl Wire for Numbering {
    fn put(&self, body: &mut Body) {
        self.instance.put(body);
        self.levels.len().put(body);
        self.levels.iter().for_each(|level| level.put(body));
        u16::from(self.level).put(body);
        self.restart.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(Self {
            instance: Wire::take(fields)?,
            levels: Vec::take(fields)?.into(),
            level: level(Wire::take(fields)?)?,
            restart: Wire::take(fields)?,
        })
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

impl Wire for Locale {
    fn put(&self, body: &mut Body) {
        self.tag().to_owned().put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let tag = String::take(fields)?;
        let known = Self::from_tag(&tag).ok();
        known
            .filter(|known| known.tag() == tag)
            .ok_or(Error::Corrupt)
    }
}

impl Wire for [u8; 3] {
    fn put(&self, body: &mut Body) {
        let [red, green, blue] = *self;
        u32::from_be_bytes([0, red, green, blue]).put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        match u32::take(fields)?.to_be_bytes() {
            [0, red, green, blue] => Ok([red, green, blue]),
            _ => Err(Error::Corrupt),
        }
    }
}

impl Wire for Quad {
    fn put(&self, body: &mut Body) {
        for corner in self {
            corner.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let (a, b) = Wire::take(fields)?;
        let (c, d) = Wire::take(fields)?;
        Ok([a, b, c, d])
    }
}

impl Wire for [i64; 2] {
    fn put(&self, body: &mut Body) {
        let [x, y] = self;
        x.put(body);
        y.put(body);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Ok([i64::take(fields)?, i64::take(fields)?])
    }
}

/// Raw bytes travel as they are, not as one field each.
impl Wire for Vec<u8> {
    fn put(&self, body: &mut Body) {
        self.len().put(body);
        body.push_bytes(self);
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let size = usize::take(fields)?;
        let (bytes, rest) = fields.0.split_at_checked(size).ok_or(Error::Corrupt)?;
        let mut data = Self::new();
        data.try_reserve_exact(size)
            .map_err(|_| Error::ResourceLimit)?;
        data.extend_from_slice(bytes);
        fields.0 = rest;
        Ok(data)
    }
}

impl Wire for Credential {
    fn put(&self, body: &mut Body) {
        self.as_bytes().len().put(body);
        body.push_bytes(self.as_bytes());
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        Vec::take(fields).map(Self::new)
    }
}

impl Wire for Crop {
    fn put(&self, body: &mut Body) {
        for side in [self.left(), self.top(), self.right(), self.bottom()] {
            side.put(body);
        }
    }

    fn take(fields: &mut Fields<'_>) -> Result<Self> {
        let (left, top) = Wire::take(fields)?;
        let (right, bottom) = Wire::take(fields)?;
        Self::new(left, top, right, bottom).map_err(|_| Error::Corrupt)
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
        font_family, font_size_hundredths_pt, color_rgb, script, highlight_rgb, underline,
        underline_rgb, strike, caps, small_caps, emphasis, ligatures, rtl, baseline, alt_language
    }
    Ligatures { standard, contextual, historical, discretional }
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
        comments, external, cells, protection
    }
    DeviceRect { x, y, width, height }
    Update {
        version, changes, actions, view, areas, replaced, copied, left_out, lost_changes, changed_rules,
        calculated, lost_fields
    }
    LostFields { names, more }
    CalculationReport { evaluated, failed, cycles, pending }
    PageCount { confirmed, total }
    CopyReport { clip, pictures, confidential, lost_changes, left_out }
    ClipHtml { text, fragment, left_out }
    ClipRtf { data, left_out }
    Words { chart_title, axis_title, increase, decrease, total, picture }
    Info {
        version, input, saved_revision, modified, read_only, can_undo, can_redo, loaded, objects, slides
    }
    ObjectInfo { id, slide, cell, kind }
    SlideInfo { id, hidden, notes }
    SelectionFormat {
        bold, italic, hidden, font_family, font_size_hundredths_pt, color_rgb, highlight_rgb, script
    }
    RegionCell { address, value, result, state, style, capability, blocks }
    Region { range, cells }
    Selected { slide, objects }
    Geometry { version, carets, selected, composition }
    Hit { target, at }
    VectorPath { segments, even_odd }
    ParagraphFormat { heading_level, alignment }
    Style { parent, format }
    Comment { target, author, created_unix_ms, text }
    CommentReply { author, created_unix_ms, text, parent }
    CommentThread { resolved, replies }
    TextFormat { bytes, format }
    TextRevision { id, bytes, end, removed, author, created_unix_ms, kind }
    RemovedPart { revision, bytes, previous }
    PriorParagraph { style, format, flow }
    ParagraphFlow {
        start, end, first_line, character_indents, before, after, before_lines, after_lines, before_auto, after_auto,
        contextual_spacing, snap_to_grid, kinsoku, word_wrap, overflow_punct, top_line_punct,
        auto_space_de, auto_space_dn, bidi, adjust_right_indent, suppress_auto_hyphens, suppress_line_numbers, line, tabs,
        numbering, suppress_numbering, page_break_before, column_break_before, keep_next,
        keep_lines, widow_control, borders, shading, frame
    }
    CharacterIndents { start, end, first_line }
    TabStop { position, alignment, leader }
    SortKey { column, descending }
    SlideSize { width_emu, height_emu }
    SlideRect { left_emu, top_emu, width_emu, height_emu }
    ParagraphBorders { top, left, bottom, right, between, bar }
    Shading { pattern, color, fill }
    SlideSection { name, first }
    CustomShow { name, slides }
    SlideSetup { first_number, notes_size }
    ShowSetup { kind, pages, repeat, pause_ms, timings, animations, narration }
    SlideTransition { effect, duration_ms, speed, advance_click, advance_after_ms }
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
    Strike { 0 => None, 1 => Single, 2 => Double }
    Emphasis { 0 => None, 1 => Dot, 2 => Comma, 3 => Circle, 4 => UnderDot }
    Underline {
        0 => None, 1 => Single, 2 => Double, 3 => Words, 4 => Heavy, 5 => Dotted,
        6 => DottedHeavy, 7 => Dash, 8 => DashHeavy, 9 => DashLong, 10 => DashLongHeavy,
        11 => DotDash, 12 => DotDashHeavy, 13 => DotDotDash, 14 => DotDotDashHeavy, 15 => Wavy,
        16 => WavyHeavy, 17 => WavyDouble, 18 => Accounting, 19 => DoubleAccounting
    }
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
    Scope {
        0 => Edit, 1 => Save, 2 => Recalculate, 3 => Range { 0: range }, 4 => Full, 5 => Rebuild
    }
    LineSpacing { 0 => Auto { 0: size }, 1 => AtLeast { 0: size }, 2 => Exact { 0: size } }
    TabAlignment { 0 => Start, 1 => Center, 2 => End, 3 => Decimal, 4 => Bar, 5 => Clear }
    RuleStyle {
        0 => None,
        1 => Single,
        2 => Thick,
        3 => Double,
        4 => Triple,
        5 => Dotted,
        6 => Dashed,
        7 => DashSmallGap,
        8 => DotDash,
        9 => DotDotDash,
        10 => DashDotStroked,
        11 => ThinThickSmallGap,
        12 => ThickThinSmallGap,
        13 => ThinThickThinSmallGap,
        14 => ThinThickMediumGap,
        15 => ThickThinMediumGap,
        16 => ThinThickThinMediumGap,
        17 => ThinThickLargeGap,
        18 => ThickThinLargeGap,
        19 => ThinThickThinLargeGap,
        20 => Wave,
        21 => DoubleWave,
        22 => Emboss,
        23 => Engrave,
        24 => Outset,
        25 => Inset
    }
    ShadePattern {
        0 => Clear,
        1 => Solid,
        2 => Percent { 0: share },
        3 => HorizontalStripe,
        4 => VerticalStripe,
        5 => ReverseDiagonalStripe,
        6 => DiagonalStripe,
        7 => HorizontalCross,
        8 => DiagonalCross,
        9 => ThinHorizontalStripe,
        10 => ThinVerticalStripe,
        11 => ThinReverseDiagonalStripe,
        12 => ThinDiagonalStripe,
        13 => ThinHorizontalCross,
        14 => ThinDiagonalCross
    }
    DropCap { 0 => None, 1 => Text, 2 => Margin }
    FrameHeight { 0 => Content, 1 => AtLeast { 0: size }, 2 => Exact { 0: size } }
    FrameWrap { 0 => Automatic, 1 => Around, 2 => Tight, 3 => Through, 4 => NotBeside, 5 => None }
    HorizontalOrigin { 0 => Page, 1 => Margin, 2 => Column, 3 => Character }
    VerticalOrigin { 0 => Page, 1 => Margin, 2 => Paragraph, 3 => Line }
    AnchorAlign { 0 => Start, 1 => Center, 2 => End, 3 => Inside, 4 => Outside }
    TabLeader { 0 => None, 1 => Dots, 2 => Dashes, 3 => Line, 4 => Heavy, 5 => MiddleDot }
    NumberFormat {
        0 => Decimal,
        1 => UpperRoman,
        2 => LowerRoman,
        3 => UpperLetter,
        4 => LowerLetter,
        5 => Ordinal,
        6 => CardinalText,
        7 => OrdinalText,
        8 => Hex,
        9 => DecimalZero,
        10 => NumberInDash,
        11 => FullWidth,
        12 => FullWidthOther,
        13 => HalfWidth,
        14 => Circled,
        15 => CircledChinese,
        16 => FullStop,
        17 => Parenthesis,
        18 => IdeographParenthesis,
        19 => ChineseCounting,
        20 => ChineseCountingThousand,
        21 => ChineseLegal,
        22 => TaiwaneseCounting,
        23 => TaiwaneseCountingThousand,
        24 => TaiwaneseDigital,
        25 => TraditionalLegal,
        26 => IdeographDigital,
        27 => HeavenlyStem,
        28 => EarthlyBranch,
        29 => StemBranch,
        30 => JapaneseCounting,
        31 => JapaneseLegal,
        32 => Aiueo,
        33 => AiueoFullWidth,
        34 => Iroha,
        35 => IrohaFullWidth,
        36 => KoreanDigital,
        37 => KoreanDigitalHanja,
        38 => KoreanCounting,
        39 => KoreanLegal,
        40 => Ganada,
        41 => Chosung,
        42 => ThaiNumbers,
        43 => HindiNumbers
    }
    Marker { 0 => Bullet, 1 => Number { 0: format } }
    ListSuffix { 0 => Tab, 1 => Space, 2 => Nothing }
    ReviewDecision { 0 => Accept, 1 => Reject }
    RevisionKind {
        0 => Insertion,
        1 => Deletion { text: text, formats: formats },
        2 => MoveFrom { text: text, formats: formats },
        3 => MoveTo,
        4 => Formatting { previous: previous, mark: mark },
        5 => Paragraph { previous: previous }
    }
    ReviewItem {
        0 => Revision { object: object, revision: revision },
        1 => Comment { id: id, comment: comment, thread: thread }
    }
    TrackedEdit {
        0 => Text { object: object, bytes: bytes, text: text },
        1 => Format { object: object, bytes: bytes, format: format },
        2 => Move { object: object, bytes: bytes, to: to, at: at }
    }
    Capability { 0 => Editable, 1 => Preserve, 2 => ReadOnly, 3 => Reject }
    ReviewView { 0 => Original, 1 => Final, 2 => Markup }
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
        13 => RemoveSlide { 0: slide },
        14 => Duplicate { 0: object },
        15 => MoveObject { object: object, to: to },
        16 => SetParagraphFormat { object: object, format: format },
        17 => SetStyle { object: object, style: style },
        18 => InsertStyle { 0: style },
        19 => UpdateStyle { id: id, style: style },
        20 => RemoveStyle { 0: id },
        21 => InsertTable { before: before, rows: rows, columns: columns },
        22 => InsertDrawing { slide: slide, frame: frame, figure: figure },
        23 => InsertComment { 0: comment },
        24 => ReplyToComment { id: id, reply: reply },
        25 => ResolveComment { id: id, resolved: resolved },
        26 => EditComment { id: id, text: text },
        27 => EditNote { id: id, text: text },
        28 => ShowNote { id: id, visible: visible },
        29 => RemoveComment { 0: id },
        30 => CopySheet { sheet: sheet, name: name },
        31 => SetSheetVisibility { sheet: sheet, visibility: visibility },
        32 => ProtectSheet { sheet: sheet, protect: protect, key: key },
        33 => DefineName { sheet: sheet, name: name, source: source },
        34 => RemoveDefinedName { sheet: sheet, name: name },
        35 => MergeCells { 0: range },
        36 => SplitCells { 0: cell },
        37 => FillCells { source: source, destination: destination },
        38 => ResizeSheet { sheet: sheet, axis: axis, at: at, count: count, change: change },
        39 => SetArrayFormula { range: range, formula: formula },
        40 => ClearArrayFormula { 0: range },
        41 => CopyRange { source: source, to: to },
        42 => MoveRange { source: source, to: to },
        43 => SortRows { range: range, keys: keys },
        44 => InsertSlide { at: at },
        45 => DuplicateSlide { 0: slide },
        46 => SetSlideSize { 0: size },
        47 => ResizeSlides { size: size, how: how },
        48 => SetSlideLink { object: object, target: target },
        49 => SetSections { 0: sections },
        50 => SetCustomShows { 0: shows },
        51 => SetSlideSetup { 0: setup },
        52 => SetShowSetup { 0: setup },
        53 => SetShowAction { object: object, action: action },
        54 => SetTransition { slide: slide, transition: transition },
        55 => SetAllTransitions { 0: transition },
        56 => SetSlideFrame { object: object, frame: frame },
        57 => MoveObjects { selected: selected, by_emu: by_emu },
        58 => AlignObjects { selected: selected, align: align, to: to },
        59 => DistributeObjects { selected: selected, axis: axis },
        60 => MatchObjectSize { selected: selected, size: size },
        61 => RotateObjects { selected: selected, angle: angle, center_emu: center_emu },
        62 => CropObjects { selected: selected, crop: crop },
        63 => OrderObjects { selected: selected, order: order },
        64 => GroupObjects { 0: selected },
        65 => SplitGroups { 0: selected },
        66 => ConnectObjects { start: start, end: end },
        67 => InsertThread { 0: comment },
        68 => InsertParagraphAfter { after: after, text: text },
        69 => InsertCut { source: source, before: before, axis: axis },
        70 => ProtectPart { object: object, protect: protect, key: key },
        71 => ProtectStructure { protect: protect, key: key }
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
        13 => UpdateComposition { id: id, preedit: preedit, caret: caret },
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
        26 => ApplyStyle { style: style, targets: targets },
        27 => ShowSheet { 0: sheet },
        28 => ShowSlide { 0: slide },
        29 => SetDate { 0: date },
        30 => SelectPoint { point: point, mode: mode },
        31 => SetReview { 0: review },
        32 => Copy,
        33 => Cut,
        34 => FinishCut { 0: clip },
        35 => AbandonCut { 0: clip },
        36 => PasteClip { 0: clip },
        37 => Calculate { scope: scope, now: now, seed: seed },
        38 => Review { revisions: revisions, decision: decision },
        39 => Track { edit: edit, author: author, created_unix_ms: created_unix_ms },
        40 => HoldClip { 0: data },
        41 => SetAddress { 0: address },
        42 => SetWords { 0: words },
        43 => HoldHtml { text: text, fragment: fragment, locale: locale, year: year },
        44 => HoldRtf { 0: data },
        45 => RefreshPivot { 0: cell }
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
        11 => ImeAnchor { view: view, id: id },
        12 => Geometry { 0: view },
        13 => Hit { view: view, point: point },
        14 => ClipText { 0: clip },
        15 => ClipPicture { clip: clip, index: index },
        16 => Pages { view: view, through: through },
        17 => ReviewItems,
        18 => ClipPackage { 0: clip },
        19 => Object { 0: id },
        20 => Blocks { 0: cell },
        21 => ClipHtml { 0: clip },
        22 => ClipRtf { 0: clip }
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
        11 => ImeAnchor { target: target, at: at },
        12 => Geometry { 0: geometry },
        13 => Hit { 0: hit },
        14 => Picture { 0: bytes },
        15 => Pages { 0: count },
        16 => ReviewItems { 0: items },
        17 => ClipPackage { 0: data },
        18 => ClipHtml { 0: html },
        19 => ClipRtf { 0: rtf }
    }
    ObjectKind {
        0 => Paragraph { bytes: bytes },
        1 => Table { rows: rows, columns: columns, sheet: sheet },
        2 => Chart,
        3 => Equation,
        4 => Drawing { text: text }
    }
    Figure {
        0 => Rectangle,
        1 => Ellipse,
        2 => Path { 0: path },
        3 => TextBox { 0: text },
        4 => Picture { bytes: bytes, crop: crop, alt_text: alt_text }
    }
    Segment {
        0 => Move { 0: to },
        1 => Line { 0: to },
        2 => Quadratic { 0: control, 1: to },
        3 => Cubic { 0: first, 1: second, 2: to },
        4 => Close
    }
    Alignment { 0 => Start, 1 => Center, 2 => End, 3 => Justify, 4 => Distribute }
    CommentTarget {
        0 => Text { paragraph: paragraph, bytes: bytes },
        1 => Cell { 0: cell },
        2 => Slide { slide: slide, x_emu: x_emu, y_emu: y_emu }
    }
    SheetVisibility { 0 => Visible, 1 => Hidden, 2 => VeryHidden }
    Axis { 0 => Rows, 1 => Columns }
    Resize { 0 => Insert, 1 => Delete }
    SlideResize { 0 => Fit, 1 => Fill }
    ShowKind {
        0 => Presenter,
        1 => Window { scrollbar: scrollbar },
        2 => Kiosk { restart_ms: restart_ms }
    }
    ShowPages { 0 => All, 1 => Range { first: first, last: last }, 2 => Custom { 0: name } }
    ShowAction {
        0 => Next, 1 => Previous, 2 => First, 3 => Last, 4 => LastViewed, 5 => End,
        6 => Custom { name: name, returns: returns }
    }
    MorphMode { 0 => Object, 1 => Word, 2 => Character }
    TransitionEffect {
        0 => None, 1 => FadeSmoothly, 2 => FadeThroughBlack, 3 => PushLeft, 4 => PushUp,
        5 => CoverLeft, 6 => UncoverLeft, 7 => WipeRight, 8 => SplitVerticalOut, 9 => Dissolve,
        10 => Morph { 0: mode }, 11 => Unknown, 12 => Move { 0: kind, 1: direction },
        13 => Reveal { 0: pattern }, 14 => CutThroughBlack
    }
    PageMove { 0 => Push, 1 => Cover, 2 => Uncover }
    AnimationDirection {
        0 => Left, 1 => Right, 2 => Up, 3 => Down, 4 => UpLeft, 5 => UpRight, 6 => DownLeft,
        7 => DownRight
    }
    RevealPattern {
        0 => Wipe { 0: edge },
        1 => Barn { vertical: vertical, out: out },
        2 => Blinds { vertical: vertical },
        3 => Box { out: out },
        4 => Checkerboard { down: down },
        5 => Circle { out: out },
        6 => Diamond { out: out },
        7 => Dissolve,
        8 => Plus { out: out },
        9 => RandomBars { vertical: vertical },
        10 => Strips { 0: corner },
        11 => Wedge,
        12 => Wheel { spokes: spokes }
    }
    TransitionSpeed { 0 => Slow, 1 => Medium, 2 => Fast }
    SlideAlign { 0 => Left, 1 => Center, 2 => Right, 3 => Top, 4 => Middle, 5 => Bottom }
    AlignTo { 0 => Selection, 1 => Slide, 2 => First }
    SlideAxis { 0 => Horizontal, 1 => Vertical }
    MatchSize { 0 => Width, 1 => Height, 2 => Both }
    LayerOrder { 0 => Back, 1 => Backward, 2 => Forward, 3 => Front }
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
    fn earlier_formats_of_a_tracked_paragraph_arrive_unchanged() {
        let level = ListLevel {
            marker: Marker::Number(NumberFormat::LowerRoman),
            pattern: "%1)".into(),
            start: 3,
            restart_after: Some(0),
            suffix: ListSuffix::Space,
            alignment: Some(Alignment::End),
            tab: Some(-720),
            format: Format {
                underline: Some(Underline::WavyDouble),
                strike: Some(Strike::Double),
                ..Format::default()
            },
            indent: Some(720),
            first_line: Some(-360),
        };
        let flow = ParagraphFlow {
            first_line: Some(-5),
            line: Some(LineSpacing::Exact(280)),
            tabs: vec![TabStop {
                position: 99,
                alignment: TabAlignment::Clear,
                leader: TabLeader::MiddleDot,
            }],
            numbering: Some(Numbering {
                instance: "1".into(),
                levels: [level].into(),
                level: 255,
                restart: None,
            }),
            suppress_numbering: true,
            widow_control: Some(false),
            borders: Some(
                ParagraphBorders {
                    left: Some(ParagraphBorder {
                        style: RuleStyle::Wave,
                        width_eighth_pt: 6,
                        space_pt: 31,
                        color: Some([1, 2, 3]),
                        shadow: true,
                    }),
                    ..ParagraphBorders::default()
                }
                .into(),
            ),
            shading: Some(Shading {
                pattern: ShadePattern::Percent(125),
                color: None,
                fill: Some([4, 5, 6]),
            }),
            frame: Some(
                TextFrame {
                    drop_cap: DropCap::Margin,
                    lines: 3,
                    height: FrameHeight::Exact(600),
                    wrap: FrameWrap::NotBeside,
                    y: -20,
                    align_x: Some(AnchorAlign::Outside),
                    ..TextFrame::default()
                }
                .into(),
            ),
            ..ParagraphFlow::default()
        };
        let previous = vec![TextFormat {
            bytes: 0..2,
            format: Format::default(),
        }];
        let kinds = vec![
            RevisionKind::Paragraph {
                previous: Box::new(PriorParagraph {
                    style: Some(StyleId::from_value(7)),
                    format: ParagraphFormat::default(),
                    flow,
                }),
            },
            RevisionKind::Formatting {
                previous: previous.clone(),
                mark: Some(Format::default()),
            },
        ];
        let revisions: Vec<_> = kinds
            .into_iter()
            .map(|kind| TextRevision {
                id: RevisionId::from_value(4),
                bytes: 0..2,
                end: true,
                removed: vec![RemovedPart {
                    revision: RevisionId::from_value(3),
                    bytes: 1..4,
                    previous: previous.clone(),
                }],
                author: "A".into(),
                created_unix_ms: Some(5),
                kind,
            })
            .collect();
        let bytes = encode(&revisions);
        assert_eq!(decode::<Vec<TextRevision>>(&bytes).unwrap(), revisions);
        for end in 0..bytes.len() {
            assert!(decode::<Vec<TextRevision>>(&bytes[..end]).is_err());
        }
    }

    #[test]
    fn a_language_travels_as_its_tag_and_only_in_its_own_spelling() {
        for locale in [Locale::EnUs, Locale::ZhCn, Locale::DeDe] {
            assert_eq!(decode::<Locale>(&encode(&locale)).unwrap(), locale);
        }
        for text in ["zh-cn", "xx-XX", ""] {
            assert!(decode::<Locale>(&encode(&text.to_owned())).is_err());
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
            areas: Some(vec![
                DeviceRect {
                    x: 1,
                    y: 2,
                    width: 3,
                    height: 4,
                };
                16
            ]),
            replaced: 0,
            copied: Some(CopyReport {
                clip: 1,
                pictures: 2,
                confidential: true,
                lost_changes: 7,
                left_out: 4,
            }),
            left_out: 3,
            lost_changes: 5,
            changed_rules: 6,
            calculated: Some(CalculationReport {
                evaluated: 4,
                failed: 3,
                cycles: 2,
                pending: 1,
            }),
            lost_fields: LostFields {
                names: vec!["f".repeat(2 * 1024)],
                more: 2,
            },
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
