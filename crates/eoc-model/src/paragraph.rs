mod decoration;
mod frame;
mod indents;

use std::ops::Range;
use std::sync::Arc;

use crate::{
    Alignment, Format, Model, ModelError, NumberFormat, Object, ObjectId, StyleId, Transaction,
    format_number,
};

pub use decoration::*;
pub use frame::*;
pub use indents::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSpacing {
    Auto(u32),
    AtLeast(u32),
    Exact(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAlignment {
    Start,
    Center,
    End,
    Decimal,
    Bar,
    Clear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabLeader {
    #[default]
    None,
    Dots,
    Dashes,
    Line,
    Heavy,
    MiddleDot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabStop {
    pub position: i32,
    pub alignment: TabAlignment,
    pub leader: TabLeader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Marker {
    Bullet,
    Number(NumberFormat),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ListSuffix {
    #[default]
    Tab,
    Space,
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListLevel {
    pub marker: Marker,
    pub pattern: String,
    pub start: u32,
    /// One-based ancestor level, zero disables automatic restart.
    pub restart_after: Option<u8>,
    pub suffix: ListSuffix,
    pub alignment: Option<Alignment>,
    pub tab: Option<i32>,
    pub format: Format,
    /// Nothing when the level leaves the indent to the style of the paragraph.
    pub indent: Option<i32>,
    pub first_line: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbering {
    pub instance: String,
    pub levels: Arc<[ListLevel]>,
    pub level: u8,
    pub restart: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Page,
    Column,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParagraphFlow {
    pub start: Option<i32>,
    pub end: Option<i32>,
    pub first_line: Option<i32>,
    /// Take the place of the distances in twips where they are not zero.
    pub character_indents: CharacterIndents,
    pub before: Option<u32>,
    pub after: Option<u32>,
    pub before_lines: Option<i32>,
    pub after_lines: Option<i32>,
    pub before_auto: Option<bool>,
    pub after_auto: Option<bool>,
    pub contextual_spacing: Option<bool>,
    pub snap_to_grid: Option<bool>,
    pub kinsoku: Option<bool>,
    pub word_wrap: Option<bool>,
    pub overflow_punct: Option<bool>,
    pub top_line_punct: Option<bool>,
    pub auto_space_de: Option<bool>,
    pub auto_space_dn: Option<bool>,
    pub bidi: Option<bool>,
    pub adjust_right_indent: Option<bool>,
    pub suppress_auto_hyphens: Option<bool>,
    /// Leaves the lines out of the count of `LineNumbers`.
    pub suppress_line_numbers: Option<bool>,
    /// Automatic line spacing uses 240ths of a line. Other distances are twips.
    pub line: Option<LineSpacing>,
    pub tabs: Vec<TabStop>,
    pub numbering: Option<Numbering>,
    pub suppress_numbering: bool,
    pub page_break_before: Option<bool>,
    pub column_break_before: Option<bool>,
    pub keep_next: Option<bool>,
    pub keep_lines: Option<bool>,
    pub widow_control: Option<bool>,
    pub borders: Option<Arc<ParagraphBorders>>,
    pub shading: Option<Shading>,
    pub frame: Option<Arc<TextFrame>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SectionBreak {
    #[default]
    NextPage,
    Continuous,
    OddPage,
    EvenPage,
    NextColumn,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    pub width: u32,
    pub gap_after: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub orientation: Orientation,
    pub top: i32,
    pub bottom: i32,
    pub left: u32,
    pub right: u32,
    pub header: u32,
    pub footer: u32,
    pub gutter: u32,
    pub mirror: bool,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            width: 11906,
            height: 16838,
            orientation: Orientation::Portrait,
            top: 1440,
            bottom: 1440,
            left: 1440,
            right: 1440,
            header: 720,
            footer: 720,
            gutter: 0,
            mirror: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Page,
    NumPages,
    SectionPages,
    Date,
    Reference(String),
    /// Preserve the source instruction and result independently of the calculated page text.
    Stored {
        field: crate::BodyField,
        result: String,
        complex: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderRun {
    Text(String),
    Field(Field),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderFooter {
    /// None links to the previous section. An empty run list explicitly unlinks.
    pub odd: Option<Vec<HeaderRun>>,
    pub even: Option<Vec<HeaderRun>>,
    pub first: Option<Vec<HeaderRun>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentGrid {
    pub kind: Option<GridKind>,
    pub line_pitch: Option<i32>,
    pub char_space: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridKind {
    Default,
    Lines,
    LinesAndChars,
    SnapToChars,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageAlignment {
    #[default]
    Top,
    Center,
    Bottom,
    Justify,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub vertical_alignment: PageAlignment,
    pub notes: crate::NoteSettings,
    pub grid: Option<DocumentGrid>,
    pub start: SectionBreak,
    pub page: Page,
    pub columns: Vec<Column>,
    pub separator: bool,
    pub different_first: bool,
    pub different_even: bool,
    pub header: HeaderFooter,
    pub footer: HeaderFooter,
    pub number_format: NumberFormat,
    pub number_start: Option<u32>,
    pub borders: Option<PageBorders>,
    pub line_numbers: Option<LineNumbers>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentControl {
    pub tag: String,
    pub alias: Option<String>,
    pub bytes: Range<usize>,
    pub lock_content: bool,
    pub lock_control: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterStyle {
    pub bytes: Range<usize>,
    pub style: StyleId,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParagraphProperties {
    pub mark: Format,
    pub flow: ParagraphFlow,
    /// Section attributes belong to the first paragraph in that section.
    pub section: Option<Box<Section>>,
    pub breaks: Vec<(usize, Break)>,
    pub controls: Vec<ContentControl>,
    pub references: Vec<crate::TextReference>,
    /// Holds further entries of the contents list that the previous paragraph belongs to.
    pub continues_contents: bool,
    pub characters: Vec<CharacterStyle>,
}

impl ParagraphFlow {
    pub fn validate(&self) -> Result<(), ModelError> {
        if (self.page_break_before == Some(true) && self.column_break_before == Some(true))
            || matches!(
                self.line,
                Some(LineSpacing::Exact(0) | LineSpacing::Auto(0))
            )
            || self
                .tabs
                .windows(2)
                .any(|pair| pair[0].position >= pair[1].position)
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(number) = &self.numbering {
            if self.suppress_numbering
                || number.instance.trim().is_empty()
                || number.levels.len() > 9
                || usize::from(number.level) >= number.levels.len()
            {
                return Err(ModelError::InvalidLocation);
            }
            for (index, level) in number.levels.iter().enumerate() {
                if level
                    .restart_after
                    .is_some_and(|at| usize::from(at) > index)
                {
                    return Err(ModelError::InvalidLocation);
                }
            }
        }
        Ok(())
    }
}

impl Page {
    pub fn content_size(&self) -> Result<(u32, u32), ModelError> {
        let width = self
            .width
            .checked_sub(self.left)
            .and_then(|w| w.checked_sub(self.right))
            .and_then(|w| w.checked_sub(self.gutter));
        let height = self
            .height
            .checked_sub(self.top.unsigned_abs())
            .and_then(|h| h.checked_sub(self.bottom.unsigned_abs()));
        match (width, height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Ok((w, h)),
            _ => Err(ModelError::InvalidLocation),
        }
    }
}

impl Section {
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.line_numbers.is_some_and(|numbers| numbers.every == 0) {
            return Err(ModelError::InvalidLocation);
        }
        let (width, _) = self.page.content_size()?;
        let mut free = width;
        for (i, c) in self.columns.iter().enumerate() {
            if c.width == 0 {
                return Err(ModelError::InvalidLocation);
            }
            let gap = if i + 1 == self.columns.len() {
                0
            } else {
                c.gap_after
            };
            free = free
                .checked_sub(c.width)
                .and_then(|n| n.checked_sub(gap))
                .ok_or(ModelError::InvalidLocation)?;
        }
        for part in [&self.header, &self.footer] {
            for run in [&part.first, &part.even, &part.odd]
                .into_iter()
                .flatten()
                .flatten()
            {
                match run {
                    HeaderRun::Field(Field::Reference(name)) if name.trim().is_empty() => {
                        return Err(ModelError::InvalidLocation);
                    }
                    HeaderRun::Field(Field::Stored { field, .. })
                        if !field.instruction.trim().eq_ignore_ascii_case("DATE")
                            && !matches!(
                                field.code(),
                                Some(
                                    crate::FieldCode::Page
                                        | crate::FieldCode::NumPages
                                        | crate::FieldCode::SectionPages
                                        | crate::FieldCode::Reference(_)
                                )
                            ) =>
                    {
                        return Err(ModelError::InvalidLocation);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

impl ParagraphProperties {
    fn validate(&self, model: &Model, text: &str) -> Result<(), ModelError> {
        self.flow.validate()?;
        crate::reference::validate(&self.references, text)?;
        if let Some(section) = &self.section {
            section.validate()?;
        }
        let mut end = 0;
        for span in &self.characters {
            if span.bytes.start < end
                || span.bytes.is_empty()
                || text.get(span.bytes.clone()).is_none()
            {
                return Err(ModelError::InvalidLocation);
            }
            if model
                .named_style(span.style)?
                .is_some_and(|n| n.kind != crate::StyleKind::Character)
            {
                return Err(ModelError::InvalidLocation);
            }
            end = span.bytes.end;
        }
        end = 0;
        for control in &self.controls {
            if control.bytes.start < end || text.get(control.bytes.clone()).is_none() {
                return Err(ModelError::InvalidLocation);
            }
            end = control.bytes.end;
        }
        if self
            .breaks
            .iter()
            .any(|(byte, _)| text.as_bytes().get(*byte) != Some(&b'\n'))
            || self.breaks.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    pub(super) fn check_content(
        &self,
        id: ObjectId,
        bytes: &Range<usize>,
    ) -> Result<(), ModelError> {
        let start = self
            .controls
            .partition_point(|c| c.bytes.end <= bytes.start);
        if self.controls[start..]
            .iter()
            .take_while(|c| c.bytes.start < bytes.end)
            .any(|c| c.lock_content && !c.bytes.is_empty())
        {
            return Err(locked(id));
        }
        Ok(())
    }

    pub(super) fn locked(&self, id: ObjectId) -> Result<(), ModelError> {
        if self
            .controls
            .iter()
            .any(|c| c.lock_control || c.lock_content)
        {
            return Err(locked(id));
        }
        Ok(())
    }
}

fn locked(id: ObjectId) -> ModelError {
    ModelError::Restricted {
        object: Some(id),
        level: crate::Capability::Preserve,
        reason: crate::DiagnosticKind::ProtectedRegion,
    }
}

impl Model {
    pub fn paragraph_properties(&self, id: ObjectId) -> Result<&ParagraphProperties, ModelError> {
        static EMPTY: std::sync::LazyLock<ParagraphProperties> =
            std::sync::LazyLock::new(ParagraphProperties::default);
        let entry = self.entry(id)?;
        if !matches!(entry.object.as_ref(), Object::Paragraph(_)) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(entry.properties.as_deref().unwrap_or(&EMPTY))
    }

    pub fn set_paragraph_properties(
        &mut self,
        id: ObjectId,
        properties: ParagraphProperties,
    ) -> Result<(), ModelError> {
        let Object::Paragraph(text) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        properties.validate(self, text)?;
        // Sections divide the body only.
        if properties.section.is_some() && self.story_of(id).is_some() {
            return Err(ModelError::InvalidLocation);
        }
        let old = self.paragraph_properties(id)?;
        if old == &properties {
            return Ok(());
        }
        if old.characters != properties.characters
            || old.breaks != properties.breaks
            || old.references != properties.references
        {
            for control in old
                .controls
                .iter()
                .filter(|c| c.lock_content && !c.bytes.is_empty())
            {
                let bytes = &control.bytes;
                let inside = |props: &ParagraphProperties| {
                    let first = props
                        .characters
                        .partition_point(|s| s.bytes.end <= bytes.start);
                    props.characters[first..]
                        .iter()
                        .take_while(|s| s.bytes.start < bytes.end)
                        .map(|s| {
                            (
                                s.bytes.start.max(bytes.start)..s.bytes.end.min(bytes.end),
                                s.style,
                            )
                        })
                        .collect::<Vec<_>>()
                };
                let breaks = |props: &ParagraphProperties| {
                    let first = props.breaks.partition_point(|(at, _)| *at < bytes.start);
                    props.breaks[first..]
                        .iter()
                        .take_while(|(at, _)| *at < bytes.end)
                        .copied()
                        .collect::<Vec<_>>()
                };
                let references = |props: &ParagraphProperties| {
                    props
                        .references
                        .iter()
                        .filter(|r| {
                            r.bytes.start < bytes.end
                                && (r.bytes.end > bytes.start || r.bytes.start == bytes.start)
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                };
                if inside(old) != inside(&properties)
                    || breaks(old) != breaks(&properties)
                    || references(old) != references(&properties)
                {
                    return Err(locked(id));
                }
            }
        }
        if old.controls != properties.controls {
            let mut remaining = properties.controls.iter();
            for control in &old.controls {
                if (control.lock_control || control.lock_content)
                    && !remaining.any(|after| after == control)
                {
                    return Err(locked(id));
                }
            }
        }
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        entry.properties =
            (properties != ParagraphProperties::default()).then(|| Arc::new(properties));
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_paragraph_properties(
        &mut self,
        id: ObjectId,
        properties: ParagraphProperties,
    ) -> Result<(), ModelError> {
        self.0.check_edit_target(crate::EditTarget::Object(id))?;
        let old = &self.0.paragraph_properties(id)?.references;
        let kept = |references: &[crate::TextReference]| -> Vec<_> {
            let kinds = references.iter().map(|r| &r.kind);
            kinds
                .filter(|kind| matches!(kind, crate::ReferenceKind::Kept(_)))
                .cloned()
                .collect()
        };
        if kept(old) != kept(&properties.references) {
            return Err(crate::reference::kept(id));
        }
        let known = |new: &crate::TextReference| old.iter().any(|r| r.kind == new.kind);
        if (properties.references.iter()).any(|new| new.is_opaque() && !known(new)) {
            return Err(ModelError::InvalidLocation);
        }
        let old = &self.0.paragraph_properties(id)?.flow;
        let sides = |flow: &ParagraphFlow| (flow.start, flow.end, flow.first_line);
        let mut properties = properties;
        if sides(old) != sides(&properties.flow) {
            let inherited = match self.0.object_style(id)? {
                Some(style) => self.0.inherited_paragraph(style)?.1,
                None => ParagraphFlow::default(),
            };
            properties.flow.settle_indents(old, &inherited);
        }
        let shared = self
            .0
            .shared_switches(id, properties.section.as_deref_mut())?;
        let changed = self.0.changed_headers(id, properties.section.as_deref())?;
        self.0.set_paragraph_properties(id, properties)?;
        for key in changed {
            self.0.drop_running(key)?;
        }
        if let Some(switches) = shared {
            self.0.share_switches(id, switches)?;
        }
        Ok(())
    }
}

pub(super) fn rebase(
    id: ObjectId,
    old: &Option<Arc<ParagraphProperties>>,
    before: &str,
    after: &str,
    edits: &[(Range<usize>, &str)],
) -> Result<Option<Arc<ParagraphProperties>>, ModelError> {
    let Some(props) = old else { return Ok(None) };
    if props.characters.is_empty()
        && props.controls.is_empty()
        && props.breaks.is_empty()
        && props.references.is_empty()
    {
        return Ok(old.clone());
    }
    for (range, value) in edits {
        if &before[range.clone()] != *value {
            props.check_content(id, range)?;
            crate::reference::check_kept(&props.references, id, range)?;
        }
    }
    let mut next = (**props).clone();
    let mut edge = crate::runs::map_edges(edits, before);
    for span in &mut next.characters {
        let start = if span.bytes.start == 0 {
            0
        } else {
            edge(span.bytes.start)
        };
        span.bytes = start..edge(span.bytes.end);
    }
    for plain in crate::reference::plain(props, edits) {
        next.characters = (next.characters.iter())
            .flat_map(|span| {
                let (start, end) = (span.bytes.start, span.bytes.end);
                [start..end.min(plain.start), start.max(plain.end)..end].map(|bytes| {
                    CharacterStyle {
                        bytes,
                        style: span.style,
                    }
                })
            })
            .filter(|span| span.bytes.start < span.bytes.end)
            .collect();
    }
    next.characters.retain(|s| !s.bytes.is_empty());
    let mut changes = edits
        .iter()
        .filter(|(r, value)| &before[r.clone()] != *value)
        .peekable();
    let mut removed = 0;
    let mut inserted = 0;
    next.breaks.retain_mut(|(at, _)| {
        while let Some((r, value)) = changes.next_if(|(r, _)| r.end <= *at) {
            removed += r.len();
            inserted += value.len();
        }
        if changes.peek().is_some_and(|(r, _)| r.contains(at)) {
            return false;
        }
        *at = *at - removed + inserted;
        true
    });
    let mut edge = crate::runs::map_edges(edits, before);
    for (i, control) in next.controls.iter_mut().enumerate() {
        let bytes = control.bytes.clone();
        let start = if bytes.start == 0 && (i == 0 || !before.is_empty()) {
            0
        } else {
            edge(bytes.start)
        };
        let range = start..edge(bytes.end);
        if control.lock_content && before[bytes] != after[range.clone()] {
            return Err(locked(id));
        }
        control.bytes = range;
    }
    crate::reference::rebase(&mut next.references, &props.controls, before, edits);
    Ok((next != ParagraphProperties::default()).then(|| Arc::new(next)))
}

impl Numbering {
    pub fn next_label(
        &self,
        counts: &mut [Option<u32>; 9],
        budget: &mut usize,
    ) -> Result<String, ModelError> {
        let level = usize::from(self.level);
        if self.levels.len() > counts.len() {
            return Err(ModelError::InvalidLocation);
        }
        let rule = self.levels.get(level).ok_or(ModelError::InvalidLocation)?;
        counts[level] = Some(match (self.restart, counts[level]) {
            (Some(value), _) => value,
            (None, None) => rule.start,
            (None, Some(n)) => n.checked_add(1).ok_or(ModelError::ResourceLimit)?,
        });
        for (i, child) in self.levels.iter().enumerate().skip(level + 1) {
            if child.restart_after.unwrap_or(i as u8) == self.level + 1 {
                counts[i] = None;
            }
        }
        let mut result = String::new();
        let mut append = |v: &str| -> Result<(), ModelError> {
            *budget = budget
                .checked_sub(v.len())
                .ok_or(ModelError::ResourceLimit)?;
            result
                .try_reserve(v.len())
                .map_err(|_| ModelError::ResourceLimit)?;
            result.push_str(v);
            Ok(())
        };
        if rule.marker == Marker::Bullet {
            append(&rule.pattern)?;
            return Ok(result);
        }
        let mut rest = rule.pattern.as_str();
        while let Some((prefix, tail)) = rest.split_once('%') {
            append(prefix)?;
            if let Some(&digit @ b'1'..=b'9') = tail.as_bytes().first() {
                let index = usize::from(digit - b'1');
                if index <= level {
                    let item = &self.levels[index];
                    match item.marker {
                        Marker::Bullet => append(&item.pattern)?,
                        Marker::Number(kind) => {
                            append(&format_number(kind, counts[index].unwrap_or(item.start))?)?
                        }
                    }
                }
                rest = &tail[1..];
            } else {
                append("%")?;
                rest = tail;
            }
        }
        append(rest)?;
        Ok(result)
    }
}
