use super::*;
use std::sync::Arc;

type Run = (Range<u32>, Arc<str>);

#[derive(Default)]
pub(in crate::odf::sheet::grid) struct Formats {
    bands: BTreeMap<u32, Vec<Run>>,
    width: u32,
}

impl Formats {
    pub(in crate::odf::sheet::grid) fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }

    pub(in crate::odf::sheet::grid) fn rows(&self) -> impl Iterator<Item = u32> + '_ {
        self.bands.keys().copied()
    }

    pub(in crate::odf::sheet::grid) fn width(&self) -> u32 {
        self.width
    }

    pub(in crate::odf::sheet::grid) fn active(&self, row: u32) -> &[Run] {
        self.bands
            .range(..=row)
            .next_back()
            .map_or(&[], |(_, runs)| runs.as_slice())
    }

    pub(in crate::odf::sheet::grid) fn code(&self, row: u32, column: u32) -> Option<&str> {
        let runs = self.active(row);
        let i = runs.partition_point(|(span, _)| span.end <= column);
        let (span, code) = runs.get(i)?;
        span.contains(&column).then_some(code.as_ref())
    }
}

pub(in crate::odf::sheet::grid) fn changes(
    sheet: Node<'_, '_>,
    catalog: &styles::Catalog<'_, '_>,
    table: &Table,
    remaining: &mut usize,
) -> Result<Formats> {
    let mut original = Table::new(ROWS, COLUMNS)?;
    let mut budget = *remaining;
    super::read(sheet, catalog, None, original.grid_mut(), &mut budget)?;
    let mut out = Formats::default();
    original
        .number_format_changes(table, budget, |rows, cols, target| {
            // Empty restores General, including when clearing a single inherited code.
            let code = target.unwrap_or_default();
            out.width = out.width.max(cols.end);
            out.bands.entry(rows.end).or_default();
            let runs = out.bands.entry(rows.start).or_default();
            if let Some((span, previous)) = runs.last_mut()
                && span.end == cols.start
                && previous.as_ref() == code
            {
                span.end = cols.end;
            } else {
                *remaining = remaining
                    .checked_sub(size_of::<Run>() + code.len())
                    .ok_or(eoc_model::TableError::ResourceLimit)?;
                runs.push((cols, Arc::from(code)));
            }
            Ok(())
        })
        .map_err(|error| match error {
            eoc_model::TableError::ResourceLimit => Error::Limit,
            _ => Error::Unrepresentable,
        })?;
    Ok(out)
}
