use super::*;
use crate::{
    Conformance::{self, *},
    FileFormat::Xlsx,
    Package, xml,
};
use eoc_model::{
    Cell, CellAddress, Chart, ChartKind, Document, Model, ModelError, Object, Series, Snapshot,
    Table,
};

fn point(value: &str) -> Cell {
    Cell {
        text: value.into(),
        ..Cell::default()
    }
}

#[test]
fn sheet_ranges_use_checked_absolute_and_escaped_addresses() -> Result<()> {
    let mut m = Model::default();
    let a = m.insert(Object::Table(Table::new(1, 1)?))?;
    let b = m.insert(Object::Table(Table::new(1, 1)?))?;
    let sheets = [(a, "A'1.2 & 3"), (b, "Sheet1")];
    for (odf, expected) in [
        (false, "'A''1.2 & 3'!$AA$2:$XFD$1048576"),
        (true, "$'A''1.2 & 3'.$AA$2:.$XFD$1048576"),
    ] {
        let area = sheet::region(a, 1..sheet::ROWS, 26..sheet::COLUMNS);
        assert_eq!(reference(area, &sheets, odf)?, expected);
        assert_eq!(parse_reference(expected, &sheets, odf)?, area);
        assert_eq!(
            reference(area, &[(a, "1"), (a, "2")], odf),
            Err(Error::InvalidRange)
        );
        assert_eq!(
            reference(area, &[(a, "1"), (b, "1")], odf),
            Err(Error::InvalidRange)
        );
        assert_eq!(
            reference(
                CellRange {
                    first_row: u32::MAX,
                    ..area
                },
                &sheets,
                odf
            ),
            Err(Error::InvalidRange)
        );
    }
    let single = sheet::region(b, 0..1, 0..1);
    for (text, odf) in [
        ("Sheet1!a$1", false),
        ("sheet1!$A1", false),
        ("Sheet1.A1:Sheet1.A1", true),
        ("$Sheet1.$A$1", true),
    ] {
        assert_eq!(parse_reference(text, &sheets, odf)?, single);
    }
    // Excel writes simple names as they are, and takes a dollar sign for a part of the name.
    for (name, text) in [
        ("Sheet1", "Sheet1.$A$1"),
        ("x,y", "x,y.$A$1"),
        ("My Data", "'My Data'.$A$1"),
        ("$A", "'$A'.$A$1"),
    ] {
        let one = [(b, name)];
        assert_eq!(odf_reference(single, &one)?, text);
        assert_eq!(parse_reference(text, &one, true)?, single);
    }
    assert_eq!(parse_reference("$A.$A$1", &[(b, "$A")], true)?, single);
    for text in [
        "A1",
        "[1]Sheet1!A1",
        "Sheet1!A0",
        "Sheet1!A$1:$A$0",
        "Sheet1!XFE1",
        "Sheet1!$A$1048577",
        "Sheet1!B2:A1",
        "Sheet1!A1:B3:C4",
        "Sheet1!A1:'A''1.2 & 3'!B1",
        "Sheet1!A1,Sheet1!C1",
        "'Sheet1!A1",
    ] {
        assert_eq!(
            parse_reference(text, &sheets, false),
            Err(Error::InvalidRange),
            "{text}"
        );
    }
    Ok(())
}

fn sample(class: Conformance) -> Result<(Package, Document, Snapshot, ObjectId, ObjectId)> {
    let (book, doc) = Package::create(Xlsx(class))?;
    let base = doc.snapshot()?;
    let source = base.model().order()[0];
    let Object::Table(table) = base.model().object(source)? else {
        panic!()
    };
    let mut table = table.clone();
    for (r, c, v) in [
        (0, 1, "基础系列"),
        (1, 0, "1"),
        (2, 0, "2"),
        (3, 0, "3"),
        (1, 1, "12"),
        (3, 1, "-2"),
        (2, 3, "0007"),
    ] {
        table.set(r, c, point(v))?;
    }
    let mut series = Series::new(
        String::new(),
        ChartKind::Column,
        sheet::region(source, 1..4, 1..2),
    );
    series.name_cell = Some(CellAddress {
        table: source,
        row: 0,
        column: 1,
    });
    series.categories = Some(sheet::region(source, 1..4, 0..1));
    let chart = Chart::new("季度营收趋势".into(), vec![series]);
    let snap = doc.edit(base.version(), |tx| {
        tx.replace(source, Object::Table(table))?;
        tx.insert(Object::Chart(chart))?;
        Ok(())
    })?;
    let id = snap.model().order()[1];
    Ok((book, doc, snap, source, id))
}

const REL: &str = "rId7";

fn check_values(class: Conformance, chart: &str, bytes: &[u8], first: &str) -> Result<()> {
    let (book, _) = Package::open(bytes)?;
    let sheet_xml = book.parts.text("xl/worksheets/sheet1.xml")?;
    let doc = xml::parse(sheet_xml)?;
    let lookup = |r: &str| {
        doc.descendants()
            .find(|n| n.has_tag_name((class.sheet(), "c")) && n.attribute("r") == Some(r))
            .unwrap()
    };
    for (r, text) in [("B2", first), ("B4", "-2")] {
        let node = lookup(r);
        assert_eq!(node.attribute("t"), Some("n"));
        assert_eq!(sheet::child(node, "v")?.unwrap().text(), Some(text));
    }
    assert_eq!(lookup("D3").attribute("t"), Some("inlineStr"));
    assert_eq!(
        lookup("D3")
            .descendants()
            .find(|n| n.has_tag_name("t"))
            .unwrap()
            .text(),
        Some("0007")
    );
    let c = ooxml::namespace(class);
    let chart = xml::parse(chart)?;
    let cache = chart
        .descendants()
        .find(|n| n.has_tag_name((c, "numCache")))
        .unwrap();
    assert_eq!(
        sheet::child(cache, "ptCount")?.unwrap().attribute("val"),
        Some("3")
    );
    let pts = sheet::children(cache, "pt")
        .map(|p| {
            (
                p.attribute("idx").unwrap(),
                sheet::child(p, "v").unwrap().unwrap().text().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(pts, [("0", first), ("2", "-2")]);
    Ok(())
}

#[test]
fn embedded_workbook_and_chart_are_published_from_one_revision() -> Result<()> {
    for class in [Strict, Transitional] {
        let (book, _doc, start, _, id) = sample(class)?;
        assert!(book.encode(&start).is_err());
        let (chart, bytes) = write_embedded(&book, &start, id, REL)?;
        check_values(class, &chart, &bytes, "12")?;
        let (previous, doc, key) = read_embedded(&chart, &bytes, REL)?;
        let initial = doc.snapshot()?;
        assert!(!doc.is_modified()?);
        assert_eq!(
            doc.undo(initial.version()).err(),
            Some(ModelError::NothingToUndo)
        );
        assert_eq!(
            initial.chart_data(key)?.series,
            start.chart_data(id)?.series
        );
        let table = initial.model().order()[0];
        let Object::Table(grid) = initial.model().object(table)? else {
            panic!()
        };
        let mut grid = grid.clone();
        grid.set(1, 1, point("24"))?;
        grid.set(0, 1, point("EOC"))?;
        grid.set(3, 0, point("9"))?;
        let changed = doc.edit(initial.version(), |tx| {
            tx.replace(table, Object::Table(grid))
        })?;
        let (updated, saved) = write_embedded(&previous, &changed, key, REL)?;
        check_values(class, &updated, &saved, "24")?;
        let (_, fresh, other) = read_embedded(&updated, &saved, REL)?;
        let series = fresh.snapshot()?.chart_data(other)?.series;
        assert_eq!(series, changed.chart_data(key)?.series);
        assert_eq!(series[0].name, "EOC");
        assert_eq!(
            series[0].categories.as_ref().unwrap()[2].as_deref(),
            Some("9")
        );
        assert_eq!(write_embedded(&previous, &initial, key, REL)?.0, chart);
        let undo = doc.undo(changed.version())?;
        assert_eq!(write_embedded(&previous, &undo, key, REL)?.0, chart);
        assert_eq!(
            write_embedded(&previous, &doc.redo(undo.version())?, key, REL)?.0,
            updated
        );
    }
    Ok(())
}

#[test]
fn wrong_relations_foreign_documents_and_extra_objects_refuse_the_pair() -> Result<()> {
    for class in [Strict, Transitional] {
        let (book, doc, snap, source, id) = sample(class)?;
        let (chart, bytes) = write_embedded(&book, &snap, id, REL)?;
        assert_eq!(
            read_embedded(&chart, &bytes, "rId8").err(),
            Some(Error::InvalidPackage)
        );
        let no_link = write_ooxml(&snap, id, &[(source, "Sheet1")], class, None)?;
        assert_eq!(
            read_embedded(&no_link, &bytes, REL).err(),
            Some(Error::InvalidPackage)
        );
        let (other, _, _, _, _) = sample(class)?;
        assert_eq!(
            write_embedded(&other, &snap, id, REL),
            Err(Error::Model(ModelError::WrongDocument))
        );
        assert!(write_embedded(&book, &snap, id, "").is_err());
        let extra = doc.edit(snap.version(), |tx| {
            tx.insert(Object::Table(Table::new(1, 1).unwrap()))
                .map(drop)
        })?;
        assert_eq!(
            write_embedded(&book, &extra, id, REL),
            Err(Error::Unrepresentable)
        );
        assert_eq!(write_embedded(&book, &snap, id, REL)?, (chart, bytes));
    }
    Ok(())
}
