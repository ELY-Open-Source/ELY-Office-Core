use super::{Band, Caption, Error, Grid, Result, SlideRect, SlideSize, charge};
use crate::sheet;
use crate::show::scene;
use eoc_model::{
    Cell, CellAddress, CellKind, CellLayout, EMU_PER_TWIP, GridTracks, ModelError, ObjectId,
    Snapshot, Table,
};
use eoc_render::layout_slide_text;
use eoc_table::format::Locale;
use eoc_text::{FontIssue, Fonts};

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

/// A table grows downwards where its text needs more room than the file gives it, up to the lower
/// edge of the slide.
pub(super) fn layout(
    snapshot: &Snapshot,
    id: ObjectId,
    table: &Table,
    (bounds, slide): (SlideRect, SlideSize),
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
            size: [width, 0],
            outside: [0; 2],
            ground: None,
            bands: Vec::new(),
            labels: Vec::new(),
        },
        edges: edges::Edges::default(),
    };
    let default = CellLayout::default();
    let mut cells = Vec::new();
    for (key, cell) in table.cells() {
        let layout = style.and_then(|s| s.cells.get(&key)).unwrap_or(&default);
        charge(painter.remaining, size_of::<Spot<'_>>())?;
        cells.push(painter.spot(key, cell, layout)?);
    }
    let blank = Cell::default();
    if let Some(style) = style {
        for (&key, layout) in &style.cells {
            if table.cell(key.0, key.1).is_none() {
                charge(painter.remaining, size_of::<Spot<'_>>())?;
                cells.push(painter.spot(key, &blank, layout)?);
            }
        }
    }
    painter.grow(&cells)?;
    let height = painter.y[painter.y.len() - 1];
    let floor = slide.height_emu as i64 - bounds.top_emu;
    painter.output.size[1] = height.min(floor.max(bounds.height_emu as i64));
    painter.output.ground = style
        .and_then(|style| style.ground.clone())
        .map(|fill| (fill, [width as u64, height as u64]));
    for spot in cells {
        painter.cell(spot)?;
    }
    painter.edges.draw(&mut painter.output, painter.remaining)?;
    let mut output = painter.output;
    let [width, height] = output.size;
    output.fit([
        bounds.left_emu,
        bounds.top_emu,
        slide.width_emu as i64 - bounds.left_emu - width,
        floor - height,
    ]);
    Ok(output)
}

/// A cell with the text that it shows.
struct Spot<'a> {
    at: CellAddress,
    cell: &'a Cell,
    style: &'a CellLayout,
    text: String,
    /// The color of a number format goes before that of the text.
    color: Option<[u8; 3]>,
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
        color: [u8; 4],
        remaining: &mut usize,
    ) -> Result<()> {
        if x < right && y < bottom {
            charge(remaining, size_of::<Band>())?;
            let rect = [x, y, right, bottom];
            self.bands.push(Band { rect, color });
        }
        Ok(())
    }

    /// Makes room for the outer half of the lines around the table, as far as the slide goes:
    /// `room` at the left, top, right and bottom, negative where the table leaves it. What lies
    /// further out is cut off.
    fn fit(&mut self, room: [i64; 4]) {
        let [w, h] = self.size;
        let mut reach = [0; 4];
        for Band { rect, .. } in &self.bands {
            let past = [-rect[0], -rect[1], rect[2] - w, rect[3] - h];
            for (reach, past) in reach.iter_mut().zip(past) {
                *reach = past.max(*reach);
            }
        }
        for (reach, room) in reach.iter_mut().zip(room) {
            *reach = (*reach).min(room);
        }
        let [left, top, right, bottom] = reach;
        self.size = [(w + left + right).max(0), (h + top + bottom).max(0)];
        self.outside = [left, top];
        let [w, h] = self.size;
        self.bands.retain_mut(|Band { rect, .. }| {
            *rect = [
                (rect[0] + left).max(0),
                (rect[1] + top).max(0),
                (rect[2] + left).min(w),
                (rect[3] + top).min(h),
            ];
            rect[0] < rect[2] && rect[1] < rect[3]
        });
        for label in &mut self.labels {
            label.line.x += left;
            label.line.baseline += top;
        }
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

/// The place of a point of the box after a quarter turn around the center of the box.
fn turned([x, y]: [i64; 2], angle: i32, [w, h]: [i64; 2]) -> [i64; 2] {
    match angle.signum() {
        1 => [(w + h) / 2 - y, (h - w) / 2 + x],
        -1 => [(w - h) / 2 + y, (w + h) / 2 - x],
        _ => [x, y],
    }
}

/// The turn of a row between a half turn to the left and one to the right.
fn angle(rotation: i32) -> i32 {
    const TURN: i32 = 360 * 60_000;
    let angle = rotation.rem_euclid(TURN);
    if angle > TURN / 2 {
        angle - TURN
    } else {
        angle
    }
}

impl<'a> Builder<'_> {
    fn spot(
        &self,
        (row, column): (u32, u32),
        cell: &'a Cell,
        style: &'a CellLayout,
    ) -> Result<Spot<'a>> {
        if !style.nested.is_empty() {
            return Err(Error::UnsupportedObject(self.id));
        }
        let at = CellAddress {
            table: self.id,
            row,
            column,
        };
        let (text, color) = value(self.snapshot, self.table, at, cell)?;
        Ok(Spot {
            at,
            cell,
            style,
            text,
            color,
        })
    }

    /// The edges of a cell from left to right and its range of rows.
    fn place(&self, spot: &Spot<'_>) -> ([i64; 2], std::ops::Range<usize>) {
        let (row, col) = (spot.at.row as usize, spot.at.column as usize);
        let right = col + spot.cell.column_span as usize;
        let sides = [self.x[col], self.x[right]];
        (
            [sides[0].min(sides[1]), sides[0].max(sides[1])],
            row..row + spot.cell.row_span as usize,
        )
    }

    /// Every row gets at least the height that the text of its cells needs, also an empty text. What
    /// a cell over several rows still lacks goes to the last of them. Turned text wraps at the
    /// height that the file states. Measured in PowerPoint 16.0.20625.
    fn grow(&mut self, cells: &[Spot<'_>]) -> Result<()> {
        let mut heights: Vec<i64> = self.y.array_windows().map(|[a, b]| b - a).collect();
        let (single, tall): (Vec<_>, Vec<_>) =
            cells.iter().partition(|spot| spot.cell.row_span == 1);
        for spot in single.into_iter().chain(tall) {
            let ([left, right], rows) = self.place(spot);
            let given: i64 = heights[rows.clone()].iter().sum();
            if left == right || given == 0 {
                continue;
            }
            let size = [(right - left) as u64, given as u64];
            let mut content = self
                .snapshot
                .model()
                .slide_cell(spot.at, spot.text.clone(), size)?;
            if content.writing != eoc_model::BoxWriting::Horizontal {
                continue;
            }
            content.fit = eoc_model::BoxFit::ResizeShape;
            let needed = i64::try_from(layout_slide_text(self.fonts, &content)?.height)
                .map_err(|_| Error::Limit)?;
            if needed > given {
                heights[rows.end - 1] += needed - given;
            }
        }
        let mut edge = 0i64;
        for (place, height) in self.y[1..].iter_mut().zip(heights) {
            edge = edge.checked_add(height).ok_or(Error::Limit)?;
            *place = edge;
        }
        Ok(())
    }

    fn cell(&mut self, spot: Spot<'_>) -> Result<()> {
        let ([x1, x2], rows) = self.place(&spot);
        let [y1, y2] = [self.y[rows.start], self.y[rows.end]];
        if x1 == x2 || y1 == y2 {
            return Ok(());
        }
        let Spot {
            at, cell, style, ..
        } = spot;
        if let Some([r, g, b]) = style.fill {
            let rgba = [r, g, b, 255 - style.transparency];
            self.output.band([x1, y1, x2, y2], rgba, self.remaining)?;
        }
        let col = at.column as usize;
        self.edges.insert(
            &self.x[col..=col + cell.column_span as usize],
            &self.y[rows.start..=rows.end],
            style.borders,
            self.remaining,
        )?;
        if spot.text.is_empty() {
            return Ok(());
        }
        let size = [x2 - x1, y2 - y1];
        let content =
            self.snapshot
                .model()
                .slide_cell(at, spot.text, size.map(|side| side as u64))?;
        let [top, right, bottom, left] = content.margins;
        if left + right >= content.width || top + bottom >= content.height {
            return Err(Error::TextOverflow(self.id));
        }
        if content
            .paragraphs
            .iter()
            .any(|p| p.format.hidden == Some(true))
        {
            return Ok(());
        }
        let mut frame = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: content.width,
            height_emu: content.height,
        };
        let (rows, _) = scene::text(
            &content,
            &mut frame,
            (Error::UnsupportedObject(self.id), None),
            self.fonts,
            self.issues,
            self.remaining,
            &mut || false,
        )?;
        for row in rows {
            let mut line = row.data;
            if line.line.clusters.is_empty() {
                continue;
            }
            let angle = angle(row.rotation);
            if !row.label {
                let plain = &content.paragraphs[row.paragraph].format;
                line.color = spot.color.or(plain.color_rgb).unwrap_or_default();
                for cluster in line.line.clusters.iter().filter(|c| c.advance > 0) {
                    let format = scene::format_at(&row.formats, cluster.bytes.start);
                    let Some([r, g, b]) = format.unwrap_or(plain).highlight_rgb else {
                        continue;
                    };
                    let top = line.baseline - line.line.ascent;
                    let start = line.x + cluster.start;
                    let far = [start + cluster.advance, top + line.line.thickness];
                    let [ax, ay] = turned([start, top], angle, size);
                    let [bx, by] = turned(far, angle, size);
                    let rect = [
                        x1 + ax.min(bx),
                        y1 + ay.min(by),
                        x1 + ax.max(bx),
                        y1 + ay.max(by),
                    ];
                    self.output.band(rect, [r, g, b, 255], self.remaining)?;
                }
            }
            let [x, baseline] = turned([line.x, line.baseline], angle, size);
            line.x = x1 + x;
            line.baseline = y1 + baseline;
            // The bands hold the highlights already.
            let mut formats = row.formats.to_vec();
            for run in &mut formats {
                run.format.highlight_rgb = None;
                if spot.color.is_some() {
                    run.format.color_rgb = None;
                }
            }
            self.output.labels.push(Caption {
                cell: (at.row, at.column),
                line,
                formats: formats.into(),
                angle,
            });
        }
        Ok(())
    }
}
