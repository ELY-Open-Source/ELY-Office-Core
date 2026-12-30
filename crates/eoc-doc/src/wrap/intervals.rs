use std::ops::Range;

use eoc_model::{ModelError, WrapMode, WrapSide};

use super::{MAX_PICTURES, PlacedPicture, contour};

const MAX_LINE_EDGES: usize = 262_144;

impl PlacedPicture {
    fn exclude(
        &self,
        mut x: Range<i128>,
        mut y: Range<i128>,
        blocked: &mut Vec<Range<i128>>,
    ) -> Result<(), ModelError> {
        if matches!(
            self.wrap,
            WrapMode::Inline | WrapMode::Behind | WrapMode::InFront
        ) {
            return Ok(());
        }
        self.bounds.validate()?;
        if let Some(cell) = self.cell {
            x.start = x.start.max(i128::from(cell.left));
            x.end = x.end.min(i128::from(cell.right));
            y.start = y.start.max(i128::from(cell.top));
            y.end = y.end.min(i128::from(cell.bottom));
            if x.is_empty() || y.is_empty() {
                return Ok(());
            }
        }
        let [top, right, bottom, left] = self.distances.map(i128::from);
        let band = y.start - bottom..y.end + top;
        let first = blocked.len();
        if self.edges.is_empty() {
            if band.start >= i128::from(self.bounds.bottom)
                || band.end <= i128::from(self.bounds.top)
            {
                return Ok(());
            }
            blocked.push(i128::from(self.bounds.left)..i128::from(self.bounds.right));
        } else {
            contour::project(&self.edges, self.bounds, band, blocked)?;
        }
        let mut start = x.end;
        let mut end = x.start;
        for cut in &mut blocked[first..] {
            cut.start = (cut.start - left).max(x.start);
            cut.end = (cut.end + right).min(x.end);
            start = start.min(cut.start);
            end = end.max(cut.end);
        }
        if start >= end {
            blocked.truncate(first);
            return Ok(());
        }
        if self.wrap == WrapMode::Through && self.side == WrapSide::Both {
            return Ok(());
        }
        blocked.truncate(first);
        if self.wrap == WrapMode::TopBottom {
            blocked.push(x);
        } else {
            let keep_left = start - x.start >= x.end - end;
            blocked.push(match self.side {
                WrapSide::Both => start..end,
                WrapSide::Left => start..x.end,
                WrapSide::Right => x.start..end,
                WrapSide::Largest if keep_left => start..x.end,
                WrapSide::Largest => x.start..end,
            });
        }
        Ok(())
    }
}

/// Return sorted free horizontal ranges for the entire line band. Both inputs are half-open EMU ranges.
pub fn text_intervals(
    x: Range<i64>,
    y: Range<i64>,
    pictures: &[PlacedPicture],
) -> Result<Vec<Range<i64>>, ModelError> {
    if x.start > x.end || y.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    if pictures.len() > MAX_PICTURES {
        return Err(ModelError::ResourceLimit);
    }
    let mut edges = 0;
    for picture in pictures {
        edges += picture.edges.len();
        if edges > MAX_LINE_EDGES {
            return Err(ModelError::ResourceLimit);
        }
    }
    let x = i128::from(x.start)..i128::from(x.end);
    let y = i128::from(y.start)..i128::from(y.end);
    let mut blocked = Vec::new();
    blocked
        .try_reserve(pictures.len() + edges + edges / 2)
        .map_err(|_| ModelError::ResourceLimit)?;
    for picture in pictures {
        picture.exclude(x.clone(), y.clone(), &mut blocked)?;
    }
    blocked.sort_unstable_by_key(|range| (range.start, range.end));
    let mut available = Vec::new();
    let mut next = x.start;
    for cut in blocked {
        if cut.is_empty() || cut.end <= next {
            continue;
        }
        if next < cut.start {
            available.push(next as i64..cut.start as i64);
        }
        next = cut.end;
    }
    if next < x.end {
        available.push(next as i64..x.end as i64);
    }
    Ok(available)
}
