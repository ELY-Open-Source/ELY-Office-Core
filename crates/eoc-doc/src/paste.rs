use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    CellAddress, Document, EditTarget, ListLevel, Model, ModelError, NamedStyle, Numbering, Object,
    ObjectId, ParagraphProperties, Place, Snapshot, Style, StyleId, StyleKind, Table, Transaction,
    Version,
};

mod body;
pub use body::{BodyPaste, paste_body};

/// The place this many blocks further in the same body or cell.
pub(crate) fn behind(place: Place, count: usize) -> Place {
    match place {
        Place::Body(index) => Place::Body(index + count),
        Place::Cell { cell, index } => Place::Cell {
            cell,
            index: index + count,
        },
        Place::ChartData(_) => place,
    }
}

/// Adds an object to the end of a table cell or of the body.
fn append(
    tx: &mut Transaction<'_>,
    cell: Option<CellAddress>,
    object: Object,
) -> Result<ObjectId, ModelError> {
    let Some(cell) = cell else {
        return tx.insert(object);
    };
    let end = tx.model().story(cell)?.len();
    tx.insert_in_cell(cell, end, object)
}

type ListKey = (String, Arc<[ListLevel]>);

#[derive(Default)]
struct Selection {
    styles: Vec<StyleId>,
    keys: BTreeSet<String>,
    names: BTreeSet<(StyleKind, String)>,
    lists: BTreeSet<String>,
}

impl Selection {
    fn read(source: &Model, ids: &[ObjectId]) -> Result<Self, ModelError> {
        let mut result = Self::default();
        let mut visited = BTreeSet::new();
        let mut pending: Vec<_> = ids.iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            source.check_edit_target(EditTarget::Object(id))?;
            match source.object(id)? {
                Object::Table(table) => {
                    result.table(source, id, table, &mut visited)?;
                    let blocks = table
                        .stories()
                        .rev()
                        .flat_map(|(_, story)| story.iter().rev());
                    pending.extend(blocks);
                    continue;
                }
                Object::Paragraph(_) => {}
                // Only the blocks of cells get here, since a paste selects text and tables.
                _ if source.cell_of(id).is_some() => {
                    if let Some(style) = source.object_style(id)? {
                        result.chain(source, style, &mut visited)?;
                    }
                    continue;
                }
                _ => return Err(ModelError::InvalidLocation),
            }
            let props = source.paragraph_properties(id)?;
            if let Some(list) = &props.flow.numbering {
                result.lists.insert(list.instance.clone());
            }
            let styles = source
                .object_style(id)?
                .into_iter()
                .chain(props.characters.iter().map(|c| c.style));
            for style in styles {
                result.chain(source, style, &mut visited)?;
            }
        }
        Ok(result)
    }

    fn table(
        &mut self,
        source: &Model,
        id: ObjectId,
        table: &Table,
        visited: &mut BTreeSet<StyleId>,
    ) -> Result<(), ModelError> {
        let cells = table.cells().filter_map(|(_, cell)| cell.style);
        for style in source.object_style(id)?.into_iter().chain(cells) {
            self.chain(source, style, visited)?;
        }
        Ok(())
    }

    /// Adds a style behind its ancestors.
    fn chain(
        &mut self,
        source: &Model,
        style: StyleId,
        visited: &mut BTreeSet<StyleId>,
    ) -> Result<(), ModelError> {
        let first = self.styles.len();
        let mut current = Some(style);
        while let Some(key) = current {
            if !visited.insert(key) {
                break;
            }
            if let Some(name) = source.named_style(key)? {
                self.keys.insert(name.key.clone());
                self.names.insert((name.kind, name.name.clone()));
                if let Some(list) = &name.flow.numbering {
                    self.lists.insert(list.instance.clone());
                }
            }
            self.styles.push(key);
            current = source.style(key)?.parent;
        }
        // Resolve deep ancestry without recursion, sharing parents across the selection.
        self.styles[first..].reverse();
        Ok(())
    }
}

fn candidates(base: &str) -> impl Iterator<Item = String> {
    std::iter::once(base.to_owned()).chain((2..=u32::MAX).map(move |n| format!("{base}_{n}")))
}

fn aliases(base: &str, name: &str) -> bool {
    name.strip_prefix(base)
        .and_then(|s| s.strip_prefix('_'))
        .is_some_and(|n| !n.starts_with('0') && n.parse::<u32>().is_ok_and(|i| i >= 2))
}

struct Transfer<'a> {
    source: &'a Model,
    local: bool,
    selected: Selection,
    styles: BTreeMap<StyleId, StyleId>,
    unnamed: BTreeMap<Option<StyleId>, Vec<StyleId>>,
    names: BTreeSet<(StyleKind, String)>,
    lists: BTreeMap<ListKey, String>,
    used: BTreeSet<String>,
}

impl<'a> Transfer<'a> {
    fn new(
        source: &'a Model,
        target: &Model,
        ids: &[ObjectId],
        local: bool,
    ) -> Result<Self, ModelError> {
        let selected = Selection::read(source, ids)?;
        let mut transfer = Self {
            source,
            local,
            selected,
            styles: BTreeMap::new(),
            unnamed: BTreeMap::new(),
            names: BTreeSet::new(),
            lists: BTreeMap::new(),
            used: BTreeSet::new(),
        };
        let remap_lists = !local && !transfer.selected.lists.is_empty();
        if remap_lists || !transfer.selected.styles.is_empty() {
            for id in target.style_ids() {
                if let Some(meta) = target.named_style(id)? {
                    transfer.names.insert((meta.kind, meta.name.clone()));
                    if remap_lists && let Some(list) = &meta.flow.numbering {
                        transfer.used.insert(list.instance.clone());
                    }
                } else {
                    transfer
                        .unnamed
                        .entry(target.style(id)?.parent)
                        .or_default()
                        .push(id);
                }
            }
        }
        if remap_lists {
            for id in target.walk() {
                if matches!(target.object(id)?, Object::Paragraph(_))
                    && let Some(list) = &target.paragraph_properties(id)?.flow.numbering
                {
                    transfer.used.insert(list.instance.clone());
                }
            }
        }
        Ok(transfer)
    }

    fn numbering(&mut self, list: &mut Numbering) -> Result<(), ModelError> {
        if self.local {
            return Ok(());
        }
        // Match the counter identity in list_labels, including different definitions with one name.
        let key = (list.instance.clone(), Arc::clone(&list.levels));
        if let Some(name) = self.lists.get(&key) {
            list.instance.clone_from(name);
            return Ok(());
        }
        let name = candidates(&list.instance)
            .find(|n| {
                !self.used.contains(n) && (*n == list.instance || !self.selected.lists.contains(n))
            })
            .ok_or(ModelError::ResourceLimit)?;
        self.used.insert(name.clone());
        self.lists.insert(key, name.clone());
        list.instance = name;
        Ok(())
    }

    fn remap(&self, id: StyleId) -> Result<StyleId, ModelError> {
        self.styles
            .get(&id)
            .copied()
            .ok_or(ModelError::MissingStyle(id))
    }

    fn theme(
        &self,
        target: &Model,
        name: &mut NamedStyle,
        style: &mut Style,
    ) -> Result<(), ModelError> {
        if let Some(slot) = name.theme_font {
            let value = self
                .source
                .theme()
                .ok_or(ModelError::InvalidLocation)?
                .font(slot);
            if target.theme().is_none_or(|theme| theme.font(slot) != value) {
                name.theme_font = None;
                style.format.font_family = Some(value.to_owned());
            }
        }
        if let Some(slot) = name.theme_color {
            let value = self
                .source
                .theme()
                .and_then(|t| t.colors.get(&slot))
                .ok_or(ModelError::InvalidLocation)?;
            if target.theme().and_then(|t| t.colors.get(&slot)) != Some(value) {
                name.theme_color = None;
                style.format.color_rgb = Some(*value);
            }
        }
        Ok(())
    }

    fn matches(
        &self,
        target: &Model,
        id: StyleId,
        name: &NamedStyle,
        style: &Style,
    ) -> Result<bool, ModelError> {
        if target.style(id)? != style {
            return Ok(false);
        }
        let Some(existing) = target.named_style(id)? else {
            return Ok(false);
        };
        if existing == name {
            return Ok(true);
        }
        // A prior paste can already have allocated a suffix for this key or display name.
        if existing.name != name.name
            && (!aliases(&name.name, &existing.name)
                || !self.names.contains(&(name.kind, name.name.clone()))
                || self
                    .selected
                    .names
                    .contains(&(name.kind, existing.name.clone())))
        {
            return Ok(false);
        }
        let mut canonical = existing.clone();
        canonical.key.clone_from(&name.key);
        canonical.name.clone_from(&name.name);
        canonical.next.clone_from(&name.next);
        Ok(&canonical == name)
    }

    fn named(
        &mut self,
        tx: &mut Transaction<'_>,
        mut name: NamedStyle,
        mut style: Style,
    ) -> Result<StyleId, ModelError> {
        if let Some(list) = &mut name.flow.numbering {
            self.numbering(list)?;
        }
        self.theme(tx.model(), &mut name, &mut style)?;
        let original = name.key.clone();
        for key in candidates(&original) {
            if key != original && self.selected.keys.contains(&key) {
                continue;
            }
            if let Some(existing) = tx.model().style_by_key(&key) {
                if self.matches(tx.model(), existing, &name, &style)? {
                    return Ok(existing);
                }
                continue;
            }
            let display = candidates(&name.name)
                .find(|s| {
                    let pair = (name.kind, s.clone());
                    !self.names.contains(&pair)
                        && (*s == name.name || !self.selected.names.contains(&pair))
                })
                .ok_or(ModelError::ResourceLimit)?;
            self.names.insert((name.kind, display.clone()));
            name.key = key;
            name.name = display;
            let next = name.next.take();
            name.next = next.filter(|key| tx.model().style_by_key(key).is_some());
            return tx.insert_named_style(name, style);
        }
        Err(ModelError::ResourceLimit)
    }

    fn unnamed(
        &mut self,
        tx: &mut Transaction<'_>,
        id: StyleId,
        style: Style,
    ) -> Result<StyleId, ModelError> {
        if self.local && tx.model().style(id).is_ok_and(|v| *v == style) {
            return Ok(id);
        }
        let candidates = self.unnamed.entry(style.parent).or_default();
        for &existing in candidates.iter() {
            if tx.model().style(existing)? == &style {
                return Ok(existing);
            }
        }
        let new = tx.insert_style(style)?;
        candidates.push(new);
        Ok(new)
    }

    fn import_styles(&mut self, tx: &mut Transaction<'_>) -> Result<(), ModelError> {
        for id in std::mem::take(&mut self.selected.styles) {
            let mut style = self.source.style(id)?.clone();
            style.parent = style.parent.map(|p| self.remap(p)).transpose()?;
            let target = if let Some(name) = self.source.named_style(id)? {
                self.named(tx, name.clone(), style)?
            } else {
                self.unnamed(tx, id, style)?
            };
            self.styles.insert(id, target);
        }
        Ok(())
    }

    fn insert(
        &mut self,
        tx: &mut Transaction<'_>,
        id: ObjectId,
        mut properties: ParagraphProperties,
        cell: Option<CellAddress>,
    ) -> Result<ObjectId, ModelError> {
        if let Some(list) = &mut properties.flow.numbering {
            self.numbering(list)?;
        }
        for span in &mut properties.characters {
            span.style = self.remap(span.style)?;
        }
        let new = append(tx, cell, self.source.object(id)?.clone())?;
        if let Some(style) = self.source.object_style(id)? {
            tx.set_style(new, Some(self.remap(style)?))?;
        }
        tx.set_paragraph_format(new, self.source.paragraph_format(id)?)?;
        let direct = self.source.text_formats(id)?;
        if !direct.is_empty() {
            tx.record_text_formats(new, direct)?;
        }
        tx.set_paragraph_properties(new, properties)?;
        Ok(new)
    }
}

pub fn paste_paragraphs(
    target: &Document,
    expected: Version,
    index: usize,
    source: &Snapshot,
    paragraphs: &[ObjectId],
) -> Result<Snapshot, ModelError> {
    target.edit(expected, |tx| {
        let len = tx.model().order().len();
        if index > len {
            return Err(ModelError::InvalidPosition { index, len });
        }
        let local = expected.document == source.version().document;
        let mut transfer = Transfer::new(source.model(), tx.model(), paragraphs, local)?;
        transfer.import_styles(tx)?;
        for (offset, &id) in paragraphs.iter().enumerate() {
            let properties = source.model().paragraph_properties(id)?.clone();
            let new = transfer.insert(tx, id, properties, None)?;
            if index < len {
                tx.move_to(new, index + offset)?;
            }
        }
        Ok(())
    })
}
