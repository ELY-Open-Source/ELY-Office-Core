//! ECMA-376-1 §17.4. A stored cell owns the entire rectangle, including vertical continuations.
mod geometry;
mod grid;
mod look;
mod properties;
mod rows;
mod styles;
#[cfg(test)]
mod tests;
mod update;
mod write;

pub(super) use properties::unknown;

use std::collections::BTreeMap;

use eoc_model::{Cell, CellLayout, ParagraphFlow, RowLayout, Table, TableLayout};
use roxmltree::Node;

use super::sections::one;
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result, xml};
pub(super) use grid::regrid;
use properties::{Defaults, Merge, Piece};
pub(super) use properties::{theme_rgb, themed};
pub(super) use styles::Styles;
pub(super) use update::{Content, bound, same_grid, update};
pub(super) use write::encode as write;

const MAX_DEPTH: u8 = 16;

/// Structure of a table whose text can be read completely.
pub(super) struct Shape<'a, 'i> {
    rows: u32,
    columns: u32,
    lead: u32,
    /// Cells in reading order without the covered parts of vertical or horizontal merges.
    pub cells: Vec<((u32, u32), Node<'a, 'i>)>,
}

/// Rows of a table, also those in content controls.
pub(super) fn rows<'a, 'i>(
    table: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    super::blocks(table, w).filter(move |n| n.has_tag_name((w, "tr")))
}

/// Cells of a row, also those in content controls.
pub(super) fn cells<'a, 'i>(
    row: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    super::blocks(row, w).filter(move |n| n.has_tag_name((w, "tc")))
}

/// Text below an element that the reader does not enter would be lost.
fn strays(node: Node<'_, '_>, w: &str, known: &[&str]) -> bool {
    xml::children(node).filter(Node::is_element).any(|n| {
        if n.has_tag_name((w, "sdt")) {
            return xml::children(n)
                .filter(|n| n.has_tag_name((w, "sdtContent")))
                .any(|content| strays(content, w, known));
        }
        !(n.tag_name().namespace() == Some(w) && known.contains(&n.tag_name().name()))
            && n.descendants()
                .any(|n| n.has_tag_name((w, "p")) || n.has_tag_name((w, "tc")))
    })
}

fn blank(tc: Node<'_, '_>, w: &str) -> bool {
    !tc.descendants().any(|n| {
        n.has_tag_name((w, "tbl"))
            || n.has_tag_name((w, "r"))
                && n.children()
                    .any(|c| c.is_element() && !c.has_tag_name((w, "rPr")))
    })
}

/// None for a table that would lose text. The layout of the file decides this, not its options.
pub(super) fn shape<'a, 'i>(table: Node<'a, 'i>, w: &'static str) -> Result<Option<Shape<'a, 'i>>> {
    if super::unread::hides(table, w) {
        return Ok(None);
    }
    nested_shape(table, w, 1)
}

fn nested_shape<'a, 'i>(
    table: Node<'a, 'i>,
    w: &'static str,
    depth: u8,
) -> Result<Option<Shape<'a, 'i>>> {
    if depth > MAX_DEPTH {
        return Err(Error::Limit);
    }
    if strays(table, w, &["tblPr", "tblGrid", "tr"]) {
        return Ok(None);
    }
    let lead = grid::lead(table, w)?;
    let mut found = Vec::new();
    let mut columns = 0;
    let mut active = BTreeMap::<u32, u32>::new();
    let mut count = 0u32;
    for row in rows(table, w) {
        if strays(row, w, &["trPr", "tblPrEx", "tc"]) {
            return Ok(None);
        }
        let above = std::mem::take(&mut active);
        let mut open = false;
        let places = grid::extents(row, w, lead)?;
        let end = places.last().ok_or(Error::InvalidPackage)?.1.end;
        for (tc, place) in places {
            let pr = one(tc, w, "tcPr")?;
            let (column, span) = (place.start, place.end - place.start);
            let (vertical, horizontal) = properties::merges(pr, w)?;
            if horizontal != Merge::Separate && w == Conformance::Strict.word() {
                return Ok(None);
            }
            let mut last = None;
            for block in super::blocks(tc, w) {
                if block.has_tag_name((w, "tbl")) {
                    if nested_shape(block, w, depth + 1)?.is_none() {
                        return Ok(None);
                    }
                    last = Some(false);
                } else if block.has_tag_name((w, "p")) {
                    last = Some(true);
                } else if !block.has_tag_name((w, "tcPr"))
                    && !block.has_tag_name((w, "sdt"))
                    && block.descendants().any(|n| n.has_tag_name((w, "p")))
                {
                    return Ok(None);
                }
            }
            match last {
                None => return Err(Error::InvalidPackage),
                Some(false) => return Ok(None),
                Some(true) => {}
            }
            let covered = vertical == Merge::Continue || horizontal == Merge::Continue;
            if vertical == Merge::Continue && above.get(&column) != Some(&span)
                || horizontal == Merge::Continue && !open
            {
                return Err(Error::InvalidPackage);
            }
            if covered && !blank(tc, w) {
                return Ok(None);
            }
            if vertical != Merge::Separate {
                active.insert(column, span);
            }
            open = horizontal != Merge::Separate;
            if !covered {
                found.try_reserve(1).map_err(|_| Error::Limit)?;
                found.push(((count, column), tc));
            }
        }
        // Columns after the last cell of every row vanish like those before the first.
        columns = columns.max(end);
        if columns as usize > MAX_EXPANDED_BYTES / "<w:gridCol/>".len() {
            return Err(Error::Limit);
        }
        count = count.checked_add(1).ok_or(Error::Limit)?;
    }
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    Ok(Some(Shape {
        rows: count,
        columns,
        lead,
        cells: found,
    }))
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

    /// Rows, spans and appearance. The blocks of the cells become objects of their own.
    fn table(&mut self, node: Node<'_, '_>, shape: &Shape<'_, '_>) -> Result<Table> {
        let w = self.class.word();
        self.charge(size_of::<Table>() + size_of::<TableLayout>())?;
        let (height, columns) = (shape.rows, shape.columns);
        let pr = one(node, w, "tblPr")?;
        let rules = self
            .styles
            .resolve(pr, height, columns, &mut self.remaining)?;
        let defaults = Defaults::read(pr, self.class, rules, self.styles.theme())?;
        // Word takes the place of the whole table from its first row.
        let first = rows(node, w).next();
        let first = first.map(|row| one(row, w, "trPr")).transpose()?.flatten();
        let first = first.map(|pr| properties::table_alignment(pr, self.class));
        let mut builder = Builder {
            layout: TableLayout {
                alignment: first.transpose()?.flatten().or(defaults.rules.alignment),
                indent: defaults.rules.indent,
                lines: defaults.lines(),
                fixed: defaults.fixed,
                right_to_left: pr
                    .map(|n| properties::flag(n, w, "bidiVisual"))
                    .transpose()?
                    .unwrap_or_default(),
                preferred_width: pr
                    .map(|n| geometry::width(n, w, "tblW"))
                    .transpose()?
                    .flatten(),
                margins: defaults.rules.margins,
                floating: pr.map(|n| geometry::floating(n, w)).transpose()?.flatten(),
                widths: grid::read(node, w, (shape.lead, columns), &mut self.remaining)?,
                ..TableLayout::default()
            },
            cells: Vec::new(),
            active: BTreeMap::new(),
            defaults,
        };
        for (index, row) in rows(node, w).enumerate() {
            builder.row(self, row, index as u32, (shape.lead, columns))?;
        }
        builder.finish(height, columns)
    }

    /// What the table style gives to paragraphs and text of this cell.
    fn defaults(&mut self, piece: &mut Piece, rules: &styles::Rules) -> Result<()> {
        let text = rules.text(piece.mask, &mut self.remaining)?;
        piece.style.horizontal = text.align;
        piece.style.format = text.format;
        piece.style.complex = text.complex;
        if text.flow != ParagraphFlow::default() {
            self.charge(size_of::<ParagraphFlow>())?;
            piece.style.flow = Some(Box::new(text.flow));
        }
        Ok(())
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
    fn row(
        &mut self,
        reader: &mut Reader,
        row: Node<'_, '_>,
        index: u32,
        (lead, columns): (u32, u32),
    ) -> Result<()> {
        let w = reader.class.word();
        let look = &self.defaults.rules.look;
        let mask = look.row(index, look::mask(one(row, w, "trPr")?, w)?);
        let (inherited, vertical, margins) = self.defaults.rules.row(row, w, (mask, lead))?;
        let (mut layout, header) = properties::row(row, w, inherited)?;
        let places = grid::extents(row, w, lead)?;
        let (Some((_, first)), Some((_, last))) = (places.first(), places.last()) else {
            return Err(Error::InvalidPackage);
        };
        layout.before = first.start;
        layout.after = columns - last.end;
        if layout.before == 0 {
            layout.gaps[0] = None;
        }
        if layout.after == 0 {
            layout.gaps[1] = None;
        }
        // ECMA-376-1 §17.4.49: only rows that follow the first row without a gap repeat.
        if header && self.layout.header_rows == index {
            self.layout.header_rows += 1;
        }
        if layout != RowLayout::default() {
            reader.charge(size_of::<(u32, RowLayout)>())?;
            self.layout.rows.insert(index, layout);
        }
        let previous = std::mem::take(&mut self.active);
        let mut pending: Option<Piece> = None;
        for (node, place) in places {
            let mut piece = self.defaults.cell(
                node,
                reader.class,
                index,
                place,
                (mask, vertical, margins),
                reader.styles.theme(),
            )?;
            if piece.vertical != Merge::Continue && piece.horizontal != Merge::Continue {
                reader.defaults(&mut piece, &self.defaults.rules)?;
            }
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
            piece.absorb(&mut anchor.style, 2);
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
