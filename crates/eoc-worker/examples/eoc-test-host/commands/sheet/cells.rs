//! Alignment, borders, links and sparklines of worksheet cells.
use eoc::model::{
    BorderLine, CellBorders, CellHorizontal, CellVertical, LineStyle, SheetLink, SparkKind,
    SparkLook, Sparkline,
};
use eoc::table::edit::BorderEdit;

use super::*;

const LINE: BorderLine = BorderLine {
    width_emu: 9_525,
    style: LineStyle::Solid,
    rgb: [0; 3],
};

fn horizontal(name: &str) -> Option<CellHorizontal> {
    Some(match name {
        "left" => CellHorizontal::Left,
        "center" => CellHorizontal::Center,
        "right" => CellHorizontal::Right,
        "justify" => CellHorizontal::Justify,
        _ => return None,
    })
}

fn vertical(name: &str) -> Option<CellVertical> {
    Some(match name {
        "top" => CellVertical::Top,
        "middle" => CellVertical::Center,
        "bottom" => CellVertical::Bottom,
        _ => return None,
    })
}

/// The link of a cell and the source values of a sparkline that a case starts with.
pub(super) fn extras(
    model: &mut Model,
    id: ObjectId,
    before: &Value,
    selection: Option<CellRange>,
) -> Step {
    if let Some(address) = before["url"].as_str() {
        let (rows, columns) = spans(selection.ok_or_else(|| missing("cell"))?);
        let shown = content(&before["display"])?;
        edit_table(model, id, |sheet| {
            sheet.set_value(rows.start, columns.start, shown)?;
            Ok(sheet.set_links(vec![SheetLink {
                rows,
                columns,
                address: Some(address.into()),
                location: None,
                tooltip: None,
                display: None,
                origin: None,
            }])?)
        })?;
    }
    if let (Some(range), Some(values), true) = (
        before["range"].as_str(),
        before["values"].as_array(),
        before.get("E2").is_some(),
    ) {
        let (rows, columns) = spans(locate(model, id, range)?);
        for (row, value) in rows.zip(values) {
            put(model, id, &cell_name(row, columns.start), value)?;
        }
    }
    Ok(())
}

impl Sheet {
    pub(super) fn unlink(&self, expected: Version) -> Step {
        let at = self.first()?;
        self.change(expected, |tx, _| {
            let mut sheet = table(tx.model(), at.table)?.clone();
            let mut links = sheet.links().to_vec();
            links
                .retain(|link| !(link.rows.contains(&at.row) && link.columns.contains(&at.column)));
            sheet.set_links(links)?;
            Ok(tx.replace(at.table, Object::Table(sheet))?)
        })
    }

    pub(super) fn address(&self) -> Step<Value> {
        let at = self.first()?;
        let snapshot = self.snapshot()?;
        let mut links = table(snapshot.model(), at.table)?.links().iter();
        let found =
            links.find(|link| link.rows.contains(&at.row) && link.columns.contains(&at.column));
        Ok(json!(found.and_then(|link| link.address.as_deref())))
    }

    pub(super) fn spark(&self, args: &[Value], expected: Version) -> Step {
        if args[0] != "insert" || args[3] != "line" {
            return Err(broken(args));
        }
        let anchor = self.cell(text(&args[1])?)?;
        self.change(expected, |tx, id| {
            let source = locate(tx.model(), id, text(&args[2])?)?;
            let mut all = table(tx.model(), id)?.annotations().clone();
            all.sparklines.push(Sparkline {
                origin: None,
                anchor,
                source,
                absolute: [true; 4],
                look: Some(Arc::new(SparkLook {
                    kind: SparkKind::Line,
                    ..SparkLook::default()
                })),
            });
            Ok(edit::set_annotations(tx, id, all)?)
        })
    }

    pub(super) fn sparkline(&self, at: CellAddress) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let model = snapshot.model();
        let mut all = table(model, at.table)?.annotations().sparklines.iter();
        let Some(found) = all.find(|spark| spark.anchor == at) else {
            return Ok(Value::Null);
        };
        let sheet = model.sheet(found.source.table);
        let sheet = &sheet.ok_or_else(|| missing("sheet"))?.name;
        let (rows, columns) = spans(found.source);
        let [row, column, last_row, last_column] =
            found.absolute.map(|fixed| if fixed { "$" } else { "" });
        let first = format!("{column}{}{row}{}", letters(columns.start), rows.start + 1);
        let last = format!(
            "{last_column}{}{last_row}{}",
            letters(columns.end - 1),
            rows.end
        );
        let kind = found
            .look
            .as_deref()
            .map(|look| look.kind)
            .unwrap_or_default();
        let kind = match kind {
            SparkKind::Line => "line",
            SparkKind::Column => "column",
            SparkKind::WinLoss => "stacked",
        };
        Ok(json!({"type": kind, "data": format!("${sheet}.{first}:{last}")}))
    }

    fn align(&self, expected: Version, range: CellRange, name: &str) -> Step {
        self.change(expected, |tx, _| {
            let (across, down) = (horizontal(name), vertical(name));
            if across.is_none() && down.is_none() {
                return Err(broken(("alignment", name)));
            }
            Ok(edit::update_look(tx, range, |look| {
                let own = &mut look.alignment;
                own.horizontal = across.unwrap_or(own.horizontal);
                own.vertical = down.unwrap_or(own.vertical);
            })?)
        })
    }

    fn lines(&self, expected: Version, range: CellRange, name: &str) -> Step {
        let edit = match name {
            "none" => BorderEdit::all(None),
            "all" => BorderEdit::all(Some(LINE)),
            "outer" => BorderEdit {
                inner_columns: Some(None),
                inner_rows: Some(None),
                ..BorderEdit::outline(Some(LINE))
            },
            other => return Err(broken(("borders", other))),
        };
        self.change(expected, |tx, _| Ok(edit::set_borders(tx, range, edit)?))
    }

    /// Gives the cells the look that a case starts with.
    pub(super) fn dress(&self, before: &Value, selection: Option<CellRange>) -> Step {
        for key in ["horizontal", "vertical", "borders"] {
            let Some(name) = before[key].as_str() else {
                continue;
            };
            let range = selection.ok_or_else(|| missing("selection"))?;
            let version = self.snapshot()?.version();
            if key == "borders" {
                self.lines(version, range, name)?;
            } else {
                self.align(version, range, name)?;
            }
        }
        Ok(())
    }

    pub(super) fn paint(&self, name: &str, expected: Version) -> Step {
        let range = self.selected()?;
        if let Some(kind) = name.strip_prefix("op.cells.borders_") {
            self.lines(expected, range, kind)
        } else if let Some(kind) = name.strip_prefix("op.align.") {
            self.align(expected, range, kind)
        } else {
            Err(broken(("command", name)))
        }
    }

    /// A property that every selected cell has, or null.
    pub(super) fn painted(&self, key: &str) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let sheet = table(snapshot.model(), self.active)?;
        let (rows, columns) = spans(self.selected()?);
        let look = |row, column| sheet.grid().and_then(|grid| grid.look(row, column));
        let cells = || {
            rows.clone()
                .flat_map(|r| columns.clone().map(move |c| (r, c)))
        };
        let common = |all: Vec<&'static str>| {
            let same = all.windows(2).all(|pair| pair[0] == pair[1]);
            json!(all.first().filter(|_| same))
        };
        let alignment = |(r, c)| look(r, c).map(|look| look.alignment).unwrap_or_default();
        let borders = |r, c| -> CellBorders { look(r, c).map(|l| l.borders).unwrap_or_default() };
        let style = |line: Option<BorderLine>| match line {
            None => "none",
            Some(line) if line.style == LineStyle::Solid => "solid",
            Some(_) => "other",
        };
        let outer = || {
            let (top, bottom) = (rows.start, rows.end - 1);
            let (left, right) = (columns.start, columns.end - 1);
            let across = columns.clone().flat_map(|c| {
                let (first, last) = (borders(top, c), borders(bottom, c));
                [first.top, last.bottom]
            });
            let down = rows.clone().flat_map(|r| {
                let (first, last) = (borders(r, left), borders(r, right));
                [first.left, last.right]
            });
            across.chain(down).map(style).collect::<Vec<_>>()
        };
        let between_rows = || {
            let cells = cells().filter(|(r, _)| r + 1 < rows.end);
            cells
                .map(|(r, c)| {
                    let (upper, lower) = (borders(r, c).bottom, borders(r + 1, c).top);
                    style(BorderLine::resolve(upper, lower))
                })
                .collect::<Vec<_>>()
        };
        let between_columns = || {
            let cells = cells().filter(|(_, c)| c + 1 < columns.end);
            cells
                .map(|(r, c)| {
                    let (left, right) = (borders(r, c).right, borders(r, c + 1).left);
                    style(BorderLine::resolve(left, right))
                })
                .collect::<Vec<_>>()
        };
        Ok(match key {
            "horizontal" => common(
                cells()
                    .map(|at| match alignment(at).horizontal {
                        CellHorizontal::Left => "left",
                        CellHorizontal::Center => "center",
                        CellHorizontal::Right => "right",
                        CellHorizontal::Justify => "justify",
                        _ => "other",
                    })
                    .collect(),
            ),
            "vertical" => common(
                cells()
                    .map(|at| match alignment(at).vertical {
                        CellVertical::Top => "top",
                        CellVertical::Center => "middle",
                        CellVertical::Bottom => "bottom",
                        _ => "other",
                    })
                    .collect(),
            ),
            "outer_edges" => common(outer()),
            "inner_horizontal" => common(between_rows()),
            "inner_vertical" => common(between_columns()),
            "borders" => {
                let lines = [outer(), between_rows(), between_columns()].concat();
                match common(lines).as_str() {
                    Some("none") => json!("none"),
                    Some("solid") => json!("all"),
                    _ => Value::Null,
                }
            }
            other => return Err(broken(("look", other))),
        })
    }
}
