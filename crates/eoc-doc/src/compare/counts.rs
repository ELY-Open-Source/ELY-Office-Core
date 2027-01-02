use std::collections::HashMap;

use eoc_model::{ModelError, Object, ReferenceKind, Shape, Snapshot, Table, TableLayout, tasks};
use unicode_segmentation::UnicodeSegmentation;

use crate::{ReviewView, review_text};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Statistics {
    /// Extended grapheme clusters including spaces, excluding line and paragraph separators.
    pub characters: u64,
    pub characters_without_spaces: u64,
    pub words: u64,
    pub paragraphs: u64,
    /// Exact physical page count for this snapshot and review view, if available.
    pub pages: Option<u32>,
}

fn add(total: &mut u64, value: u64) -> Result<(), ModelError> {
    *total = total.checked_add(value).ok_or(ModelError::ResourceLimit)?;
    Ok(())
}

impl Statistics {
    fn include(&mut self, other: Self) -> Result<(), ModelError> {
        add(&mut self.characters, other.characters)?;
        add(
            &mut self.characters_without_spaces,
            other.characters_without_spaces,
        )?;
        add(&mut self.words, other.words)?;
        add(&mut self.paragraphs, other.paragraphs)
    }

    fn text(&mut self, value: &str) -> Result<(), ModelError> {
        let mut characters = 0;
        let mut non_spaces = 0;
        for cluster in value.graphemes(true) {
            if matches!(cluster, "\r" | "\n" | "\r\n" | "\u{2028}" | "\u{2029}") {
                continue;
            }
            characters += 1;
            if !cluster.chars().all(char::is_whitespace) {
                non_spaces += 1;
            }
        }
        add(&mut self.characters, characters)?;
        add(&mut self.characters_without_spaces, non_spaces)?;
        add(&mut self.words, value.unicode_words().count() as u64)
    }

    fn paragraphs(&mut self, value: &str) -> Result<(), ModelError> {
        add(&mut self.paragraphs, value.split('\n').count() as u64)?;
        self.text(value)
    }

    fn table(
        &mut self,
        table: &Table,
        nested: &mut HashMap<*const TableLayout, Self>,
    ) -> Result<(), ModelError> {
        // Each cell anchor contains at least one paragraph, including implicit empty cells.
        let mut anchors = u64::from(table.rows()) * u64::from(table.columns());
        for row in table.document_layout().iter().flat_map(|l| l.rows.values()) {
            anchors -= u64::from(row.before) + u64::from(row.after);
        }
        for (_, cell) in table.cells() {
            anchors -= u64::from(cell.row_span) * u64::from(cell.column_span) - 1;
            add(&mut self.paragraphs, cell.text.matches('\n').count() as u64)?;
            self.text(&cell.text)?;
        }
        add(&mut self.paragraphs, anchors)?;
        let Some(layout) = table.document_layout() else {
            return Ok(());
        };
        let key = std::ptr::from_ref(layout);
        if let Some(&count) = nested.get(&key) {
            return self.include(count);
        }
        let mut count = Self::default();
        for (_, child) in layout.cells.values().flat_map(|cell| &cell.nested) {
            count.table(child, nested)?;
        }
        nested.insert(key, count);
        self.include(count)
    }
}

/// Count body paragraphs, cell paragraphs, text boxes and note bodies. Running heads and comments are excluded.
pub fn statistics(
    snapshot: &Snapshot,
    view: ReviewView,
    pages: Option<u32>,
) -> Result<Statistics, ModelError> {
    super::check(snapshot)?;
    if pages == Some(0) {
        return Err(ModelError::InvalidLocation);
    }
    let mut count = Statistics {
        pages,
        ..Statistics::default()
    };
    let model = snapshot.model();
    let mut nested = HashMap::new();
    for id in model.walk_text() {
        tasks::checkpoint()?;
        match model.object(id)? {
            Object::Paragraph(text) => {
                add(&mut count.paragraphs, 1)?;
                if view == ReviewView::Final || model.revisions(id)?.is_empty() {
                    count.text(text)?;
                } else {
                    count.text(&review_text(model, id, view)?.text)?;
                }
                for reference in &model.paragraph_properties(id)?.references {
                    if let ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) =
                        &reference.kind
                    {
                        count.paragraphs(&note.body)?;
                    }
                }
            }
            // The blocks of its cells follow, and every cell has at least one.
            Object::Table(table) if table.has_stories() => {}
            Object::Table(table) => count.table(table, &mut nested)?,
            Object::Drawing(drawing) => {
                if let Shape::TextBox(text) = &drawing.shape {
                    count.paragraphs(text)?;
                }
            }
            Object::Chart(_) | Object::Equation(_) => {}
        }
    }
    Ok(count)
}
