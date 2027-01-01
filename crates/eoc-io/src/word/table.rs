//! ECMA-376-1 §17.4. A stored cell owns the entire rectangle, including vertical continuations.
mod geometry;
mod grid;
mod look;
mod properties;
mod styles;
#[cfg(test)]
mod tests;
mod update;
mod write;

use std::collections::BTreeMap;

use eoc_model::{Cell, CellDirection, CellLayout, RowLayout, Table, TableLayout};
use roxmltree::Node;

use super::sections::one;
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result, xml};
use properties::{Defaults, Merge, Piece, container};
pub(super) use styles::Styles;
pub(super) use update::update;

const MAX_DEPTH: u8 = 16;

#[cfg(test)]
fn read(node: Node<'_, '_>, class: Conformance, remaining: &mut usize) -> Result<Table> {
    Styles::new(None, class)?.read(node, remaining)
}

pub(super) fn write(table: &Table, class: Conformance) -> Result<String> {
    write::encode(table, class)
}

struct Reader<'s, 'a, 'i> {
    styles: &'s Styles<'a, 'i>,
    class: Conformance,
    remaining: usize,
}

impl Reader<'_, '_, '_> {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or(Error::Limit)?;
        Ok(())
    }

    fn table(&mut self, node: Node<'_, '_>, depth: u8) -> Result<Table> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit);
        }
        let w = self.class.word();
        if !node.has_tag_name((w, "tbl")) {
            return Err(Error::InvalidPackage);
        }
        self.charge(size_of::<Table>() + size_of::<TableLayout>())?;
        container(node, w, &["tblPr", "tblGrid", "tr"])?;
        let rows = || xml::children(node).filter(|n| n.has_tag_name((w, "tr")));
        let height = u32::try_from(rows().count()).map_err(|_| Error::Limit)?;
        let first = rows().next().ok_or(Error::InvalidPackage)?;
        let columns = grid::columns(first, w)?;
        let pr = one(node, w, "tblPr")?;
        let rules = self
            .styles
            .resolve(pr, height, columns, &mut self.remaining)?;
        let defaults = Defaults::read(pr, self.class, rules, self.styles.theme())?;
        let mut builder = Builder {
            layout: TableLayout {
                fixed: defaults.fixed,
                preferred_width: pr
                    .map(|n| geometry::width(n, w, "tblW"))
                    .transpose()?
                    .flatten(),
                margins: defaults.rules.margins,
                floating: pr.map(|n| geometry::floating(n, w)).transpose()?.flatten(),
                widths: grid::read(node, w, columns, &mut self.remaining)?,
                ..TableLayout::default()
            },
            cells: Vec::new(),
            active: BTreeMap::new(),
            defaults,
        };
        for (index, row) in rows().enumerate() {
            builder.row(self, row, index as u32, depth)?;
        }
        builder.finish(height, columns)
    }

    fn content(
        &mut self,
        node: Node<'_, '_>,
        piece: &mut Piece,
        depth: u8,
        rules: &styles::Rules,
    ) -> Result<String> {
        let w = self.class.word();
        let style = &mut piece.style;
        let mut text = String::new();
        let mut count = 0u32;
        let mut paragraph = None;
        for block in xml::children(node).filter(Node::is_element) {
            if block.has_tag_name((w, "tcPr")) {
                continue;
            }
            if block.has_tag_name((w, "tbl")) {
                self.charge(size_of::<u32>())?;
                let child = self.table(block, depth + 1)?;
                style.nested.try_reserve(1).map_err(|_| Error::Limit)?;
                style.nested.push((count, child));
                continue;
            }
            let current = properties::paragraph(
                block,
                self.class,
                rules,
                piece.mask,
                self.styles.theme(),
                &mut self.remaining,
            )?;
            if paragraph
                .as_ref()
                .is_some_and(|previous| previous != &current)
            {
                return Err(Error::Unsupported);
            }
            paragraph = Some(current);
            let line = super::collect(block, w)?.text;
            if line.contains('\n') {
                return Err(Error::Unsupported);
            }
            let size = line.len() + usize::from(count > 0);
            self.charge(size)?;
            text.try_reserve(size).map_err(|_| Error::Limit)?;
            if count > 0 {
                text.push('\n');
            }
            text.push_str(&line);
            count += 1;
        }
        if let Some(text) = paragraph {
            style.horizontal = text.align;
            style.line = text.line;
            style.format = text.format;
            if text.rtl == Some(true) {
                if style.direction != CellDirection::LeftToRight {
                    return Err(Error::Unsupported);
                }
                style.direction = CellDirection::RightToLeft;
            }
        } else if style.nested.is_empty() {
            return Err(Error::InvalidPackage);
        } else {
            // An empty string denotes one paragraph. A table-only cell has none.
            return Err(Error::Unsupported);
        }
        Ok(text)
    }
}

struct Anchor {
    row: u32,
    column: u32,
    cell: Cell,
    style: CellLayout,
}

struct Builder {
    layout: TableLayout,
    defaults: Defaults,
    cells: Vec<Anchor>,
    active: BTreeMap<u32, usize>,
}

impl Builder {
    fn row(&mut self, reader: &mut Reader, row: Node<'_, '_>, index: u32, depth: u8) -> Result<()> {
        let w = reader.class.word();
        container(row, w, &["trPr", "tc"])?;
        let look = &self.defaults.rules.look;
        let mask = look.row(index, look::mask(one(row, w, "trPr")?, w)?);
        let (inherited, vertical, margins) = self.defaults.rules.row(row, w, mask)?;
        let (layout, header) = properties::row(row, w, inherited)?;
        if header {
            if self.layout.header_rows != index {
                return Err(Error::Unsupported);
            }
            self.layout.header_rows += 1;
        }
        if layout != RowLayout::default() {
            reader.charge(size_of::<(u32, RowLayout)>())?;
            self.layout.rows.insert(index, layout);
        }
        let previous = std::mem::take(&mut self.active);
        let mut next = 0u32;
        let mut pending: Option<Piece> = None;
        for node in xml::children(row).filter(|n| n.has_tag_name((w, "tc"))) {
            let mut piece = self.defaults.cell(
                node,
                reader.class,
                index,
                next,
                (mask, vertical, margins),
                reader.styles.theme(),
            )?;
            let span = piece.cell.column_span;
            next = next.checked_add(span).ok_or(Error::Limit)?;
            if next > self.defaults.rules.look.columns {
                return Err(Error::Unsupported);
            }
            piece.cell.text = reader.content(node, &mut piece, depth, &self.defaults.rules)?;
            if piece.horizontal == Merge::Continue {
                let head = pending.as_mut().ok_or(Error::InvalidPackage)?;
                head.extend(piece)?;
            } else {
                if let Some(head) = pending.take() {
                    self.place(reader, &previous, index, head)?;
                }
                pending = Some(piece);
            }
        }
        if let Some(last) = pending {
            self.place(reader, &previous, index, last)?;
        } else {
            return Err(Error::InvalidPackage);
        }
        if next != self.defaults.rules.look.columns {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    fn place(
        &mut self,
        reader: &mut Reader,
        previous: &BTreeMap<u32, usize>,
        row: u32,
        piece: Piece,
    ) -> Result<()> {
        let column = piece.column;
        if piece.vertical == Merge::Continue {
            let &index = previous.get(&column).ok_or(Error::InvalidPackage)?;
            let anchor = &mut self.cells[index];
            if anchor.cell.column_span != piece.cell.column_span {
                return Err(Error::InvalidPackage);
            }
            piece.absorb(&mut anchor.style, 2)?;
            anchor.cell.row_span += 1;
            self.active.insert(column, index);
            return Ok(());
        }
        if piece.vertical == Merge::Restart {
            self.active.insert(column, self.cells.len());
        } else if piece.cell == Cell::default() && piece.style == CellLayout::default() {
            return Ok(());
        }
        reader.charge(size_of::<Anchor>())?;
        self.cells.try_reserve(1).map_err(|_| Error::Limit)?;
        self.cells.push(Anchor {
            row,
            column,
            cell: piece.cell,
            style: piece.style,
        });
        Ok(())
    }

    fn finish(mut self, rows: u32, columns: u32) -> Result<Table> {
        let mut table = Table::new(rows, columns)?;
        // Reverse order avoids revisiting every earlier merged anchor in Table::set.
        for Anchor {
            row,
            column,
            cell,
            style,
        } in self.cells.into_iter().rev()
        {
            if cell != Cell::default() {
                table.set(row, column, cell)?;
            }
            if style != CellLayout::default() {
                self.layout.cells.insert((row, column), style);
            }
        }
        table.set_document_layout(self.layout)?;
        Ok(table)
    }
}
