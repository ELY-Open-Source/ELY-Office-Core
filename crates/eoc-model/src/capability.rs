use std::collections::BTreeSet;

use crate::diagnostics::Output;
use crate::{
    CellAddress, ChangeSet, CommentTarget, Diagnostic, DiagnosticKind, Location, Model, ModelError,
    Object, ObjectId, SheetProtection,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Capability {
    Editable,
    Preserve,
    ReadOnly,
    Reject,
}

impl Diagnostic {
    /// The error of a change that this refuses. It names the object and the reason.
    pub fn error(&self) -> ModelError {
        ModelError::Restricted {
            object: self.location.object(),
            level: self.level,
            reason: self.kind,
        }
    }
}

impl ChangeSet {
    fn structural(&self, before: &Model, after: &Model) -> bool {
        !self.inserted.is_empty()
            || !self.removed.is_empty()
            || !self.reordered.is_empty()
            || self.workbook
            || (!self.slides.is_empty() && !before.deck.same_structure(&after.deck))
            || !self.styles.is_empty()
            || self.theme
            || self.updated.iter().any(|id| {
                let old = &before.objects[id];
                let new = &after.objects[id];
                old.style != new.style
                    || old.drawing_style != new.drawing_style
                    || old.picture_layout != new.picture_layout
                    || old.picture_layer != new.picture_layer
                    || old.picture_anchor.map(|(owner, _)| owner)
                        != new.picture_anchor.map(|(owner, _)| owner)
                    || old.properties.as_deref().and_then(|p| p.section.as_deref())
                        != new.properties.as_deref().and_then(|p| p.section.as_deref())
                    || old
                        .properties
                        .iter()
                        .flat_map(|p| p.references.iter().map(|r| &r.kind))
                        .ne(new
                            .properties
                            .iter()
                            .flat_map(|p| p.references.iter().map(|r| &r.kind)))
                    || match (old.object.as_ref(), new.object.as_ref()) {
                        (Object::Paragraph(_), Object::Paragraph(_))
                        | (Object::Equation(_), Object::Equation(_)) => false,
                        (Object::Table(a), Object::Table(b)) => {
                            let layout = |cell: Option<&crate::Cell>| {
                                cell.map_or((1, 1, None), |c| (c.row_span, c.column_span, c.style))
                            };
                            a.rows() != b.rows()
                                || a.columns() != b.columns()
                                || !self.same_settings(*id, a, b)
                                || a.document_layout() != b.document_layout()
                                || self.table_cells(*id).any(|at| {
                                    layout(a.cell(at.row, at.column))
                                        != layout(b.cell(at.row, at.column))
                                        || a.number_format(at.row, at.column)
                                            != b.number_format(at.row, at.column)
                                        || a.rich_text(at.row, at.column)
                                            != b.rich_text(at.row, at.column)
                                })
                        }
                        (Object::Drawing(a), Object::Drawing(b)) => {
                            let placed = (a.left_emu, a.top_emu, a.width_emu, a.height_emu)
                                != (b.left_emu, b.top_emu, b.width_emu, b.height_emu);
                            let free = before.slide_place_is_exact(*id);
                            (placed && !free)
                                || !(placed && free && a.shape == b.shape)
                                    && !matches!(
                                        (&a.shape, &b.shape),
                                        (crate::Shape::TextBox(_), crate::Shape::TextBox(_))
                                            | (crate::Shape::Picture(_), crate::Shape::Picture(_))
                                    )
                        }
                        _ => true,
                    }
            })
    }

    /// An entry with a line break may also switch on wrapping in its cell.
    pub(super) fn same_settings(&self, id: ObjectId, a: &crate::Table, b: &crate::Table) -> bool {
        let cells = self.table_cells(id).map(|at| (at.row, at.column));
        a.same_sheet_settings(b) || a.same_but_line_breaks(b, cells)
    }

    pub(crate) fn table_cells(&self, id: ObjectId) -> impl Iterator<Item = CellAddress> {
        self.cells.table(id)
    }

    /// Changes of the objects above the cells of a worksheet and of single cells, and nothing else.
    fn beside_cells(&self, id: ObjectId, before: &Model, after: &Model) -> bool {
        let (Some(old), Some(new)) = (before.objects.get(&id), after.objects.get(&id)) else {
            return false;
        };
        let (Object::Table(a), Object::Table(b)) = (old.object.as_ref(), new.object.as_ref())
        else {
            return false;
        };
        !self.reordered.contains(&id)
            && a.drawings() != b.drawings()
            && a.document_layout() == b.document_layout()
            && a.same_cell_settings(b)
            && old.style == new.style
            && self.styles.is_empty()
    }

    fn local_cells(&self, id: ObjectId, before: &Model, after: &Model) -> bool {
        if self.reordered.contains(&id) || self.table_cells(id).next().is_none() {
            return false;
        }
        if let (Object::Table(a), Object::Table(b)) = (
            before.objects[&id].object.as_ref(),
            after.objects[&id].object.as_ref(),
        ) && (a.document_layout() != b.document_layout() || !self.same_settings(id, a, b))
        {
            return false;
        }
        let old = before.objects[&id].style;
        let new = after.objects[&id].style;
        old == new
            && (self.styles.is_empty()
                || old
                    .is_none_or(|style| before.resolve_style(style) == after.resolve_style(style)))
    }
}

impl Model {
    pub(super) fn check_document_input(&self) -> Result<(), ModelError> {
        self.check_document_scope(false)
    }

    pub(super) fn check_slide_review_input(&self) -> Result<(), ModelError> {
        self.check_document_scope(true)
    }

    fn check_document_scope(&self, allow_loading: bool) -> Result<(), ModelError> {
        if let Some(issue) = self
            .issues
            .get(&None)
            .into_iter()
            .flatten()
            .filter(|issue| {
                issue.location == Location::Document
                    && issue.level != Capability::Editable
                    && (!allow_loading || issue.kind != DiagnosticKind::Loading)
            })
            .max_by_key(|issue| issue.level)
        {
            return Err(issue.error());
        }
        Ok(())
    }

    pub fn check_external_input(&self) -> Result<(), ModelError> {
        // An external cache has no object scope to exempt it from a protected range.
        self.check_write(|d| d.blocks_save || d.kind == DiagnosticKind::ProtectedRegion)?;
        self.check_document_input()
    }

    // A slide object carries its own frame, so other opaque parts of the deck do not depend on it.
    fn slide_place_is_exact(&self, id: ObjectId) -> bool {
        self.objects.get(&id).is_some_and(|e| e.slide.is_some())
            && !self
                .issues
                .get(&Some(id))
                .into_iter()
                .flatten()
                .any(|d| d.kind == DiagnosticKind::UnknownLayoutOption && !d.is_look())
    }

    fn object_restriction(&self, id: ObjectId) -> Result<Option<&Diagnostic>, ModelError> {
        self.entry(id)?;
        let mut changes = ChangeSet::default();
        changes.invalidated.insert(id);
        changes.propagate(&[self]);
        Ok(self.restriction(self, &changes, false))
    }

    pub(super) fn check_copy(&self, id: ObjectId) -> Result<(), ModelError> {
        self.check_sheet_copy(id)?;
        if let Some(issue) = self.object_restriction(id)? {
            return Err(issue.error());
        }
        Ok(())
    }

    pub fn check_edit_target(&self, target: crate::EditTarget) -> Result<(), ModelError> {
        match target {
            crate::EditTarget::Object(id) => self.check_copy(id),
            crate::EditTarget::Cell(cell) => {
                target.check(self)?;
                self.check_locked_cell(cell)?;
                self.check_pivot_output(cell)?;
                if matches!(self.object(cell.table)?,Object::Table(t) if !t.is_anchor(cell.row,cell.column))
                {
                    return Err(ModelError::InvalidCell(cell));
                }
                let changes = ChangeSet::calculation(self, [cell].into());
                match self.restriction(self, &changes, false) {
                    Some(issue) => Err(issue.error()),
                    None => Ok(()),
                }
            }
        }
    }

    pub fn capability(&self, id: ObjectId) -> Result<Capability, ModelError> {
        if self.workbook.locked.contains_key(&id) {
            return Ok(Capability::ReadOnly);
        }
        Ok(self
            .object_restriction(id)?
            .map_or(Capability::Editable, |d| d.level))
    }

    pub fn cell_capability(&self, cell: CellAddress) -> Result<Capability, ModelError> {
        if !matches!(self.object(cell.table)?,Object::Table(t) if cell.row<t.rows() && cell.column<t.columns())
        {
            return Err(ModelError::InvalidCell(cell));
        }
        let access = if self.check_locked_cell(cell).is_err()
            || self.check_pivot_output(cell).is_err()
        {
            Capability::ReadOnly
        } else if matches!(self.object(cell.table)?,Object::Table(t) if !t.is_anchor(cell.row,cell.column)
            || t.formula_region(cell.row,cell.column).is_some_and(|g|g.fixed()))
        {
            Capability::Preserve
        } else {
            Capability::Editable
        };
        let changes = ChangeSet::calculation(self, [cell].into());
        Ok(self
            .restriction(self, &changes, false)
            .map_or(access, |d| access.max(d.level)))
    }

    fn restriction(
        &self,
        other: &Model,
        changes: &ChangeSet,
        calculation: bool,
    ) -> Option<&Diagnostic> {
        let permits = |id| self.permits(other, changes, id);
        self.restriction_where(other, changes, calculation, &permits)
    }

    /// Whether the protection of the structure is lifted, or a change concerns protections only.
    fn keeps_structure(&self, other: &Model, changes: &ChangeSet) -> bool {
        if self.structure_protection() == SheetProtection::Locked
            && other.structure_protection() == SheetProtection::None
        {
            return true;
        }
        if !changes.workbook || !self.workbook.same_but_protection(&other.workbook) {
            return false;
        }
        let mut before = self.fork();
        before.workbook = other.workbook.clone();
        !ChangeSet::between(&before, other).structural(&before, other)
    }

    /// `permits` tells whether the protection of a worksheet allows its part of the change.
    fn restriction_where(
        &self,
        other: &Model,
        changes: &ChangeSet,
        calculation: bool,
        permits: &dyn Fn(ObjectId) -> bool,
    ) -> Option<&Diagnostic> {
        if self.issues.is_empty() || changes.is_empty() {
            return None;
        }
        let structural = self.issues.contains_key(&None) && changes.structural(self, other);
        let intact = std::cell::LazyCell::new(|| {
            !changes.slides.is_empty()
                && changes.styles.is_empty()
                && !changes.theme
                && changes.updated.is_empty()
                && self.intact_slide_objects(other)
        });
        let untouched = |issue: &Diagnostic| {
            issue.kind == DiagnosticKind::UnsupportedObject
                && issue.source_slide.is_some()
                && *intact
        };
        let mut strictest = self
            .issues
            .get(&None)
            .into_iter()
            .flatten()
            .filter(|issue| {
                if issue.level == Capability::Editable || untouched(issue) {
                    return false;
                }
                match (&issue.kind, &issue.location) {
                    // A tab without cells keeps its place by itself.
                    (DiagnosticKind::UnsupportedObject, Location::Source { part, .. })
                        if self.other_tabs().iter().any(|tab| tab.part == **part) =>
                    {
                        false
                    }
                    (DiagnosticKind::ProtectedStructure, _) => {
                        structural && !self.keeps_structure(other, changes)
                    }
                    (DiagnosticKind::Loading, _)
                    | (DiagnosticKind::UnsupportedObject, Location::Source { .. }) => structural,
                    _ => true,
                }
            })
            .max_by_key(|issue| issue.level);
        // One step may lift a protection and change what it closed.
        let closed = std::cell::LazyCell::new(|| self.closed_after(other));
        let lifted = |issue: &Diagnostic, id| {
            changes.protection && issue.output == Some(Output::Author) && !closed.contains(&id)
        };
        // A lock stops typing. The formula in a locked cell still follows its inputs.
        let passes = |issue: &Diagnostic| {
            issue.output == Some(Output::Formula) || issue.kind == DiagnosticKind::ProtectedRegion
        };
        let mut pending: Vec<_> = changes.invalidated.iter().copied().collect();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(entry) = self.objects.get(&id) else {
                continue;
            };
            // The protection of the worksheet allows exactly this change.
            let permitted = self.sheet(id).is_some() && permits(id);
            let gone = self.sheet(id).is_some() && !other.objects.contains_key(&id);
            if let Some(issues) = self.issues.get(&Some(id)) {
                let local = changes.local_cells(id, self, other);
                let beside = changes.beside_cells(id, self, other);
                for issue in issues {
                    if untouched(issue)
                        || lifted(issue, id)
                        || (calculation && passes(issue) && local)
                        || permitted && issue.kind == DiagnosticKind::ProtectedRegion
                    {
                        continue;
                    }
                    // What is only kept goes with its worksheet, because nothing is left beside it.
                    if gone
                        && issue.kind == DiagnosticKind::UnsupportedObject
                        && issue.level == Capability::Preserve
                    {
                        continue;
                    }
                    if matches!(issue.location, Location::Cells(range) if local && !changes.touches(self,range))
                    {
                        continue;
                    }
                    // The lock of a cell guards that cell and not the objects above it.
                    if issue.kind == DiagnosticKind::ProtectedRegion
                        && matches!(issue.location, Location::Cells(range) if beside && !changes.touches(self,range))
                    {
                        continue;
                    }
                    if issue.level > strictest.map_or(Capability::Editable, |d| d.level) {
                        strictest = Some(issue);
                    }
                }
            }
            for relation in entry.object.relations() {
                if let Some(values) = relation.data_range() {
                    if let Some(issues) = self.issues.get(&Some(values.table)) {
                        for issue in issues {
                            // A chart reads a formula result. Its cell still guards direct writes.
                            if issue.output == Some(Output::Formula)
                                || issue.kind == DiagnosticKind::ProtectedRegion
                                    && (calculation || permits(values.table))
                            {
                                continue;
                            }
                            if matches!(issue.location, Location::Cells(area) if !self.ranges_overlap(area, values))
                            {
                                continue;
                            }
                            if issue.level > strictest.map_or(Capability::Editable, |d| d.level) {
                                strictest = Some(issue);
                            }
                        }
                    }
                } else {
                    pending.push(relation.target());
                }
            }
        }
        strictest
    }

    pub(crate) fn check_calculation(&self, changes: &ChangeSet) -> Result<(), ModelError> {
        for id in changes.cells.tables() {
            if matches!(self.object(id)?, Object::Table(t) if !t.pivots().is_empty()) {
                for cell in changes.cells.table(id) {
                    self.check_pivot_output(cell)?;
                }
            }
        }
        if let Some(issue) = self.restriction(self, changes, true) {
            return Err(issue.error());
        }
        Ok(())
    }

    /// Compare as an update of generated text, which passes the locks on that text alone.
    pub(crate) fn check_generated(
        &self,
        after: &Model,
        changes: &ChangeSet,
    ) -> Result<(), ModelError> {
        let [mut before, mut next] = [self.fork(), after.fork()];
        before.open_generated();
        next.open_generated();
        before.check_changes(&next, changes)
    }

    /// A field that runs over several paragraphs loses both of its ends or none.
    fn check_field_ends(&self, after: &Model, changes: &ChangeSet) -> Result<(), ModelError> {
        let open = |model: &Model, id| model.open_fields(id).unwrap_or(0);
        let mut balance = 0;
        let mut first = None;
        let ids = [&changes.removed, &changes.updated, &changes.inserted];
        for &id in ids.into_iter().flatten() {
            let change = open(after, id) - open(self, id);
            balance += change;
            if change != 0 {
                first.get_or_insert(id);
            }
        }
        let moved = (changes.reordered.iter()).find(|&&id| open(self, id) != 0);
        match moved.copied().or(first.filter(|_| balance != 0)) {
            Some(id) => Err(crate::reference::kept(id)),
            None => Ok(()),
        }
    }

    /// Compare as the work of a conversion, which worksheets protected without a secret do not stop.
    pub(crate) fn check_projection(
        &self,
        after: &Model,
        changes: &ChangeSet,
    ) -> Result<(), ModelError> {
        let [mut before, mut next] = [self.fork(), after.fork()];
        before.open_sheets(&self.keyless_sheets());
        next.open_sheets(&after.keyless_sheets());
        before.check_changes(&next, changes)
    }

    /// A contents list keeps its first entry as long as another one is left, as in Word.
    fn check_contents_heads(&self, after: &Model, changes: &ChangeSet) -> Result<(), ModelError> {
        let heads = changes.removed.iter().copied();
        for id in heads.filter(|&id| self.heads_contents(id).unwrap_or(false)) {
            let listed = self.contents_paragraphs(id).unwrap_or_default();
            if listed.iter().any(|entry| after.objects.contains_key(entry)) {
                return Err(crate::reference::kept(id));
            }
        }
        Ok(())
    }

    pub(crate) fn check_changes(
        &self,
        after: &Model,
        changes: &ChangeSet,
    ) -> Result<(), ModelError> {
        // One step may lift the protection of a worksheet and change what it closed.
        let lifted = self.lifted_sheets(after);
        if !lifted.is_empty() {
            let mut before = self.fork();
            before.open_sheets(&lifted);
            return before.check_changes(after, changes);
        }
        self.check_sheet_changes(after, changes)?;
        self.check_field_ends(after, changes)?;
        self.check_charts(after, changes)?;
        after.check_animation_edits(self, changes)?;
        for &id in changes.inserted.iter().chain(&changes.updated) {
            if after.objects.contains_key(&id) {
                after.check_cells(id)?;
                if matches!(after.object(id)?, Object::Table(_))
                    && let Some(cell) = after.cell_of(id)
                {
                    after.check_cell_end(cell)?;
                }
            }
        }
        let before = self.restriction(after, changes, false);
        let next = if std::ptr::eq(self, after) {
            None
        } else {
            // Cells that arrive locked do not forbid the change that brought them.
            let permits = |id| self.permits(after, changes, id) || after.permits(self, changes, id);
            after.restriction_where(self, changes, false, &permits)
        };
        if let Some(d) = before.into_iter().chain(next).max_by_key(|d| d.level) {
            return Err(d.error());
        }
        self.check_contents_heads(after, changes)?;
        // Where the format cannot store them, a thread may move but not be replaced, edited or removed.
        for key in &changes.comments {
            if let Some(old) = self.comments.by_id.get(key)
                && matches!(old.target, CommentTarget::Cell(_))
                && !self.comments.cell_threads
                && self.comments.threads.contains_key(key)
                && (after.comments.threads.get(key) != self.comments.threads.get(key)
                    || after.comments.notes.contains_key(key)
                    || after.comments.by_id.get(key).is_none_or(|new| {
                        !matches!(new.target, CommentTarget::Cell(_))
                            || old.author != new.author
                            || old.created_unix_ms != new.created_unix_ms
                            || old.text != new.text
                    }))
            {
                return Err(ModelError::ReadOnly);
            }
        }
        // Comment overlays must respect the target's protection without invalidating calculations.
        for model in [self, after] {
            if !model.issues.is_empty() || model.workbook != Default::default() {
                for key in &changes.comments {
                    if let Some(comment) = model.comments.by_id.get(key) {
                        comment.target.check_permission(model)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn check_complete(&self) -> Result<(), ModelError> {
        if let Some(issue) = self
            .diagnostics()
            .filter(|d| {
                matches!(
                    d.kind,
                    DiagnosticKind::Loading | DiagnosticKind::UnresolvedDependency
                )
            })
            .max_by_key(|d| d.level)
        {
            return Err(issue.error());
        }
        Ok(())
    }

    pub fn check_save(&self) -> Result<(), ModelError> {
        self.check_write(|d| d.blocks_save)?;
        self.validate_revisions()
    }

    fn check_write(&self, blocks: impl Fn(&Diagnostic) -> bool) -> Result<(), ModelError> {
        if let Some(issue) = self
            .diagnostics()
            .filter(|d| blocks(d))
            .max_by_key(|d| d.level)
        {
            return Err(issue.error());
        }
        Ok(())
    }
}
