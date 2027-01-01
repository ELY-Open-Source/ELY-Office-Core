use std::ops::Range;

use super::{
    BoxLayout, BoxWriting, LineBox, RenderError, ResolvedBox, Result, Rotation, SlideTextLine,
};

const QUARTER: i32 = 90 * 60_000;

#[derive(Clone, Debug, PartialEq)]
pub struct PositionedSlideLine {
    pub paragraph: usize,
    pub label: bool,
    /// Horizontal paint coordinates before the combined rotation around the shape centre.
    pub x: i64,
    pub y: i64,
    pub rotation: i32,
    pub line: LineBox,
}

impl PositionedSlideLine {
    /// Corners of the inked advance in a box of the given size, after the row's own turn.
    pub fn corners(&self, size: [u64; 2]) -> Option<[[f64; 2]; 4]> {
        let clusters = || self.line.clusters.iter().filter(|c| c.advance > 0);
        let start = clusters().map(|c| c.start).min()?;
        let end = clusters().map(|c| c.start + c.advance).max()?;
        Some(self.span_corners(start..end, size))
    }

    /// The same for one advance span of the row, measured from its origin.
    pub fn span_corners(&self, span: Range<i64>, [width, height]: [u64; 2]) -> [[f64; 2]; 4] {
        let (left, right) = ((self.x + span.start) as f64, (self.x + span.end) as f64);
        let (top, bottom) = (self.y as f64, (self.y + self.line.thickness) as f64);
        let turn = Rotation::new(self.rotation);
        [[left, top], [right, top], [right, bottom], [left, bottom]].map(|[x, y]| {
            turn.apply(x, y, width as f64 / 2., height as f64 / 2.)
                .into()
        })
    }
}

fn distance(v: i128) -> Result<i64> {
    i64::try_from(v).map_err(|_| RenderError::ResourceLimit)
}

fn rotate(
    row: &mut PositionedSlideLine,
    [width, height]: [u64; 2],
    backwards: bool,
    advance: u64,
) -> Result<()> {
    let (x, y) = (i128::from(row.x), i128::from(row.y));
    let (w, h) = (i128::from(width), i128::from(height));
    let turn = if backwards {
        row.x = distance((w + h) / 2 - y - i128::from(advance))?;
        row.y = distance((h - w) / 2 + x)?;
        -QUARTER
    } else {
        row.x = distance((w - h) / 2 + y)?;
        row.y = distance((h + w) / 2 - x - i128::from(row.line.thickness))?;
        QUARTER
    };
    row.rotation = (row.rotation.rem_euclid(4 * QUARTER) + turn).rem_euclid(4 * QUARTER);
    Ok(())
}

fn append(out: &mut Vec<PositionedSlideLine>, value: PositionedSlideLine) -> Result<()> {
    if out.len() >= crate::image::MAX_PIXEL_BYTES / size_of::<PositionedSlideLine>() {
        return Err(RenderError::ResourceLimit);
    }
    out.try_reserve(1).map_err(|_| RenderError::ResourceLimit)?;
    out.push(value);
    Ok(())
}

impl SlideTextLine {
    /// Resolve writing direction once for both raster and vector drawing.
    pub fn positioned(
        layout: BoxLayout<Self>,
        content: &ResolvedBox,
    ) -> Result<Vec<PositionedSlideLine>> {
        let size = [layout.width, layout.height];
        let mut out = Vec::new();
        for row in layout.lines {
            let SlideTextLine { line, label } = row.payload;
            for (is_label, mut line) in label.into_iter().map(|l| (true, l)).chain([(false, line)])
            {
                let fragment = |line| PositionedSlideLine {
                    paragraph: row.paragraph,
                    x: row.x,
                    y: row.y,
                    rotation: content.rotation,
                    label: is_label,
                    line,
                };
                if content.writing == BoxWriting::Horizontal {
                    append(&mut out, fragment(line))?;
                } else if matches!(
                    content.writing,
                    BoxWriting::Vertical | BoxWriting::Vertical270
                ) || line.clusters.iter().all(|c| c.sideways)
                {
                    for c in &mut line.clusters {
                        c.sideways = false;
                    }
                    let mut run = fragment(line);
                    rotate(
                        &mut run,
                        size,
                        content.writing == BoxWriting::Vertical270,
                        row.height,
                    )?;
                    append(&mut out, run)?;
                } else {
                    // The stored pen offsets are visual. Emit source order for selectable text.
                    line.clusters.sort_unstable_by_key(|c| c.bytes.start);
                    let clusters = std::mem::take(&mut line.clusters).into_vec();
                    for mut c in clusters {
                        let mut run = fragment(LineBox {
                            bytes: c.bytes.clone(),
                            graphemes: c.graphemes.clone(),
                            advance: c.advance,
                            ..line.clone()
                        });
                        run.y = run
                            .y
                            .checked_add(c.start)
                            .ok_or(RenderError::ResourceLimit)?;
                        c.start = 0;
                        if c.sideways {
                            c.sideways = false;
                            rotate(&mut run, size, false, 0)?;
                        } else {
                            // Vertical OpenType offsets are relative to the top centre of the cell.
                            for glyph in &mut c.glyphs {
                                glyph.x_offset = glyph
                                    .x_offset
                                    .checked_add(line.thickness / 2)
                                    .ok_or(RenderError::ResourceLimit)?;
                            }
                            run.line.thickness = c.advance;
                            run.line.ascent = 0;
                            run.line.advance = line.thickness;
                            c.advance = line.thickness;
                        }
                        run.line.clusters.push(c);
                        append(&mut out, run)?;
                    }
                }
            }
        }
        Ok(out)
    }
}
