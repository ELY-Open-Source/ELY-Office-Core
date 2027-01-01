//! Worksheet pages. One table for each printed area, continued over all of its pages.
use super::shaped::{Shaped, spoken};
use super::*;
use crate::sheet::{MarkKind, PlacedDrawing, PlacedMark, PlacedPage, PlacedText, SheetPages};
use crate::structure::{Role, Tree};
use eoc_model::{CellAddress, FillPattern, Model, Table};
use eoc_render::{MergeIndex, Rotation};
use eoc_table::print::PrintRect;
use eoc_table::workbook::table;
use eoc_text::FontIssue;
use std::collections::BTreeMap;
use std::sync::Arc;

mod scene;

/// The worksheet and the index of its print area.
type AreaKey = (ObjectId, usize);

#[derive(Default)]
struct Printed {
    rows: BTreeSet<u32>,
    columns: BTreeSet<u32>,
}

struct Area {
    cells: BTreeMap<(u32, u32), Node>,
    /// Repeated titles belong to the content only where they appear first.
    shown: BTreeSet<(u32, u32)>,
    section: Node,
    /// Drawings that already belong to the content.
    figures: BTreeSet<(u32, u32, String)>,
}

fn is_header(data: &Table, row: u32, column: u32) -> bool {
    data.structured_at(row, column)
        .is_some_and(|t| t.header && t.rows.start == row)
        || data
            .filters()
            .iter()
            .any(|f| f.rows.start == row && f.columns.contains(&column))
}

fn collect(model: &Model, pages: &[PlacedPage]) -> Result<BTreeMap<AreaKey, Printed>> {
    let mut areas = BTreeMap::<AreaKey, Printed>::new();
    for page in pages {
        let data = table(model, page.sheet)?;
        let source = &page.source;
        let area = areas.entry((page.sheet, source.area)).or_default();
        for region in source.regions() {
            area.rows.extend(region.rows);
            area.columns.extend(region.columns);
        }
        if let Some(grid) = data.grid() {
            area.rows.retain(|&row| !grid.rows.is_hidden(row));
            area.columns
                .retain(|&column| !grid.columns.is_hidden(column));
        }
    }
    Ok(areas)
}

// Blank cells stay in the tree, because a table with missing cells cannot be navigated.
fn cells(
    out: &mut Writer<'_>,
    tree: &mut Tree,
    parent: Node,
    data: &Table,
    index: usize,
    printed: &Printed,
) -> Result<Area> {
    let merges = MergeIndex::new(data).map_err(|_| PdfError::ResourceLimit)?;
    let root = tree.add(parent, Role::Table, (index, 0))?;
    let titles = data.print_settings();
    let mut nodes = BTreeMap::new();
    for &row in &printed.rows {
        out.check()?;
        let line = tree.add(root, Role::Row, (row as usize, 0))?;
        for &column in &printed.columns {
            let anchor = merges.anchor(row, column);
            // The first printed cell of a merge stands for it when its anchor is hidden.
            let (rows, columns) = merges
                .region(row, column)
                .unwrap_or((row..row + 1, column..column + 1));
            let first = (
                printed.rows.range(rows.clone()).next().copied(),
                printed.columns.range(columns.clone()).next().copied(),
            );
            if first != (Some(row), Some(column)) {
                continue;
            }
            let role = if titles
                .repeat_rows
                .as_ref()
                .is_some_and(|t| t.contains(&row))
                || is_header(data, row, column)
            {
                Role::Header
            } else if titles
                .repeat_columns
                .as_ref()
                .is_some_and(|t| t.contains(&column))
            {
                Role::RowHeader
            } else {
                Role::Cell
            };
            let cell = tree.add(line, role, (column as usize, 0))?;
            tree.get_mut(cell).spans = [
                printed.rows.range(rows).count() as u32,
                printed.columns.range(columns).count() as u32,
            ];
            nodes.insert(anchor, cell);
        }
    }
    Ok(Area {
        cells: nodes,
        shown: BTreeSet::new(),
        section: parent,
        figures: BTreeSet::new(),
    })
}

fn rectangle(page: &mut Page, rect: &PrintRect, operator: &str) -> Result<()> {
    writeln!(
        page.content,
        "{} {} {} {} re {operator}",
        pt(rect.x as i64),
        pt(rect.y as i64),
        pt(rect.width as i64),
        pt(rect.height as i64)
    )?;
    Ok(())
}

/// Pattern, ink and the bits of the pixel size and the origin.
type TileKey = (FillPattern, [u8; 3], u64, [u64; 2]);

struct Painter<'a, 'f> {
    out: Writer<'a>,
    tags: Tags,
    subsets: Subsets<'f>,
    base: Option<Arc<str>>,
    issues: BTreeMap<CellAddress, Vec<FontIssue>>,
    tiles: BTreeMap<TileKey, Id>,
}

impl Painter<'_, '_> {
    fn text(&mut self, page: &mut Page, item: &PlacedText, area: &mut Area) -> Result<()> {
        let at = (item.address.row, item.address.column);
        let node = if area.shown.insert(at) {
            let cell = *area.cells.get(&at).ok_or(PdfError::InvalidStructure)?;
            let node = self.tags.tree.add(cell, Role::Paragraph, (0, 0))?;
            self.tags.tree.get_mut(node).language =
                spoken(&item.runs, 0).filter(|tag| Some(tag) != self.base.as_ref());
            Some(node)
        } else {
            None
        };
        if let Some(clip) = &item.clip {
            page.content.push_str("q\n");
            rectangle(page, clip, "W n")?;
        }
        let turn = Rotation::new(item.angle);
        let scale = f64::from(item.percent) / 100.;
        let (a, b) = turn.apply(scale, 0., 0., 0.);
        let (c, d) = turn.apply(0., scale, 0., 0.);
        let issues = self
            .issues
            .get(&item.address)
            .map_or(&[][..], Vec::as_slice);
        for (index, ([x, y], line)) in item.lines.iter().enumerate() {
            let shaped = Shaped {
                text: &item.text,
                line,
                x: 0,
                baseline: 0,
                color: item.color,
                formats: &item.runs,
                issues,
            };
            let Some(value) = shaped.value()? else {
                continue;
            };
            let own = match node {
                Some(node) => {
                    page.begin(&mut self.out, &mut self.tags, node, (index, 0))?;
                    self.tags.tree.get(node).language.clone()
                }
                None => {
                    page.content
                        .push_str("/Artifact << /Type /Pagination /Subtype /Header >> BDC\n");
                    None
                }
            };
            writeln!(
                page.content,
                "q {} {} {} {} {} {} cm",
                real(a),
                real(b),
                real(c),
                real(d),
                pt(*x),
                pt(*y)
            )?;
            let own = own.or_else(|| self.base.clone());
            shaped.paint(&mut self.out, &mut self.subsets, page, value, own.as_ref())?;
            page.content.push_str("Q\nEMC\n");
        }
        if item.clip.is_some() {
            page.content.push_str("Q\n");
        }
        Ok(())
    }

    /// Drawings become images at 300 pixels per inch.
    fn drawing(
        &mut self,
        page: &mut Page,
        source: &PlacedPage,
        item: &PlacedDrawing,
        index: usize,
        area: &mut Area,
    ) -> Result<()> {
        let scale = 300. / 914_400.;
        let raster = item
            .raster(scale, source.source.percent, self.subsets.fonts())
            .map_err(|error| {
                eprintln!("stage=pdf_drawing at={:?} code={error:?}", item.cells);
                PdfError::ResourceLimit
            })?;
        let Some((canvas, corner)) = raster else {
            return Ok(());
        };
        let (width, height) = canvas.size();
        let id = image::surface(&mut self.out, &canvas.into_image())?;
        write!(page.images, " /Im{id} {id} 0 R")?;
        let emu = |v: u32| (f64::from(v) / scale).round() as i64;
        let ([x, y], w, h) = (corner.map(emu), emu(width), emu(height));
        let key = (
            item.cells.first_row,
            item.cells.first_column,
            item.name.clone(),
        );
        if area.figures.insert(key) {
            let node = self.tags.tree.add(area.section, Role::Figure, (index, 0))?;
            let alt = [&item.alt_text, &item.name]
                .into_iter()
                .find(|text| !text.is_empty());
            self.tags.tree.get_mut(node).alt = alt.cloned();
            self.tags.bounds(node, page.height, [x, y, w, h]);
            page.begin(&mut self.out, &mut self.tags, node, (0, 0))?;
        } else {
            page.content.push_str("/Artifact BMC\n");
        }
        writeln!(
            page.content,
            "q {} 0 0 {} {} {} cm /Im{id} Do Q\nEMC",
            pt(w),
            pt(-h),
            pt(x),
            pt(y + h)
        )?;
        Ok(())
    }

    // ISO 32000-1 §14.8.2.2. Running text and headings are not part of the content.
    fn mark(&mut self, page: &mut Page, mark: &PlacedMark) -> Result<()> {
        page.content.push_str(match mark.kind {
            MarkKind::Header => "/Artifact << /Type /Pagination /Subtype /Header >> BDC\n",
            MarkKind::Footer => "/Artifact << /Type /Pagination /Subtype /Footer >> BDC\n",
            MarkKind::Heading => "/Artifact << /Type /Pagination >> BDC\n",
        });
        for (rect, rgb) in &mark.rules {
            page.content.push_str(&color(*rgb));
            rectangle(page, rect, "f")?;
        }
        let scale = real(f64::from(mark.percent) / 100.);
        for ([x, y], line) in &mark.lines {
            let shaped = Shaped {
                text: &mark.text,
                line,
                x: 0,
                baseline: 0,
                color: [0; 3],
                formats: &mark.runs,
                issues: &mark.issues,
            };
            let Some(value) = shaped.value()? else {
                continue;
            };
            writeln!(
                page.content,
                "q {scale} 0 0 {scale} {} {} cm",
                pt(*x),
                pt(*y)
            )?;
            let own = self.base.clone();
            shaped.paint(&mut self.out, &mut self.subsets, page, value, own.as_ref())?;
            page.content.push_str("Q\n");
        }
        page.content.push_str("EMC\n");
        Ok(())
    }

    fn page(&mut self, page: &mut Page, source: &PlacedPage, area: &mut Area) -> Result<()> {
        writeln!(page.content, "q 1 0 0 -1 0 {} cm", pt(page.height))?;
        self.scene(page, source)?;
        for (index, (rect, rgb)) in source.fills.iter().enumerate() {
            if index.is_multiple_of(256) {
                self.out.check()?;
            }
            page.content.push_str("/Artifact BMC\n");
            page.content.push_str(&color(*rgb));
            rectangle(page, rect, "f")?;
            page.content.push_str("EMC\n");
        }
        for item in &source.texts {
            self.out.check()?;
            self.text(page, item, area)?;
        }
        for (index, item) in source.drawings.iter().enumerate() {
            self.out.check()?;
            self.drawing(page, source, item, index, area)?;
        }
        for mark in &source.marks {
            self.out.check()?;
            self.mark(page, mark)?;
        }
        page.content.push_str("Q\n");
        Ok(())
    }
}

pub(crate) fn encode(
    source: &SheetPages<'_>,
    options: &PdfOptions,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<PdfFile> {
    let mut out = Writer::new(cancelled)?;
    let model = source.snapshot().model();
    let base = options.language(model)?;
    let mut book = Book::new(&mut out)?;
    let mut tree = Tree::new();
    let printed = collect(model, source.pages())?;
    let mut sections = BTreeMap::new();
    let mut areas = BTreeMap::new();
    for (index, page) in source.pages().iter().enumerate() {
        let key = (page.sheet, page.source.area);
        if areas.contains_key(&key) {
            continue;
        }
        let section = match sections.get(&page.sheet) {
            Some(&node) => node,
            None => {
                let node = tree.add(Tree::ROOT, Role::Section, (index, 0))?;
                sections.insert(page.sheet, node);
                node
            }
        };
        let data = table(model, page.sheet)?;
        let area = cells(&mut out, &mut tree, section, data, index, &printed[&key])?;
        areas.insert(key, area);
    }
    let mut issues = BTreeMap::<CellAddress, Vec<FontIssue>>::new();
    for (address, issue) in source.font_issues() {
        issues.entry(*address).or_default().push(issue.clone());
    }
    for list in issues.values_mut() {
        // A title repeated on several pages reports the same ranges each time.
        list.sort_by_key(|issue| (issue.bytes.start, issue.bytes.end));
        list.dedup();
    }
    let mut painter = Painter {
        tags: Tags::new(&mut out, tree)?,
        out,
        subsets: Subsets::new(source.fonts()),
        base,
        issues,
        tiles: BTreeMap::new(),
    };
    let mut entries = Vec::new();
    let mut named = BTreeSet::new();
    for item in source.pages() {
        painter.out.check()?;
        let [width, height] = [item.width, item.height]
            .map(|v| i64::try_from(v).map_err(|_| PdfError::InvalidPage(item.physical)));
        let (width, height) = (width?, height?);
        let mut page = Page::dimensions(&mut painter.out, item.physical, width, height)?;
        book.add(&page)?;
        if named.insert(item.sheet) {
            entries.push(navigation::Bookmark {
                title: model
                    .sheet(item.sheet)
                    .map_or_else(|| item.physical.to_string(), |sheet| sheet.name.clone()),
                destination: format!("[{} 0 R /Fit]", page.id),
                level: 1,
            });
        }
        let area = areas
            .get_mut(&(item.sheet, item.source.area))
            .ok_or(PdfError::InvalidStructure)?;
        painter.page(&mut page, item, area)?;
        page.write(&mut painter.out, &mut painter.tags, book.tree, width)?;
    }
    let mut out = painter.out;
    painter.subsets.write(&mut out)?;
    book.outline = navigation::outline(&mut out, entries)?;
    book.finish(out, painter.tags, options, painter.base.as_deref())
}
