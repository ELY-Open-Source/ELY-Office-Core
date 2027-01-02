//! ODF 1.4 Part 3 §§9.2.8, 10.3 and 19.627–19.629. Drawings are shown and move with their cells.
mod write;

pub(in crate::odf) use write::prepare;

use eoc_model::{
    CellPoint, Drawing, DrawingAnchor, DrawingFollow, DrawingStyle, ObjectId, Shape, SheetDrawing,
    SheetGraphic,
};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, axis, cells, extent, grid,
};
use crate::odf::slides::{self, objects::figure};
use crate::odf::{DRAW, SVG, picture};
use crate::{Error, Parts, Result, chart};

pub(in crate::odf) struct Reader<'a, 'i> {
    parts: &'a Parts,
    pictures: picture::Reader<'a, 'i>,
    styles: slides::GraphicStyles<'a, 'i>,
}

type Item = (Drawing, DrawingStyle);

impl<'a, 'i> Reader<'a, 'i> {
    pub(in crate::odf) fn new(
        parts: &'a Parts,
        root: Node<'a, 'i>,
        styles: Option<Node<'a, 'i>>,
    ) -> Result<Self> {
        Ok(Self {
            parts,
            pictures: picture::Reader::new(parts, root, styles)?,
            styles: slides::graphic_styles(root, styles),
        })
    }

    fn chart(
        &self,
        node: Node<'_, '_>,
        sheets: &[(ObjectId, &str)],
    ) -> Result<(SheetGraphic, bool)> {
        let source = match slides::chart_source(self.parts, node) {
            Ok(path) => path,
            Err(Error::Unsupported) => return Ok((SheetGraphic::Unsupported, false)),
            Err(error) => return Err(error),
        };
        let notes = chart::Notes::default();
        Ok(
            match chart::read_noted(self.parts.text(&source)?, sheets, &notes) {
                Ok(chart) => (SheetGraphic::Chart(chart), !notes.visible().is_empty()),
                Err(error) if error.interrupted() => return Err(error),
                Err(_) => (SheetGraphic::Unsupported, false),
            },
        )
    }

    fn holds_chart(&self, node: Node<'_, '_>) -> bool {
        let mut objects = node.children().filter(|n| n.has_tag_name((DRAW, "object")));
        objects.any(|object| slides::chart_source(self.parts, object).is_ok())
    }

    fn graphic(
        &mut self,
        node: Node<'_, '_>,
        sheets: &[(ObjectId, &str)],
        remaining: &mut usize,
    ) -> Result<(Option<Item>, SheetGraphic, bool)> {
        if node.has_tag_name((DRAW, "frame")) {
            let object = node.children().find(|n| n.has_tag_name((DRAW, "object")));
            if let Some(object) = object {
                let (graphic, partial) = self.chart(object, sheets)?;
                if graphic != SheetGraphic::Unsupported {
                    return Ok((None, graphic, partial));
                }
                // The file may hold a picture of what has no drawn form here.
                let picture = self.pictures.read(node, remaining)?;
                let picture = picture.map(|drawing| (drawing, DrawingStyle::default()));
                return Ok((picture, graphic, true));
            }
            return Ok(match self.pictures.read(node, remaining)? {
                Some(drawing) => (
                    Some((drawing, DrawingStyle::default())),
                    SheetGraphic::Unsupported,
                    false,
                ),
                None => (None, SheetGraphic::Unsupported, false),
            });
        }
        Ok(match figure::read(node, &self.styles)? {
            Some(figure) => (
                Some((figure.drawing, figure.style)),
                SheetGraphic::Unsupported,
                figure.partial,
            ),
            None => (None, SheetGraphic::Unsupported, false),
        })
    }

    fn drawing(
        &mut self,
        node: Node<'_, '_>,
        cell: Option<(u32, u32)>,
        sheets: &[(ObjectId, &str)],
        remaining: &mut usize,
    ) -> Result<SheetDrawing> {
        let (item, mut graphic, partial) = match self.graphic(node, sheets, remaining) {
            Ok(value) => value,
            Err(Error::Limit) => return Err(Error::Limit),
            Err(_) => (None, SheetGraphic::Unsupported, false),
        };
        let bounds = match &item {
            Some((drawing, _)) => Some((
                drawing.left_emu,
                drawing.top_emu,
                drawing.width_emu,
                drawing.height_emu,
            )),
            None => slides::geometry(node).ok(),
        };
        let (left, top, width, height) = bounds.unwrap_or((0, 0, 0, 0));
        let at = [left.max(0) as u64, top.max(0) as u64];
        let size = [width, height];
        let anchor = match cell {
            None => DrawingAnchor::Sheet { at, size },
            Some((row, column)) => {
                let from = CellPoint {
                    row,
                    column,
                    offset: at,
                };
                match end(node)?.filter(|to| to.row >= row && to.column >= column) {
                    Some(to) => DrawingAnchor::Cells([from, to]),
                    None => DrawingAnchor::Cell { from, size },
                }
            }
        };
        if let Some((mut drawing, style)) = item {
            (drawing.left_emu, drawing.top_emu) = (0, 0);
            let line = matches!(drawing.shape, Shape::Path(_));
            let extent = [width.max(1), height.max(1)];
            if line || !size.contains(&0) {
                graphic = SheetGraphic::Shapes {
                    extent,
                    items: vec![(drawing, style)],
                };
            }
        }
        let text = |name| {
            node.children()
                .find(|n| n.has_tag_name((SVG, name)))
                .and_then(|n| n.text())
                .unwrap_or("")
                .to_owned()
        };
        let display = node.attribute((DRAW, "display"));
        let name = node.attribute((DRAW, "name")).unwrap_or("").to_owned();
        let mut alt_text = text("desc");
        if alt_text.is_empty() {
            alt_text = text("title");
        }
        *remaining = remaining
            .checked_sub(size_of::<SheetDrawing>() + name.len() + alt_text.len())
            .ok_or(Error::Limit)?;
        Ok(SheetDrawing {
            name,
            alt_text,
            anchor,
            references: Vec::new(),
            untracked: !matches!(graphic, SheetGraphic::Chart(_)) && self.holds_chart(node),
            graphic,
            theme: None,
            partial,
            follow: DrawingFollow::Resize,
            visible: matches!(display, None | Some("always" | "screen")),
            printed: matches!(display, None | Some("always" | "printer")),
        })
    }

    pub(in crate::odf) fn read(
        &mut self,
        sheet: Node<'_, '_>,
        sheets: &[(ObjectId, &str)],
        remaining: &mut usize,
    ) -> Result<Vec<SheetDrawing>> {
        let held = held(sheet)?;
        let mut found = Vec::with_capacity(held.len());
        for (node, at) in held {
            found.push(self.drawing(node, at, sheets, remaining)?);
        }
        Ok(found)
    }
}

pub(super) fn drawn(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace() == Some(DRAW)
}

/// The drawings of a worksheet from back to front, with the cells that hold them. Without layers
/// those of its page come first.
#[expect(clippy::type_complexity)]
fn held<'a, 'i>(sheet: Node<'a, 'i>) -> Result<Vec<(Node<'a, 'i>, Option<(u32, u32)>)>> {
    let mut found = Vec::new();
    if !sheet.descendants().any(drawn) {
        return Ok(found);
    }
    let lists = sheet
        .children()
        .filter(|n| n.has_tag_name((TABLE, "shapes")));
    found.extend(
        lists
            .flat_map(|n| n.children())
            .filter(|&n| drawn(n))
            .map(|n| (n, None)),
    );
    let mut next = 0;
    for (step, row) in axis(sheet, "table-row", ROW_GROUPS).enumerate() {
        grid::checkpoint(step)?;
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut column = 0;
        for cell in cells(row) {
            let columns = extent(cell, COLUMN_REPEAT, &mut column, COLUMNS)?;
            let at = Some((rows.start, columns.start));
            found.extend(cell.children().filter(|&n| drawn(n)).map(|n| (n, at)));
        }
    }
    // The stored layers count. Their place among the cells says nothing about them.
    let layer = |node: Node<'_, '_>| node.attribute((DRAW, "z-index"))?.parse::<u64>().ok();
    if found.iter().all(|(node, _)| layer(*node).is_some()) {
        found.sort_by_key(|(node, _)| layer(*node));
    }
    Ok(found)
}

fn end(node: Node<'_, '_>) -> Result<Option<CellPoint>> {
    let Some(address) = node.attribute((TABLE, "end-cell-address")) else {
        return Ok(None);
    };
    let (_, cell) = chart::split_sheet(address, true)?;
    let (rows, columns) = crate::sheet::area(&cell.replace('$', ""))?;
    let offset = |key| -> Result<u64> {
        let value = node
            .attribute((TABLE, key))
            .map_or(Ok(0), |v| slides::scaled_emu(v.trim(), 1))?;
        Ok(value.clamp(0, i128::from(u32::MAX)) as u64)
    };
    Ok(Some(CellPoint {
        row: rows.start,
        column: columns.start,
        offset: [offset("end-x")?, offset("end-y")?],
    }))
}
