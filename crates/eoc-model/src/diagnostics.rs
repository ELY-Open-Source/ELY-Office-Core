use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use perennial::ordmap::DiffItem;
use perennial::{OrdMap, Vector};

use crate::{
    Capability, CellAddress, CellRange, Model, ModelError, Object, ObjectId, Shape, Snapshot,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DiagnosticKind {
    MissingGlyph,
    MissingFont,
    BrokenLink,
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
    TargetUnavailable,
    EditingLocked,
    OriginalRequired,
    UnknownScope,
    IncompleteDocument,
    OverwriteForbidden,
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
    pub impact: Impact,
    pub level: Capability,
    pub actions: &'static [DiagnosticAction],
    pub blocks_save: bool,
    pub(crate) formula_output: bool,
}

impl Diagnostic {
    fn new(kind: DiagnosticKind, location: Location) -> Self {
        use Capability::*;
        use DiagnosticAction::*;
        use DiagnosticKind::*;
        let (impact, level) = match kind {
            MissingGlyph => (Impact::GlyphUnavailable, Editable),
            MissingFont => (Impact::FontUnavailable, Editable),
            BrokenLink => (Impact::TargetUnavailable, Editable),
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
            level,
            impact,
            actions,
            formula_output: false,
            blocks_save,
        }
    }
}

impl Model {
    pub fn report(&mut self, kind: DiagnosticKind, location: Location) -> Result<(), ModelError> {
        self.record_issue(kind, location, false)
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
        self.record_issue(
            DiagnosticKind::UnsupportedObject,
            Location::Cells(range),
            true,
        )?;
        if let Some(value) = value {
            self.formula_cache.insert(cell, value);
        }
        Ok(())
    }

    fn record_issue(
        &mut self,
        kind: DiagnosticKind,
        location: Location,
        formula_output: bool,
    ) -> Result<(), ModelError> {
        use DiagnosticKind::*;
        let key = location.object();
        if let Some(id) = key {
            self.entry(id)?;
        }
        match &location {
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
        if matches!(kind, MissingFont | MissingGlyph)
            || matches!(
                kind,
                Loading | SignedDocument | MacroEnabled | ReadOnlyDocument | ProtectedStructure
            ) && location != Location::Document
        {
            return Err(ModelError::InvalidLocation);
        }
        let mut issue = Diagnostic::new(kind, location);
        issue.formula_output = formula_output;
        if matches!(issue.location, Location::Source { .. }) {
            issue.source_slide = match key {
                Some(id) => self.entry(id)?.slide,
                None => self.deck.last(),
            };
        }
        let entries = self.issues.entry(key).or_default();
        if entries.last() != Some(&issue) {
            entries.push_back(issue);
        }
        Ok(())
    }

    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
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
                        Location::Source { object, .. } => *object = Some(copy),
                        Location::Object(object) | Location::Text { object, .. } => *object = copy,
                        Location::CellText { cell, .. } => cell.table = copy,
                        Location::Cells(range) => range.table = copy,
                    }
                    d
                })
                .collect();
            self.issues.insert(Some(copy), rows);
        }
        let fonts = self.fonts.clone();
        self.fonts.extend(
            fonts
                .range((id, None)..=(id, Some((u32::MAX, u32::MAX))))
                .map(|(&(_, cell), runs)| ((copy, cell), runs.clone())),
        );
    }

    pub(crate) fn merge_diagnostics(&mut self, chunk: &Model) {
        let mut combined = Vector::new();
        let mut seen = std::collections::HashSet::new();
        for model in [&*self, chunk] {
            if let Some(rows) = model.issues.get(&None) {
                for issue in rows {
                    if issue.kind != DiagnosticKind::Loading
                        && seen.insert((issue.kind, &issue.location, issue.source_slide))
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
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.issues
            .get(&None)
            .is_some_and(|rows| rows.iter().any(|i| i.kind == DiagnosticKind::Loading))
    }
}

pub(super) type FontKey = (ObjectId, Option<(u32, u32)>);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WordFonts {
    pub ascii: Option<Arc<str>>,
    pub ansi: Option<Arc<str>>,
    pub asian: Option<Arc<str>>,
    pub complex: Option<Arc<str>>,
    pub hint_asian: bool,
    pub chinese: bool,
    pub cs: bool,
    pub rtl: bool,
}

impl WordFonts {
    fn family(&self, c: char) -> Option<&str> {
        if c.is_control() {
            return None;
        }
        if self.cs || self.rtl {
            return self.complex.as_deref();
        }
        if self.asian.as_deref() == Some("Times New Roman")
            && self.ascii.is_some()
            && self.ascii == self.ansi
        {
            return self.ascii.as_deref();
        }
        match c as u32 {
            0..=0x7f | 0x590..=0x7bf | 0xfb1d..=0xfdff | 0xfe70..=0xfefe => self.ascii.as_deref(),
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
            | 0x10000.. => self.asian.as_deref(),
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
                self.asian.as_deref()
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
                self.asian.as_deref()
            }
            0x100..=0x2af if self.hint_asian => None,
            _ => self.ansi.as_deref(),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
enum FontSource {
    Single(Arc<str>),
    Word(Arc<WordFonts>),
}

#[derive(Clone)]
pub(super) struct FontRun {
    bytes: Range<usize>,
    source: FontSource,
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
        family: &str,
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

    pub fn record_cell_font(
        &mut self,
        cell: CellAddress,
        bytes: Range<usize>,
        family: &str,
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
        if (bytes.is_empty() && !empty_word)
            || matches!(&source, FontSource::Single(family) if family.trim().is_empty())
            || value.and_then(|s| s.get(bytes.clone())).is_none()
        {
            return Err(ModelError::InvalidLocation);
        }
        let runs = self.fonts.entry(key).or_default();
        if let Some(last) = runs.back_mut() {
            if empty_word || last.bytes.end > bytes.start {
                return Err(ModelError::InvalidLocation);
            }
            if last.bytes.end == bytes.start && last.source == source {
                last.bytes.end = bytes.end;
                return Ok(());
            }
        }
        runs.push_back(FontRun { bytes, source });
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
    }

    pub(super) fn rebase_fonts(&mut self, id: ObjectId, object: &Object) {
        if self.fonts.is_empty() {
            return;
        }
        let old = self.objects[&id].object.as_ref();
        if let (Object::Table(a), Object::Table(b)) = (old, object) {
            for change in a.cells.diff(&b.cells) {
                match change {
                    DiffItem::Add(..) => {}
                    DiffItem::Remove(&key, _) => {
                        self.fonts.remove(&(id, Some(key)));
                    }
                    DiffItem::Update {
                        old: (&key, before),
                        new: (_, after),
                    } => {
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

fn rebase(fonts: &mut OrdMap<FontKey, Vector<FontRun>>, key: FontKey, old: &str, new: &str) {
    if old == new || !fonts.contains_key(&key) {
        return;
    }
    let (removed, inserted) = text_change(old, new);
    rebase_range(fonts, key, removed, inserted.len(), new.is_empty());
}

pub(crate) fn rebase_range(
    fonts: &mut OrdMap<FontKey, Vector<FontRun>>,
    key: FontKey,
    removed: Range<usize>,
    inserted: usize,
    empty: bool,
) {
    let Some(runs) = fonts.get(&key) else { return };
    let mut next = Vector::new();
    let shift = |pos: usize| pos - removed.len() + inserted;
    for run in runs {
        let r = &run.bytes;
        let bytes = if r.end < removed.start || r.end == removed.start && !removed.is_empty() {
            r.clone()
        } else if r.start >= removed.end && !(removed.is_empty() && r.start == 0) {
            shift(r.start)..shift(r.end)
        } else {
            let start = if r.start <= removed.start {
                r.start
            } else {
                removed.start + inserted
            };
            let end = if r.end > removed.end {
                shift(r.end)
            } else if r.start <= removed.start {
                removed.start + inserted
            } else {
                removed.start
            };
            start..end.max(start)
        };
        if !bytes.is_empty() || (empty && r.start == 0 && matches!(run.source, FontSource::Word(_)))
        {
            next.push_back(FontRun {
                bytes,
                source: run.source.clone(),
            });
        }
    }
    if next.is_empty() {
        fonts.remove(&key);
    } else {
        fonts.insert(key, next);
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

fn check_runs<'a>(
    issues: &mut Vec<Diagnostic>,
    fonts: &BTreeMap<String, BTreeSet<char>>,
    text: &str,
    inherited: Option<&'a str>,
    runs: Option<&'a Vector<FontRun>>,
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
    let mut first = 0;
    for run in runs.into_iter().flatten() {
        if first < run.bytes.start {
            switch(first, inherited);
        }
        match &run.source {
            FontSource::Single(name) => switch(run.bytes.start, Some(name)),
            FontSource::Word(faces) => {
                for (offset, ch) in text[run.bytes.clone()].char_indices() {
                    switch(run.bytes.start + offset, faces.family(ch));
                }
            }
        }
        first = run.bytes.end;
    }
    if first < text.len() {
        switch(first, inherited);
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
        for &id in model.order() {
            let entry = model.entry(id)?;
            let inherited = entry
                .style
                .map(|s| model.resolve_style(s))
                .transpose()?
                .and_then(|s| s.font_family);
            if let Some(s) = text(&entry.object) {
                let locate = |bytes, family| Location::Text {
                    object: id,
                    bytes,
                    family,
                };
                check_runs(
                    &mut issues,
                    fonts,
                    s,
                    inherited.as_deref(),
                    model.fonts.get(&(id, None)),
                    locate,
                );
            } else if let Object::Table(table) = entry.object.as_ref() {
                for ((row, column), cell) in table.cells() {
                    let explicit = cell
                        .style
                        .map(|s| model.resolve_style(s))
                        .transpose()?
                        .and_then(|s| s.font_family);
                    let cell_id = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    check_runs(
                        &mut issues,
                        fonts,
                        &cell.text,
                        explicit.as_deref().or(inherited.as_deref()),
                        model.fonts.get(&(id, Some((row, column)))),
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
