use super::{Band, Caption, Error, Grid, Line, Result, SlideRect, charge};
use crate::sheet;
use eoc_model::{
    Alignment, Cell, CellAddress, CellDirection, CellKind, CellLayout, EMU_PER_TWIP, EditTarget,
    GridTracks, ModelError, ObjectId, Snapshot, Table, VerticalAlign,
};
use eoc_render::{styled_ranges, text_style};
use eoc_table::format::Locale;
use eoc_text::{FontIssue, Fonts, Justification, Paragraph, TextStyle};
use std::sync::Arc;

mod edges;

fn axis(
    count: u32,
    extent: u64,
    tracks: Option<&GridTracks>,
    twips: impl Fn(u32) -> Option<u32>,
    remaining: &mut usize,
) -> Result<Vec<i64>> {
    let n = u64::from(count);
    let len = count as usize + 1;
    charge(remaining, len * size_of::<i64>())?;
    let weight = |i: u32| {
        if tracks.is_some_and(|g| g.is_hidden(i)) {
            return 0;
        }
        tracks
            .and_then(|g| g.size(i))
            .or_else(|| {
                twips(i)
                    .filter(|&v| v != 0)
                    .map(|v| u64::from(v) * EMU_PER_TWIP as u64)
            })
            .unwrap_or_else(|| extent / n + u64::from(u64::from(i) < extent % n))
    };
    let total = (0..count).map(|i| u128::from(weight(i))).sum::<u128>();
    let mut edges = Vec::with_capacity(len);
    edges.push(0);
    let mut sum = 0u128;
    for i in 0..count {
        sum += u128::from(weight(i));
        let point = sum
            .checked_mul(u128::from(extent))
            .and_then(|v| v.checked_add(total / 2))
            .ok_or(Error::Limit)?;
        edges.push(i64::try_from(point / total.max(1)).map_err(|_| Error::Limit)?);
    }
    Ok(edges)
}

pub(super) fn layout(
    snapshot: &Snapshot,
    id: ObjectId,
    table: &Table,
    bounds: SlideRect,
    fonts: &mut Fonts,
    issues: &mut Vec<FontIssue>,
    remaining: &mut usize,
) -> Result<Grid> {
    if u64::from(table.rows()) * u64::from(table.columns()) > 1_048_576 {
        return Err(Error::Limit);
    }
    if !table.annotations().is_empty() || !table.formula_regions().is_empty() {
        return Err(Error::UnsupportedObject(id));
    }
    let style = table.document_layout();
    let tracks = table.grid();
    let mut x = axis(
        table.columns(),
        bounds.width_emu,
        tracks.map(|g| &g.columns),
        |i| style?.widths.get(i as usize).copied(),
        remaining,
    )?;
    let y = axis(
        table.rows(),
        bounds.height_emu,
        tracks.map(|g| &g.rows),
        |i| style?.rows.get(&i)?.height,
        remaining,
    )?;
    let width = bounds.width_emu as i64;
    let height = bounds.height_emu as i64;
    if tracks.is_some_and(|g| g.rtl) {
        for v in &mut x {
            *v = width - *v;
        }
    }
    let mut painter = Builder {
        snapshot,
        id,
        table,
        fonts,
        issues,
        remaining,
        x,
        y,
        output: Grid {
            size: [width, height],
            bands: Vec::new(),
            labels: Vec::new(),
        },
        edges: edges::Edges::default(),
    };
    let default = CellLayout::default();
    for (key, cell) in table.cells() {
        let layout = style.and_then(|s| s.cells.get(&key)).unwrap_or(&default);
        painter.cell(key, cell, layout)?;
    }
    if let Some(style) = style {
        for (&key, layout) in &style.cells {
            if table.cell(key.0, key.1).is_none() {
                painter.cell(key, &Cell::default(), layout)?;
            }
        }
    }
    painter.edges.draw(&mut painter.output, painter.remaining)?;
    Ok(painter.output)
}

struct Builder<'a> {
    snapshot: &'a Snapshot,
    id: ObjectId,
    table: &'a Table,
    fonts: &'a mut Fonts,
    issues: &'a mut Vec<FontIssue>,
    remaining: &'a mut usize,
    x: Vec<i64>,
    y: Vec<i64>,
    output: Grid,
    edges: edges::Edges,
}

impl Grid {
    fn band(
        &mut self,
        [x, y, right, bottom]: [i64; 4],
        color: [u8; 3],
        remaining: &mut usize,
    ) -> Result<()> {
        let [w, h] = self.size;
        let rect = [x.max(0), y.max(0), right.min(w), bottom.min(h)];
        if rect[0] < rect[2] && rect[1] < rect[3] {
            charge(remaining, size_of::<Band>())?;
            self.bands.push(Band { rect, color });
        }
        Ok(())
    }
}

fn value(
    snapshot: &Snapshot,
    table: &Table,
    at: CellAddress,
    source: &Cell,
) -> Result<(String, Option<[u8; 3]>)> {
    if matches!(
        table.cell_kind(at.row, at.column),
        CellKind::Blank | CellKind::Text
    ) && table.number_format(at.row, at.column).is_none()
    {
        return Ok((source.text.clone(), None));
    }
    let map = |error| match error {
        sheet::SheetError::Model(error) => Error::Model(error),
        sheet::SheetError::Limit => Error::Limit,
        _ => Error::UnsupportedObject(at.table),
    };
    let model = snapshot.model();
    let locale = match model.document_language() {
        None => Locale::default(),
        Some(tag) if tag.eq_ignore_ascii_case("und") => Locale::default(),
        Some(tag) => Locale::from_tag(tag).map_err(|_| ModelError::InvalidCalculationSettings)?,
    };
    let raw = sheet::value(snapshot, table, at).map_err(map)?;
    let formatted = sheet::format(
        table,
        at,
        &raw,
        locale,
        model.calculation_settings().date_system,
    )
    .map_err(map)?;
    if formatted.fill.is_some() || !formatted.padding.is_empty() {
        return Err(Error::UnsupportedObject(at.table));
    }
    Ok((
        formatted.text,
        formatted.color.and_then(|color| color.default_rgb()),
    ))
}

impl Builder<'_> {
    fn cell(&mut self, (r, c): (u32, u32), cell: &Cell, style: &CellLayout) -> Result<()> {
        let row = r as usize;
        let col = c as usize;
        if self.x[col] == self.x[col + 1] || self.y[row] == self.y[row + 1] {
            return Ok(());
        }
        if !style.nested.is_empty() {
            return Err(Error::UnsupportedObject(self.id));
        }
        let right = col + cell.column_span as usize;
        let bottom = row + cell.row_span as usize;
        let x1 = self.x[col].min(self.x[right]);
        let x2 = self.x[col].max(self.x[right]);
        let y1 = self.y[row];
        let y2 = self.y[bottom];
        if let Some(rgb) = style.fill {
            self.output.band([x1, y1, x2, y2], rgb, self.remaining)?;
        }
        self.edges.insert(
            &self.x[col..=right],
            &self.y[row..=bottom],
            style.borders,
            self.remaining,
        )?;
        let at = CellAddress {
            table: self.id,
            row: r,
            column: c,
        };
        let (value, color) = value(self.snapshot, self.table, at, cell)?;
        if value.is_empty() {
            return Ok(());
        }
        charge(self.remaining, value.len())?;
        let model = self.snapshot.model();
        let formats = model.layout_formats(EditTarget::Cell(at))?;
        let base = if let Some(run) = formats.first().filter(|f| f.bytes.start == 0) {
            run.format.clone()
        } else {
            let mut format = model
                .object_style(self.id)?
                .map(|id| model.resolve_style(id))
                .transpose()?
                .unwrap_or_default();
            format.overlay(&style.format);
            if let Some(id) = cell.style {
                format.overlay(&model.resolve_style(id)?);
            }
            if self.table.grid().is_some_and(|grid| grid.is_bold(r, c)) {
                format.bold = Some(true);
            }
            format
        };
        if base.hidden == Some(true) {
            return Ok(());
        }
        let [top, right, bottom, left] = self
            .table
            .document_layout()
            .map(|d| d.cell_margins(r, c))
            .unwrap_or_default()
            .map(|n| i64::from(n) * EMU_PER_TWIP);
        let [x, y, w, h] = [
            x1 + left,
            y1 + top,
            x2 - x1 - left - right,
            y2 - y1 - top - bottom,
        ];
        if w <= 0 || h <= 0 {
            return Err(Error::TextOverflow(self.id));
        }
        let mut direction = style.direction;
        if direction == CellDirection::LeftToRight
            && let Some(grid) = self.table.grid()
        {
            direction = grid.direction(r, c);
        }
        let rotation = match direction {
            CellDirection::LeftToRight | CellDirection::RightToLeft => 0,
            CellDirection::TopToBottom => 90 * 60_000,
            CellDirection::BottomToTop => -90 * 60_000,
        };
        let (limit, height) = if rotation == 0 { (w, h) } else { (h, w) };
        let rtl = direction == CellDirection::RightToLeft;
        let alignment = style.horizontal.unwrap_or(Alignment::Start);
        let mut text = text_style(&TextStyle::default(), &base);
        if let Some(language) = &base.language {
            text.language.clone_from(language);
        }
        let mut paragraph = Paragraph::new(limit, text.size_emu);
        if rtl {
            paragraph.rtl = Some(true);
        }
        paragraph.justify = match alignment {
            Alignment::Justify => Justification::Justify,
            Alignment::Distribute => Justification::Distribute,
            _ => Justification::None,
        };
        let ranges = if value == cell.text {
            styled_ranges(&text, formats)
        } else {
            Vec::new()
        };
        let shaped = self.fonts.layout(&value, &text, &ranges, &paragraph)?;
        self.issues.extend(shaped.issues);
        let total = shaped
            .lines
            .iter()
            .try_fold(0i64, |sum, line| sum.checked_add(line.thickness))
            .ok_or(Error::Limit)?;
        if total > height {
            return Err(Error::TextOverflow(self.id));
        }
        let mut dy = match style.vertical {
            VerticalAlign::Top => 0,
            VerticalAlign::Center => (height - total) / 2,
            VerticalAlign::Bottom => height - total,
        };
        let text: Arc<str> = value.into();
        let color = color.or(base.color_rgb).unwrap_or_default();
        for line in shaped.lines {
            crate::show::layout::charge_line(&line, self.remaining)?;
            if line.advance > limit || line.thickness <= 0 {
                return Err(Error::TextOverflow(self.id));
            }
            let dx = match alignment {
                Alignment::Center => (limit - line.advance) / 2,
                Alignment::Start if rtl => limit - line.advance,
                Alignment::End if !rtl => limit - line.advance,
                _ => 0,
            };
            let offset = dy + line.ascent;
            let (origin, baseline) = match rotation.cmp(&0) {
                std::cmp::Ordering::Less => (x + offset, y + h - dx),
                std::cmp::Ordering::Greater => (x + w - offset, y + dx),
                std::cmp::Ordering::Equal => (x + dx, y + offset),
            };
            if let Some(rgb) = base.highlight_rgb {
                let (end, bottom) = (dx + line.advance, dy + line.thickness);
                let rect = match rotation.cmp(&0) {
                    std::cmp::Ordering::Less => [x + dy, y + h - end, x + bottom, y + h - dx],
                    std::cmp::Ordering::Greater => [x + w - bottom, y + dx, x + w - dy, y + end],
                    std::cmp::Ordering::Equal => [x + dx, y + dy, x + end, y + bottom],
                };
                self.output.band(rect, rgb, self.remaining)?;
            }
            dy += line.thickness;
            if !line.clusters.is_empty() {
                let line = Line {
                    text: text.clone(),
                    line,
                    x: origin,
                    baseline,
                    color,
                };
                self.output.labels.push(Caption {
                    cell: (r, c),
                    line,
                    angle: rotation,
                });
            }
        }
        Ok(())
    }
}
