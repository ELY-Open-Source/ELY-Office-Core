use std::collections::{BTreeMap, BTreeSet};

use perennial::ordmap::DiffItem;

use crate::{CellRange, CellSet, CommentId, ExternalId, Model, Object, ObjectId, SlideId, StyleId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellAddress {
    pub table: ObjectId,
    pub row: u32,
    pub column: u32,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct ChangeSet {
    pub inserted: BTreeSet<ObjectId>,
    pub updated: BTreeSet<ObjectId>,
    pub removed: BTreeSet<ObjectId>,
    pub reordered: BTreeSet<ObjectId>,
    pub invalidated: BTreeSet<ObjectId>,
    pub styles: BTreeSet<StyleId>,
    pub theme: bool,
    pub workbook: bool,
    pub slides: BTreeSet<SlideId>,
    pub comments: BTreeSet<CommentId>,
    pub external: BTreeSet<ExternalId>,
    pub cells: CellSet,
    /// The protection of a section or table of a text document.
    pub protection: bool,
}

pub(super) fn changed_key<K: Copy, V>(change: DiffItem<'_, K, V>) -> K {
    match change {
        DiffItem::Add(key, _)
        | DiffItem::Remove(key, _)
        | DiffItem::Update { new: (key, _), .. } => *key,
    }
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn between(before: &Model, after: &Model) -> Self {
        let mut changes = Self::default();
        changes.slide_changes(before, after);
        changes.workbook = before.workbook != after.workbook;
        changes.comments.extend(
            before
                .comments
                .by_id
                .diff(&after.comments.by_id)
                .map(changed_key),
        );
        changes.comments.extend(
            before
                .comments
                .threads
                .diff(&after.comments.threads)
                .map(changed_key),
        );
        changes.comments.extend(
            before
                .comments
                .spots
                .diff(&after.comments.spots)
                .map(changed_key),
        );
        changes.comments.extend(
            before
                .comments
                .notes
                .diff(&after.comments.notes)
                .map(changed_key),
        );
        for key in &changes.comments {
            let comment = after
                .comments
                .by_id
                .get(key)
                .or_else(|| before.comments.by_id.get(key));
            if let Some(crate::CommentTarget::Slide { slide, .. }) = comment.map(|c| &c.target) {
                changes.slides.insert(*slide);
            }
        }
        changes
            .external
            .extend(before.external.diff(&after.external).map(changed_key));
        for change in before.objects.diff(&after.objects) {
            match change {
                DiffItem::Add(&id, _) => {
                    changes.inserted.insert(id);
                    changes.invalidated.insert(id);
                }
                DiffItem::Remove(&id, _) => {
                    changes.removed.insert(id);
                    changes.invalidated.insert(id);
                }
                DiffItem::Update {
                    old: (&id, old),
                    new: (_, new),
                } => {
                    changes.updated.insert(id);
                    if let (Object::Table(a), Object::Table(b)) =
                        (old.object.as_ref(), new.object.as_ref())
                        && a.rows() == b.rows()
                        && a.columns() == b.columns()
                    {
                        let before_rows = a.grid().map(|g| &g.rows);
                        let after_rows = b.grid().map(|g| &g.rows);
                        let visible_changed = before_rows
                            .into_iter()
                            .flat_map(|r| r.hidden())
                            .ne(after_rows.into_iter().flat_map(|r| r.hidden()))
                            || before_rows
                                .into_iter()
                                .flat_map(|r| r.filtered())
                                .ne(after_rows.into_iter().flat_map(|r| r.filtered()))
                            || before_rows
                                .into_iter()
                                .flat_map(|r| r.groups())
                                .ne(after_rows.into_iter().flat_map(|r| r.groups()));
                        let precision_changed = !after.calculation_settings().full_precision
                            && a.grid()
                                .into_iter()
                                .flat_map(|g| g.number_format_ranges())
                                .ne(b.grid().into_iter().flat_map(|g| g.number_format_ranges()));
                        changes.workbook |= a.structured_tables() != b.structured_tables()
                            || a.formula_regions() != b.formula_regions()
                            || a.filters() != b.filters()
                            || precision_changed
                            || visible_changed;
                        if old.style != new.style
                            || old.slide_object != new.slide_object
                            || old.slide_link != new.slide_link
                            || old.show_action != new.show_action
                            || old.slide_frame != new.slide_frame
                            || old.slide_media != new.slide_media
                            || a.document_layout() != b.document_layout()
                            || !a.same_sheet_settings(b)
                        {
                            changes.invalidated.insert(id);
                        }
                        for (first_row, column, rows) in a.cells.changed_rows(&b.cells) {
                            changes.cells.insert_rows(id, first_row, column, rows);
                        }
                    } else {
                        changes.invalidated.insert(id);
                    }
                }
            }
        }
        changes.invalidated.extend(after.changed_gaps(before));
        changes.theme = before.theme != after.theme;
        changes.protection = before.guards != after.guards;
        let mut style_update = changes.theme;
        for change in before.names.diff(&after.names) {
            style_update = true;
            changes.styles.insert(changed_key(change));
        }
        for change in before.styles.diff(&after.styles) {
            style_update |= matches!(change, DiffItem::Update { .. });
            changes.styles.insert(changed_key(change));
        }
        if style_update {
            changes.invalidate_styles(before, after);
        }
        for change in before.owners.diff(&after.owners) {
            let id = changed_key(change);
            let owner = |model: &Model| model.owners.get(&id).map(|owner| owner.object());
            if before.objects.contains_key(&id)
                && after.objects.contains_key(&id)
                && owner(before) != owner(after)
            {
                changes.reordered.insert(id);
                changes.invalidated.insert(id);
            }
        }
        if !before.order.ptr_eq(&after.order) {
            let old = before
                .order
                .iter()
                .filter(|&id| !changes.removed.contains(id) && !after.owners.contains_key(id));
            let new = after
                .order
                .iter()
                .filter(|&id| !changes.inserted.contains(id) && !before.owners.contains_key(id));
            for (&a, &b) in old.zip(new) {
                if a != b {
                    changes.reordered.insert(b);
                    changes.invalidated.insert(b);
                }
            }
            // Reordering a middle sheet changes the membership of a 3-D reference.
            if !changes.reordered.is_empty() && !changes.workbook {
                changes.workbook = before
                    .order
                    .iter()
                    .filter(|id| before.sheet(**id).is_some())
                    .ne(after.order.iter().filter(|id| after.sheet(**id).is_some()));
            }
        }
        changes.propagate(&[before, after]);
        changes
    }

    pub(crate) fn calculation(model: &Model, cells: CellSet) -> Self {
        let mut changes = Self {
            cells,
            ..Self::default()
        };
        changes.propagate(&[model]);
        changes
    }

    fn invalidate_styles(&mut self, before: &Model, after: &Model) {
        let mut effective = BTreeMap::new();
        let mut changed = |id| {
            *effective.entry(id).or_insert_with(|| {
                before.resolve_style(id) != after.resolve_style(id)
                    || before.inherited_paragraph(id) != after.inherited_paragraph(id)
            })
        };
        for (&id, entry) in after.objects.iter() {
            if self.invalidated.contains(&id) {
                continue;
            }
            if entry.style.is_some_and(&mut changed)
                || entry
                    .properties
                    .as_ref()
                    .is_some_and(|p| p.characters.iter().any(|s| changed(s.style)))
            {
                self.invalidated.insert(id);
            } else if let Object::Table(table) = entry.object.as_ref() {
                for ((row, column), cell) in table.cells() {
                    if cell.style.is_some_and(&mut changed) {
                        self.cells.insert(CellAddress {
                            table: id,
                            row,
                            column,
                        });
                    }
                }
            }
        }
    }

    pub(crate) fn propagate(&mut self, models: &[&Model]) {
        if models.iter().any(|model| !model.deck.is_empty()) {
            let mut roots: Vec<_> = self.invalidated.iter().copied().collect();
            while let Some(id) = roots.pop() {
                for model in models {
                    if let Some(entry) = model.objects.get(&id)
                        && entry.slide.is_some()
                        && let Object::Drawing(crate::Drawing {
                            shape: crate::Shape::Group(children),
                            ..
                        }) = &*entry.object
                    {
                        roots.extend(
                            children
                                .iter()
                                .copied()
                                .filter(|key| self.invalidated.insert(*key)),
                        );
                    }
                }
            }
        }
        let tables: Vec<_> = self.cells.tables().collect();
        let mut invalidated = std::mem::take(&mut self.invalidated);
        spread(&mut invalidated, models, &tables, |values| {
            self.contains_change(values)
        });
        self.invalidated = invalidated;
    }

    /// Objects that read any of the cells, directly or through another object.
    pub(crate) fn readers(model: &Model, cells: &CellSet) -> BTreeSet<ObjectId> {
        let tables: Vec<_> = cells.tables().collect();
        let mut found = BTreeSet::new();
        spread(&mut found, &[model], &tables, |values| {
            cells.intersects(values)
        });
        found
    }

    pub(crate) fn touches(&self, model: &Model, values: CellRange) -> bool {
        self.contains_change(values) || model.any_merge(values, |span| self.contains_change(span))
    }

    pub(crate) fn contains_change(&self, values: CellRange) -> bool {
        self.cells.intersects(values)
    }
}

// A table whose cells changed only invalidates the objects that read those cells.
fn spread(
    invalidated: &mut BTreeSet<ObjectId>,
    models: &[&Model],
    tables: &[ObjectId],
    changed: impl Fn(CellRange) -> bool,
) {
    let mut pending: Vec<_> = invalidated.iter().map(|&id| (id, false)).collect();
    for &table in tables {
        if invalidated.insert(table) {
            pending.push((table, true));
        }
    }
    while let Some((target, local)) = pending.pop() {
        for model in models {
            // The layout and the protection of a cell block depend on the tables around it.
            if let Some(cell) = model.cell_of(target)
                && invalidated.insert(cell.table)
            {
                pending.push((cell.table, false));
            }
            let edges = (target, ObjectId(0))..=(target, ObjectId(u64::MAX));
            for &(_, source) in model.incoming.range(edges) {
                if invalidated.contains(&source) {
                    continue;
                }
                if local
                    && !model.objects[&source].object.relations().any(|link| {
                        link.data_range().is_some_and(|values| {
                            values.table == target
                                && (changed(values) || model.any_merge(values, &changed))
                        })
                    })
                {
                    continue;
                }
                invalidated.insert(source);
                pending.push((source, false));
            }
        }
    }
}

impl CellRange {
    fn intersects(self, other: Self) -> bool {
        self.first_row < other.first_row + other.row_count
            && other.first_row < self.first_row + self.row_count
            && self.first_column < other.first_column + other.column_count
            && other.first_column < self.first_column + self.column_count
    }
}

impl Model {
    pub(crate) fn ranges_overlap(&self, a: CellRange, b: CellRange) -> bool {
        a.table == b.table && (a.intersects(b) || self.any_merge(a, |span| span.intersects(b)))
    }

    fn any_merge(&self, area: CellRange, matches: impl Fn(CellRange) -> bool) -> bool {
        let Ok(Object::Table(grid)) = self.object(area.table) else {
            return false;
        };
        let end = area.first_row + area.row_count;
        grid.merged.range(..(end, 0)).any(|&(row, column)| {
            if column >= area.first_column + area.column_count {
                return false;
            }
            let cell = &grid.cells[&(row, column)];
            let span = CellRange {
                table: area.table,
                first_row: row,
                first_column: column,
                row_count: cell.row_span,
                column_count: cell.column_span,
            };
            span.intersects(area) && matches(span)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Cell, CellRange, Chart, ChartKind, Drawing, Format, ModelError, Series, Shape, Style, Table,
    };

    fn chart(table: ObjectId, first_row: u32, first_column: u32) -> Object {
        Object::Chart(Chart::new(
            String::new(),
            vec![Series::new(
                "x".into(),
                ChartKind::Column,
                CellRange {
                    table,
                    first_row,
                    first_column,
                    row_count: 2,
                    column_count: 1,
                },
            )],
        ))
    }

    fn drawing(shape: Shape) -> Object {
        Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape,
        })
    }

    #[test]
    fn edits_report_added_replaced_and_removed_anchors_in_both_directions() -> Result<(), ModelError>
    {
        let mut before = Model::default();
        let mut grid = Table::new(3, 3).unwrap();
        grid.set(0, 0, Cell::default()).unwrap();
        grid.set(1, 1, Cell::default()).unwrap();
        let table = before.insert(Object::Table(grid.clone()))?;
        let first = before.insert(chart(table, 0, 0))?;
        let second = before.insert(chart(table, 0, 1))?;
        let third = before.insert(chart(table, 1, 2))?;
        before.insert(chart(table, 1, 0))?;
        before.insert(chart(table, 0, 2))?;

        let mut after = before.fork();
        grid.set(
            0,
            0,
            Cell {
                text: "2".into(),
                ..Cell::default()
            },
        )
        .unwrap();
        grid.remove(1, 1).unwrap();
        grid.set(2, 2, Cell::default()).unwrap();
        after.replace(table, Object::Table(grid))?;
        let expected = ChangeSet {
            updated: BTreeSet::from([table]),
            cells: (0..3)
                .map(|i| CellAddress {
                    table,
                    row: i,
                    column: i,
                })
                .collect(),
            invalidated: BTreeSet::from([table, first, second, third]),
            ..ChangeSet::default()
        };
        assert_eq!(ChangeSet::between(&before, &after), expected);
        assert_eq!(ChangeSet::between(&after, &before), expected);
        assert!(before.order_cache.get().is_none());
        assert!(after.order_cache.get().is_none());
        Ok(())
    }

    #[test]
    fn calculation_limits_hits_by_table_row_and_column() -> Result<(), ModelError> {
        let mut model = Model::default();
        let table = model.insert(Object::Table(Table::new(3, 2).unwrap()))?;
        let other = model.insert(Object::Table(Table::new(3, 2).unwrap()))?;
        let hit = model.insert(chart(table, 0, 0))?;
        model.insert(chart(table, 1, 0))?;
        model.insert(chart(table, 0, 1))?;
        model.insert(chart(other, 0, 0))?;
        let cells = CellSet::from([CellAddress {
            table,
            row: 0,
            column: 0,
        }]);
        assert_eq!(
            ChangeSet::calculation(&model, cells.clone()),
            ChangeSet {
                cells,
                invalidated: BTreeSet::from([table, hit]),
                ..ChangeSet::default()
            }
        );
        assert!(ChangeSet::calculation(&model, CellSet::new()).is_empty());
        Ok(())
    }

    #[test]
    fn dimensions_or_table_style_invalidate_all_series_without_expanding_cells()
    -> Result<(), ModelError> {
        let mut before = Model::default();
        let style = before.insert_style(Style::default())?;
        let mut grid = Table::new(2, 2).unwrap();
        grid.set(0, 0, Cell::default()).unwrap();
        let table = before.insert(Object::Table(grid))?;
        let left = before.insert(chart(table, 0, 0))?;
        let right = before.insert(chart(table, 0, 1))?;
        let mut resized = before.fork();
        resized.replace(table, Object::Table(Table::new(3, 2).unwrap()))?;
        let mut styled = before.fork();
        styled.set_style(table, Some(style))?;
        for after in [&resized, &styled] {
            assert_eq!(
                ChangeSet::between(&before, after),
                ChangeSet {
                    updated: BTreeSet::from([table]),
                    invalidated: BTreeSet::from([table, left, right]),
                    ..ChangeSet::default()
                }
            );
        }
        Ok(())
    }

    #[test]
    fn inherited_changes_skip_overridden_properties_and_follow_cell_styles()
    -> Result<(), ModelError> {
        let mut before = Model::default();
        let root = before.insert_style(Style::default())?;
        let inherited = before.insert_style(Style {
            parent: Some(root),
            ..Style::default()
        })?;
        let pinned = before.insert_style(Style {
            parent: Some(root),
            format: Format {
                bold: Some(false),
                ..Format::default()
            },
        })?;
        let mut grid = Table::new(2, 2).unwrap();
        for (column, style) in [(0, inherited), (1, pinned)] {
            grid.set(
                0,
                column,
                Cell {
                    style: Some(style),
                    ..Cell::default()
                },
            )
            .unwrap();
        }
        let table = before.insert(Object::Table(grid))?;
        let left = before.insert(chart(table, 0, 0))?;
        let right = before.insert(chart(table, 0, 1))?;
        before.set_style(right, Some(pinned))?;
        let shape = before.insert(drawing(Shape::Rectangle))?;
        before.set_style(shape, Some(inherited))?;
        let mut after = before.fork();
        let mut changed = Style::default();
        changed.format.bold = Some(true);
        after.update_style(root, changed)?;
        assert_eq!(
            ChangeSet::between(&before, &after),
            ChangeSet {
                styles: BTreeSet::from([root]),
                cells: CellSet::from([CellAddress {
                    table,
                    row: 0,
                    column: 0
                }]),
                invalidated: BTreeSet::from([shape, table, left]),
                ..ChangeSet::default()
            }
        );
        Ok(())
    }

    #[test]
    fn only_relative_order_of_surviving_ids_counts_as_a_reorder() -> Result<(), ModelError> {
        let mut before = Model::default();
        let mut grid = Table::new(1, 1).unwrap();
        grid.set(0, 0, Cell::default()).unwrap();
        let old = before.insert(Object::Table(grid.clone()))?;
        let a = before.insert(drawing(Shape::Rectangle))?;
        let b = before.insert(drawing(Shape::Ellipse))?;
        let mut after = before.fork();
        after.remove(old)?;
        let new = after.insert(Object::Table(grid))?;
        let mut expected = ChangeSet {
            inserted: BTreeSet::from([new]),
            removed: BTreeSet::from([old]),
            invalidated: BTreeSet::from([new, old]),
            ..ChangeSet::default()
        };
        assert_eq!(ChangeSet::between(&before, &after), expected);
        after.move_to(b, 0)?;
        expected.reordered.extend([a, b]);
        expected.invalidated.extend([a, b]);
        assert_eq!(ChangeSet::between(&before, &after), expected);
        Ok(())
    }

    #[test]
    fn net_zero_edits_are_empty_but_unreferenced_style_changes_count() -> Result<(), ModelError> {
        let mut before = Model::default();
        let a = before.insert(drawing(Shape::Ellipse))?;
        before.insert(drawing(Shape::Rectangle))?;
        let mut after = before.fork();
        after.move_to(a, 1)?;
        after.replace(a, drawing(Shape::Rectangle))?;
        after.move_to(a, 0)?;
        after.replace(a, drawing(Shape::Ellipse))?;
        assert!(ChangeSet::between(&before, &after).is_empty());
        let style = after.insert_style(Style::default())?;
        let changed = ChangeSet::between(&before, &after);
        assert!(!changed.is_empty());
        assert_eq!(changed.styles, BTreeSet::from([style]));
        assert!(changed.invalidated.is_empty());
        after.remove_style(style)?;
        assert!(ChangeSet::between(&before, &after).is_empty());
        Ok(())
    }

    #[test]
    fn connector_cycles_propagate_once_to_all_downstream_objects() -> Result<(), ModelError> {
        let mut before = Model::default();
        let start = before.insert(drawing(Shape::Rectangle))?;
        let end = before.insert(drawing(Shape::Ellipse))?;
        let first = before.insert(drawing(Shape::Connector { start, end }))?;
        let second = before.insert(drawing(Shape::Connector { start: first, end }))?;
        before.replace(first, drawing(Shape::Connector { start, end: second }))?;
        let last = before.insert(drawing(Shape::Connector { start: second, end }))?;
        let mut after = before.fork();
        after.replace(start, drawing(Shape::Ellipse))?;
        assert_eq!(
            ChangeSet::between(&before, &after),
            ChangeSet {
                updated: BTreeSet::from([start]),
                invalidated: BTreeSet::from([start, first, second, last]),
                ..ChangeSet::default()
            }
        );
        Ok(())
    }
}
