//! Reports as Excel stores them: the forms, their subtotals, and what a refresh must leave alone.
use super::*;
use eoc::model::{
    CellAddress as Address, CellRange, CellValue, DiagnosticKind, PivotField, PivotForm,
    PivotFunction, PivotLayout, PivotMeasure, PivotSort,
};
use eoc::table::{
    edit,
    pivot::{self, Status},
    workbook,
};

const REPORT: &str = "xl/pivotTables/pivotTable1.xml";
const DEFINITION: &str = "xl/pivotCache/pivotCacheDefinition1.xml";
const SHEET: &str = "xl/worksheets/sheet2.xml";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STYLE: &str = r#"<pivotTableStyleInfo name="PivotStyleMedium4" showRowHeaders="1" showColHeaders="1" showRowStripes="1" showColStripes="0" showLastColumn="1"/>"#;
const NOTE: &str = r#"<ext uri="{962EF5D1-5CA2-4c93-8EF4-DBF5C05439D2}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:pivotTableDefinition hideValuesRow="1"/></ext>"#;

fn address(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn sheets(snapshot: &Snapshot) -> [ObjectId; 2] {
    ["Sheet1", "Pivot"].map(|name| snapshot.model().sheet_by_name(name).unwrap())
}

/// A workbook of EOC whose parts the tests replace by those of Excel.
fn base() -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Xlsx(Transitional))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    let source = blank.model().order()[0];
    let filled = document.edit(blank.version(), |tx| {
        workbook::add_sheet(tx, "Pivot")?;
        let rows = [
            ["K", "P", "N"],
            ["East", "a", "1"],
            ["East", "b", "2"],
            ["West", "a", "4"],
            ["West", "b", "8"],
        ];
        for (row, cells) in rows.iter().enumerate() {
            for (column, text) in cells.iter().enumerate() {
                let value = match text.parse() {
                    Ok(n) => CellValue::Number(n),
                    Err(_) => CellValue::Text(text.to_string()),
                };
                edit::set_value(tx, address(source, row as u32, column as u32), value)?;
            }
        }
        Ok(())
    })?;
    let mut layout = PivotLayout::new(
        "Pivot",
        CellRange {
            table: source,
            first_row: 0,
            first_column: 0,
            row_count: 5,
            column_count: 3,
        },
        address(sheets(&filled)[1], 2, 0),
    );
    layout.rows = vec![PivotField::new(0), PivotField::new(1)];
    layout.values.push(PivotMeasure {
        field: 2,
        function: PivotFunction::Sum,
        caption: "求和项:N".into(),
    });
    let created = pivot::create(document, &filled, layout).unwrap();
    session.encode(&created, SaveTarget::NewFile)
}

fn cells(grid: &[&str]) -> String {
    let mut rows = String::new();
    for (index, line) in grid.iter().enumerate() {
        let row = index + 3;
        rows.push_str(&format!(r#"<row r="{row}">"#));
        for (column, text) in line.split('|').enumerate() {
            let at = format!("{}{row}", ["A", "B", "C"][column]);
            if text.parse::<f64>().is_ok() {
                rows.push_str(&format!(r#"<c r="{at}"><v>{text}</v></c>"#));
            } else if !text.is_empty() {
                rows.push_str(&format!(
                    r#"<c r="{at}" t="inlineStr"><is><t xml:space="preserve">{text}</t></is></c>"#
                ));
            }
        }
        rows.push_str("</row>");
    }
    format!(r#"<worksheet xmlns="{MAIN}"><sheetData>{rows}</sheetData></worksheet>"#)
}

struct Case {
    form: PivotForm,
    top: bool,
    /// Attributes of the outer row field and of every field.
    outer: &'static str,
    every: &'static str,
    lines: &'static str,
    grid: &'static [&'static str],
    fresh: &'static [&'static str],
}

const HEADED: &str = r#"<i><x/></i><i r="1"><x/></i><i r="1"><x v="1"/></i><i><x v="1"/></i><i r="1"><x/></i><i r="1"><x v="1"/></i><i t="grand"><x/></i>"#;
const CASES: [Case; 4] = [
    Case {
        form: PivotForm::Compact,
        top: true,
        outer: "",
        every: "",
        lines: HEADED,
        grid: &[
            "行标签|求和项:N",
            "East|3",
            "a|1",
            "b|2",
            "West|12",
            "a|4",
            "b|8",
            "总计|15",
        ],
        fresh: &[
            "行标签|求和项:N",
            "East|3",
            "a|1",
            "c|2",
            "West|14",
            "a|4",
            "b|10",
            "总计|17",
        ],
    },
    Case {
        form: PivotForm::Compact,
        top: false,
        outer: r#" subtotalTop="0""#,
        every: "",
        lines: r#"<i><x/></i><i r="1"><x/></i><i r="1"><x v="1"/></i><i t="default"><x/></i><i><x v="1"/></i><i r="1"><x/></i><i r="1"><x v="1"/></i><i t="default"><x v="1"/></i><i t="grand"><x/></i>"#,
        grid: &[
            "行标签|求和项:N",
            "East|",
            "a|1",
            "b|2",
            "East 汇总|3",
            "West|",
            "a|4",
            "b|8",
            "West 汇总|12",
            "总计|15",
        ],
        fresh: &[
            "行标签|求和项:N",
            "East|",
            "a|1",
            "c|2",
            "East 汇总|3",
            "West|",
            "a|4",
            "b|10",
            "West 汇总|14",
            "总计|17",
        ],
    },
    Case {
        form: PivotForm::Outline,
        top: true,
        outer: "",
        every: r#" compact="0""#,
        lines: HEADED,
        grid: &[
            "K|P|求和项:N",
            "East||3",
            "|a|1",
            "|b|2",
            "West||12",
            "|a|4",
            "|b|8",
            "总计||15",
        ],
        fresh: &[
            "K|P|求和项:N",
            "East||3",
            "|a|1",
            "|c|2",
            "West||14",
            "|a|4",
            "|b|10",
            "总计||17",
        ],
    },
    Case {
        form: PivotForm::Tabular,
        top: true,
        outer: "",
        every: r#" compact="0" outline="0""#,
        lines: r#"<i><x/><x/></i><i r="1"><x v="1"/></i><i t="default"><x/></i><i><x v="1"/><x/></i><i r="1"><x v="1"/></i><i t="default"><x v="1"/></i><i t="grand"><x/></i>"#,
        grid: &[
            "K|P|求和项:N",
            "East|a|1",
            "|b|2",
            "East 汇总||3",
            "West|a|4",
            "|b|8",
            "West 汇总||12",
            "总计||15",
        ],
        fresh: &[
            "K|P|求和项:N",
            "East|a|1",
            "|c|2",
            "East 汇总||3",
            "West|a|4",
            "|b|10",
            "West 汇总||14",
            "总计||17",
        ],
    },
];

impl Case {
    fn definition(&self) -> String {
        let wide = self.form != PivotForm::Compact;
        let (last, left) = if wide { ("C", 2) } else { ("B", 1) };
        let field = |own: &str| {
            format!(
                r#"<pivotField axis="axisRow"{own}{} showAll="0" dragToPage="0"><items count="3"><item x="0"/><item x="1"/><item t="default"/></items></pivotField>"#,
                self.every
            )
        };
        format!(
            r#"<pivotTableDefinition xmlns="{MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="xr" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision" xr:uid="{{5DF08F0B-0E8C-4D51-A8C9-2C7C3C3A2B11}}" name="数据透视表1" cacheId="1" applyNumberFormats="0" applyWidthHeightFormats="1" dataCaption="值" updatedVersion="8" minRefreshableVersion="3" useAutoFormatting="1" itemPrintTitles="1" createdVersion="8" indent="0" outline="1" outlineData="1" multipleFieldFilters="0"><location ref="A3:{last}{}" firstHeaderRow="1" firstDataRow="1" firstDataCol="{left}"/><pivotFields count="3">{}{}<pivotField dataField="1"{} showAll="0"/></pivotFields><rowFields count="2"><field x="0"/><field x="1"/></rowFields><rowItems count="{}">{}</rowItems><colItems count="1"><i/></colItems><dataFields count="1"><dataField name="求和项:N" fld="2" baseField="0" baseItem="0"/></dataFields>{STYLE}<extLst>{NOTE}</extLst></pivotTableDefinition>"#,
            self.grid.len() + 2,
            field(self.outer),
            field(""),
            self.every,
            self.grid.len() - 1,
            self.lines
        )
    }

    fn package(&self, base: &[u8], table: &str) -> Result<Vec<u8>> {
        let cache = part(base, DEFINITION)?
            .replace(r#" recordCount="#, r#" refreshedBy="A" refreshedDate="45000.5" createdVersion="8" refreshedVersion="8" minRefreshableVersion="3" recordCount="#)
            .replace("</pivotCacheDefinition>", r#"<extLst><ext uri="{725AE2AE-9491-48be-B2B4-4EB974FC3084}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:pivotCacheDefinition pivotCacheId="77"/></ext></extLst></pivotCacheDefinition>"#);
        with_parts(
            base,
            &[
                (REPORT, table.as_bytes()),
                (DEFINITION, cache.as_bytes()),
                (SHEET, cells(self.grid).as_bytes()),
            ],
        )
    }
}

fn assert_grid(snapshot: &Snapshot, grid: &[&str]) -> Result<()> {
    let table = workbook::table(snapshot.model(), sheets(snapshot)[1])?;
    for (row, line) in grid.iter().enumerate() {
        let shown: Vec<_> = (0..line.split('|').count())
            .map(|column| match table.value(row as u32 + 2, column as u32) {
                CellValue::Text(s) => s,
                CellValue::Number(n) => n.to_string(),
                CellValue::Blank => String::new(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(shown.join("|"), *line, "row {row}");
    }
    Ok(())
}

fn change(document: &eoc::model::Document) -> Result<Snapshot> {
    let start = document.snapshot()?;
    let source = sheets(&start)[0];
    document
        .edit(start.version(), |tx| {
            edit::set_value(tx, address(source, 2, 1), CellValue::Text("c".into()))?;
            edit::set_value(tx, address(source, 4, 2), CellValue::Number(10.))
        })
        .map_err(Into::into)
}

#[test]
fn every_excel_form_refreshes_in_place_and_keeps_words_styles_and_extensions() -> Result<()> {
    let base = base()?;
    for (index, case) in CASES.iter().enumerate() {
        let bytes = case.package(&base, &case.definition())?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let document = session.document(id)?;
        let start = document.snapshot()?;
        assert_eq!(start.model().diagnostics().count(), 0, "{index}");
        let anchor = address(sheets(&start)[1], 2, 0);
        let layout = &pivot::get(&start, anchor).unwrap().layout;
        assert_eq!(layout.rows[0].form, case.form);
        assert_eq!(layout.rows[0].subtotal_top, case.top);
        assert_eq!(pivot::status(&start, anchor), Ok(Status::Current));
        // A refresh of unchanged data changes nothing.
        let same = pivot::refresh(document, &start, anchor).unwrap();
        assert_eq!(same.version(), start.version(), "{index}");
        let changed = change(document)?;
        assert_grid(&changed, case.grid)?;
        let fresh = pivot::refresh(document, &changed, anchor).unwrap();
        assert_grid(&fresh, case.fresh)?;
        let saved = session.encode(&fresh, SaveTarget::NewFile)?;
        let xml = part(&saved, REPORT)?;
        assert!(xml.contains(STYLE) && xml.contains(NOTE), "{xml}");
        assert!(xml.contains(r#"useAutoFormatting="1""#) && xml.contains(r#"dragToPage="0""#));
        assert!(xml.contains(r#"baseField="0" baseItem="0""#));
        // Excel keeps supplying these words, and it numbers its own revisions.
        assert!(!xml.contains("HeaderCaption") && !xml.contains("grandTotalCaption"));
        assert!(!xml.contains("xr:uid"));
        let cache = part(&saved, DEFINITION)?;
        assert!(cache.contains(r#"pivotCacheId="77""#) && cache.contains(r#"createdVersion="8""#));
        assert!(!cache.contains("refreshedDate"));
        let mut other = Session::default();
        let id = other.open_bytes(&saved)?;
        let document = other.document(id)?;
        let reopened = document.snapshot()?;
        assert_eq!(reopened.model().diagnostics().count(), 0);
        assert_grid(&reopened, case.fresh)?;
        let anchor = address(sheets(&reopened)[1], 2, 0);
        assert_eq!(pivot::status(&reopened, anchor), Ok(Status::Current));
        // The new item joined the stored order, so the next refresh leaves it in place.
        let item = eoc::model::CalculatedValue::Text("c".into());
        let field = &pivot::get(&reopened, anchor).unwrap().layout.rows[1];
        assert_eq!(field.sort, PivotSort::Manual);
        assert_eq!(field.order.last().unwrap().value(), item);
        let again = pivot::refresh(document, &reopened, anchor).unwrap();
        assert_eq!(again.version(), reopened.version());
    }
    Ok(())
}

#[test]
fn settings_that_change_the_cells_in_an_unknown_way_keep_the_report_as_it_is() -> Result<()> {
    let base = base()?;
    let case = &CASES[0];
    let good = case.definition();
    for (from, to) in [
        (r#" showAll="0""#, ""),
        (r#" showAll="0""#, r#" insertBlankRow="1" showAll="0""#),
        (r#"<item x="0"/>"#, r#"<item sd="0" x="0"/>"#),
        (r#" indent="0""#, r#" indent="0" showHeaders="0""#),
        (r#" indent="0""#, r#" indent="0" gridDropZones="1""#),
        (r#"hideValuesRow="1""#, r#"hideValuesRow="1" altText="A""#),
        ("A3:B10", "A3:B11"),
        (r#"<i r="1"><x/></i>"#, r#"<i t="blank"><x/></i>"#),
    ] {
        let bad = good.replacen(from, to, 1);
        assert_ne!(bad, good, "{from}");
        let bytes = case.package(&base, &bad)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        let anchor = address(sheets(&snapshot)[1], 2, 0);
        assert!(pivot::get(&snapshot, anchor).is_err(), "{to}");
        let mut issues = snapshot.model().diagnostics();
        assert!(issues.any(|d| d.kind == DiagnosticKind::UnsupportedObject));
        let saved = session.encode(&snapshot, SaveTarget::NewFile)?;
        assert_eq!(part(&saved, REPORT)?, bad);
    }
    Ok(())
}
