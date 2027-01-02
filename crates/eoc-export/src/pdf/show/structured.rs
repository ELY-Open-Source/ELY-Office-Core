use super::*;
use crate::show::gradient::Gradient;
use crate::show::structured::{Content, Grid, Structured};
use crate::structure::Role;
use eoc_model::{Fill, Object};

impl Painter<'_, '_> {
    pub(super) fn structured(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        item: &Item,
        data: &Structured,
        parent: Node,
        bounds: [i64; 4],
    ) -> Result<()> {
        let rect = item.bounds;
        writeln!(
            page.content,
            "q 1 0 0 1 {} {} cm\n0 0 {} {} re W n",
            pt(rect.left_emu),
            pt(rect.top_emu),
            pt(rect.width_emu as i64),
            pt(rect.height_emu as i64)
        )?;
        match &data.0 {
            Content::Table(grid) => {
                let cells = self.cells(parent, source, item.id, grid)?;
                self.table(page, grid, &cells)?;
            }
            Content::Chart(plot) => {
                let [w, h] = plot.size;
                writeln!(
                    page.content,
                    "{} 0 0 {} 0 0 cm",
                    points(rect.width_emu as f64 / f64::from(w)),
                    points(rect.height_emu as f64 / f64::from(h))
                )?;
                let key = self.next_key();
                let figure = self.tags.tree.add(parent, Role::Figure, key)?;
                let Object::Chart(chart) = source.snapshot.model().object(item.id)? else {
                    return Err(PdfError::Unsupported(item.id));
                };
                if chart.title.trim().is_empty() {
                    self.missing.push(item.id);
                } else {
                    self.tags.tree.get_mut(figure).alt = Some(chart.title.clone());
                }
                self.tags.bounds(figure, page.height, bounds);
                self.brush()
                    .chart(page, &plot.layout, plot.size, Some(figure))?;
            }
        }
        page.content.push_str("Q\n");
        Ok(())
    }

    fn table(
        &mut self,
        page: &mut Page,
        grid: &Grid,
        cells: &BTreeMap<(u32, u32), Node>,
    ) -> Result<()> {
        if let Some((fill, size)) = &grid.ground {
            let [left, top] = grid.outside;
            let [width, height] = size.map(|side| pt(side as i64));
            writeln!(
                page.content,
                "/Artifact BMC\nq 1 0 0 1 {} {} cm",
                pt(left),
                pt(top)
            )?;
            if let Fill::Solid([r, g, b, alpha]) = *fill {
                self.paints.opacity(page, alpha)?;
                writeln!(
                    page.content,
                    "{}0 0 {width} {height} re f",
                    color([r, g, b])
                )?;
            } else if let Some(gradient) = Gradient::new(fill, *size) {
                writeln!(page.content, "0 0 {width} {height} re W n")?;
                let lost = PdfError::InvalidStructure;
                self.paints
                    .gradient(&mut self.out, page, gradient, u8::MAX, lost)?;
            }
            page.content.push_str("Q\nEMC\n");
        }
        let mut current = None;
        if !grid.bands.is_empty() {
            page.content.push_str("/Artifact BMC\n");
            for (i, band) in grid.bands.iter().enumerate() {
                if i.is_multiple_of(128) {
                    self.out.check()?;
                }
                let [x1, y1, x2, y2] = band.rect;
                let [r, g, b, alpha] = band.color;
                let clear = alpha != u8::MAX;
                if clear {
                    page.content.push_str("q\n");
                    self.paints.opacity(page, alpha)?;
                }
                writeln!(
                    page.content,
                    "{}{} {} {} {} re f",
                    color([r, g, b]),
                    pt(x1),
                    pt(y1),
                    pt(x2 - x1),
                    pt(y2 - y1)
                )?;
                if clear {
                    page.content.push_str("Q\n");
                }
            }
            page.content.push_str("EMC\n");
        }
        for label in &grid.labels {
            let row = &label.line;
            let cell = *cells.get(&label.cell).ok_or(PdfError::InvalidStructure)?;
            let node = match current {
                Some((owner, node)) if owner == cell => node,
                _ => {
                    let key = self.next_key();
                    self.tags.tree.add(cell, Role::Paragraph, key)?
                }
            };
            current = Some((cell, node));
            if label.angle == 0 {
                self.line(page, row, &label.formats, Some(node))?;
            } else {
                let s = label.angle.signum();
                writeln!(
                    page.content,
                    "q 0 {s} {} 0 {} {} cm",
                    -s,
                    pt(row.x),
                    pt(row.baseline)
                )?;
                let local = Line {
                    x: 0,
                    baseline: 0,
                    color: row.color,
                    text: row.text.clone(),
                    line: row.line.clone(),
                };
                self.line(page, &local, &label.formats, Some(node))?;
                page.content.push_str("Q\n");
            }
        }
        Ok(())
    }
}
