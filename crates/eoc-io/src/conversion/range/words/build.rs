use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    Cell, CellAddress, CharacterStyle, Comment, CommentTarget, Drawing, EditTarget, Field,
    FieldCode, Format, HeaderFooter, HeaderRun, ListLevel, Model, Numbering, Object, ObjectId,
    ParagraphFlow, ParagraphProperties, PictureLayout, ReferenceKind, Section, SectionBreak, Shape,
    StyleId, Table, TableLayout, TextFormat, TextReference, WrapMode,
};

use super::DocumentDependencyKind::{self as Kind, *};
use super::{
    DocumentContent, DocumentDependency, DocumentOmission, DocumentPart, DocumentRangeOptions,
    DocumentSelection, SectionPages, SplitCell, accepts, commented, picture,
};
use crate::conversion::range::{flat, images};
use crate::{Error, Result};

type Counts = [Option<u32>; 9];

pub(super) fn bookmark(model: &Model, name: &str) -> Result<Option<(ObjectId, usize)>> {
    for id in model.walk() {
        if let Object::Paragraph(text) = model.object(id)?
            && model
                .paragraph_properties(id)?
                .references
                .iter()
                .any(|r| matches!(&r.kind, ReferenceKind::Bookmark(key) if key == name))
        {
            return Ok(Some((id, text.len())));
        }
    }
    Ok(None)
}

/// What the pages show of the blocks in a cell, which is all of them unless the cell is cut.
fn shown(model: &Model, cell: CellAddress, split: &[SplitCell]) -> Result<Vec<DocumentPart>> {
    if let Some(part) = split.iter().find(|part| part.cell == cell) {
        return Ok(part.blocks.clone());
    }
    let whole = |&object: &ObjectId| {
        let content = match model.object(object)? {
            Object::Paragraph(text) => DocumentContent::Paragraph(0..text.len()),
            Object::Table(table) => DocumentContent::Rows {
                rows: (0..table.rows()).collect(),
                split: Vec::new(),
            },
            _ => DocumentContent::Whole,
        };
        Ok(DocumentPart {
            object,
            content,
            after_gap: false,
        })
    };
    model.story(cell)?.iter().map(whole).collect()
}

/// These parts and everything in the cells of their tables, in reading order.
fn expand(model: &Model, parts: &[DocumentPart]) -> Result<Vec<DocumentPart>> {
    let mut out = Vec::new();
    for part in parts {
        out.push(part.clone());
        let DocumentContent::Rows { rows, split } = &part.content else {
            continue;
        };
        let Object::Table(table) = model.object(part.object)? else {
            return Err(Error::InvalidRange);
        };
        for ((row, column), _) in table.stories() {
            let span = table.cell(row, column).map_or(1, |cell| cell.row_span);
            if !(row..row + span).any(|row| rows.binary_search(&row).is_ok()) {
                continue;
            }
            let cell = CellAddress {
                table: part.object,
                row,
                column,
            };
            out.extend(expand(model, &shown(model, cell, split)?)?);
        }
    }
    Ok(out)
}

// Kept byte ranges of one source text, in order.
struct Cut(Vec<Range<usize>>);

impl Cut {
    fn new(model: &Model, target: EditTarget, bytes: &Range<usize>, hidden: bool) -> Result<Self> {
        let mut kept = Vec::new();
        let mut at = bytes.start;
        if !hidden {
            for run in model.layout_formats(target)? {
                if run.format.hidden != Some(true) {
                    continue;
                }
                let start = run.bytes.start.clamp(at, bytes.end);
                if at < start {
                    kept.push(at..start);
                }
                at = at.max(run.bytes.end.min(bytes.end));
            }
        }
        if at < bytes.end {
            kept.push(at..bytes.end);
        }
        Ok(Self(kept))
    }

    fn text(&self, source: &str) -> String {
        self.0.iter().map(|r| &source[r.clone()]).collect()
    }

    fn len(&self) -> usize {
        self.0.iter().map(Range::len).sum()
    }

    fn map(&self, at: usize) -> usize {
        self.0
            .iter()
            .map(|r| at.clamp(r.start, r.end) - r.start)
            .sum()
    }

    fn span(&self, bytes: &Range<usize>) -> Range<usize> {
        self.map(bytes.start)..self.map(bytes.end)
    }

    fn holds(&self, bytes: &Range<usize>) -> bool {
        self.span(bytes).len() == bytes.len()
            && (!bytes.is_empty()
                || self
                    .0
                    .iter()
                    .any(|r| (r.start..=r.end).contains(&bytes.start)))
    }
}

pub(super) struct Draft<'a> {
    model: &'a Model,
    selection: &'a DocumentSelection,
    options: DocumentRangeOptions,
    widened: bool,
    flat: bool,
    pub out: Model,
    pub found: Vec<DocumentDependency>,
    pub omitted: Vec<DocumentOmission>,
    names: BTreeSet<&'a str>,
    linked: BTreeSet<String>,
    styles: BTreeMap<StyleId, StyleId>,
    counts: BTreeMap<(String, Vec<ListLevel>), Counts>,
    placed: BTreeMap<ObjectId, Vec<(ObjectId, Cut)>>,
    section: Option<Option<ObjectId>>,
    /// The selected parts with the blocks in the cells of their tables.
    pub parts: Vec<DocumentPart>,
    /// Where new blocks go. None is the end of the body.
    cell: Option<CellAddress>,
}

impl<'a> Draft<'a> {
    pub fn new(
        model: &'a Model,
        selection: &'a DocumentSelection,
        options: DocumentRangeOptions,
        widened: bool,
        flat: bool,
    ) -> Result<Self> {
        let mut draft = Self {
            model,
            selection,
            options,
            widened,
            flat,
            out: Model::default(),
            found: Vec::new(),
            omitted: Vec::new(),
            names: BTreeSet::new(),
            linked: BTreeSet::new(),
            styles: BTreeMap::new(),
            counts: BTreeMap::new(),
            placed: BTreeMap::new(),
            section: None,
            parts: expand(model, &selection.parts)?,
            cell: None,
        };
        draft.settings()?;
        draft.bookmarks()?;
        for part in &selection.parts {
            draft.part(part)?;
        }
        draft.loose_notes()?;
        draft.comments()?;
        Ok(draft)
    }

    fn settings(&mut self) -> Result<()> {
        if let Some(theme) = self.model.theme() {
            self.out.set_theme(theme.clone())?;
        }
        self.out
            .set_default_fonts(self.model.default_fonts().cloned());
        if self.model.has_word_settings() {
            self.out
                .set_word_settings(self.model.word_settings().clone())?;
        }
        self.out
            .set_document_language(self.model.document_language().map(str::to_owned))?;
        if !self.model.has_word_settings() && *self.model.default_format() != Format::default() {
            self.out
                .set_document_format(Some(self.model.default_format().clone()))?;
        }
        if let Some(style) = self.model.normal_style() {
            self.style(style)?;
        }
        Ok(())
    }

    fn cut(&self, part: &DocumentPart) -> Result<Option<Cut>> {
        let DocumentContent::Paragraph(bytes) = &part.content else {
            return Ok(None);
        };
        Cut::new(
            self.model,
            EditTarget::Object(part.object),
            bytes,
            self.options.hidden,
        )
        .map(Some)
    }

    // Bookmarks inside the pages, and the ones a kept link or field uses.
    fn bookmarks(&mut self) -> Result<()> {
        for part in &self.parts {
            let Some(cut) = self.cut(part)? else { continue };
            for item in &self.model.paragraph_properties(part.object)?.references {
                match &item.kind {
                    ReferenceKind::Bookmark(name) if cut.holds(&item.bytes) => {
                        self.names.insert(name);
                    }
                    ReferenceKind::Hyperlink(target) if !cut.span(&item.bytes).is_empty() => {
                        if let Some(name) = target.strip_prefix('#') {
                            self.linked.insert(name.to_owned());
                        }
                    }
                    ReferenceKind::Field(field) if cut.holds(&item.bytes) => {
                        if let Some(FieldCode::Reference(name) | FieldCode::PageReference(name)) =
                            field.code()
                        {
                            self.linked.insert(name.to_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut named = Vec::new();
        for &key in self.selection.sections.keys() {
            for section in self.sections(key) {
                let parts = [&section.header, &section.footer];
                let variants = parts.into_iter().flat_map(|h| [&h.odd, &h.even, &h.first]);
                named.extend(variants.flatten().flatten().filter_map(header_reference));
            }
        }
        self.linked.extend(named.into_iter().map(str::to_owned));
        Ok(())
    }

    /// Records the link and says whether the live form has to go.
    fn drop_link(&mut self, object: Option<ObjectId>, kind: Kind) -> Result<bool> {
        let accepted = self.widened && accepts(&kind);
        self.found.push(DocumentDependency { object, kind });
        if !accepted && !self.flat {
            return Err(Error::Unrepresentable);
        }
        Ok(!accepted)
    }

    fn insert(&mut self, object: Object) -> Result<ObjectId> {
        let Some(cell) = self.cell else {
            return Ok(self.out.insert(object)?);
        };
        let end = self.out.story(cell)?.len();
        Ok(self.out.insert_in_cell(cell, end, object)?)
    }

    fn style(&mut self, id: StyleId) -> Result<StyleId> {
        let mut chain = Vec::new();
        let mut next = Some(id);
        while let Some(key) = next
            && !self.styles.contains_key(&key)
        {
            chain.push(key);
            next = self.model.style(key)?.parent;
        }
        for key in chain.into_iter().rev() {
            let mut style = self.model.style(key)?.clone();
            style.parent = style.parent.map(|p| self.styles[&p]);
            let new = match self.model.named_style(key)? {
                Some(name) => self.out.insert_named_style(name.clone(), style)?,
                None => self.out.insert_style(style)?,
            };
            self.styles.insert(key, new);
        }
        Ok(self.styles[&id])
    }

    // From the owner of the pages back to the first section, for inherited headers.
    fn sections(&self, owner: Option<ObjectId>) -> Vec<&'a Section> {
        let mut out = Vec::new();
        let Some(owner) = owner else { return out };
        for &id in self.model.order() {
            if let Ok(props) = self.model.paragraph_properties(id)
                && let Some(section) = props.section.as_deref()
            {
                out.push(section);
            }
            if id == owner {
                break;
            }
        }
        out.reverse();
        out
    }

    fn owner(&self, object: ObjectId) -> Option<ObjectId> {
        let mut owner = None;
        for &id in self.model.order() {
            if let Ok(props) = self.model.paragraph_properties(id)
                && props.section.is_some()
            {
                owner = Some(id);
            }
            if id == object {
                break;
            }
        }
        owner
    }

    fn header(
        &mut self,
        owner: Option<ObjectId>,
        pages: SectionPages,
        part: impl Fn(&Section) -> &HeaderFooter,
    ) -> Result<HeaderFooter> {
        let chain = self.sections(owner);
        let find = |variant: fn(&HeaderFooter) -> &Option<Vec<HeaderRun>>| {
            chain.iter().find_map(|s| variant(part(s)).clone())
        };
        let mut odd = pages.odd.then(|| find(|h| &h.odd)).flatten();
        let mut even = pages.even.then(|| find(|h| &h.even)).flatten();
        let mut first = pages.first.then(|| find(|h| &h.first)).flatten();
        let inherits = |variant: fn(&HeaderFooter) -> &Option<Vec<HeaderRun>>| {
            self.out.order().iter().any(|&id| {
                let props = self.out.paragraph_properties(id).ok();
                let section = props.and_then(|props| props.section.as_deref());
                section.is_some_and(|section| variant(part(section)).is_some())
            })
        };
        let inherited = [
            inherits(|h| &h.odd),
            inherits(|h| &h.even) && pages.even && pages.odd,
            inherits(|h| &h.first) && pages.first,
        ];
        // Page parity can change in the copy, so a single variant serves every page.
        if pages.even && !pages.odd {
            odd = even.take();
        }
        for runs in [&mut odd, &mut even, &mut first].into_iter().flatten() {
            for run in runs {
                if let Some(name) = header_reference(run).map(str::to_owned)
                    && !self.names.contains(name.as_str())
                    && self.drop_link(owner, Bookmark(name))?
                {
                    match run {
                        HeaderRun::Field(Field::Stored { result, .. }) => {
                            *run = HeaderRun::Text(std::mem::take(result));
                        }
                        _ => return Err(Error::Unrepresentable),
                    }
                }
            }
        }
        // An earlier section of the copy must not lend its header to a page that had none.
        for (runs, inherited) in [&mut odd, &mut even, &mut first].into_iter().zip(inherited) {
            if inherited {
                runs.get_or_insert_default();
            }
        }
        Ok(HeaderFooter { odd, even, first })
    }

    /// The section to open before this part, and whether a page break replaces a gap.
    fn open(&mut self, part: &DocumentPart) -> Result<(Option<Box<Section>>, bool)> {
        let owner = self.owner(part.object);
        let initial = self.section.is_none();
        if self.section == Some(owner) {
            if part.after_gap {
                self.omitted
                    .push(DocumentOmission::PageNumbers(part.object));
            }
            return Ok((None, part.after_gap));
        }
        self.section = Some(owner);
        let Some(source) = self.sections(owner).first().copied() else {
            let number = self.selection.sections.get(&owner).map_or(1, |p| p.number);
            if initial && number != 1 {
                let section = Section {
                    number_start: Some(number),
                    ..Section::default()
                };
                return Ok((Some(Box::new(section)), false));
            }
            return Ok((None, part.after_gap));
        };
        // A section that starts in the middle of a page owns no page of its own.
        let pages = self.selection.sections.get(&owner).copied();
        let mut section = source.clone();
        let shown = pages.unwrap_or(SectionPages {
            odd: true,
            even: source.different_even,
            first: source.different_first,
            number: 0,
        });
        section.header = self.header(owner, shown, |s| &s.header)?;
        section.footer = self.header(owner, shown, |s| &s.footer)?;
        section.different_first = shown.first;
        section.different_even = shown.even && shown.odd;
        if let Some(pages) = pages
            && (initial && pages.number != 1 || part.after_gap)
        {
            section.number_start = Some(pages.number);
        }
        if part.after_gap && section.start == SectionBreak::Continuous {
            section.start = SectionBreak::NextPage;
        }
        Ok((Some(Box::new(section)), false))
    }

    fn part(&mut self, part: &DocumentPart) -> Result<()> {
        let (section, gap) = self.open(part)?;
        if let DocumentContent::Paragraph(bytes) = &part.content {
            return self.paragraph(part, bytes, section, gap);
        }
        // Only a paragraph can open a section or a page.
        if section.is_some() || gap {
            let id = self.out.insert(Object::Paragraph(String::new()))?;
            self.out.set_paragraph_properties(
                id,
                ParagraphProperties {
                    section,
                    flow: ParagraphFlow {
                        page_break_before: gap.then_some(true),
                        ..ParagraphFlow::default()
                    },
                    ..ParagraphProperties::default()
                },
            )?;
        }
        match &part.content {
            DocumentContent::Rows { rows, split } => self.table(part.object, rows, split),
            _ => self.whole(part.object),
        }
    }

    fn list(
        &mut self,
        id: ObjectId,
        continued: bool,
        flow: &mut ParagraphFlow,
        prefix: &mut String,
    ) -> Result<()> {
        let resolved = self.model.resolved_paragraph(id)?.1;
        let Some(list) = resolved.numbering else {
            return Ok(());
        };
        let level = &list.levels[usize::from(list.level)];
        let plain = |flow: &mut ParagraphFlow| {
            flow.numbering = None;
            flow.suppress_numbering = true;
            flow.start = Some(resolved.start.or(level.indent).unwrap_or_default());
        };
        if continued {
            plain(flow);
            flow.first_line = Some(0);
            return Ok(());
        }
        let (label, counters) = self
            .selection
            .labels
            .get(&id)
            .cloned()
            .ok_or(Error::InvalidRange)?;
        let key = (list.instance.clone(), list.levels.to_vec());
        let state = self.counts.entry(key).or_default();
        let mut budget = crate::MAX_EXPANDED_BYTES;
        let restarted = Numbering {
            restart: counters[usize::from(list.level)],
            ..list.clone()
        };
        for item in [&list, &restarted] {
            let mut next = *state;
            if item.next_label(&mut next, &mut budget)? == label {
                *state = next;
                if std::ptr::eq(item, &restarted) {
                    flow.numbering = Some(item.clone());
                }
                return Ok(());
            }
        }
        if self.drop_link(Some(id), ListNumber)? {
            plain(flow);
            flow.first_line = Some(resolved.first_line.or(level.first_line).unwrap_or_default());
            prefix.push_str(&label);
            prefix.push('\t');
        }
        Ok(())
    }

    fn references(&mut self, id: ObjectId, cut: &Cut, shift: usize) -> Result<Vec<TextReference>> {
        let mut out = Vec::new();
        for (index, item) in self
            .model
            .paragraph_properties(id)?
            .references
            .iter()
            .enumerate()
        {
            let bytes = cut.span(&item.bytes);
            let whole = cut.holds(&item.bytes);
            if bytes.is_empty() && !whole {
                continue;
            }
            let keep = match &item.kind {
                ReferenceKind::Bookmark(name) => {
                    let used = whole && self.linked.contains(name);
                    if !used {
                        self.omitted.push(DocumentOmission::Bookmark {
                            object: id,
                            name: name.clone(),
                        });
                    }
                    used
                }
                ReferenceKind::Hyperlink(target) => match target.strip_prefix('#') {
                    Some(name) if self.names.contains(name) => true,
                    Some(name) => !self.drop_link(Some(id), Bookmark(name.to_owned()))?,
                    None => !self.drop_link(Some(id), ExternalLink(target.clone()))?,
                },
                ReferenceKind::IndexEntry(_) => {
                    self.omitted.push(DocumentOmission::IndexEntry(id));
                    false
                }
                ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_) => {
                    self.selection
                        .notes
                        .iter()
                        .any(|n| n.paragraph == id && n.index == index && n.complete)
                        || !self.drop_link(Some(id), Note(index))?
                }
                ReferenceKind::Field(field) => match field.code() {
                    Some(FieldCode::Page | FieldCode::NumPages | FieldCode::SectionPages)
                        if whole =>
                    {
                        true
                    }
                    Some(FieldCode::Reference(name) | FieldCode::PageReference(name)) if whole => {
                        self.names.contains(name)
                            || !self.drop_link(Some(id), Bookmark(name.to_owned()))?
                    }
                    _ => !self.drop_link(Some(id), Kind::Field(item.bytes.clone()))?,
                },
                ReferenceKind::Kept(_) => {
                    !self.drop_link(Some(id), Kind::Field(item.bytes.clone()))?
                }
            };
            if keep {
                if let ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) = &item.kind {
                    for paragraph in &note.format.paragraphs {
                        if let Some(style) = self.model.note_style(paragraph) {
                            self.style(style)?;
                        }
                    }
                }
                out.push(TextReference {
                    bytes: bytes.start + shift..bytes.end + shift,
                    kind: item.kind.clone(),
                });
            }
        }
        Ok(out)
    }

    fn paragraph(
        &mut self,
        part: &DocumentPart,
        bytes: &Range<usize>,
        section: Option<Box<Section>>,
        gap: bool,
    ) -> Result<()> {
        let id = part.object;
        let model = self.model;
        let Object::Paragraph(source) = model.object(id)? else {
            return Err(Error::InvalidRange);
        };
        let props = model.paragraph_properties(id)?;
        let cut = self.cut(part)?.ok_or(Error::InvalidRange)?;
        if cut.len() != bytes.len() {
            self.omitted.push(DocumentOmission::HiddenText(id));
        }
        if !model.revisions(id)?.is_empty() {
            self.omitted.push(DocumentOmission::Revisions(id));
        }
        if !props.controls.is_empty() {
            self.omitted.push(DocumentOmission::ContentControls(id));
        }
        let mut flow = props.flow.clone();
        let mut value = String::new();
        self.list(id, bytes.start > 0, &mut flow, &mut value)?;
        if gap {
            flow.page_break_before = Some(true);
        } else if bytes.start > 0 {
            flow.page_break_before = Some(false);
        }
        let shift = value.len();
        value.push_str(&cut.text(source));
        let new = self.insert(Object::Paragraph(value))?;
        self.out
            .set_paragraph_format(new, model.paragraph_format(id)?)?;
        if let Some(style) = model.object_style(id)? {
            let style = self.style(style)?;
            self.out.set_style(new, Some(style))?;
        }
        let moved = |r: Range<usize>| r.start + shift..r.end + shift;
        let formats: Vec<_> = model
            .text_formats(id)?
            .iter()
            .map(|run| TextFormat {
                bytes: moved(cut.span(&run.bytes)),
                format: run.format.clone(),
            })
            .filter(|run| !run.bytes.is_empty())
            .collect();
        self.out.record_text_formats(new, &formats)?;
        let mut characters = Vec::new();
        for run in &props.characters {
            let bytes = moved(cut.span(&run.bytes));
            if !bytes.is_empty() {
                characters.push(CharacterStyle {
                    bytes,
                    style: self.style(run.style)?,
                });
            }
        }
        let breaks = props
            .breaks
            .iter()
            .filter(|(at, _)| cut.holds(&(*at..*at + 1)))
            .map(|&(at, kind)| (cut.map(at) + shift, kind))
            .collect();
        let references = self.references(id, &cut, shift)?;
        self.out.set_paragraph_properties(
            new,
            ParagraphProperties {
                mark: props.mark.clone(),
                flow,
                section,
                breaks,
                controls: Vec::new(),
                references,
                continues_contents: false,
                characters,
            },
        )?;
        for child in model.dependents(id)? {
            if let Some((_, at)) = model.picture_anchor(child)?
                && cut.holds(&(at..at))
                && !self.parts.iter().any(|p| p.object == child)
            {
                self.omitted.push(DocumentOmission::Picture(child));
            }
        }
        self.placed.entry(id).or_default().push((new, cut));
        Ok(())
    }

    fn table(&mut self, id: ObjectId, rows: &[u32], split: &[SplitCell]) -> Result<()> {
        let Object::Table(source) = self.model.object(id)? else {
            return Err(Error::InvalidRange);
        };
        let place = |row: u32| rows.binary_search(&row).ok().map(|i| i as u32);
        let mut out = Table::new(rows.len() as u32, source.columns())?;
        let empty = TableLayout::default();
        let layout = source.document_layout().unwrap_or(&empty);
        let mut cells = BTreeMap::new();
        let mut stories = Vec::new();
        let mut hidden = false;
        let styled = layout.cells.keys().map(|&at| (at, None));
        let filled = source.cells().map(|(at, cell)| (at, Some(cell)));
        let mut anchors: BTreeMap<_, Option<&Cell>> = styled.collect();
        anchors.extend(filled);
        for ((row, column), cell) in anchors {
            let blank = Cell::default();
            let cell = cell.unwrap_or(&blank);
            let covered: Vec<_> = (row..row + cell.row_span).filter_map(place).collect();
            let Some(&top) = covered.first() else {
                continue;
            };
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let mut bytes = Some(0..cell.text.len());
            let mut cut_short = covered.len() != cell.row_span as usize;
            if let Some(part) = split.iter().find(|s| s.cell == at) {
                cut_short = true;
                bytes.clone_from(&part.bytes);
            }
            let mut style = layout.cells.get(&(row, column)).cloned();
            if cut_short {
                self.drop_link(Some(id), SplitCell(at))?;
                if let Some(style) = &mut style {
                    style.nested.clear();
                }
            }
            if let Some(style) = style.as_mut().filter(|style| !style.story.is_empty()) {
                style.story.clear();
                stories.push(((top, column), shown(self.model, at, split)?));
                bytes = Some(0..0);
            }
            let secret = !cell.text.is_empty() && {
                let formats = self.model.layout_formats(EditTarget::Cell(at))?;
                formats.iter().any(|r| r.format.hidden == Some(true))
            };
            let text = if secret && !self.options.hidden {
                hidden = true;
                String::new()
            } else {
                let bytes = bytes.ok_or(Error::Unrepresentable)?;
                cell.text.get(bytes).ok_or(Error::InvalidRange)?.to_owned()
            };
            let value = Cell {
                text,
                row_span: covered.len() as u32,
                column_span: cell.column_span,
                style: cell.style.map(|s| self.style(s)).transpose()?,
            };
            if value != Cell::default() {
                out.set(top, column, value)?;
            }
            if let Some(style) = style {
                cells.insert((top, column), style);
            }
        }
        if hidden {
            self.omitted.push(DocumentOmission::HiddenText(id));
        }
        if source.document_layout().is_some() {
            out.set_document_layout(TableLayout {
                header_rows: rows
                    .iter()
                    .enumerate()
                    .take_while(|&(i, &r)| r < layout.header_rows && i as u32 == r)
                    .count() as u32,
                rows: layout
                    .rows
                    .iter()
                    .filter_map(|(&r, value)| Some((place(r)?, *value)))
                    .collect(),
                cells,
                ..layout.clone()
            })?;
        }
        let new = self.insert(Object::Table(out))?;
        let outer = self.cell;
        for ((row, column), blocks) in stories {
            let cell = CellAddress {
                table: new,
                row,
                column,
            };
            self.cell = Some(cell);
            for part in &blocks {
                match &part.content {
                    DocumentContent::Paragraph(bytes) => {
                        self.paragraph(part, bytes, None, false)?
                    }
                    DocumentContent::Rows { rows, split } => {
                        self.table(part.object, rows, split)?;
                    }
                    DocumentContent::Whole => self.whole(part.object)?,
                }
            }
            let last = self.out.story(cell)?.last().copied();
            let open = match last {
                Some(id) => matches!(self.out.object(id)?, Object::Table(_)),
                None => true,
            };
            if open {
                self.insert(Object::Paragraph(String::new()))?;
            }
        }
        self.cell = outer;
        // The copy has no table styles.
        self.out.settle_cells(new)?;
        Ok(())
    }

    fn whole(&mut self, id: ObjectId) -> Result<()> {
        let model = self.model;
        let Some(image) = picture(model, id)? else {
            if matches!(model.object(id)?, Object::Equation(_)) {
                let new = self.insert(model.object(id)?.clone())?;
                if let Some((owner, at)) = model.picture_anchor(id)?
                    && let Some((target, cut)) = self
                        .placed
                        .get(&owner)
                        .and_then(|copies| copies.iter().find(|(_, cut)| cut.holds(&(at..at))))
                {
                    let (target, at) = (*target, cut.map(at));
                    self.out.set_picture_anchor(new, target, at)?;
                }
            } else {
                self.drop_link(Some(id), Unsupported)?;
            }
            return Ok(());
        };
        let Object::Drawing(drawing) = model.object(id)? else {
            return Err(Error::InvalidRange);
        };
        let clipped = model.drawing_style(id)?.is_some_and(|s| s.clip.is_some());
        let mut drawing = drawing.clone();
        if (clipped || image.crop != eoc_model::Crop::default() || !images::clean(image)?)
            && self.drop_link(Some(id), OriginalImage)?
        {
            // A path clip keeps hidden pixels in the rectangle around it.
            if clipped {
                return Err(Error::Unrepresentable);
            }
            drawing = Drawing {
                shape: Shape::Picture(flat::picture(image)?),
                ..drawing
            };
        }
        let new = self.insert(Object::Drawing(drawing))?;
        if let Some(style) = model.drawing_style(id)? {
            self.out.set_drawing_style(new, style.clone())?;
        }
        let anchor = model.picture_anchor(id)?;
        let place = anchor.and_then(|(owner, at)| {
            let (target, cut) = self
                .placed
                .get(&owner)?
                .iter()
                .find(|(_, cut)| cut.holds(&(at..at)))?;
            Some((*target, cut.map(at)))
        });
        if let (Some((owner, _)), None) = (anchor, place) {
            self.drop_link(Some(id), PictureAnchor(owner))?;
            self.out.set_picture_layout(
                new,
                PictureLayout {
                    wrap: WrapMode::Inline,
                    ..PictureLayout::default()
                },
            )?;
            return Ok(());
        }
        if let Some((target, at)) = place {
            self.out.set_picture_anchor(new, target, at)?;
        }
        if let Some(layout) = model.picture_layout(id)? {
            self.out.set_picture_layout(new, layout.clone())?;
        }
        if let Some(layer) = model.picture_layer(id)? {
            self.out.set_picture_layer(new, layer)?;
        }
        Ok(())
    }

    // Printed on a selected page although the text it belongs to is elsewhere.
    fn loose_notes(&mut self) -> Result<()> {
        for note in &self.selection.notes {
            let references = &self.model.paragraph_properties(note.paragraph)?.references;
            let mark = references.get(note.index).ok_or(Error::InvalidRange)?;
            let anchored = self
                .placed
                .get(&note.paragraph)
                .is_some_and(|parts| parts.iter().any(|(_, cut)| cut.holds(&mark.bytes)));
            if !anchored {
                self.drop_link(Some(note.paragraph), NoteReference(note.index))?;
                self.out.insert(Object::Paragraph(note.text.clone()))?;
            }
        }
        Ok(())
    }

    fn comments(&mut self) -> Result<()> {
        for (key, paragraph, bytes) in commented(self.model) {
            let Some(parts) = self.placed.get(&paragraph) else {
                continue;
            };
            let place = parts
                .iter()
                .find(|(_, cut)| cut.holds(&bytes) && !bytes.is_empty())
                .map(|(id, cut)| (*id, cut));
            let touched = parts.iter().any(|(_, cut)| !cut.span(&bytes).is_empty());
            let Some((target, cut)) = place.filter(|_| self.options.comments) else {
                if touched {
                    self.omitted.push(DocumentOmission::Comment(key));
                }
                continue;
            };
            let Object::Paragraph(text) = self.out.object(target)? else {
                return Err(Error::InvalidRange);
            };
            let shift = text.len() - cut.len();
            let at = cut.span(&bytes);
            self.out.record_comment(
                Comment {
                    target: CommentTarget::Text {
                        paragraph: target,
                        bytes: at.start + shift..at.end + shift,
                    },
                    ..self.model.comment(key)?.clone()
                },
                self.model.comment_thread(key)?.clone(),
            )?;
        }
        Ok(())
    }
}

fn header_reference(run: &HeaderRun) -> Option<&str> {
    match run {
        HeaderRun::Field(Field::Reference(name)) => Some(name),
        HeaderRun::Field(Field::Stored { field, .. }) if !field.locked => match field.code() {
            Some(FieldCode::Reference(name)) => Some(name),
            _ => None,
        },
        _ => None,
    }
}
