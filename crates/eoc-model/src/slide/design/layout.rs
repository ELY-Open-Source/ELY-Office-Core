use super::{BoxFit, BoxVertical, ModelError, Range, ResolvedBox, ResolvedParagraph};
use crate::EMU_PER_TWIP;

const FULL: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasuredLine<T> {
    pub bytes: Range<usize>,
    /// Offset from the column origin after indentation and horizontal alignment.
    pub x: i64,
    pub width: u64,
    pub height: u64,
    pub payload: T,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxLine<T> {
    pub paragraph: usize,
    pub column: u16,
    pub bytes: Range<usize>,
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

fn align<T>(rows: &mut [Row<T>], height: u64, vertical: BoxVertical) -> Result<(), ModelError> {
    for column in rows.chunk_by_mut(|a, b| a.line.column == b.line.column) {
        let Some(last) = column.last() else { continue };
        let used = add(last.line.y as u64, last.line.height)?;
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
    /// Measurement receives a paragraph index, effective runs, column width in EMU and font scale.
    pub fn layout<T, E: From<ModelError>>(
        &self,
        mut measure: impl FnMut(usize, &ResolvedParagraph, u64, u32) -> Result<Vec<MeasuredLine<T>>, E>,
    ) -> Result<BoxLayout<T>, E> {
        self.fit.validate()?;
        if !(1..=16).contains(&self.columns) {
            return Err(ModelError::InvalidLocation.into());
        }
        let [top, right, bottom, left] = self.margins;
        let gaps = u64::from(self.columns - 1)
            .checked_mul(self.column_gap)
            .ok_or(ModelError::ResourceLimit)?;
        let horizontal = add(add(left, right)?, gaps)?;
        let vertical = add(top, bottom)?;
        let columns = u64::from(self.columns);
        let available = self.width.saturating_sub(horizontal) / columns;
        let mut trial = |scale: u32| -> Result<BoxLayout<T>, E> {
            let mut column_width = available;
            let mut width = self.width;
            let mut rows = self.measure(column_width.max(1), scale, &mut measure)?;
            let mut height = self.height;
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
            align(&mut rows, inner, self.vertical)?;
            let mut result = BoxLayout {
                width,
                height,
                scale,
                overflow: None,
                lines: Vec::new(),
            };
            for row in rows {
                let mut line = row.line;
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
                if line.overflow {
                    result.overflow.get_or_insert(line.bytes.start);
                }
                result.lines.push(line);
            }
            Ok(result)
        };
        if let BoxFit::Scaled { scale, .. } = self.fit {
            return trial(scale);
        }
        let initial = trial(FULL)?;
        let BoxFit::Shrink { minimum } = self.fit else {
            return Ok(initial);
        };
        if initial.overflow.is_none() || minimum == FULL {
            return Ok(initial);
        }
        drop(initial);
        let mut best = trial(minimum)?;
        if best.overflow.is_some() {
            return Ok(best);
        }
        let mut high = FULL;
        while high - best.scale > 1 {
            let scale = best.scale + (high - best.scale) / 2;
            let candidate = trial(scale)?;
            if candidate.overflow.is_none() {
                best = candidate;
            } else {
                high = scale;
            }
        }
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
                if let BoxFit::Scaled { line_reduction, .. } = self.fit
                    && !matches!(flow.line, Some(crate::LineSpacing::Exact(_)))
                {
                    let reduction = u128::from(item.height) * u128::from(line_reduction);
                    item.height -= (reduction / u128::from(FULL)) as u64;
                }
                cursor = item.bytes.end;
                let before = if offset == 0 {
                    spacing(flow.before, flow.before_lines, item.height, scale)?
                } else {
                    0
                };
                let after = if offset + 1 == count {
                    spacing(flow.after, flow.after_lines, item.height, scale)?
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
