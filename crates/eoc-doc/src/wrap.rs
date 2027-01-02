mod contour;
mod intervals;
mod transform;
pub(crate) use transform::box_delta;

use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    AnchorAlign, Drawing, EMU_PER_TWIP, HorizontalOrigin, ModelError, PictureLayout, Section,
    Shape, SlideRect, VerticalOrigin, WrapMode, WrapSide,
};

use crate::page_layout;
pub use intervals::text_intervals;

const MAX_PICTURES: usize = 65_536;

/// Half-open bounds in page-local EMU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WrapRect {
    pub left: i64,
    pub top: i64,
    pub right: i64,
    pub bottom: i64,
}

impl WrapRect {
    fn validate(self) -> Result<(), ModelError> {
        if self.left >= self.right || self.top >= self.bottom {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && other.right <= self.right
            && self.top <= other.top
            && other.bottom <= self.bottom
    }
}

/// Use the anchor's physical page and zero-based column. Text coordinates are page-local EMU.
#[derive(Clone, Debug)]
pub struct WrapContext<'a> {
    pub section: &'a Section,
    pub style: Option<&'a eoc_model::DrawingStyle>,
    pub physical: u32,
    pub column: usize,
    /// Vertical bounds of the paragraph fragment on this page.
    pub paragraph: Range<i64>,
    /// Vertical bounds of the anchor line.
    pub line: Range<i64>,
    /// Horizontal bounds of the anchor character, or an empty range for a caret.
    pub character: Range<i64>,
    pub baseline: i64,
    pub cell: Option<WrapRect>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlacedPicture {
    pub origin: (i64, i64),
    pub bounds: WrapRect,
    pub wrap: WrapMode,
    /// Whether it is drawn before the text.
    pub behind: bool,
    /// Inline metrics in EMU. All three are zero for floating pictures.
    pub advance: i64,
    pub ascent: i64,
    pub descent: i64,
    side: WrapSide,
    distances: [u32; 4],
    allow_overlap: bool,
    cell: Option<WrapRect>,
    edges: Arc<[contour::Edge]>,
    /// A text frame, beside which older Word versions leave narrow places empty.
    pub(crate) text_frame: bool,
}

fn emu(value: u32) -> i64 {
    i64::from(value) * EMU_PER_TWIP
}

fn coordinate(value: i128) -> Result<i64, ModelError> {
    value.try_into().map_err(|_| ModelError::ResourceLimit)
}

pub(crate) fn position(
    reference: Range<i64>,
    offset: i64,
    size: i64,
    align: Option<AnchorAlign>,
    even: bool,
) -> i128 {
    let start = i128::from(reference.start);
    let end = i128::from(reference.end) - i128::from(size);
    match align {
        None => start + i128::from(offset),
        Some(AnchorAlign::Start) => start,
        Some(AnchorAlign::End) => end,
        Some(AnchorAlign::Center) => (start + end).div_euclid(2),
        Some(AnchorAlign::Inside) => {
            if even {
                end
            } else {
                start
            }
        }
        Some(AnchorAlign::Outside) => {
            if even {
                start
            } else {
                end
            }
        }
    }
}

fn fit(start: i128, size: i64, low: i64, high: i64) -> Result<i128, ModelError> {
    let last = i128::from(high) - i128::from(size);
    if last < i128::from(low) {
        return Err(ModelError::InvalidLocation);
    }
    Ok(start.clamp(i128::from(low), last))
}

fn avoid(
    mut rect: WrapRect,
    height: i64,
    allow_overlap: bool,
    placed: &[PlacedPicture],
) -> Result<WrapRect, ModelError> {
    let mut obstacles = Vec::new();
    for other in placed {
        if other.wrap == WrapMode::Inline || (allow_overlap && other.allow_overlap) {
            continue;
        }
        let bounds = other.bounds;
        bounds.validate()?;
        if bounds.right > rect.left && bounds.left < rect.right && bounds.bottom > rect.top {
            obstacles.push((bounds.top, bounds.bottom));
        }
    }
    obstacles.sort_unstable();
    for (top, bottom) in obstacles {
        if rect.bottom <= top {
            break;
        }
        if rect.top < bottom {
            rect.top = bottom;
            rect.bottom = bottom
                .checked_add(height)
                .ok_or(ModelError::ResourceLimit)?;
        }
    }
    Ok(rect)
}

impl PlacedPicture {
    /// Whether a free part of a line ends at this frame.
    pub(crate) fn frames(&self, part: &Range<i64>) -> bool {
        let [_, right, _, left] = self.distances.map(i64::from);
        self.text_frame
            && (self.bounds.right.saturating_add(right) == part.start
                || self.bounds.left.saturating_sub(left) == part.end)
    }

    pub(crate) fn wrap_bottom(&self) -> i64 {
        self.bounds
            .bottom
            .saturating_add(i64::from(self.distances[2]))
    }

    pub(crate) fn for_table(
        bounds: WrapRect,
        distances: [u32; 4],
        allow_overlap: bool,
        placed: &[Self],
    ) -> Result<Self, ModelError> {
        bounds.validate()?;
        if placed.len() >= MAX_PICTURES {
            return Err(ModelError::ResourceLimit);
        }
        let height = bounds
            .bottom
            .checked_sub(bounds.top)
            .ok_or(ModelError::ResourceLimit)?;
        let bounds = avoid(bounds, height, allow_overlap, placed)?;
        Ok(Self {
            origin: (bounds.left, bounds.top),
            bounds,
            wrap: WrapMode::Square,
            behind: false,
            side: WrapSide::Both,
            distances,
            allow_overlap,
            advance: 0,
            ascent: 0,
            descent: 0,
            cell: None,
            edges: Arc::default(),
            text_frame: false,
        })
    }
}

/// Place against earlier pictures on this page. A locked anchor still follows its source text.
pub fn place_picture(
    drawing: &Drawing,
    layout: &PictureLayout,
    context: &WrapContext<'_>,
    placed: &[PlacedPicture],
) -> Result<PlacedPicture, ModelError> {
    if !matches!(drawing.shape, Shape::Picture(_)) {
        return Err(ModelError::InvalidLocation);
    }
    place_frame(drawing.into(), layout, context, placed)
}

pub(crate) fn place_frame(
    frame: SlideRect,
    layout: &PictureLayout,
    context: &WrapContext<'_>,
    placed: &[PlacedPicture],
) -> Result<PlacedPicture, ModelError> {
    layout.validate_frame(frame)?;
    if placed.len() >= MAX_PICTURES || context.section.columns.len() > 65_536 {
        return Err(ModelError::ResourceLimit);
    }
    if frame.width_emu == 0
        || frame.height_emu == 0
        || context.character.start > context.character.end
        || context.paragraph.start > context.paragraph.end
        || context.line.is_empty()
        || !(context.line.start..=context.line.end).contains(&context.baseline)
    {
        return Err(ModelError::InvalidLocation);
    }
    let width = i64::try_from(frame.width_emu).map_err(|_| ModelError::ResourceLimit)?;
    let height = i64::try_from(frame.height_emu).map_err(|_| ModelError::ResourceLimit)?;
    let (dx, dy) = box_delta(width, height, context.style)?;
    let visible_width = coordinate(i128::from(width) + 2 * i128::from(dx))?;
    let visible_height = coordinate(i128::from(height) + 2 * i128::from(dy))?;
    let page = page_layout(context.section, context.physical)?;
    let column = page
        .columns
        .get(context.column)
        .ok_or(ModelError::InvalidLocation)?;
    let cell = if layout.layout_in_cell {
        context.cell
    } else {
        None
    };
    if let Some(limit) = cell {
        limit.validate()?;
    }
    let inline = layout.wrap == WrapMode::Inline;
    let [top, right, bottom, left] = layout.distances.map(i128::from);
    let (x, y, advance, ascent, descent) = if inline {
        (
            i128::from(context.character.start) + left,
            i128::from(context.baseline) - i128::from(visible_height),
            coordinate(left + i128::from(visible_width) + right)?,
            coordinate(top + i128::from(visible_height))?,
            coordinate(bottom)?,
        )
    } else {
        let horizontal = match layout.horizontal {
            HorizontalOrigin::Page => 0..emu(context.section.page.width),
            HorizontalOrigin::Margin => emu(page.body_x.start)..emu(page.body_x.end),
            HorizontalOrigin::Column => emu(column.start)..emu(column.end),
            HorizontalOrigin::Character => context.character.clone(),
        };
        let vertical = match layout.vertical {
            VerticalOrigin::Page => 0..emu(context.section.page.height),
            VerticalOrigin::Margin => emu(page.body_y.start)..emu(page.body_y.end),
            VerticalOrigin::Paragraph => context.paragraph.clone(),
            VerticalOrigin::Line => context.line.clone(),
        };
        let even = context.physical.is_multiple_of(2);
        let mut x =
            position(horizontal, frame.left_emu, width, layout.align_x, even) - i128::from(dx);
        let mut y =
            position(vertical, frame.top_emu, height, layout.align_y, even) - i128::from(dy);
        if let Some(limit) = cell {
            x = fit(x, visible_width, limit.left, limit.right)?;
            y = fit(y, visible_height, limit.top, limit.bottom)?;
        }
        (x, y, 0, 0, 0)
    };
    let mut bounds = WrapRect {
        left: coordinate(x)?,
        top: coordinate(y)?,
        right: coordinate(x + i128::from(visible_width))?,
        bottom: coordinate(y + i128::from(visible_height))?,
    };
    if !inline {
        bounds = avoid(bounds, visible_height, layout.allow_overlap, placed)?;
    }
    if cell.is_some_and(|limit| !limit.contains(bounds)) {
        return Err(ModelError::InvalidLocation);
    }
    Ok(PlacedPicture {
        origin: (
            bounds
                .left
                .checked_add(dx)
                .ok_or(ModelError::ResourceLimit)?,
            bounds
                .top
                .checked_add(dy)
                .ok_or(ModelError::ResourceLimit)?,
        ),
        bounds,
        wrap: layout.wrap,
        behind: layout.is_behind(),
        advance,
        ascent,
        descent,
        side: layout.side,
        distances: layout.distances,
        allow_overlap: layout.allow_overlap,
        cell,
        edges: transform::edges(layout, context.style, [width, height], bounds)?,
        text_frame: false,
    })
}
