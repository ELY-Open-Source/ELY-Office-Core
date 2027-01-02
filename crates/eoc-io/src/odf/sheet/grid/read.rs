use super::styles::{Catalog, CellStyle};
use super::*;

fn charge(remaining: &mut usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(size_of::<(Range<u32>, Range<u32>, u64)>())
        .ok_or(Error::Limit)?;
    Ok(())
}

struct Tracks<'a> {
    values: GridTracks,
    defaults: Vec<(Range<u32>, Option<&'a str>)>,
}

fn tracks<'a>(
    sheet: Node<'a, '_>,
    spec: Axis,
    catalog: &Catalog<'_, '_>,
    default: Option<u64>,
    remaining: &mut usize,
) -> Result<Tracks<'a>> {
    let mut values = GridTracks::default();
    let mut filtered = Vec::new();
    let mut defaults = Vec::new();
    let mut groups = BTreeMap::<usize, (Range<u32>, bool)>::new();
    let mut next = 0;
    values.set_default_size(default.or(catalog.size(spec.family, None)?))?;
    for (step, node) in axis(sheet, spec.family, spec.groups).enumerate() {
        checkpoint(step)?;
        let span = extent(node, spec.repeat, &mut next, spec.limit)?;
        match node.attribute((TABLE, "visibility")) {
            Some("collapse") => {
                charge(remaining)?;
                values.set_hidden(span.clone(), true)?;
            }
            Some("filter") => {
                charge(remaining)?;
                filtered.push(span.clone());
            }
            Some("visible") | None => {}
            _ => return Err(Error::InvalidXml),
        }
        if let Some(name) = node.attribute((TABLE, "style-name"))
            && !name.starts_with(styles::DEFAULT_RUN)
            && let Some(size) = catalog.size(spec.family, Some(name))?
            && (default.is_some() || Some(size) != values.default_size())
        {
            charge(remaining)?;
            values.set_size(span.clone(), Some(size))?;
            if spec.family == ROW && catalog.fitted(name)? {
                charge(remaining)?;
                values.set_fitted(span.clone())?;
            }
        }
        if spec.family == COLUMN {
            push(
                &mut defaults,
                span.clone(),
                node.attribute((TABLE, DEFAULT)),
            );
        }
        for group in node
            .ancestors()
            .skip(1)
            .take_while(|&n| n != sheet)
            .filter(|n| n.has_tag_name((TABLE, spec.group)))
        {
            let collapsed = match group.attribute((TABLE, "display")) {
                Some("0" | "false") => true,
                None | Some("1" | "true") => false,
                _ => return Err(Error::InvalidXml),
            };
            groups
                .entry(group.range().start)
                .or_insert((span.clone(), collapsed))
                .0
                .end = span.end;
        }
    }
    if spec.family == COLUMN && next < COLUMNS {
        push(&mut defaults, next..COLUMNS, None);
    }
    for (_, (span, collapsed)) in groups {
        charge(remaining)?;
        values.set_group(span, Some(collapsed))?;
    }
    values.set_filtered(filtered)?;
    Ok(Tracks { values, defaults })
}

pub(super) fn push<T: Eq>(runs: &mut Vec<(Range<u32>, T)>, span: Range<u32>, value: T) {
    if let Some((last, previous)) = runs.last_mut()
        && *previous == value
        && last.end == span.start
    {
        last.end = span.end;
    } else {
        runs.push((span, value));
    }
}

#[derive(Default, Eq, PartialEq)]
struct Runs {
    wrap: Vec<(Range<u32>, ())>,
    bold: Vec<(Range<u32>, ())>,
    unlock: Vec<(Range<u32>, ())>,
    conceal: Vec<(Range<u32>, ())>,
    directions: Vec<(Range<u32>, CellDirection)>,
    looks: Vec<(Range<u32>, u32)>,
}

impl Runs {
    fn record(&mut self, span: Range<u32>, value: CellStyle) {
        if value.bold {
            push(&mut self.bold, span.clone(), ());
        }
        if value.wrap {
            push(&mut self.wrap, span.clone(), ());
        }
        if value.unlocked {
            push(&mut self.unlock, span.clone(), ());
        }
        if value.concealed {
            push(&mut self.conceal, span.clone(), ());
        }
        if value.look != 0 {
            push(&mut self.looks, span.clone(), value.look);
        }
        if let Some(direction) = value.direction {
            push(&mut self.directions, span, direction);
        }
    }

    fn add(
        self,
        catalog: &Catalog<'_, '_>,
        grid: &mut WorksheetGrid,
        rows: Range<u32>,
        remaining: &mut usize,
    ) -> Result<()> {
        for (cols, look) in self.looks {
            charge(remaining)?;
            grid.set_look(rows.clone(), cols, catalog.look(look))?;
        }
        for (cols, ()) in self.bold {
            charge(remaining)?;
            grid.set_bold(rows.clone(), cols, true)?;
        }
        for (cols, ()) in self.wrap {
            charge(remaining)?;
            grid.set_wrap(rows.clone(), cols, true)?;
        }
        for (cols, ()) in self.unlock {
            charge(remaining)?;
            grid.set_locked(rows.clone(), cols, false)?;
        }
        for (cols, ()) in self.conceal {
            charge(remaining)?;
            grid.set_concealed(rows.clone(), cols, true)?;
        }
        for (cols, value) in self.directions {
            charge(remaining)?;
            grid.set_direction(rows.clone(), cols, value)?;
        }
        Ok(())
    }
}

struct Defaults<'a, 'i> {
    catalog: &'a Catalog<'a, 'i>,
    columns: Vec<(Range<u32>, CellStyle)>,
    remaining: usize,
}

impl Defaults<'_, '_> {
    fn row(&mut self, row: Option<Node<'_, '_>>) -> Result<Runs> {
        let mut runs = Runs::default();
        let base = row.and_then(|n| n.attribute((TABLE, DEFAULT)));
        let mut record = |span: Range<u32>, style: Option<&str>| -> Result<()> {
            if let Some(name) = style.or(base) {
                runs.record(span, self.catalog.cell(Some(name))?);
            } else {
                let start = self.columns.partition_point(|(s, _)| s.end <= span.start);
                for (cols, style) in self.columns[start..]
                    .iter()
                    .take_while(|(s, _)| s.start < span.end)
                {
                    self.remaining = self.remaining.checked_sub(1).ok_or(Error::Limit)?;
                    runs.record(span.start.max(cols.start)..span.end.min(cols.end), *style);
                }
            }
            Ok(())
        };
        let mut col = 0;
        if let Some(row) = row {
            for (step, cell) in cells(row).enumerate() {
                checkpoint(step + 1)?;
                let span = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
                record(span, cell.attribute((TABLE, "style-name")))?;
            }
        }
        if col < COLUMNS {
            record(col..COLUMNS, None)?;
        }
        Ok(runs)
    }
}

pub(super) fn load(
    sheet: Node<'_, '_>,
    catalog: &Catalog<'_, '_>,
    view: settings::View,
    remaining: &mut usize,
) -> Result<WorksheetGrid> {
    let mut grid = WorksheetGrid::default();
    grid.rtl = catalog.rtl(sheet)?;
    grid.rows = tracks(sheet, ROW_AXIS, catalog, view.rows, remaining)?.values;
    let columns = tracks(sheet, COLUMN_AXIS, catalog, view.columns, remaining)?;
    grid.columns = columns.values;
    let mut defaults = Defaults {
        catalog,
        columns: Vec::new(),
        remaining: MAX_EXPANDED_BYTES / size_of::<u32>(),
    };
    for (span, style) in columns.defaults {
        push(&mut defaults.columns, span, catalog.cell(style)?);
    }
    let mut next = 0;
    let mut start = 0;
    let mut pending = Runs::default();
    for (step, row) in axis(sheet, ROW, ROW_GROUPS)
        .map(Some)
        .chain([None])
        .enumerate()
    {
        checkpoint(step)?;
        let top = next;
        if let Some(row) = row {
            extent(row, ROW_REPEAT, &mut next, ROWS)?;
        } else if top == ROWS {
            break;
        }
        let runs = defaults.row(row)?;
        if runs != pending {
            pending.add(catalog, &mut grid, start..top, remaining)?;
            pending = runs;
            start = top;
        }
    }
    pending.add(catalog, &mut grid, start..ROWS, remaining)?;
    let decorated = grid.looks().next().is_some();
    grid.anchor_borders = decorated;
    match view.panes {
        GridPanes::Normal => {}
        GridPanes::Frozen { rows, columns } => grid.freeze(rows, columns)?,
        GridPanes::Split { x_emu, y_emu } => grid.split(x_emu, y_emu)?,
    }
    grid.validate(ROWS, COLUMNS)?;
    Ok(grid)
}
