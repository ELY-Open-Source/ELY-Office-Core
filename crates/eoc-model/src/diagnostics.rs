use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use perennial::ordmap::DiffItem;
use perennial::{OrdMap, Vector};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Capability, CellAddress, CellRange, EditTarget, Format, Model, ModelError, Object, ObjectId,
    Shape, Snapshot, TextFormat, Theme, ThemeFont,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DiagnosticKind {
    MissingGlyph,
    MissingFont,
    UnknownLayoutOption,
    BrokenLink,
    ExternalReference,
    InvalidAction,
    ProtectedStructure,
    ProtectedRegion,
    UnsupportedObject,
    UnresolvedDependency,
    Loading,
    SignedDocument,
    MacroEnabled,
    ReadOnlyDocument,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Location {
    Document,
    Object(ObjectId),
    Cells(CellRange),
    CellText {
        cell: CellAddress,
        bytes: Range<usize>,
        family: Arc<str>,
    },
    Text {
        object: ObjectId,
        bytes: Range<usize>,
        family: Arc<str>,
    },
    Source {
        part: Arc<str>,
        bytes: Range<usize>,
        object: Option<ObjectId>,
    },
}

impl Location {
    pub fn object(&self) -> Option<ObjectId> {
        match *self {
            Self::Document => None,
            Self::Source { object, .. } => object,
            Self::Object(id) | Self::Text { object: id, .. } => Some(id),
            Self::CellText { cell, .. } => Some(cell.table),
            Self::Cells(range) => Some(range.table),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Impact {
    GlyphUnavailable,
    FontUnavailable,
    LayoutMayDiffer,
    TargetUnavailable,
    RequiresApproval,
    EditingLocked,
    OriginalRequired,
    UnknownScope,
    IncompleteDocument,
    OverwriteForbidden,
    /// The source is kept, and the still slide is complete without it.
    NotOnSlide,
    /// Notes or comments of the slide are not read in full. The slide itself is complete.
    NotesIncomplete,
    /// The outline, a fill or a line is not drawn as stated. Place, size and text are complete.
    PaintIncomplete,
    /// A setting of text is not drawn. The text is read in full and can be edited.
    TextIncomplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticAction {
    Locate,
    InspectSource,
    CheckFontCoverage,
    InspectDependencies,
    LoadRemaining,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    pub location: Location,
    pub source_slide: Option<crate::SlideId>,
    /// The preset that the file states for an animation effect, such as an ODF preset-id or
    /// the class and number of PresentationML.
    pub effect: Option<Arc<str>>,
    /// The setting of text that is not drawn, as in the markup, for example `w:em` or `kumimoji`.
    pub setting: Option<&'static str>,
    pub impact: Impact,
    pub level: Capability,
    pub actions: &'static [DiagnosticAction],
    pub blocks_save: bool,
    pub(crate) output: Option<Output>,
}

/// What still writes a place that is closed to editing by hand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Output {
    Formula,
    Generated,
    /// Closed by the protection of a part, which its author can lift.
    Author,
}

pub(crate) type GeneratedLocks = Vec<(ObjectId, Vector<Diagnostic>)>;

impl Diagnostic {
    pub(super) fn new(kind: DiagnosticKind, location: Location) -> Self {
        use Capability::*;
        use DiagnosticAction::*;
        use DiagnosticKind::*;
        let (impact, level) = match kind {
            MissingGlyph => (Impact::GlyphUnavailable, Editable),
            MissingFont => (Impact::FontUnavailable, Editable),
            UnknownLayoutOption => (Impact::LayoutMayDiffer, Editable),
            BrokenLink | InvalidAction => (Impact::TargetUnavailable, Editable),
            ExternalReference => (Impact::RequiresApproval, Editable),
            ProtectedRegion | ProtectedStructure => (Impact::EditingLocked, ReadOnly),
            UnsupportedObject => (Impact::OriginalRequired, Preserve),
            UnresolvedDependency => (Impact::UnknownScope, Reject),
            Loading => (Impact::IncompleteDocument, ReadOnly),
            SignedDocument | MacroEnabled | ReadOnlyDocument => {
                (Impact::OverwriteForbidden, ReadOnly)
            }
        };
        let actions: &'static [_] = match kind {
            MissingGlyph | MissingFont => &[Locate, CheckFontCoverage],
            Loading => &[Locate, LoadRemaining],
            _ if matches!(location, Location::Source { .. }) => &[Locate, InspectSource],
            _ if location.object().is_some() => &[Locate, InspectDependencies],
            _ => &[Locate],
        };
        // Transactions enforce scoped protection before publication.
        let blocks_save = match kind {
            ProtectedStructure => false,
            ProtectedRegion => location.object().is_none(),
            _ => level >= ReadOnly,
        };
        Self {
            kind,
            location,
            source_slide: None,
            effect: None,
            setting: None,
            level,
            impact,
            actions,
            output: None,
            blocks_save,
        }
    }

    /// Only the look misses something. Nothing is refused or locked because of it.
    pub fn is_look(&self) -> bool {
        matches!(
            self.impact,
            Impact::PaintIncomplete | Impact::TextIncomplete
        )
    }
}

impl Model {
    pub fn report(&mut self, kind: DiagnosticKind, location: Location) -> Result<(), ModelError> {
        self.record_issue(kind, location, None)
    }

    /// Records text that is read in full and whose source has settings that a rewrite would lose.
    /// It is kept as an unsupported object is, but it can be drawn.
    pub fn report_kept_text(&mut self, location: Location) -> Result<(), ModelError> {
        let object = location.object().ok_or(ModelError::InvalidLocation)?;
        let Object::Drawing(crate::Drawing {
            shape: Shape::TextBox(_),
            ..
        }) = self.object(object)?
        else {
            return Err(ModelError::InvalidLocation);
        };
        let mut issue = Diagnostic::new(DiagnosticKind::UnsupportedObject, location);
        issue.impact = Impact::LayoutMayDiffer;
        self.add_issue(issue, None)
    }

    /// Names markup in the text of a paragraph that is only kept. The text beside it can be edited.
    pub fn report_kept_markup(&mut self, location: Location) -> Result<(), ModelError> {
        let object = location.object().ok_or(ModelError::InvalidLocation)?;
        self.paragraph_properties(object)?;
        let mut issue = Diagnostic::new(DiagnosticKind::UnsupportedObject, location);
        issue.level = Capability::Editable;
        self.add_issue(issue, None)
    }

    /// Records an outline, fill or line that is kept in the source but not drawn as stated.
    pub fn report_paint(&mut self, location: Location) -> Result<(), ModelError> {
        location.object().ok_or(ModelError::InvalidLocation)?;
        let mut issue = Diagnostic::new(DiagnosticKind::UnknownLayoutOption, location);
        issue.impact = Impact::PaintIncomplete;
        self.add_issue(issue, None)
    }

    /// Goes back to the issues before a header was read. Only names of settings that are not drawn stay, without
    /// an object, because nothing in a header may lock the body.
    pub fn settle_header_issues(&mut self, before: &Self) -> Result<(), ModelError> {
        let mut named = Vec::new();
        for (key, rows) in &self.issues {
            let known = before.issues.get(key).map_or(0, |rows| rows.len());
            named.extend(
                rows.iter()
                    .skip(known)
                    .filter(|issue| issue.kind == DiagnosticKind::UnknownLayoutOption)
                    .cloned(),
            );
        }
        self.issues = before.issues.clone();
        for mut issue in named {
            if let Location::Source { object, .. } = &mut issue.location {
                *object = None;
                self.add_issue(issue, None)?;
            }
        }
        Ok(())
    }

    /// Names a setting of text that is kept in the source but not drawn. The location has no object
    /// for text outside the body, such as a header or a note.
    pub fn report_text_setting(
        &mut self,
        name: &'static str,
        location: Location,
    ) -> Result<(), ModelError> {
        if !matches!(location, Location::Source { .. }) {
            return Err(ModelError::InvalidLocation);
        }
        let mut issue = Diagnostic::new(DiagnosticKind::UnknownLayoutOption, location);
        issue.impact = Impact::TextIncomplete;
        issue.setting = Some(name);
        self.add_issue(issue, None)
    }

    /// Protect a paragraph whose text only an update may write, such as an entry of a contents list.
    pub fn report_generated(&mut self, location: Location) -> Result<(), ModelError> {
        let id = location.object().ok_or(ModelError::InvalidLocation)?;
        self.paragraph_properties(id)?;
        let kind = DiagnosticKind::ProtectedRegion;
        self.record_issue(kind, location, Some(Output::Generated))
    }

    /// Forgets what the source file can only keep. Protection by the author stays.
    pub(crate) fn release(&mut self) {
        for (id, rows) in self.issues.clone().iter() {
            let rest: Vector<_> = rows
                .iter()
                .filter(|d| {
                    d.kind != DiagnosticKind::UnsupportedObject
                        && d.output != Some(Output::Generated)
                })
                .cloned()
                .collect();
            if rest.is_empty() {
                self.issues.remove(id);
            } else {
                self.issues.insert(*id, rest);
            }
        }
    }

    fn is_generated(&self, id: ObjectId) -> bool {
        self.issues
            .get(&Some(id))
            .is_some_and(|rows| rows.iter().any(|d| d.output == Some(Output::Generated)))
    }

    /// Take out the locks that the protection of a part put on this object. Others stay.
    pub(crate) fn open_guarded(&mut self, id: ObjectId) {
        let Some(rows) = self.issues.get(&Some(id)) else {
            return;
        };
        let rest: Vector<_> = rows
            .iter()
            .filter(|d| d.output != Some(Output::Author))
            .cloned()
            .collect();
        if rest.is_empty() {
            self.issues.remove(&Some(id));
        } else {
            self.issues.insert(Some(id), rest);
        }
    }

    pub(crate) fn open_structure(&mut self) {
        let Some(rows) = self.issues.get(&None) else {
            return;
        };
        let rest = rows.iter();
        let rest = rest.filter(|d| d.kind != DiagnosticKind::ProtectedStructure);
        let rest: Vector<_> = rest.cloned().collect();
        if rest.is_empty() {
            self.issues.remove(&None);
        } else {
            self.issues.insert(None, rest);
        }
    }

    /// Take out the locks on generated text and return the rows that held them.
    pub(crate) fn open_generated(&mut self) -> GeneratedLocks {
        let ids = self.issues.keys().filter_map(|id| *id);
        let locks: GeneratedLocks = ids
            .filter(|&id| self.is_generated(id))
            .filter_map(|id| Some((id, self.issues.get(&Some(id))?.clone())))
            .collect();
        for (id, rows) in &locks {
            let rest: Vector<_> = rows
                .iter()
                .filter(|d| d.output != Some(Output::Generated))
                .cloned()
                .collect();
            if rest.is_empty() {
                self.issues.remove(&Some(*id));
            } else {
                self.issues.insert(Some(*id), rest);
            }
        }
        locks
    }

    pub(crate) fn close_generated(&mut self, locks: GeneratedLocks) -> Result<(), ModelError> {
        let mut lists = Vec::new();
        for (id, rows) in locks {
            if !self.objects.contains_key(&id) {
                continue;
            }
            if !self.paragraph_properties(id)?.continues_contents {
                lists.push(id);
            }
            self.issues.insert(Some(id), rows);
        }
        // Entries that the update added are protected like the rest of their list.
        for first in lists {
            for id in self.contents_paragraphs(first)? {
                if !self.is_generated(id) {
                    self.report_generated(Location::Object(id))?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn expired_group_caches(
        &self,
        id: ObjectId,
        old: &crate::Table,
        new: &crate::Table,
    ) -> Vec<CellAddress> {
        let mut expired = Vec::new();
        if self.formula_cache.is_empty() {
            return expired;
        }
        for group in old.formula_regions() {
            if matches!(group.kind, crate::FormulaKind::Shared { .. }) {
                continue;
            }
            let (row, column) = group.anchor();
            if new.formula_region(row, column) == Some(group)
                && old.formula(row, column) == new.formula(row, column)
            {
                continue;
            }
            let first = CellAddress {
                table: id,
                row,
                column,
            };
            let last = CellAddress {
                table: id,
                row: group.rows.end - 1,
                column: group.columns.end - 1,
            };
            expired.extend(
                self.formula_cache
                    .range(first..=last)
                    .filter_map(|(&at, _)| group.columns.contains(&at.column).then_some(at)),
            );
        }
        expired
    }

    pub fn record_formula_cache(
        &mut self,
        range: CellRange,
        value: Option<crate::CalculatedValue>,
    ) -> Result<(), ModelError> {
        if range.row_count != 1 || range.column_count != 1 {
            return Err(ModelError::InvalidRange(range));
        }
        let cell = CellAddress {
            table: range.table,
            row: range.first_row,
            column: range.first_column,
        };
        if matches!(value,Some(crate::CalculatedValue::Number(x)) if !x.is_finite()) {
            return Err(ModelError::InvalidNumber(cell));
        }
        if !matches!(self.object(cell.table)?,Object::Table(t) if t.formula(cell.row,cell.column).is_some() || t.formula_region(cell.row,cell.column).is_some())
        {
            self.record_issue(
                DiagnosticKind::UnsupportedObject,
                Location::Cells(range),
                Some(Output::Formula),
            )?;
        }
        self.formula_cache.insert(cell, value);
        Ok(())
    }

    pub(super) fn record_issue(
        &mut self,
        kind: DiagnosticKind,
        location: Location,
        output: Option<Output>,
    ) -> Result<(), ModelError> {
        self.locate_issue(kind, location, output, None, None)
    }

    pub fn report_slide(
        &mut self,
        page: crate::SlideId,
        kind: DiagnosticKind,
        location: Location,
    ) -> Result<(), ModelError> {
        self.report_on_slide(page, kind, location, None)
    }

    /// Records kept source that no still slide shows: `NotOnSlide` or `NotesIncomplete`.
    pub fn report_off_slide(
        &mut self,
        page: crate::SlideId,
        location: Location,
        impact: Impact,
    ) -> Result<(), ModelError> {
        if !matches!(impact, Impact::NotOnSlide | Impact::NotesIncomplete) {
            return Err(ModelError::InvalidLocation);
        }
        self.check_on_slide(page, &location)?;
        let mut issue = Diagnostic::new(DiagnosticKind::UnsupportedObject, location);
        issue.impact = impact;
        self.add_issue(issue, Some(page))
    }

    /// Records an animation effect that is kept but cannot be played as authored.
    pub fn report_slide_effect(
        &mut self,
        page: crate::SlideId,
        location: Location,
        effect: &str,
    ) -> Result<(), ModelError> {
        let kind = DiagnosticKind::UnsupportedObject;
        self.report_on_slide(page, kind, location, Some(effect.into()))
    }

    fn report_on_slide(
        &mut self,
        page: crate::SlideId,
        kind: DiagnosticKind,
        location: Location,
        effect: Option<Arc<str>>,
    ) -> Result<(), ModelError> {
        self.check_on_slide(page, &location)?;
        self.locate_issue(kind, location, None, Some(page), effect)
    }

    fn check_on_slide(&self, page: crate::SlideId, location: &Location) -> Result<(), ModelError> {
        self.slide_settings(page)?;
        if !matches!(location, Location::Source { .. }) {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(id) = location.object()
            && self.slide_of(id)? != Some(page)
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    fn locate_issue(
        &mut self,
        kind: DiagnosticKind,
        location: Location,
        output: Option<Output>,
        page: Option<crate::SlideId>,
        effect: Option<Arc<str>>,
    ) -> Result<(), ModelError> {
        let mut issue = Diagnostic::new(kind, location);
        issue.output = output;
        issue.effect = effect;
        self.add_issue(issue, page)
    }

    fn add_issue(
        &mut self,
        mut issue: Diagnostic,
        page: Option<crate::SlideId>,
    ) -> Result<(), ModelError> {
        use DiagnosticKind::*;
        let key = issue.location.object();
        if let Some(id) = key {
            self.entry(id)?;
        }
        match &issue.location {
            Location::Source { part, bytes, .. } if part.is_empty() || bytes.is_empty() => {
                return Err(ModelError::InvalidLocation);
            }
            Location::Cells(range) if !matches!(self.object(range.table)?,Object::Table(t) if range.fits(t)) =>
            {
                return Err(ModelError::InvalidRange(*range));
            }
            Location::Text { .. } | Location::CellText { .. } => {
                return Err(ModelError::InvalidLocation);
            }
            _ => {}
        }
        if matches!(issue.kind, MissingFont | MissingGlyph)
            || matches!(
                issue.kind,
                Loading | SignedDocument | MacroEnabled | ReadOnlyDocument | ProtectedStructure
            ) && issue.location != Location::Document
        {
            return Err(ModelError::InvalidLocation);
        }
        if matches!(issue.location, Location::Source { .. }) {
            issue.source_slide = match key {
                Some(id) => self.entry(id)?.slide,
                None => page.or_else(|| self.deck.last()),
            };
        }
        let entries = self.issues.entry(key).or_default();
        if entries.last() != Some(&issue) {
            entries.push_back(issue);
        }
        Ok(())
    }

    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.reported()
            .chain(self.workbook.locked.values().flatten())
    }

    /// The same without the locks of worksheets that are protected without a secret.
    pub fn reported(&self) -> impl Iterator<Item = &Diagnostic> {
        self.issues.values().flat_map(|rows| rows.iter())
    }

    pub(super) fn copy_diagnostics(&mut self, id: ObjectId, copy: ObjectId) {
        if let Some(rows) = self.issues.get(&Some(id)) {
            let rows = rows
                .iter()
                .cloned()
                .map(|mut d| {
                    match &mut d.location {
                        Location::Document => {}
                        Location::Source { object, .. } => {
                            *object = Some(copy);
                            d.source_slide = self.objects.get(&copy).and_then(|item| item.slide);
                        }
                        Location::Object(object) | Location::Text { object, .. } => *object = copy,
                        Location::CellText { cell, .. } => cell.table = copy,
                        Location::Cells(range) => range.table = copy,
                    }
                    d
                })
                .collect();
            self.issues.insert(Some(copy), rows);
        }
        let source = self.fork();
        self.copy_fonts(&source, id, copy);
    }

    pub(crate) fn copy_fonts(&mut self, source: &Self, id: ObjectId, copy: ObjectId) {
        self.fonts.extend(
            source
                .fonts
                .range((id, None)..=(id, Some((u32::MAX, u32::MAX))))
                .map(|(&(_, cell), runs)| ((copy, cell), runs.clone())),
        );
        for strip in source.cell_fonts.strips().filter(|s| s.table == id) {
            let values = strip.values.to_vec();
            self.cell_fonts
                .put(copy, strip.first_row, strip.column, strip.rows, values);
        }
    }

    pub(crate) fn merge_diagnostics(&mut self, chunk: &Model) {
        let mut combined = Vector::new();
        let mut seen = std::collections::HashSet::new();
        for model in [&*self, chunk] {
            if let Some(rows) = model.issues.get(&None) {
                for issue in rows {
                    if issue.kind != DiagnosticKind::Loading
                        && seen.insert((
                            issue.kind,
                            &issue.location,
                            issue.source_slide,
                            issue.setting,
                        ))
                    {
                        combined.push_back(issue.clone());
                    }
                }
            }
        }
        if chunk.is_loading() {
            combined.push_back(Diagnostic::new(DiagnosticKind::Loading, Location::Document));
        }
        self.issues = self.issues.clone().union(chunk.issues.clone());
        if combined.is_empty() {
            self.issues.remove(&None);
        } else {
            self.issues.insert(None, combined);
        }
        self.fonts = self.fonts.clone().union(chunk.fonts.clone());
        self.cell_fonts.merge(&chunk.cell_fonts);
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.issues
            .get(&None)
            .is_some_and(|rows| rows.iter().any(|i| i.kind == DiagnosticKind::Loading))
    }
}

pub(super) type FontKey = (ObjectId, Option<(u32, u32)>);

/// The size, weight and slant that Word keeps beside the usual ones and takes for runs of complex scripts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ComplexValues {
    pub size_hundredths_pt: Option<NonZeroU32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

impl ComplexValues {
    /// These values, and those of `below` where there are none.
    pub fn or(self, below: Self) -> Self {
        Self {
            size_hundredths_pt: self.size_hundredths_pt.or(below.size_hundredths_pt),
            bold: self.bold.or(below.bold),
            italic: self.italic.or(below.italic),
        }
    }

    fn of(format: &Format) -> Self {
        Self {
            size_hundredths_pt: format.font_size_hundredths_pt,
            bold: format.bold,
            italic: format.italic,
        }
    }
}

/// What a run of complex scripts inherits.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ComplexLook {
    /// From the defaults of the document, below the style of a table.
    pub defaults: ComplexValues,
    /// From paragraph and character styles.
    pub styled: ComplexValues,
    /// The values of the run itself are in `styled`, too. Its own format then holds those of the usual set.
    pub direct: bool,
}

impl ComplexLook {
    /// Sets these values instead of the usual ones in the resolved format of a run. `own` is its direct format
    /// and `table` what the style of its table says.
    fn apply(&self, own: Option<&Format>, table: ComplexValues, format: &mut Format) {
        let own = own.filter(|_| !self.direct).map(ComplexValues::of);
        let mut styled = self.styled;
        if !self.direct {
            // Bold in both the table style and a style below it is not bold.
            let toggle = |own: Option<bool>, table: Option<bool>| {
                own.map(|own| own ^ table.unwrap_or(false))
            };
            styled.bold = toggle(styled.bold, table.bold);
            styled.italic = toggle(styled.italic, table.italic);
        }
        let found = own
            .unwrap_or_default()
            .or(styled)
            .or(table)
            .or(self.defaults);
        format.font_size_hundredths_pt =
            found.size_hundredths_pt.or(format.font_size_hundredths_pt);
        // What only the usual set states does not count.
        format.bold = found.bold.or(format.bold.map(|_| false));
        format.italic = found.italic.or(format.italic.map(|_| false));
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WordFonts {
    /// Live Latin theme bindings in ascii, hAnsi, eastAsia and cs order.
    pub theme_slots: [Option<ThemeFont>; 4],
    pub ascii: Option<Arc<str>>,
    pub ansi: Option<Arc<str>>,
    pub asian: Option<Arc<str>>,
    pub complex: Option<Arc<str>>,
    pub inherit_missing: bool,
    pub hint_asian: bool,
    pub chinese: bool,
    pub cs: bool,
    pub rtl: bool,
    /// What `cs` and `rtl` runs inherit, without the direct format of the run.
    pub look: ComplexLook,
}

impl WordFonts {
    /// The family of a number in a run from right to left.
    fn number<'a>(&'a self, theme: Option<&'a Theme>) -> Option<&'a str> {
        let bound = self.theme_slots[0].and_then(|slot| theme.map(|theme| theme.font(slot)));
        bound.or(self.ascii.as_deref())
    }

    /// The declared family for one character by ISO/IEC 29500-1 §17.3.2.26. A paragraph mark is U+000D.
    pub fn family<'a>(&'a self, c: char, theme: Option<&'a Theme>) -> Option<&'a str> {
        let face = |at: usize, raw: &'a Option<Arc<str>>| {
            self.theme_slots[at]
                .and_then(|slot| theme.map(|t| t.font(slot)))
                .or(raw.as_deref())
        };
        let ascii = face(0, &self.ascii);
        let ansi = face(1, &self.ansi);
        let asian = face(2, &self.asian);
        if self.cs || self.rtl {
            // Word 16.0.20625 takes this font where neither the run nor the theme names one.
            let unnamed = (!self.inherit_missing).then_some("Times New Roman");
            return face(3, &self.complex).or(unnamed);
        }
        if asian == Some("Times New Roman") && ascii.is_some() && ascii == ansi {
            return ascii;
        }
        match c as u32 {
            0..=0x7f | 0x590..=0x7bf | 0xfb1d..=0xfdff | 0xfe70..=0xfefe => ascii,
            0x1100..=0x11ff
            | 0x2f00..=0x2fdf
            | 0x2ff0..=0x319f
            | 0x3200..=0x4dbf
            | 0x4e00..=0x9faf
            | 0xa000..=0xa4cf
            | 0xac00..=0xd7af
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe6f
            | 0xff00..=0xffef
            | 0x10000.. => asian,
            0xa1
            | 0xa4
            | 0xa7..=0xa8
            | 0xaa
            | 0xad
            | 0xaf..=0xb4
            | 0xb6..=0xba
            | 0xbc..=0xbf
            | 0xd7
            | 0xf7
            | 0x2b0..=0x4ff
            | 0x2000..=0x27bf
            | 0x2e80..=0x2eff
            | 0xe000..=0xf8ff
            | 0xfb00..=0xfb1c
                if self.hint_asian =>
            {
                asian
            }
            0xe0..=0xe1
            | 0xe8..=0xea
            | 0xec..=0xed
            | 0xf2..=0xf3
            | 0xf9..=0xfa
            | 0xfc
            | 0x100..=0x2af
            | 0x1e00..=0x1eff
                if self.hint_asian && self.chinese =>
            {
                asian
            }
            _ => ansi,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
enum FontSource {
    Single(Arc<str>),
    Word(Arc<WordFonts>),
    /// The paragraph mark after the last byte.
    Mark(Arc<WordFonts>),
}

#[derive(Clone)]
pub(super) struct FontRun {
    bytes: Range<usize>,
    source: FontSource,
}

/// Nearly every cell has one run, held inline. A vector would reserve a whole leaf for it.
#[derive(Clone)]
pub(super) enum FontRuns {
    One(FontRun),
    Many(Box<Vector<FontRun>>),
}

impl FontRuns {
    fn iter(&self) -> impl Iterator<Item = &FontRun> {
        let (one, many) = match self {
            Self::One(run) => (Some(run), None),
            Self::Many(runs) => (None, Some(runs)),
        };
        one.into_iter()
            .chain(many.into_iter().flat_map(|runs| runs.iter()))
    }

    fn last(&self) -> Option<&FontRun> {
        match self {
            Self::One(run) => Some(run),
            Self::Many(runs) => runs.back(),
        }
    }

    fn last_mut(&mut self) -> Option<&mut FontRun> {
        match self {
            Self::One(run) => Some(run),
            Self::Many(runs) => runs.back_mut(),
        }
    }

    fn push(&mut self, run: FontRun) {
        if let Self::One(first) = self {
            *self = Self::Many(Box::new([first.clone()].into_iter().collect()));
        }
        if let Self::Many(runs) = self {
            runs.push_back(run);
        }
    }
}

pub(crate) fn text(object: &Object) -> Option<&str> {
    match object {
        Object::Paragraph(s) => Some(s),
        Object::Drawing(d) => match &d.shape {
            Shape::TextBox(s) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

pub fn text_change<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let start = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    (start..old.len() - suffix, &new[start..new.len() - suffix])
}

impl Model {
    pub fn record_font(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        family: impl Into<Arc<str>>,
    ) -> Result<(), ModelError> {
        self.record_run((id, None), bytes, FontSource::Single(family.into()))
    }

    pub fn record_word_fonts(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        faces: WordFonts,
    ) -> Result<(), ModelError> {
        if !matches!(self.object(id)?, Object::Paragraph(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.record_run((id, None), bytes, FontSource::Word(Arc::new(faces)))
    }

    /// Record the fonts of the paragraph mark after every run of the paragraph.
    pub fn record_mark_fonts(&mut self, id: ObjectId, faces: WordFonts) -> Result<(), ModelError> {
        let Object::Paragraph(text) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let end = text.len();
        self.record_run((id, None), end..end, FontSource::Mark(Arc::new(faces)))
    }

    /// Fonts of text that declares none, from the document defaults and the default paragraph style.
    pub fn default_fonts(&self) -> Option<&WordFonts> {
        self.default_fonts.as_deref()
    }

    /// The families that the document states for its text as a whole, one for each kind of script.
    pub fn default_families(&self) -> Vec<String> {
        let theme = self.theme();
        let stated = self.default_fonts().into_iter().flat_map(|faces| {
            let letters = ['a', '\u{4e00}', '\u{5d0}'].map(|c| faces.family(c, theme));
            letters.into_iter().flatten().map(str::to_owned)
        });
        let mut all: Vec<_> = stated
            .chain(self.default_format().font_family.clone())
            .collect();
        all.sort();
        all.dedup();
        all
    }

    pub fn set_default_fonts(&mut self, faces: Option<WordFonts>) {
        self.default_fonts = faces.map(Arc::new);
    }

    /// The family that a sign gets which Word inserts after the text before `byte`.
    pub fn inserted_family(
        &self,
        id: ObjectId,
        byte: usize,
        sign: char,
    ) -> Result<Option<String>, ModelError> {
        let value = EditTarget::Object(id).text(self)?;
        let before = value.get(..byte).ok_or(ModelError::InvalidLocation)?;
        let at = before.char_indices().last().map_or(0, |(at, _)| at);
        let inherited = self.block_format(id)?;
        let direct = self.text_formats(id)?;
        let styled = self.styled_formats(id, direct)?;
        let runs = self.font_runs((id, None), value);
        let mut resolve = run_at(
            value,
            self.theme(),
            inherited.font_family.as_deref(),
            runs.as_deref(),
            styled.as_ref(),
            direct,
            self.default_fonts(),
        );
        Ok(resolve(at, sign).0.map(str::to_owned))
    }

    /// The resolved format of a paragraph mark, with the family that measures it.
    pub fn mark_format(&self, id: ObjectId) -> Result<Format, ModelError> {
        self.mark_format_of(id, '\r')
    }

    /// The same for another character. A list number has the format of the mark, and its
    /// characters take the font of their script.
    pub fn mark_format_of(&self, id: ObjectId, c: char) -> Result<Format, ModelError> {
        let mut format = self.block_format(id)?;
        let direct = &self.paragraph_properties(id)?.mark;
        let styled = format.font_family.take();
        format.overlay(direct);
        if format.font_family.is_none() {
            let faces = self.fonts.get(&(id, None)).and_then(FontRuns::last);
            let family = match faces.map(|run| &run.source) {
                Some(FontSource::Mark(faces)) => faces
                    .family(c, self.theme())
                    .map(str::to_owned)
                    .or_else(|| styled.filter(|_| faces.inherit_missing)),
                _ => styled,
            };
            format.font_family = family.or_else(|| {
                self.default_fonts()
                    .and_then(|faces| faces.family(c, self.theme()))
                    .map(str::to_owned)
            });
        }
        Ok(format)
    }

    pub fn record_cell_font(
        &mut self,
        cell: CellAddress,
        bytes: Range<usize>,
        family: impl Into<Arc<str>>,
    ) -> Result<(), ModelError> {
        self.record_run(
            (cell.table, Some((cell.row, cell.column))),
            bytes,
            FontSource::Single(family.into()),
        )
    }

    fn record_run(
        &mut self,
        key: FontKey,
        bytes: Range<usize>,
        source: FontSource,
    ) -> Result<(), ModelError> {
        let value = match (self.object(key.0)?, key.1) {
            (object, None) => text(object),
            (Object::Table(table), Some((row, column))) => {
                table.cell(row, column).map(|cell| cell.text.as_str())
            }
            _ => None,
        };
        let empty_word = value == Some("") && matches!(source, FontSource::Word(_));
        let mark = matches!(source, FontSource::Mark(_));
        if (bytes.is_empty() && !empty_word && !mark)
            || matches!(&source, FontSource::Single(family) if family.trim().is_empty())
            || value.and_then(|s| s.get(bytes.clone())).is_none()
        {
            return Err(ModelError::InvalidLocation);
        }
        if let (Some((row, column)), FontSource::Single(family)) = (key.1, &source) {
            let cell = CellAddress {
                table: key.0,
                row,
                column,
            };
            if self.cell_fonts.contains_key(&cell) {
                return Err(ModelError::InvalidLocation);
            }
            let whole = bytes.start == 0 && value.is_some_and(|text| text.len() == bytes.end);
            if whole && !self.fonts.contains_key(&key) {
                self.cell_fonts.insert(cell, family.clone());
                return Ok(());
            }
        }
        let Some(runs) = self.fonts.get_mut(&key) else {
            self.fonts
                .insert(key, FontRuns::One(FontRun { bytes, source }));
            return Ok(());
        };
        if let Some(last) = runs.last_mut() {
            if matches!(last.source, FontSource::Mark(_)) {
                return Err(ModelError::InvalidLocation);
            }
            if mark {
                runs.push(FontRun { bytes, source });
                return Ok(());
            }
            if empty_word || last.bytes.end > bytes.start {
                return Err(ModelError::InvalidLocation);
            }
            if last.bytes.end == bytes.start && last.source == source {
                last.bytes.end = bytes.end;
                return Ok(());
            }
        }
        runs.push(FontRun { bytes, source });
        Ok(())
    }

    /// Gives a paragraph the fonts recorded for the part of a cell text it was made from.
    pub(super) fn copy_cell_fonts(
        &mut self,
        source: &Model,
        cell: CellAddress,
        bytes: &Range<usize>,
        paragraph: ObjectId,
    ) -> Result<(), ModelError> {
        let key = (cell.table, Some((cell.row, cell.column)));
        let runs = source.font_runs(key, crate::EditTarget::Cell(cell).text(source)?);
        for run in runs.iter().flat_map(|runs| runs.iter()) {
            let start = run.bytes.start.max(bytes.start);
            let end = run.bytes.end.min(bytes.end);
            if start < end {
                let part = start - bytes.start..end - bytes.start;
                self.record_run((paragraph, None), part, run.source.clone())?;
            }
        }
        Ok(())
    }

    pub(super) fn remove_fonts(&mut self, id: ObjectId) {
        let keys: Vec<_> = self
            .fonts
            .range((id, None)..=(id, Some((u32::MAX, u32::MAX))))
            .map(|(&key, _)| key)
            .collect();
        for key in keys {
            self.fonts.remove(&key);
        }
        self.cell_fonts.remove_table(id);
    }

    /// The recorded fonts of a paragraph or of a cell with this text.
    fn font_runs(&self, key: FontKey, text: &str) -> Option<Cow<'_, FontRuns>> {
        if let Some((row, column)) = key.1 {
            let cell = CellAddress {
                table: key.0,
                row,
                column,
            };
            if let Some(family) = self.cell_fonts.get(&cell) {
                let source = FontSource::Single(family.clone());
                let bytes = 0..text.len();
                return Some(Cow::Owned(FontRuns::One(FontRun { bytes, source })));
            }
        }
        self.fonts.get(&key).map(Cow::Borrowed)
    }

    pub(super) fn rebase_fonts(&mut self, id: ObjectId, object: &Object) {
        if self.fonts.is_empty() && self.cell_fonts.is_empty() {
            return;
        }
        let old = self.objects[&id].object.as_ref();
        if let (Object::Table(a), Object::Table(b)) = (old, object) {
            let address = |(row, column)| CellAddress {
                table: id,
                row,
                column,
            };
            for change in a.cells.diff(&b.cells) {
                match change {
                    DiffItem::Add(..) => {}
                    DiffItem::Remove(&key, _) => {
                        self.fonts.remove(&(id, Some(key)));
                        self.cell_fonts.remove(&address(key));
                    }
                    DiffItem::Update {
                        old: (&key, before),
                        new: (_, after),
                    } => {
                        // One family over the whole text stays so until no text is left.
                        if after.text.is_empty() {
                            self.cell_fonts.remove(&address(key));
                        }
                        rebase(&mut self.fonts, (id, Some(key)), &before.text, &after.text);
                    }
                }
            }
        } else if let (Some(before), Some(after)) = (text(old), text(object)) {
            rebase(&mut self.fonts, (id, None), before, after);
        } else {
            self.remove_fonts(id);
        }
    }
}

fn rebase(fonts: &mut OrdMap<FontKey, FontRuns>, key: FontKey, old: &str, new: &str) {
    if old == new || !fonts.contains_key(&key) {
        return;
    }
    rebase_edits(fonts, key, &[text_change(old, new)], old, new.is_empty());
}

pub(crate) fn rebase_edits(
    fonts: &mut OrdMap<FontKey, FontRuns>,
    key: FontKey,
    edits: &[(Range<usize>, &str)],
    old: &str,
    empty: bool,
) {
    let Some(runs) = fonts.get(&key) else { return };
    let mut edge = crate::runs::map_edges(edits, old);
    let mut next = None::<FontRuns>;
    for run in runs.iter() {
        let r = &run.bytes;
        let start = if r.start == 0 { 0 } else { edge(r.start) };
        let bytes = start..edge(r.end);
        let mark = matches!(run.source, FontSource::Mark(_));
        let bytes = if mark { bytes.end..bytes.end } else { bytes };
        if mark
            || !bytes.is_empty()
            || (empty && r.start == 0 && matches!(run.source, FontSource::Word(_)))
        {
            let run = FontRun {
                bytes,
                source: run.source.clone(),
            };
            match &mut next {
                Some(runs) => runs.push(run),
                None => next = Some(FontRuns::One(run)),
            }
        }
    }
    if let Some(runs) = next {
        fonts.insert(key, runs);
    } else {
        fonts.remove(&key);
    }
}

fn check_font(
    issues: &mut Vec<Diagnostic>,
    fonts: &BTreeMap<String, BTreeSet<char>>,
    family: &str,
    text: &str,
    bytes: Range<usize>,
    location: impl Fn(Range<usize>, Arc<str>) -> Location,
) {
    if bytes.is_empty() {
        return;
    }
    let Some(coverage) = fonts.get(family) else {
        issues.push(Diagnostic::new(
            DiagnosticKind::MissingFont,
            location(bytes, Arc::from(family)),
        ));
        return;
    };
    let mut start = None;
    for (pos, c) in text[bytes.clone()].char_indices() {
        let offset = bytes.start + pos;
        if !c.is_control() && !coverage.contains(&c) {
            start.get_or_insert(offset);
        } else if let Some(first) = start.take() {
            issues.push(Diagnostic::new(
                DiagnosticKind::MissingGlyph,
                location(first..offset, Arc::from(family)),
            ));
        }
    }
    if let Some(first) = start {
        issues.push(Diagnostic::new(
            DiagnosticKind::MissingGlyph,
            location(first..bytes.end, Arc::from(family)),
        ));
    }
}

/// Finds the numbers of right-to-left runs, which Word 16.0.20625 sets in the normal font: digits with
/// the points and commas between them, but not behind Latin letters.
#[derive(Default)]
struct Numbers {
    run: Option<usize>,
    latin: bool,
}

impl Numbers {
    /// Visits ascending offsets of `text`.
    fn holds(&mut self, text: &str, run: &Range<usize>, at: usize, c: char) -> bool {
        if self.run.replace(run.start) != Some(run.start) {
            self.latin = false;
        }
        if c.is_alphabetic() {
            self.latin = !matches!(
                c as u32,
                0x590..=0x8ff
                    | 0xfb1d..=0xfdff
                    | 0xfe70..=0xfeff
                    | 0x10800..=0x10fff
                    | 0x1e800..=0x1efff
            );
        }
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let between = |before: &str, after: &str| {
            digit(before.chars().next_back()) && digit(after.chars().nth(1))
        };
        let joined = matches!(c, '.' | ',')
            && text
                .get(run.start..at)
                .zip(text.get(at..run.end.min(text.len())))
                .is_some_and(|(before, after)| between(before, after));
        !self.latin && (c.is_ascii_digit() || joined)
    }
}

/// The second set of values for a character and the format that is stored with it.
type Complex<'a> = (&'a ComplexLook, Option<&'a Format>);

/// The family of a character, its direct format, whether Word sets it upright in spite of it, and the
/// second set where that one counts.
type Resolved<'a> = (
    Option<&'a str>,
    Option<&'a Format>,
    bool,
    Option<Complex<'a>>,
);

// Both callers visit ascending byte offsets. Diagnostics visit scalars and layout visits graphemes.
fn run_at<'a>(
    text: &'a str,
    theme: Option<&'a Theme>,
    inherited: Option<&'a str>,
    runs: Option<&'a FontRuns>,
    formats: &'a [TextFormat],
    explicit: &'a [TextFormat],
    fallback: Option<&'a WordFonts>,
) -> impl FnMut(usize, char) -> Resolved<'a> + 'a {
    let mut numbers = Numbers::default();
    let mut overrides = formats.iter().peekable();
    let mut source = runs
        .into_iter()
        .flat_map(FontRuns::iter)
        .filter(|run| !matches!(run.source, FontSource::Mark(_)))
        .peekable();
    let mut direct_fonts = explicit.iter().peekable();
    move |at, ch| {
        while overrides.next_if(|s| s.bytes.end <= at).is_some() {}
        while source.next_if(|s| s.bytes.end <= at).is_some() {}
        let direct = overrides
            .peek()
            .copied()
            .filter(|s| s.bytes.start <= at)
            .map(|s| &s.format);
        let raw = source.peek().copied().filter(|s| s.bytes.start <= at);
        let styled = direct.and_then(|f| f.font_family.as_deref());
        let word = raw.and_then(|run| match &run.source {
            FontSource::Word(faces) if faces.rtl => Some((run, faces)),
            _ => None,
        });
        let number = word.is_some_and(|(run, _)| numbers.holds(text, &run.bytes, at, ch));
        // Word slants the letters of such a run only if it is one of a complex script as well.
        let upright = word.is_some_and(|(_, faces)| !faces.cs && !number);
        while direct_fonts.next_if(|s| s.bytes.end <= at).is_some() {}
        let own = direct_fonts
            .peek()
            .copied()
            .filter(|s| s.bytes.start <= at)
            .map(|s| &s.format);
        let complex = raw.and_then(|run| match &run.source {
            FontSource::Word(faces) if faces.cs || faces.rtl => Some((&faces.look, own)),
            _ => None,
        });
        let family = if let Some(run) = raw {
            own.and_then(|own| own.font_family.as_deref())
                .or_else(|| match &run.source {
                    FontSource::Word(faces) if number => {
                        faces.number(theme).or(styled).or(inherited)
                    }
                    FontSource::Single(name) => Some(name.as_ref()),
                    FontSource::Word(faces) if faces.inherit_missing => {
                        faces.family(ch, theme).or(styled).or(inherited)
                    }
                    FontSource::Word(faces) => faces.family(ch, theme),
                    FontSource::Mark(_) => None,
                })
        } else {
            styled
                .or(inherited)
                .or_else(|| fallback.and_then(|faces| faces.family(ch, theme)))
        };
        (family, direct, upright, complex)
    }
}

fn effective(inherited: &Format, direct: &Format, family: Option<&str>) -> Format {
    let mut format = inherited.clone();
    format.overlay(direct);
    format.font_family = family.map(str::to_owned);
    format
}

impl Model {
    // The returned declarations are owned. Font substitution belongs to the consuming layout.
    pub fn layout_formats(&self, target: EditTarget) -> Result<Vec<TextFormat>, ModelError> {
        let value = target.text(self)?;
        self.resolve_layout_formats(target, value, self.text_formats(target.object())?)
    }

    /// Resolve the current text using the supplied direct runs in place of stored overrides.
    pub fn layout_formats_with_direct(
        &self,
        id: ObjectId,
        direct: &[TextFormat],
    ) -> Result<Vec<TextFormat>, ModelError> {
        let target = EditTarget::Object(id);
        let value = target.text(self)?;
        crate::formatting::validate_formats(value, direct)?;
        self.resolve_layout_formats(target, value, direct)
    }

    /// The font of a table cell apart from the fonts of its single characters.
    pub fn cell_format(&self, cell: crate::CellAddress) -> Result<Format, ModelError> {
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let mut format = self.block_format(cell.table)?;
        let key = (cell.row, cell.column);
        if let Some(layout) = table
            .document_layout()
            .and_then(|layout| layout.cells.get(&key))
        {
            format.overlay(&layout.format);
        }
        if let Some(style) = table.cell(cell.row, cell.column).and_then(|c| c.style) {
            let explicit = self.resolve_style(style)?;
            let family = explicit
                .font_family
                .as_deref()
                .or(format.font_family.as_deref());
            format = effective(&format, &explicit, family);
        }
        if !table.structured_tables().is_empty() || !table.pivot_looks().is_empty() {
            format.overlay(&self.table_looks(table).format(cell.row, cell.column));
        }
        if let Some(grid) = table.grid() {
            if let Some(look) = grid.look(cell.row, cell.column) {
                format.overlay(&look.font);
            }
            if grid.is_bold(cell.row, cell.column) {
                format.bold = Some(true);
            }
        }
        Ok(format)
    }

    fn resolve_layout_formats(
        &self,
        target: EditTarget,
        value: &str,
        direct: &[TextFormat],
    ) -> Result<Vec<TextFormat>, ModelError> {
        if value.is_empty() {
            return Ok(Vec::new());
        }
        let id = target.object();
        let styled = self.styled_formats(id, direct)?;
        let (cell, inherited, formats) = match target {
            EditTarget::Object(_) => (None, self.block_format(id)?, styled.as_ref()),
            EditTarget::Cell(address) => {
                let Object::Table(table) = self.object(id)? else {
                    return Err(ModelError::InvalidCell(address));
                };
                let (row, column) = (address.row, address.column);
                let runs = table.rich_text(row, column);
                (Some((row, column)), self.cell_format(address)?, runs)
            }
        };
        let runs = self.font_runs((id, cell), value);
        let blank = Format::default();
        let mut result: Vec<TextFormat> = Vec::new();
        let fallback = self.default_fonts();
        let resolved = fallback.is_none() || inherited.font_family.is_some();
        if runs.is_none() && formats.is_empty() && resolved {
            if inherited != blank {
                result.push(TextFormat {
                    bytes: 0..value.len(),
                    format: inherited,
                });
            }
            return Ok(result);
        }
        let mut resolve = run_at(
            value,
            self.theme(),
            inherited.font_family.as_deref(),
            runs.as_deref(),
            formats,
            direct,
            fallback,
        );
        let table = self
            .cell_layout(id)
            .map_or_else(ComplexValues::default, |layout| layout.complex);
        let mut active: Option<Resolved<'_>> = None;
        let mut start = 0;
        let points = value
            .grapheme_indices(true)
            .map(|(at, cluster)| (at, Some(resolve(at, cluster.chars().next().unwrap()))));
        for (at, next) in points.chain([(value.len(), None)]) {
            if active == next {
                continue;
            }
            if let Some((family, direct, upright, complex)) = active {
                let mut format = effective(&inherited, direct.unwrap_or(&blank), family);
                if let Some((look, own)) = complex {
                    look.apply(own, table, &mut format);
                }
                if upright && format.italic == Some(true) {
                    format.italic = Some(false);
                }
                if format != blank {
                    if let Some(last) = result.last_mut()
                        && last.bytes.end == start
                        && last.format == format
                    {
                        last.bytes.end = at;
                    } else {
                        result
                            .try_reserve(1)
                            .map_err(|_| ModelError::ResourceLimit)?;
                        result.push(TextFormat {
                            bytes: start..at,
                            format,
                        });
                    }
                }
            }
            active = next;
            start = at;
        }
        Ok(result)
    }
}

fn check_runs<'a>(
    issues: &mut Vec<Diagnostic>,
    fonts: &BTreeMap<String, BTreeSet<char>>,
    text: &'a str,
    (inherited, theme, fallback): (Option<&'a str>, Option<&'a Theme>, Option<&'a WordFonts>),
    runs: Option<&'a FontRuns>,
    (formats, explicit): (&'a [TextFormat], &'a [TextFormat]),
    locate: impl Fn(Range<usize>, Arc<str>) -> Location,
) {
    let mut start = 0;
    let mut active = None;
    let mut switch = |at: usize, family: Option<&'a str>| {
        if active == family {
            return;
        }
        if let Some(previous) = active {
            check_font(issues, fonts, previous, text, start..at, &locate);
        }
        active = family;
        start = at;
    };
    if runs.is_none()
        && !formats.iter().any(|f| f.format.font_family.is_some())
        && (fallback.is_none() || inherited.is_some())
    {
        switch(0, inherited);
    } else {
        let mut resolve = run_at(text, theme, inherited, runs, formats, explicit, fallback);
        for (at, ch) in text.char_indices().filter(|(_, ch)| !ch.is_control()) {
            switch(at, resolve(at, ch).0);
        }
    }
    switch(text.len(), None);
}

impl Snapshot {
    pub fn diagnostics(
        &self,
        fonts: &BTreeMap<String, BTreeSet<char>>,
    ) -> Result<Vec<Diagnostic>, ModelError> {
        let model = self.model();
        let mut issues: Vec<_> = model.diagnostics().cloned().collect();
        for id in model.walk() {
            let entry = model.entry(id)?;
            let inherited = entry
                .style
                .map(|s| model.resolve_style(s))
                .transpose()?
                .and_then(|s| s.font_family)
                .or_else(|| model.default_format().font_family.clone());
            if let Some(s) = text(&entry.object) {
                let direct = model.text_formats(id)?;
                let locate = |bytes, family| Location::Text {
                    object: id,
                    bytes,
                    family,
                };
                let formats = if entry.slide.is_some()
                    && matches!(entry.object.as_ref(), Object::Drawing(_))
                {
                    let mut ranges = Vec::new();
                    for paragraph in model.effective_box(id)?.paragraphs {
                        for mut run in paragraph.formats {
                            run.bytes.start += paragraph.bytes.start;
                            run.bytes.end += paragraph.bytes.start;
                            ranges.push(run);
                        }
                    }
                    std::borrow::Cow::Owned(ranges)
                } else {
                    model.styled_formats(id, direct)?
                };
                check_runs(
                    &mut issues,
                    fonts,
                    s,
                    (inherited.as_deref(), model.theme(), model.default_fonts()),
                    model.fonts.get(&(id, None)),
                    (&formats, direct),
                    locate,
                );
            } else if let Object::Table(table) = entry.object.as_ref() {
                for ((row, column), cell) in table.cells() {
                    let cell_id = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    let inherited = model.cell_format(cell_id)?.font_family;
                    let runs = table.rich_text(row, column);
                    check_runs(
                        &mut issues,
                        fonts,
                        &cell.text,
                        (inherited.as_deref(), model.theme(), model.default_fonts()),
                        model
                            .font_runs((id, Some((row, column))), &cell.text)
                            .as_deref(),
                        (runs, &[]),
                        |bytes, family| Location::CellText {
                            cell: cell_id,
                            bytes,
                            family,
                        },
                    );
                }
            }
        }
        Ok(issues)
    }
}
