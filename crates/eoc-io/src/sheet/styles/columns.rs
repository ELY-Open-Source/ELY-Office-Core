use super::*;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Attribute<'a> {
    Bold,
    Wrap,
    Unlocked,
    Concealed,
    Direction(u8, u8),
    Number(&'a str),
    Look(&'a Arc<CellLook>),
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct Column<'a> {
    bold: bool,
    wrap: bool,
    unlocked: bool,
    concealed: bool,
    direction: (u8, u8),
    code: Option<&'a str>,
    look: Option<&'a Arc<CellLook>>,
}

fn defaults(grid: &WorksheetGrid) -> Result<BTreeMap<u32, Column<'_>>> {
    let mut spans = BTreeMap::<Attribute<'_>, BTreeMap<u32, i64>>::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    let attrs = grid
        .number_format_ranges()
        .map(|(r, c, v)| (r, c, Attribute::Number(v)))
        .chain(grid.bold_ranges().map(|(r, c)| (r, c, Attribute::Bold)))
        .chain(grid.wrapped().map(|(r, c)| (r, c, Attribute::Wrap)))
        .chain(grid.unlocked().map(|(r, c)| (r, c, Attribute::Unlocked)))
        .chain(grid.concealed().map(|(r, c)| (r, c, Attribute::Concealed)))
        .chain(grid.directions().map(|(r, c, d)| {
            let (reading, rotation) = direction(Some(d));
            (r, c, Attribute::Direction(reading, rotation))
        }))
        .chain(
            grid.looks()
                .map(|(r, c, look)| (r, c, Attribute::Look(look))),
        );
    for (rows, columns, attribute) in attrs {
        remaining = remaining.checked_sub(160).ok_or(Error::Limit)?;
        let edges = spans.entry(attribute).or_default();
        let count = i64::from(rows.end - rows.start);
        *edges.entry(columns.start).or_default() += count;
        *edges.entry(columns.end).or_default() -= count;
    }
    let mut columns = BTreeMap::<u32, Column>::new();
    for (attribute, events) in spans {
        let mut height = 0;
        let mut start = 0;
        for (end, delta) in events {
            // A majority style belongs on the column. Explicit cells carry the exceptions.
            if height > i64::from(ROWS / 2) {
                for c in start..end {
                    let column = columns.entry(c).or_default();
                    match attribute {
                        Attribute::Bold => column.bold = true,
                        Attribute::Wrap => column.wrap = true,
                        Attribute::Unlocked => column.unlocked = true,
                        Attribute::Concealed => column.concealed = true,
                        Attribute::Direction(r, t) => column.direction = (r, t),
                        Attribute::Number(code) => column.code = Some(code),
                        Attribute::Look(look) => column.look = Some(look),
                    }
                }
            }
            height += delta;
            start = end;
        }
    }
    Ok(columns)
}

pub(super) fn changes(
    sheet: Node<'_, '_>,
    old: &WorksheetGrid,
    target: &WorksheetGrid,
    styles: &mut StyleList<'_, '_>,
) -> Result<Vec<(u32, Option<u32>)>> {
    if old == target {
        return Ok(Vec::new());
    }
    let before = defaults(old)?;
    let after = defaults(target)?;
    if before == after {
        return Ok(Vec::new());
    }
    let mut source = vec![0u32; COLUMNS as usize];
    for cols in children(sheet, "cols") {
        for col in children(cols, "col") {
            if let Some(id) = col.attribute("style") {
                let span = tracks::column(col)?;
                source[span.start as usize..span.end as usize].fill(number(id)?);
            }
        }
    }
    let mut changes = Vec::new();
    let mut last = None;
    let mut prior = None;
    for (c, index) in source.into_iter().enumerate() {
        let col = c as u32;
        let a = before.get(&col).copied().unwrap_or_default();
        let b = after.get(&col).copied().unwrap_or_default();
        if prior == Some((index, a, b)) {
            continue;
        }
        prior = Some((index, a, b));
        let mut xf = Format::existing(index, &styles.formats);
        if a.bold != b.bold {
            xf.bold = b.bold
        }
        if a.wrap != b.wrap {
            xf.wrap = b.wrap
        }
        if a.unlocked != b.unlocked {
            xf.locked = !b.unlocked
        }
        if a.concealed != b.concealed {
            xf.concealed = b.concealed
        }
        if a.direction != b.direction {
            (xf.reading, xf.rotation) = b.direction
        }
        if a.code != b.code {
            xf.number = styles.numbers.resolve(&styles.formats.numbers, b.code)?
        }
        if a.look != b.look {
            xf.look = b.look.cloned();
        }
        let next = styles.index(xf)?;
        let next = (next != index).then_some(next);
        if last != next {
            changes.push((col, next));
            last = next;
        }
    }
    Ok(changes)
}
