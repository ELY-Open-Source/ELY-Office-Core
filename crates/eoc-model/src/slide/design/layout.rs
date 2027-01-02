use super::{
    BoxFit, BoxOverflow, BoxVertical, BoxWriting, ModelError, Range, ResolvedBox, ResolvedParagraph,
};
use crate::{Alignment, EMU_PER_TWIP, LineSpacing};

const FULL: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasuredLine<T> {
    pub bytes: Range<usize>,
    /// Offset from the column origin after indentation and horizontal alignment.
    pub x: i64,
    pub width: u64,
    /// How far a mark at the end stands out of the column, beyond the width.
    pub hanging: u64,
    pub height: u64,
    pub payload: T,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxLine<T> {
    pub paragraph: usize,
    pub column: u16,
    pub bytes: Range<usize>,
    /// Bounds in the shape's physical axes before applying its independent text rotation.
    pub x: i64,
    pub y: i64,
    pub width: u64,
    pub height: u64,
    pub payload: T,
    pub overflow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxLayout<T> {
    pub width: u64,
    pub height: u64,
    pub scale: u32,
    /// First byte of the first line outside its column, including retained overflow lines.
    pub overflow: Option<usize>,
    pub lines: Vec<BoxLine<T>>,
}

struct Row<T> {
    line: BoxLine<T>,
    hanging: u64,
    before: u64,
    after: u64,
    column_break: bool,
    together: u64,
}

fn add(a: u64, b: u64) -> Result<u64, ModelError> {
    a.checked_add(b).ok_or(ModelError::ResourceLimit)
}

fn distance(n: u64) -> Result<i64, ModelError> {
    i64::try_from(n).map_err(|_| ModelError::ResourceLimit)
}

impl BoxWriting {
    fn logical_margins(self, [top, right, bottom, left]: [u64; 4]) -> [u64; 4] {
        match self {
            Self::Horizontal => [top, right, bottom, left],
            Self::Vertical270 => [left, top, right, bottom],
            Self::MongolianVertical | Self::WordArtVertical => [left, bottom, right, top],
            _ => [right, bottom, left, top],
        }
    }

    fn physical<T>(self, layout: &mut BoxLayout<T>) -> Result<(), ModelError> {
        if self == Self::Horizontal {
            return Ok(());
        }
        std::mem::swap(&mut layout.width, &mut layout.height);
        let reverse = |extent, origin: i64, size| {
            distance(extent)?
                .checked_sub_unsigned(size)
                .and_then(|end| end.checked_sub(origin))
                .ok_or(ModelError::ResourceLimit)
        };
        for line in &mut layout.lines {
            (line.x, line.y) = match self {
                Self::Vertical270 => (line.y, reverse(layout.height, line.x, line.width)?),
                Self::MongolianVertical | Self::WordArtVertical => (line.y, line.x),
                _ => (reverse(layout.width, line.y, line.height)?, line.x),
            };
            std::mem::swap(&mut line.width, &mut line.height);
        }
        Ok(())
    }
}

fn compressed(height: u64, spacing: Option<LineSpacing>, fit: BoxFit) -> u64 {
    let BoxFit::Scaled { line_reduction, .. } = fit else {
        return height;
    };
    let factor = match spacing {
        Some(LineSpacing::Auto(n)) if n > 0 => n,
        None => 240,
        _ => return height,
    };
    // DrawingML subtracts percentage points only from proportional line spacing.
    let amount = u128::from(height) * u128::from(line_reduction) * 240
        / (u128::from(factor) * u128::from(FULL));
    height
        .saturating_sub(amount.min(u128::from(height)) as u64)
        .max(1)
}

fn spacing(
    twips: Option<u32>,
    lines: Option<i32>,
    thickness: u64,
    scale: u32,
) -> Result<u64, ModelError> {
    let n = if let Some(lines) = lines {
        (u128::from(thickness) * u128::from(lines.max(0) as u32) + 50) / 100
    } else {
        (u128::from(twips.unwrap_or(0)) * EMU_PER_TWIP as u128 * u128::from(scale)
            + u128::from(FULL / 2))
            / u128::from(FULL)
    };
    u64::try_from(n).map_err(|_| ModelError::ResourceLimit)
}

fn place<T>(rows: &mut [Row<T>], height: u64, columns: u16) -> Result<bool, ModelError> {
    let mut column = 0;
    let mut y = 0;
    let mut fits = true;
    let mut outside = false;
    for row in rows {
        let needed = if row.together <= height {
            row.together.max(row.line.height)
        } else {
            row.line.height
        };
        let begin = add(y, row.before)?;
        if row.column_break || (y > 0 && add(begin, needed)? > height) {
            if column + 1 < columns {
                column += 1;
                y = 0;
            } else if row.column_break {
                outside = true;
            }
        }
        let top = add(y, row.before)?;
        let bottom = add(top, row.line.height)?;
        row.line.column = column;
        row.line.y = distance(top)?;
        row.line.overflow = outside || bottom > height;
        fits &= !row.line.overflow;
        y = add(bottom, row.after)?;
    }
    Ok(fits)
}

fn resize<T>(rows: &mut [Row<T>], columns: u16, original: u64) -> Result<u64, ModelError> {
    let mut low = 1;
    let mut high = 1;
    for row in rows.iter() {
        high = add(high, add(add(row.before, row.line.height)?, row.after)?)?;
    }
    if !place(rows, high, columns)? {
        return Ok(original);
    }
    while low < high {
        let middle = low + (high - low) / 2;
        if place(rows, middle, columns)? {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Ok(low)
}

/// Text that is taller than its box keeps its middle or its lower edge and runs over upwards, as in
/// PowerPoint 16.0.20625. `over` is false where it stays below the upper edge.
fn align<T>(
    rows: &mut [Row<T>],
    height: u64,
    vertical: BoxVertical,
    over: bool,
) -> Result<(), ModelError> {
    for column in rows.chunk_by_mut(|a, b| a.line.column == b.line.column) {
        let Some(last) = column.last() else { continue };
        let used = add(last.line.y as u64, last.line.height)?;
        if over && used > height {
            let rise = match vertical {
                BoxVertical::Top => 0,
                BoxVertical::Center => (used - height) / 2,
                BoxVertical::Bottom | BoxVertical::Justified | BoxVertical::Distributed => {
                    used - height
                }
            };
            let rise = distance(rise)?;
            for row in column {
                row.line.y -= rise;
            }
            continue;
        }
        let space = u128::from(height.saturating_sub(used));
        let n = column.len() as u128;
        for (index, row) in column.iter_mut().enumerate() {
            let i = index as u128;
            let offset = match vertical {
                BoxVertical::Top => 0,
                BoxVertical::Center => space / 2,
                BoxVertical::Bottom => space,
                BoxVertical::Justified if n > 1 => i * space / (n - 1),
                BoxVertical::Justified => 0,
                BoxVertical::Distributed => (2 * i + 1) * space / (2 * n),
            };
            row.line.y = distance(add(row.line.y as u64, offset as u64)?)?;
        }
    }
    Ok(())
}

impl ResolvedBox {
    /// From the sides of the box to the text: what the outline keeps free, then the margins.
    fn text_insets(&self) -> Result<[u64; 4], ModelError> {
        let Some(form) = &self.style.form else {
            return Ok(self.margins);
        };
        let size = [self.width, self.height];
        let [left, top, right, bottom] = form.layout(size).ok_or(ModelError::InvalidLocation)?.text;
        let [width, height] = size.map(|v| v as i64);
        // The room beside the text mirrors with the outline, its margins do not. Text that a vertical
        // flip turns round sees the other side.
        let mut sides = [width - right, left];
        if self.style.flip_x != self.style.flip_y {
            sides.reverse();
        }
        let mut insets = self.margins;
        for (inset, free) in insets
            .iter_mut()
            .zip([top, sides[0], height - bottom, sides[1]])
        {
            *inset = add(*inset, free.max(0) as u64)?;
        }
        Ok(insets)
    }

    /// Measurement receives a paragraph index, effective runs, column width in EMU and font scale.
    pub fn layout<T, E: From<ModelError>>(
        &self,
        mut measure: impl FnMut(usize, &ResolvedParagraph, u64, u32) -> Result<Vec<MeasuredLine<T>>, E>,
    ) -> Result<BoxLayout<T>, E> {
        self.fit.validate()?;
        if !(1..=16).contains(&self.columns) {
            return Err(ModelError::InvalidLocation.into());
        }
        let [top, right, bottom, left] = self.writing.logical_margins(self.text_insets()?);
        let (inline, block) = if self.writing == BoxWriting::Horizontal {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        };
        let gaps = u64::from(self.columns - 1)
            .checked_mul(self.column_gap)
            .ok_or(ModelError::ResourceLimit)?;
        let horizontal = add(add(left, right)?, gaps)?;
        let vertical = add(top, bottom)?;
        let columns = u64::from(self.columns);
        let available = inline.saturating_sub(horizontal) / columns;
        let mut trial = |scale: u32| -> Result<BoxLayout<T>, E> {
            let mut column_width = available;
            let mut width = inline;
            let mut rows = self.measure(column_width.max(1), scale, &mut measure)?;
            let mut height = block;
            let mut inner = height.saturating_sub(vertical);
            if self.fit == BoxFit::ResizeShape {
                if !self.wrap {
                    let mut required = column_width;
                    for row in &rows {
                        required = required.max(add(row.line.x.max(0) as u64, row.line.width)?);
                    }
                    if required > column_width {
                        column_width = required;
                        let usable = required
                            .checked_mul(columns)
                            .ok_or(ModelError::ResourceLimit)?;
                        width = add(horizontal, usable)?;
                        rows = self.measure(column_width, scale, &mut measure)?;
                    }
                }
                inner = resize(&mut rows, self.columns, inner)?;
                height = add(inner, vertical)?;
            }
            distance(width)?;
            distance(height)?;
            place(&mut rows, inner, self.columns)?;
            // PowerPoint shows clipped text in another way, and columns were not measured.
            let over = self.columns == 1 && self.vertical_overflow == BoxOverflow::Visible;
            align(&mut rows, inner, self.vertical, over)?;
            // PowerPoint centres text as a whole when all of its paragraphs are centred. A line that
            // is too wide then takes the others along to the left.
            let centred = self.wrap
                && self.columns == 1
                && self.writing == BoxWriting::Horizontal
                && self
                    .paragraphs
                    .iter()
                    .all(|paragraph| paragraph.alignment == Alignment::Center);
            let widest = rows
                .iter()
                .map(|row| row.line.width + row.hanging)
                .max()
                .unwrap_or(0);
            let shift = if centred {
                distance(widest.saturating_sub(column_width) / 2)?
            } else {
                0
            };
            let mut result = BoxLayout {
                width,
                height,
                scale,
                overflow: None,
                lines: Vec::new(),
            };
            for row in rows {
                let mut line = row.line;
                if self.rtl_columns {
                    line.column = self.columns - 1 - line.column;
                }
                let origin = u64::from(line.column)
                    .checked_mul(add(column_width, self.column_gap)?)
                    .ok_or(ModelError::ResourceLimit)?;
                line.overflow |=
                    line.x < 0 || add(line.x.max(0) as u64, line.width)? > column_width;
                line.x = line
                    .x
                    .checked_add_unsigned(add(left, origin)?)
                    .ok_or(ModelError::ResourceLimit)?;
                line.y = line
                    .y
                    .checked_add_unsigned(top)
                    .ok_or(ModelError::ResourceLimit)?;
                line.x -= shift;
                if line.overflow {
                    result.overflow.get_or_insert(line.bytes.start);
                }
                result.lines.push(line);
            }
            self.writing.physical(&mut result)?;
            Ok(result)
        };
        let (mut high, minimum) = match self.fit {
            // A shorter text may grow again beyond the scale of its file.
            BoxFit::Scaled { .. } if self.report.changed() => (FULL, 1_000),
            BoxFit::Scaled { scale, .. } => (scale, 1_000),
            BoxFit::Shrink { minimum } => (FULL, minimum),
            _ => return trial(FULL),
        };
        if self.report.stored() {
            return trial(high);
        }
        let initial = trial(high)?;
        if initial.overflow.is_none() || minimum == high {
            self.report.found(initial.scale);
            return Ok(initial);
        }
        drop(initial);
        let mut best = trial(minimum)?;
        if best.overflow.is_some() {
            self.report.found(best.scale);
            return Ok(best);
        }
        while high - best.scale > 1 {
            let scale = best.scale + (high - best.scale) / 2;
            let candidate = trial(scale)?;
            if candidate.overflow.is_none() {
                best = candidate;
            } else {
                high = scale;
            }
        }
        self.report.found(best.scale);
        Ok(best)
    }

    fn measure<T, E: From<ModelError>>(
        &self,
        width: u64,
        scale: u32,
        measure: &mut impl FnMut(usize, &ResolvedParagraph, u64, u32) -> Result<Vec<MeasuredLine<T>>, E>,
    ) -> Result<Vec<Row<T>>, E> {
        let mut rows = Vec::new();
        for (index, paragraph) in self.paragraphs.iter().enumerate() {
            let text = self
                .text()
                .get(paragraph.bytes.clone())
                .ok_or(ModelError::InvalidLocation)?;
            let lines = measure(index, paragraph, width, scale)?;
            let flow = &paragraph.flow;
            let start = rows.len();
            let count = lines.len();
            let mut cursor = 0;
            let mut total = 0;
            for (offset, mut item) in lines.into_iter().enumerate() {
                if item.height == 0
                    || item.bytes.start != cursor
                    || text.get(item.bytes.clone()).is_none()
                {
                    return Err(ModelError::InvalidLocation.into());
                }
                let natural = item.height;
                item.height = compressed(natural, flow.line, self.fit);
                // PowerPoint scales spacing in points with no stored scale, and takes percentages
                // of a line before its reduction.
                let (base, scale) = if self.report.stored() {
                    (natural, FULL)
                } else {
                    (item.height, scale)
                };
                cursor = item.bytes.end;
                // PowerPoint starts the first paragraph at the top of the box.
                let before = if offset == 0 && index > 0 {
                    spacing(flow.before, flow.before_lines, base, scale)?
                } else {
                    0
                };
                let after = if offset + 1 == count {
                    spacing(flow.after, flow.after_lines, base, scale)?
                } else {
                    0
                };
                let column_break = offset == 0 && flow.column_break_before == Some(true);
                total = add(total, item.height)?;
                rows.push(Row {
                    line: BoxLine {
                        paragraph: index,
                        column: 0,
                        bytes: paragraph.bytes.start + item.bytes.start
                            ..paragraph.bytes.start + cursor,
                        x: item.x,
                        y: 0,
                        width: item.width,
                        height: item.height,
                        payload: item.payload,
                        overflow: false,
                    },
                    hanging: item.hanging,
                    before,
                    after,
                    column_break,
                    together: 0,
                });
            }
            if cursor != text.len() {
                return Err(ModelError::InvalidLocation.into());
            }
            if count > 1 && flow.keep_lines == Some(true) {
                rows[start].together = total;
            }
        }
        Ok(rows)
    }
}
