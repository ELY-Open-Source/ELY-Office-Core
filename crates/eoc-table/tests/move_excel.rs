//! What becomes of references when their cells move or turn, answered by Excel.
use eoc_model::{
    CellAddress, CellRange, CellValue, DefinedName, Document, ModelError, ObjectId, Snapshot,
    Transaction,
};
use eoc_table::edit::{Axis, merge, set_value};
use eoc_table::formula::transpose;
use eoc_table::organize::{Paste, PasteOptions, paste_special};
use eoc_table::remap::{insert_cut, move_range};
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet, table};

const MOVES: &str = include_str!("excel/moves.tsv");
const SHIFTED: &str = include_str!("excel/shifted.tsv");
const LINE: &str = include_str!("excel/line.tsv");
const INSERTED: &str = include_str!("excel/inserted.tsv");
const MERGED: &str = include_str!("excel/merged.tsv");
const TRANSPOSED: &str = include_str!("excel/transposed.tsv");

fn rows<const N: usize>(text: &str) -> impl Iterator<Item = [&str; N]> {
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    lines.map(|line| {
        let fields: Vec<_> = line.split('\t').collect();
        fields.try_into().unwrap()
    })
}

fn place(name: &str) -> (u32, u32) {
    let digits = name.find(|c: char| c.is_ascii_digit()).unwrap();
    let letters = name[..digits].bytes();
    let column = letters.fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    (name[digits..].parse::<u32>().unwrap() - 1, column - 1)
}

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let (first, last) = (place(first), place(last));
    CellRange {
        table,
        first_row: first.0,
        first_column: first.1,
        row_count: last.0 - first.0 + 1,
        column_count: last.1 - first.1 + 1,
    }
}

fn at(table: ObjectId, name: &str) -> CellAddress {
    let (row, column) = place(name);
    CellAddress { table, row, column }
}

fn book(
    change: impl FnOnce(&mut Transaction<'_>, [ObjectId; 3]) -> Result<(), ModelError>,
) -> (Document, [ObjectId; 3]) {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let mut ids = [first; 3];
    doc.edit(start.version(), |tx| {
        rename_sheet(tx, first, "S")?;
        ids = [first, add_sheet(tx, "O")?, add_sheet(tx, "Z")?];
        change(tx, ids)
    })
    .unwrap();
    (doc, ids)
}

#[test]
fn ranges_follow_moved_cells_as_in_excel() {
    let mut count = 0;
    for [moved, to, expected] in rows(MOVES) {
        let (doc, [source, other, reader]) = book(|tx, [_, _, reader]| {
            for (name, formula) in [("A1", "=SUM(S!J10:N15)"), ("A2", "=SUM(S!$J$10:$N$15)")] {
                set_value(tx, at(reader, name), CellValue::Formula(formula.into()))?;
            }
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Whole".into(),
                formula: "=S!$J$10:$N$15".into(),
            })
        });
        let target = match to.strip_prefix("O!") {
            Some(to) => at(other, to),
            None => at(source, to),
        };
        let version = doc.snapshot().unwrap().version();
        let next = doc
            .edit(version, |tx| move_range(tx, area(source, moved), target))
            .unwrap();
        let plain = |text: &str| text.replace(['$', '\''], "").replace("S!", "");
        let cells = table(next.model(), reader).unwrap();
        for row in 0..2 {
            let found = plain(cells.formula(row, 0).unwrap());
            assert_eq!(found, format!("=SUM({expected})"), "{moved} to {to}");
        }
        let name = next.model().defined_name(None, "Whole").unwrap();
        assert_eq!(
            plain(&name.formula),
            format!("={expected}"),
            "{moved} to {to}"
        );
        // A move of empty cells that no edge belongs to leaves nothing to undo.
        if expected != "J10:N15" {
            let undone = doc.undo(next.version()).unwrap();
            let cells = table(undone.model(), reader).unwrap();
            assert_eq!(cells.formula(0, 0), Some("=SUM(S!J10:N15)"));
        }
        count += 1;
    }
    assert!(count > 200, "{count}");
}

#[test]
fn overwritten_cells_leave_an_error_and_the_moved_ones_their_references() {
    // D2:D13 holds amounts, and F reads D and E of its row.
    let sheet = |change: fn(&mut Transaction<'_>, ObjectId) -> Result<(), ModelError>| {
        let (doc, [id, ..]) = book(|tx, [id, ..]| {
            for row in 1..13 {
                let cell = |column| CellAddress {
                    table: id,
                    row,
                    column,
                };
                set_value(tx, cell(3), CellValue::Number(f64::from(row)))?;
                set_value(tx, cell(4), CellValue::Number(2.))?;
                let formula = format!("=D{0}*E{0}", row + 1);
                set_value(tx, cell(5), CellValue::Formula(formula))?;
            }
            for (name, formula) in [("K1", "=MAX($D$2:$D$13)"), ("K2", "=D5+$D$6")] {
                set_value(tx, at(id, name), CellValue::Formula(formula.into()))?;
            }
            Ok(())
        });
        let version = doc.snapshot().unwrap().version();
        let next = doc.edit(version, |tx| change(tx, id)).unwrap();
        ["F2", "F4", "F6", "F8", "K1", "K2"].map(|name| {
            let (row, column) = place(name);
            let cells = table(next.model(), id).unwrap();
            cells.formula(row, column).unwrap().to_owned()
        })
    };
    let over = sheet(|tx, id| move_range(tx, area(id, "E2:E13"), at(id, "D2")));
    let expected = [
        "=#REF!*D2",
        "=#REF!*D4",
        "=#REF!*D6",
        "=#REF!*D8",
        "=MAX(#REF!)",
        "=#REF!+#REF!",
    ];
    assert_eq!(over, expected);
    let down = sheet(|tx, id| move_range(tx, area(id, "D2:D5"), at(id, "D4")));
    let expected = [
        "=D4*E2",
        "=D6*E4",
        "=#REF!*E6",
        "=D8*E8",
        "=MAX($D$4:$D$13)",
        "=D7+#REF!",
    ];
    assert_eq!(down, expected);
}

#[test]
fn transposed_formulas_turn_their_relative_references_as_in_excel() {
    let mut count = 0;
    for [from, formula, to, expected] in rows(TRANSPOSED) {
        // Excel wraps an offset that is longer than the other axis, and the cell it then names has
        // nothing to do with the one that was meant.
        if formula == "=XFD1" || formula == "=A1048576" {
            continue;
        }
        let found = transpose(formula, place(from), place(to)).unwrap();
        let expected = expected
            .replace("O!#REF!", "#REF!")
            .replace("S!#REF!", "#REF!");
        assert_eq!(found, expected, "{formula} from {from} to {to}");
        count += 1;
    }
    assert!(count > 100, "{count}");

    let (doc, [id, ..]) = book(|tx, [id, ..]| {
        for (name, formula) in [("D10", "=A1"), ("E10", "=D10+1"), ("D11", "=D10*2")] {
            set_value(tx, at(id, name), CellValue::Formula(formula.into()))?;
        }
        set_value(
            tx,
            at(id, "E11"),
            CellValue::Formula("=SUM(D10:E10)".into()),
        )
    });
    let options = PasteOptions {
        paste: Paste::Formulas,
        transpose: true,
        skip_blanks: false,
    };
    let source = doc.snapshot().unwrap();
    let next = paste_special(
        &doc,
        &source,
        area(id, "D10:E11"),
        at(id, "J20"),
        options,
        4,
    )
    .unwrap();
    let cells = table(next.model(), id).unwrap();
    let found = ["J20", "K20", "J21", "K21"].map(|name| {
        let (row, column) = place(name);
        cells.formula(row, column).unwrap()
    });
    assert_eq!(found, ["=A17", "=J20*2", "=J20+1", "=SUM(J20:J21)"]);
}

/// Cells as the answers show them, with the merged range of each.
fn shown(snapshot: &Snapshot, sheet: ObjectId, name: &str) -> String {
    let cells = table(snapshot.model(), sheet).unwrap();
    let range = area(sheet, name);
    let label = |row: u32, column: u32| format!("{}{}", char::from(b'A' + column as u8), row + 1);
    let one = |row: u32, column: u32| {
        let text = match cells.value(row, column) {
            CellValue::Blank => String::new(),
            CellValue::Formula(text) | CellValue::Text(text) => text,
            CellValue::Number(n) => n.to_string(),
            other => panic!("{other:?}"),
        };
        let merge = cells.merged_cells().find(|((r, c), cell)| {
            (*r..r + cell.row_span).contains(&row) && (*c..c + cell.column_span).contains(&column)
        });
        let merge = merge.map(|((r, c), cell)| {
            let last = label(r + cell.row_span - 1, c + cell.column_span - 1);
            format!("{{{}:{last}}}", label(r, c))
        });
        text + &merge.unwrap_or_default()
    };
    let lines = (range.first_row..range.first_row + range.row_count).map(|row| {
        let columns = range.first_column..range.first_column + range.column_count;
        columns
            .map(|column| one(row, column))
            .collect::<Vec<_>>()
            .join(",")
    });
    lines.collect::<Vec<_>>().join(" / ")
}

#[test]
fn a_move_takes_the_merged_cells_apart_that_it_lands_on_as_in_excel() {
    let mut count = 0;
    for [moved, to, left, right, other] in rows(MERGED) {
        let (doc, [s, o, _]) = book(|tx, [s, o, _]| {
            let mut put = |sheet, name: &str, text: &str| {
                let value = match text.starts_with('=') {
                    true => CellValue::Formula(text.into()),
                    false => CellValue::Text(text.into()),
                };
                set_value(tx, at(sheet, name), value)
            };
            for sheet in [s, o] {
                put(sheet, "B2", "old")?;
                put(sheet, "E1", "=B2&\"x\"")?;
                put(sheet, "E2", "=COUNTA(B2:C3)")?;
            }
            for (row, line) in ["n1", "n2", "n3"].into_iter().enumerate() {
                for (column, letter) in ["H", "I", "J"].into_iter().enumerate() {
                    let name = format!("{letter}{}", row + 1);
                    put(s, &name, &format!("{line}{}", column + 1))?;
                }
            }
            put(s, "H5", "big")?;
            merge(tx, area(s, "B2:C3"))?;
            merge(tx, area(o, "B2:C3"))?;
            merge(tx, area(s, "H5:I6"))
        });
        let (sheet, name) = match to.strip_prefix("O!") {
            Some(name) => (o, name),
            None => (s, to),
        };
        let start = doc.snapshot().unwrap();
        let first = name.split(':').next().unwrap();
        let next = doc.edit(start.version(), |tx| {
            move_range(tx, area(s, moved), at(sheet, first))
        });
        count += 1;
        if left == "refused" {
            assert!(
                matches!(next.err(), Some(ModelError::InvalidRange(_))),
                "{moved} {to}"
            );
            continue;
        }
        let next = next.ok().unwrap();
        assert_eq!(shown(&next, s, "A1:E5"), left, "{moved} {to}");
        assert_eq!(shown(&next, s, "H1:J7"), right, "{moved} {to}");
        if sheet == o {
            assert_eq!(shown(&next, o, "A1:E5"), other, "{moved} {to}");
        }
        let undone = doc.undo(next.version()).unwrap();
        assert_eq!(undone.content_id(), start.content_id());
    }
    assert_eq!(count, 27);
}

/// The range that `COUNTA` reads now, as the answers write it.
fn read(snapshot: &Snapshot, sheet: ObjectId, row: u32, column: u32) -> String {
    let cells = table(snapshot.model(), sheet).unwrap();
    let text = cells.formula(row, column).unwrap().replace('\'', "");
    let text = text
        .strip_prefix("=COUNTA(")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    text.strip_prefix("S!").unwrap_or(text).to_owned()
}

#[test]
fn cut_cells_are_inserted_as_in_excel() {
    let (mut count, mut wrong) = (0, Vec::new());
    for [cut, before, way, cells, others, down, right, name] in rows(INSERTED) {
        let (doc, [s, o, z]) = book(|tx, [s, o, z]| {
            for row in 0..12 {
                for column in 0..12 {
                    let at = |table| CellAddress { table, row, column };
                    let text = format!("{}.{}", row + 1, column + 1);
                    set_value(tx, at(s), CellValue::Number(text.parse().unwrap()))?;
                    if row < 5 && column < 5 {
                        set_value(tx, at(o), CellValue::Text(format!("o{text}")))?;
                    }
                    if row <= column {
                        let (first, last) = (row + 1, column + 1);
                        let text = format!("=COUNTA(S!B{first}:B{last})");
                        set_value(tx, at(z), CellValue::Formula(text))?;
                        let letter = |n: u32| char::from(b'A' + n as u8);
                        let text = format!("=COUNTA(S!{}4:{}4)", letter(row), letter(column));
                        let below = CellAddress {
                            row: row + 20,
                            ..at(z)
                        };
                        set_value(tx, below, CellValue::Formula(text))?;
                    }
                }
            }
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Whole".into(),
                formula: "=S!$B$4:$C$5".into(),
            })
        });
        let start = doc.snapshot().unwrap();
        let sheet = table(start.model(), s).unwrap();
        let (sheet, before) = (
            (sheet.rows(), sheet.columns()),
            before
                .strip_prefix("O!")
                .map_or((s, before), |name| (o, name)),
        );
        let first = before.1.split(':').next().unwrap();
        let lines = |text: &str| -> (u32, u32) {
            let (a, b) = text.split_once(':').unwrap();
            let number = |text: &str| match text.parse::<u32>() {
                Ok(row) => row - 1,
                Err(_) => place(&format!("{text}1")).1,
            };
            (number(a), number(b) - number(a) + 1)
        };
        let corner = |row, column| CellAddress {
            table: before.0,
            row,
            column,
        };
        let (source, target, axis) = match way {
            "rows" => {
                let (first_row, row_count) = lines(cut);
                let source = CellRange {
                    table: s,
                    first_row,
                    first_column: 0,
                    row_count,
                    column_count: sheet.1,
                };
                (source, corner(lines(before.1).0, 0), Axis::Rows)
            }
            "columns" => {
                let (first_column, column_count) = lines(cut);
                let source = CellRange {
                    table: s,
                    first_row: 0,
                    first_column,
                    row_count: sheet.0,
                    column_count,
                };
                (source, corner(0, lines(before.1).0), Axis::Columns)
            }
            "down" => (area(s, cut), at(before.0, first), Axis::Rows),
            _ => (area(s, cut), at(before.0, first), Axis::Columns),
        };
        let next = doc.edit(start.version(), |tx| insert_cut(tx, source, target, axis));
        let case = format!("{cut} {} {way}", before.1);
        count += 1;
        if cells == "refused" {
            assert!(
                matches!(next.err(), Some(ModelError::InvalidRange(_))),
                "{case}"
            );
            continue;
        }
        let next = next.ok().unwrap_or_else(|| panic!("{case}"));
        let mut compare = |what: &str, got: String, want: &str| {
            if got != want {
                wrong.push(format!("{case} {what}\n  got  {got}\n  want {want}"));
            }
        };
        compare("cells", shown(&next, s, "A1:I14"), cells);
        compare("others", shown(&next, o, "A1:H8"), others);
        for (offset, what, want) in [(0, "down", down), (20, "right", right)] {
            let lines = (0..12).map(|row| {
                let line = (row..12).map(|column| read(&next, z, row + offset, column));
                line.collect::<Vec<_>>().join(",")
            });
            for (got, want) in lines.zip(want.split(' ')) {
                compare(what, got, want);
            }
        }
        let names = next.model().defined_names().next().unwrap();
        compare("name", names.formula.replace('\'', ""), name);
        // Nothing moves when the cells go back to where they were.
        if next.content_id() != start.content_id() {
            let undone = doc.undo(next.version()).unwrap();
            assert_eq!(undone.content_id(), start.content_id(), "{case}");
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(count, 36);
}

/// Every range of some cells after an edit, as far as it changed.
fn changed(
    names: &[String],
    edit: impl FnOnce(&mut Transaction<'_>, [ObjectId; 3]) -> Result<(), ModelError>,
) -> Option<String> {
    let (doc, ids) = book(|tx, [_, _, reader]| {
        for (row, name) in (0..).zip(names) {
            let at = CellAddress {
                table: reader,
                row,
                column: 0,
            };
            set_value(tx, at, CellValue::Formula(format!("=COUNTA(S!{name})")))?;
        }
        Ok(())
    });
    let version = doc.snapshot().unwrap().version();
    let next = match doc.edit(version, |tx| edit(tx, ids)) {
        Ok(next) => next,
        Err(ModelError::InvalidRange(_)) => return None,
        Err(error) => panic!("{error:?}"),
    };
    let cells = table(next.model(), ids[2]).unwrap();
    let found = (0..).zip(names).filter_map(|(row, name)| {
        let text = cells.formula(row, 0).unwrap().replace('\'', "");
        let text = text
            .strip_prefix("=COUNTA(")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let text = text.strip_prefix("S!").unwrap_or(text);
        (text != name).then(|| format!("{name}>{text}"))
    });
    Some(found.collect::<Vec<_>>().join(" "))
}

#[test]
fn every_range_follows_cells_that_are_inserted_elsewhere_as_in_excel() {
    let mut names = Vec::new();
    for (top, bottom) in (3..9).flat_map(|top| (top..9).map(move |bottom| (top, bottom))) {
        for (left, right) in ('A'..'I').flat_map(|left| (left..'I').map(move |right| (left, right)))
        {
            names.push(format!("{left}{top}:{right}{bottom}"));
        }
    }
    let (mut count, mut wrong) = (0, Vec::new());
    for [cut, before, way, expected] in rows(SHIFTED) {
        let axis = if way == "down" {
            Axis::Rows
        } else {
            Axis::Columns
        };
        let found = changed(&names, |tx, [s, o, _]| {
            let target = match before.strip_prefix("O!") {
                Some(name) => at(o, name),
                None => at(s, before),
            };
            insert_cut(tx, area(s, cut), target, axis)
        });
        count += 1;
        let found = found.unwrap_or("refused".into());
        if found != expected {
            let (got, want): (Vec<_>, Vec<_>) =
                (found.split(' ').collect(), expected.split(' ').collect());
            let extra: Vec<_> = got
                .iter()
                .filter(|one| !want.contains(one))
                .take(8)
                .collect();
            let lost: Vec<_> = want
                .iter()
                .filter(|one| !got.contains(one))
                .take(8)
                .collect();
            wrong.push(format!(
                "{cut} {before} {way}\n  here  {extra:?}\n  Excel {lost:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert_eq!(count, 31);
}

#[test]
fn a_range_of_one_line_follows_every_cut_in_it_as_in_excel() {
    let names = ["D4:H4".to_owned(), "D4:H5".to_owned()];
    let (mut count, mut wrong) = (0, Vec::new());
    for [how, cut, to, one, two] in rows(LINE) {
        let found = changed(&names, |tx, [s, ..]| match how {
            "move" => move_range(tx, area(s, cut), at(s, to)),
            _ => insert_cut(tx, area(s, cut), at(s, to), Axis::Rows),
        });
        let expected = (one != "refused").then(|| {
            let whole = |name: &str| match name.split_once(':') {
                Some(_) => name.to_owned(),
                None => format!("{name}:{name}"),
            };
            let pairs = names.iter().zip([one, two].map(whole));
            let pairs = pairs.filter(|(old, new)| *old != new);
            let pairs = pairs.map(|(old, new)| format!("{old}>{new}"));
            pairs.collect::<Vec<_>>().join(" ")
        });
        count += 1;
        if found != expected {
            wrong.push(format!(
                "{how} {cut} {to}: here {found:?}, Excel {expected:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(count > 1500, "{count}");
}
