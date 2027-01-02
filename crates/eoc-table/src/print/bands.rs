use super::{Axis, Heads, PrintArea, PrintPage, Range, RenderError, SheetPrintSettings};
use eoc_model::{PrintOrder, PrintScale};

type Result<T> = std::result::Result<T, RenderError>;

const MAX_PAGES: usize = 1_048_576;

struct Band {
    body: Range<u32>,
    title: Option<Range<u32>>,
}

#[derive(Clone)]
struct Tracks<'a> {
    axis: Axis,
    title: Option<Range<u32>>,
    breaks: &'a [u32],
    /// Extent of the headings on every page, before the scale.
    head: u64,
    available: u64,
}

fn visible(axis: &Axis, range: &Range<u32>) -> Option<Range<u32>> {
    let first = axis.before(range.start);
    let end = axis.before(range.end);
    (first < end).then(|| axis.index(first)..axis.index(end - 1) + 1)
}

impl Tracks<'_> {
    fn split(&self, area: &Range<u32>, percent: u16) -> impl Iterator<Item = Result<Band>> {
        let mut ordinal = self.axis.before(area.start);
        let last = self.axis.before(area.end);
        let capacity = self.available * 100 / u64::from(percent);
        std::iter::from_fn(move || {
            if ordinal >= last {
                return None;
            }
            let start = self.axis.index(ordinal);
            // Rows already present at the leading edge are never printed twice.
            let title = self.title.as_ref().and_then(|t| {
                if t.start >= area.end || t.end <= start {
                    Some(t.clone())
                } else {
                    visible(&self.axis, &(t.start..start))
                }
            });
            let reserved = title
                .as_ref()
                .map_or(0, |t| self.axis.edge(t.end) - self.axis.edge(t.start))
                + self.head;
            let mut next = self
                .axis
                .through(self.axis.edge(start) + capacity.saturating_sub(reserved))
                .min(last);
            let at = self.breaks.partition_point(|&b| b <= start);
            if let Some(&boundary) = self.breaks.get(at) {
                next = next.min(self.axis.before(boundary));
            }
            if next <= ordinal {
                ordinal = last;
                return Some(Err(RenderError::InvalidGeometry));
            }
            ordinal = next;
            Some(Ok(Band {
                body: start..self.axis.index(next - 1) + 1,
                title,
            }))
        })
    }

    fn collect(&self, area: &Range<u32>, percent: u16, limit: usize) -> Result<Vec<Band>> {
        let mut parts = Vec::new();
        for item in self.split(area, percent) {
            if parts.len() >= limit {
                return Err(RenderError::ResourceLimit);
            }
            parts
                .try_reserve(1)
                .map_err(|_| RenderError::ResourceLimit)?;
            parts.push(item?);
        }
        Ok(parts)
    }

    fn count(
        &self,
        area: &Range<u32>,
        percent: u16,
        limit: u32,
        budget: &mut usize,
    ) -> Result<Option<u32>> {
        let mut count = 0;
        for band in self.split(area, percent) {
            *budget = budget.checked_sub(1).ok_or(RenderError::ResourceLimit)?;
            if band.is_err() || count == limit {
                return Ok(None);
            }
            count += 1;
        }
        Ok(Some(count))
    }
}

#[derive(Clone)]
struct Layout<'a> {
    heads: &'a dyn Fn(u16) -> Heads,
    rows: Tracks<'a>,
    columns: Tracks<'a>,
    areas: &'a [PrintArea],
    /// Tracks take whole units of the printer at every scale.
    exact: bool,
}

impl Layout<'_> {
    fn at(&self, percent: u16) -> Self {
        let mut next = self.clone();
        let [width, height] = (self.heads)(percent).size;
        (next.columns.head, next.rows.head) = (width, height);
        if self.exact {
            for tracks in [&mut next.rows, &mut next.columns] {
                tracks.axis = tracks.axis.printed(percent);
            }
        }
        next
    }

    fn visible(&self, area: &PrintArea) -> bool {
        self.rows.axis.before(area.rows.start) != self.rows.axis.before(area.rows.end)
            && self.columns.axis.before(area.columns.start)
                != self.columns.axis.before(area.columns.end)
    }

    fn fits(&self, scale: PrintScale, percent: u16, budget: &mut usize) -> Result<bool> {
        for area in self.areas.iter().filter(|a| self.visible(a)) {
            match scale {
                PrintScale::Fit { width, height } => {
                    if width != 0
                        && self
                            .columns
                            .count(&area.columns, percent, width, budget)?
                            .is_none()
                        || height != 0
                            && self
                                .rows
                                .count(&area.rows, percent, height, budget)?
                                .is_none()
                    {
                        return Ok(false);
                    }
                }
                PrintScale::Pages(pages) => {
                    let Some(columns) =
                        self.columns.count(&area.columns, percent, pages, budget)?
                    else {
                        return Ok(false);
                    };
                    if self
                        .rows
                        .count(&area.rows, percent, pages / columns, budget)?
                        .is_none()
                    {
                        return Ok(false);
                    }
                }
                PrintScale::Percent(_) => unreachable!(),
            }
        }
        Ok(true)
    }

    fn percent(&self, scale: PrintScale) -> Result<u16> {
        if let PrintScale::Percent(p) = scale {
            return Ok(p);
        }
        // Fit only shrinks. Whole-track rounding and repeated headings affect the page count.
        let mut budget = 16 * MAX_PAGES;
        let mut low = 9;
        let mut high = 101;
        while low + 1 < high {
            let candidate = low + (high - low) / 2;
            if self.at(candidate).fits(scale, candidate, &mut budget)? {
                low = candidate;
            } else {
                high = candidate;
            }
        }
        (low >= 10)
            .then_some(low)
            .ok_or(RenderError::InvalidGeometry)
    }
}

/// The pages with their rows and columns, which fit the scale of the pages.
pub(super) fn pages(
    [rows, columns]: [&Axis; 2],
    settings: &SheetPrintSettings,
    areas: &[PrintArea],
    heads: &dyn Fn(u16) -> Heads,
    limit: usize,
    exact: bool,
) -> Result<(Vec<PrintPage>, [Axis; 2])> {
    let (width, height) = settings.page_size();
    let [top, right, bottom, left] = settings.margins;
    let manual = matches!(settings.scale, PrintScale::Percent(_));
    // Excel 16.0.20625 keeps this free before the lower and the right margin. See bench/office/excel_page_fit.ps1.
    let spare = if exact { 7 * 914_400 / 600 } else { 0 };
    let layout = Layout {
        heads,
        rows: Tracks {
            axis: rows.clone(),
            title: settings.repeat_rows.as_ref().and_then(|r| visible(rows, r)),
            breaks: if manual { &settings.row_breaks } else { &[] },
            head: 0,
            available: (height - top - bottom).saturating_sub(spare),
        },
        columns: Tracks {
            axis: columns.clone(),
            title: settings
                .repeat_columns
                .as_ref()
                .and_then(|r| visible(columns, r)),
            breaks: if manual { &settings.column_breaks } else { &[] },
            head: 0,
            available: (width - left - right).saturating_sub(spare),
        },
        areas,
        exact,
    };
    let percent = layout.percent(settings.scale)?;
    let layout = layout.at(percent);
    let mut output = Vec::new();
    for (index, area) in areas.iter().enumerate() {
        if !layout.visible(area) {
            continue;
        }
        let remaining = limit.min(MAX_PAGES) - output.len();
        let horizontal = layout.columns.collect(&area.columns, percent, remaining)?;
        let vertical = layout
            .rows
            .collect(&area.rows, percent, remaining / horizontal.len())?;
        let count = horizontal.len() * vertical.len();
        output
            .try_reserve(count)
            .map_err(|_| RenderError::ResourceLimit)?;
        for n in 0..count {
            let (column, row) = match settings.order {
                PrintOrder::DownThenOver => (n / vertical.len(), n % vertical.len()),
                PrintOrder::OverThenDown => (n % horizontal.len(), n / horizontal.len()),
            };
            output.push(PrintPage {
                area: index,
                width,
                height,
                percent,
                rows: vertical[row].body.clone(),
                columns: horizontal[column].body.clone(),
                repeat_rows: vertical[row].title.clone(),
                repeat_columns: horizontal[column].title.clone(),
            });
        }
    }
    Ok((output, [layout.rows.axis, layout.columns.axis]))
}
