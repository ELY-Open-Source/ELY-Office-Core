use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    CellAddress, CommentId, CommentTarget, DiagnosticKind, FormatProperty, Model, Object, ObjectId,
    Shape, Snapshot, UnreadContent, UnreadPlace, Version,
};

use crate::conversion::{text, verify_document};
use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, blocks, encryption, held};

mod build;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct DocumentRangeOptions {
    pub hidden: bool,
    pub comments: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitCell {
    pub cell: CellAddress,
    /// Cell text on the selected pages. None when the shown part has no position in the text.
    pub bytes: Option<Range<usize>>,
    /// What the selected pages show of the blocks in the cell.
    pub blocks: Vec<DocumentPart>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentContent {
    Paragraph(Range<usize>),
    /// Rows shown on the pages, in ascending order, with the cells that continue elsewhere.
    Rows {
        rows: Vec<u32>,
        split: Vec<SplitCell>,
    },
    Whole,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPart {
    pub object: ObjectId,
    pub content: DocumentContent,
    /// The preceding page of the source is not selected.
    pub after_gap: bool,
}

/// Header variants that the selected pages of one section print.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SectionPages {
    pub odd: bool,
    pub even: bool,
    pub first: bool,
    /// Page number printed on the first selected page.
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotePages {
    pub paragraph: ObjectId,
    /// Position in the references of the paragraph.
    pub index: usize,
    pub complete: bool,
    /// Text printed on the selected pages, including the label.
    pub text: String,
}

/// Content of whole pages in reading order, measured against one snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSelection {
    pub version: Version,
    pub parts: Vec<DocumentPart>,
    /// Keyed by the paragraph that opens the section. None covers text before any section.
    pub sections: BTreeMap<Option<ObjectId>, SectionPages>,
    pub notes: Vec<NotePages>,
    pub labels: BTreeMap<ObjectId, (String, [Option<u32>; 9])>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentDependencyKind {
    /// A link, field or header refers to a bookmark outside the pages.
    Bookmark(String),
    ExternalLink(String),
    /// The field collects content from the whole document.
    Field(Range<usize>),
    /// The body of this note continues or appears on another page.
    Note(usize),
    /// A selected page prints this note, but its reference mark is on another page.
    NoteReference(usize),
    /// The list number depends on earlier items.
    ListNumber,
    SplitCell(CellAddress),
    OriginalImage,
    PictureAnchor(ObjectId),
    Unsupported,
    OriginalMarkup(DiagnosticKind),
    /// In the source, but not in the model. Even a flattened copy lacks it.
    Unread(UnreadContent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentDependency {
    /// None when the source markup has no known position.
    pub object: Option<ObjectId>,
    pub kind: DocumentDependencyKind,
}

/// Content inside the selected text that the copy leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentOmission {
    HiddenText(ObjectId),
    Comment(CommentId),
    /// Tracked changes become plain final text.
    Revisions(ObjectId),
    ContentControls(ObjectId),
    IndexEntry(ObjectId),
    Bookmark {
        object: ObjectId,
        name: String,
    },
    /// Anchored in the selected text, but printed on another page.
    Picture(ObjectId),
    PageNumbers(ObjectId),
    /// A text property that the target format does not hold, stated by the object or by a style.
    TextProperty {
        object: Option<ObjectId>,
        property: FormatProperty,
    },
    /// A setting of the text that the model names and does not hold.
    Undrawn {
        object: Option<ObjectId>,
        name: &'static str,
    },
}

pub struct DocumentRange<'a> {
    package: &'a Package,
    snapshot: Snapshot,
    target: FileFormat,
    selection: DocumentSelection,
    options: DocumentRangeOptions,
    widened: bool,
    dependencies: Vec<DocumentDependency>,
    accepted: Vec<DocumentDependency>,
    omitted: Vec<DocumentOmission>,
}

fn accepts(kind: &DocumentDependencyKind) -> bool {
    use DocumentDependencyKind::*;
    matches!(kind, ExternalLink(_) | Note(_) | OriginalImage)
}

fn check(model: &Model, parts: &[DocumentPart]) -> Result<()> {
    if parts.is_empty() {
        return Err(Error::InvalidRange);
    }
    for part in parts {
        let valid = match (&part.content, model.object(part.object)?) {
            (DocumentContent::Paragraph(bytes), Object::Paragraph(text)) => {
                text.get(bytes.clone()).is_some()
            }
            (DocumentContent::Rows { rows, split }, Object::Table(table)) => {
                for cell in split.iter().filter(|cell| !cell.blocks.is_empty()) {
                    if cell
                        .blocks
                        .iter()
                        .any(|block| model.cell_of(block.object) != Some(cell.cell))
                    {
                        return Err(Error::InvalidRange);
                    }
                    check(model, &cell.blocks)?;
                }
                !rows.is_empty()
                    && rows.is_sorted_by(|a, b| a < b)
                    && rows.iter().all(|&r| r < table.rows())
            }
            (DocumentContent::Whole, Object::Drawing(_) | Object::Equation(_)) => true,
            _ => false,
        };
        if !valid {
            return Err(Error::InvalidRange);
        }
    }
    Ok(())
}

impl Package {
    pub fn plan_document_range(
        &self,
        snapshot: &Snapshot,
        selection: DocumentSelection,
        target: FileFormat,
        options: DocumentRangeOptions,
    ) -> Result<DocumentRange<'_>> {
        if self.input.app() != DocumentApp::Doc || target.app() != DocumentApp::Doc {
            return Err(Error::Unsupported);
        }
        self.check_output(snapshot)?;
        if self.protection.as_ref().is_some_and(|p| !p.allows(target)) {
            return Err(Error::ProtectionRequired);
        }
        if selection.version != snapshot.version() {
            return Err(Error::InvalidRange);
        }
        check(snapshot.model(), &selection.parts)?;
        let mut plan = DocumentRange {
            package: self,
            snapshot: snapshot.clone(),
            target,
            selection,
            options,
            widened: false,
            dependencies: Vec::new(),
            accepted: Vec::new(),
            omitted: Vec::new(),
        };
        plan.analyse()?;
        Ok(plan)
    }
}

impl DocumentRange<'_> {
    pub fn selection(&self) -> &DocumentSelection {
        &self.selection
    }
    pub fn dependencies(&self) -> &[DocumentDependency] {
        &self.dependencies
    }
    /// Additional data written because the selection was widened.
    pub fn accepted(&self) -> &[DocumentDependency] {
        &self.accepted
    }
    pub fn omitted(&self) -> &[DocumentOmission] {
        &self.omitted
    }
    pub fn options(&self) -> DocumentRangeOptions {
        self.options
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn target(&self) -> FileFormat {
        self.target
    }

    fn analyse(&mut self) -> Result<()> {
        let model = self.snapshot.model();
        let draft = build::Draft::new(model, &self.selection, self.options, self.widened, true)?;
        let mut found = draft.found;
        let chosen: BTreeSet<_> = draft.parts.iter().map(|p| p.object).collect();
        for issue in model.diagnostics() {
            use DiagnosticKind::*;
            let object = issue.location.object();
            if matches!(
                issue.kind,
                BrokenLink | ExternalReference | UnsupportedObject | UnresolvedDependency
            ) && object.is_none_or(|id| chosen.contains(&id))
            {
                found.push(DocumentDependency {
                    object,
                    kind: DocumentDependencyKind::OriginalMarkup(issue.kind),
                });
            }
        }
        for item in model.unread() {
            let object = match item.place {
                UnreadPlace::After(object) => object,
                UnreadPlace::Inside(object) => Some(object),
                UnreadPlace::Running { .. } => None,
            };
            if object.is_none_or(|id| chosen.contains(&id)) {
                found.push(DocumentDependency {
                    object,
                    kind: DocumentDependencyKind::Unread(item.clone()),
                });
            }
        }
        let widened = self.widened;
        (self.accepted, self.dependencies) = found
            .into_iter()
            .partition(|item| widened && accepts(&item.kind));
        self.omitted = draft.omitted;
        for issue in model.diagnostics() {
            let object = issue.location.object();
            if let Some(name) = issue.setting
                && object.is_none_or(|id| chosen.contains(&id))
            {
                self.omitted
                    .push(DocumentOmission::Undrawn { object, name });
            }
        }
        if let Some((_, losses)) = held::project(&self.snapshot, self.target)? {
            let chosen = |(object, _): &(Option<ObjectId>, FormatProperty)| {
                object.is_none_or(|id| chosen.contains(&id))
            };
            self.omitted.extend(
                losses
                    .into_iter()
                    .filter(chosen)
                    .map(|(object, property)| DocumentOmission::TextProperty { object, property }),
            );
        }
        eprintln!(
            "stage=document_range_plan revision={} target={:?} parts={} dependencies={} omitted={}",
            self.snapshot.version().revision,
            self.target,
            self.selection.parts.len(),
            self.dependencies.len(),
            self.omitted.len()
        );
        Ok(())
    }

    /// Adds the complete rows of the outermost table around this cell.
    fn include_rows(&mut self, mut cell: CellAddress) -> Result<bool> {
        let model = self.snapshot.model();
        while let Some(outer) = model.cell_of(cell.table) {
            cell = outer;
        }
        let Object::Table(table) = model.object(cell.table)? else {
            return Err(Error::InvalidRange);
        };
        let mut rows = BTreeSet::from([cell.row]);
        for part in self
            .selection
            .parts
            .iter()
            .filter(|p| p.object == cell.table)
        {
            if let DocumentContent::Rows { rows: r, .. } = &part.content {
                rows.extend(r);
            }
        }
        // Overlapping merges can pull in further rows.
        loop {
            let count = rows.len();
            for ((r, _), cell) in table.merged_cells() {
                let span = r..r + cell.row_span;
                if rows.range(span.clone()).next().is_some() {
                    rows.extend(span);
                }
            }
            if rows.len() == count {
                break;
            }
        }
        let rows = DocumentContent::Rows {
            rows: rows.into_iter().collect(),
            split: Vec::new(),
        };
        self.include(cell.table, rows)
    }

    fn include(&mut self, object: ObjectId, content: DocumentContent) -> Result<bool> {
        if let Some(cell) = self.snapshot.model().cell_of(object) {
            return self.include_rows(cell);
        }
        let order = self.snapshot.model().order();
        let place = |id| order.iter().position(|&o| o == id);
        let parts = &mut self.selection.parts;
        if parts
            .iter()
            .any(|p| p.object == object && p.content == content)
        {
            return Ok(false);
        }
        // A complete object replaces its separate fragments.
        let gap = parts
            .iter()
            .find(|p| p.object == object)
            .is_some_and(|p| p.after_gap);
        parts.retain(|p| p.object != object);
        let at = place(object).ok_or(Error::InvalidRange)?;
        let index = parts
            .iter()
            .position(|p| place(p.object).is_some_and(|o| o > at))
            .unwrap_or(parts.len());
        parts.insert(
            index,
            DocumentPart {
                object,
                content,
                after_gap: gap,
            },
        );
        Ok(true)
    }

    /// Adds complete paragraphs and table rows that the pages refer to or cut.
    pub fn widen(&self) -> Result<Self> {
        use DocumentDependencyKind::*;
        let mut next = DocumentRange {
            package: self.package,
            snapshot: self.snapshot.clone(),
            target: self.target,
            selection: self.selection.clone(),
            options: self.options,
            widened: true,
            dependencies: self.dependencies.clone(),
            accepted: Vec::new(),
            omitted: Vec::new(),
        };
        loop {
            let mut grown = false;
            for item in std::mem::take(&mut next.dependencies) {
                let model = self.snapshot.model();
                match item.kind {
                    Bookmark(name) => {
                        let owner = build::bookmark(model, &name)?;
                        if let Some((id, size)) = owner {
                            grown |= next.include(id, DocumentContent::Paragraph(0..size))?;
                        }
                    }
                    NoteReference(_) | PictureAnchor(_) => {
                        let id = match item.kind {
                            PictureAnchor(id) => Some(id),
                            _ => item.object,
                        }
                        .ok_or(Error::InvalidRange)?;
                        let Object::Paragraph(text) = model.object(id)? else {
                            return Err(Error::InvalidRange);
                        };
                        grown |= next.include(id, DocumentContent::Paragraph(0..text.len()))?;
                    }
                    SplitCell(at) => grown |= next.include_rows(at)?,
                    _ => {}
                }
            }
            next.analyse()?;
            if !grown {
                return Ok(next);
            }
        }
    }

    /// Writes live fields and links. Refused while the pages depend on anything else.
    pub fn encode(&self) -> Result<Vec<u8>> {
        if !self.dependencies.is_empty() {
            return Err(self.failed("document_range_encode", Error::Unrepresentable));
        }
        self.write(false)
            .map_err(|code| self.failed("document_range_encode", code))
    }

    /// Replaces everything listed in `dependencies` by the text and pixels on the pages.
    pub fn encode_flattened(&self) -> Result<Vec<u8>> {
        self.write(true)
            .map_err(|code| self.failed("document_range_flatten", code))
    }

    fn failed(&self, stage: &str, code: Error) -> Error {
        eprintln!(
            "stage={stage} revision={} target={:?} parts={} code={code:?}",
            self.snapshot.version().revision,
            self.target,
            self.selection.parts.len()
        );
        code
    }

    fn write(&self, flat: bool) -> Result<Vec<u8>> {
        let mut model = build::Draft::new(
            self.snapshot.model(),
            &self.selection,
            self.options,
            self.widened,
            flat,
        )?
        .out;
        if matches!(self.target, FileFormat::Docx(_)) {
            for table in blocks::plain_tables(&model) {
                model.adopt_cells(table)?;
            }
        }
        held::hold_all(&mut model, self.target);
        let bytes = text::build(&model, self.target)?.encode()?;
        let (package, document) = Package::open(&bytes)?;
        if package.input() != Input::Document(self.target)
            || !package.parts.comment().is_empty()
            || document.is_read_only()
        {
            return Err(Error::InvalidPackage);
        }
        let saved = document.snapshot()?;
        verify_document(&model, saved.model())?;
        encryption::protect(self.package.protection.as_deref(), bytes)
    }
}

fn picture(model: &Model, id: ObjectId) -> Result<Option<&eoc_model::Picture>> {
    Ok(match model.object(id)? {
        Object::Drawing(eoc_model::Drawing {
            shape: Shape::Picture(p),
            ..
        }) => Some(p),
        _ => None,
    })
}

fn commented(model: &Model) -> impl Iterator<Item = (CommentId, ObjectId, Range<usize>)> + '_ {
    model.comments().filter_map(|(id, c)| match &c.target {
        CommentTarget::Text { paragraph, bytes } => Some((id, *paragraph, bytes.clone())),
        _ => None,
    })
}
