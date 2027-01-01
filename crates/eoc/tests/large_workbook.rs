//! Worksheets beyond the size of one XML tree: open, change a price, recalculate, save, reopen.
#[path = "data_sharing/heap.rs"]
mod heap;

use std::fmt::Write as _;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::time::Instant;

use eoc::Conformance::Transitional;
use eoc::FileFormat::Xlsx;
use eoc::model::{
    CalculatedValue as Value, CalculationMode, CellAddress, CellValue, Document, Model, Snapshot,
};
use eoc::table::{
    calculation::{Calculator, Command, Report},
    edit::set_value,
    eval::Context,
    workbook::table,
};
use eoc::{SaveTarget, Session};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const CONTEXT: Context = Context {
    now: 45_613.5,
    seed: 7,
    cell_limit: 1 << 24,
};
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const DATA: &str = "xl/worksheets/sheet1.xml";

fn amount(i: u64) -> u64 {
    (1 + i % 10) * (100 + i % 997) - i % 5
}

fn step(name: &str, start: Instant) {
    let (live, peak) = heap::process();
    println!(
        "measure={name} live={} peak={} millis={}",
        live >> 20,
        peak >> 20,
        start.elapsed().as_millis()
    );
}

/// The columns, formulas and totals of load T2 in PRD section 12.3, with the records in a fixed mixed order.
fn package(rows: u64) -> Vec<u8> {
    let last = rows + 1;
    let mut data = format!(
        r#"<worksheet xmlns="{NS}"><dimension ref="A1:H{last}"/><cols><col min="1" max="8" width="9" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="s"><v>100</v></c></row>"#
    );
    let mut chain = format!(r#"<calcChain xmlns="{NS}">"#);
    for r in 2..=last {
        let i = record(r, rows);
        let value = amount(i);
        let flag = u64::from(!i.is_multiple_of(7));
        let (g, h) = if r == 2 {
            (
                format!(r#"<f t="shared" ref="G2:G{last}" si="0">C2*D2-E2</f>"#),
                format!(r#"<f t="shared" ref="H2:H{last}" si="1">IF(F2=1,G2*Params!$A$1,0)</f>"#),
            )
        } else {
            (
                r#"<f t="shared" si="0"/>"#.into(),
                r#"<f t="shared" si="1"/>"#.into(),
            )
        };
        write!(
            data,
            r#"<row r="{r}"><c r="A{r}"><v>{i}</v></c><c r="B{r}" t="s"><v>{}</v></c><c r="C{r}"><v>{}</v></c><c r="D{r}"><v>{}</v></c><c r="E{r}"><v>{}</v></c><c r="F{r}"><v>{flag}</v></c><c r="G{r}">{g}<v>{value}</v></c><c r="H{r}">{h}<v>{}</v></c></row>"#,
            i % 100,
            1 + i % 10,
            100 + i % 997,
            i % 5,
            value * flag
        )
        .unwrap();
        write!(chain, r#"<c r="G{r}" i="1"/><c r="H{r}" i="1"/>"#).unwrap();
    }
    data.push_str("</sheetData></worksheet>");
    chain.push_str("</calcChain>");
    let expected = Totals::of(rows);
    let mut summary = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
    for (n, value) in expected.groups.iter().enumerate() {
        let r = n + 2;
        write!(
            summary,
            r#"<row r="{r}"><c r="A{r}" t="s"><v>{n}</v></c><c r="B{r}"><f>SUMIFS(Data!$H$2:$H${last},Data!$B$2:$B${last},A{r})</f><v>{value}</v></c></row>"#
        )
        .unwrap();
    }
    write!(
        summary,
        r#"<row r="102"><c r="B102"><f>SUM(B2:B101)</f><v>{0}</v></c><c r="C102"><f>SUM(Data!H2:H{last})</f><v>{0}</v></c><c r="D102"><f>COUNTIF(Data!F2:F{last},1)</f><v>{1}</v></c></row></sheetData></worksheet>"#,
        expected.total(),
        expected.active
    )
    .unwrap();
    let params = format!(
        r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#
    );
    let mut strings = format!(r#"<sst xmlns="{NS}" count="1" uniqueCount="101">"#);
    for n in 0..100 {
        write!(strings, "<si><t>K{n:02}</t></si>").unwrap();
    }
    strings.push_str("<si><t>Record</t></si></sst>");

    let mut session = Session::default();
    let id = session.create(Xlsx(Transitional)).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let source = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut parts = entries(&source);
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let sheets = [("Data", 1), ("Params", 2), ("Summary", 3)];
    let list = sheets
        .iter()
        .map(|(name, n)| format!(r#"<sheet name="{name}" sheetId="{n}" r:id="s{n}"/>"#))
        .collect::<String>();
    let links = sheets
        .iter()
        .map(|(_, n)| {
            format!(
                r#"<Relationship Id="s{n}" Type="{office}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
            )
        })
        .collect::<String>();
    let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let types = [
        ("workbook", "sheet.main"),
        ("worksheets/sheet1", "worksheet"),
        ("worksheets/sheet2", "worksheet"),
        ("worksheets/sheet3", "worksheet"),
        ("sharedStrings", "sharedStrings"),
        ("calcChain", "calcChain"),
    ]
    .iter()
    .map(|(name, kind)| {
        format!(r#"<Override PartName="/xl/{name}.xml" ContentType="{mime}.{kind}+xml"/>"#)
    })
    .collect::<String>();
    let package = "http://schemas.openxmlformats.org/package/2006";
    parts.retain(|(name, _)| name == "_rels/.rels");
    for (name, text) in [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{package}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{types}</Types>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{NS}" xmlns:r="{office}"><sheets>{list}</sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships">{links}<Relationship Id="t" Type="{office}/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="c" Type="{office}/calcChain" Target="calcChain.xml"/></Relationships>"#
            ),
        ),
        (DATA, data),
        ("xl/worksheets/sheet2.xml", params),
        ("xl/worksheets/sheet3.xml", summary),
        ("xl/sharedStrings.xml", strings),
        ("xl/calcChain.xml", chain),
    ] {
        parts.push((name.into(), text.into_bytes()));
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Record numbers 1..=rows in an order that visits each once.
fn record(row: u64, rows: u64) -> u64 {
    let stride = if rows.is_multiple_of(7919) {
        7907
    } else {
        7919
    };
    (row - 2) * stride % rows + 1
}

fn entries(package: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = ZipArchive::new(Cursor::new(package)).unwrap();
    (0..zip.len())
        .map(|index| {
            let mut file = zip.by_index(index).unwrap();
            let name = String::from_utf8(file.name_raw().to_vec()).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
struct Totals {
    groups: Vec<u64>,
    active: u64,
}

impl Totals {
    fn of(rows: u64) -> Self {
        let mut groups = vec![0; 100];
        let mut active = 0;
        for i in 1..=rows {
            if !i.is_multiple_of(7) {
                active += 1;
                groups[(i % 100) as usize] += amount(i);
            }
        }
        Self { groups, active }
    }

    fn total(&self) -> u64 {
        self.groups.iter().sum()
    }

    fn check(&self, read: impl Fn(u32, u32) -> Option<Value>) {
        let number = |n: u64| Some(Value::Number(n as f64));
        for (n, &value) in self.groups.iter().enumerate() {
            assert_eq!(read(n as u32 + 1, 1), number(value), "group {n}");
        }
        assert_eq!(read(101, 1), number(self.total()));
        assert_eq!(read(101, 2), number(self.total()));
        assert_eq!(read(101, 3), number(self.active));
    }
}

fn at(snapshot: &Snapshot, sheet: usize, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[sheet],
        row,
        column,
    }
}

fn cached(snapshot: &Snapshot, row: u32, column: u32) -> Option<Value> {
    let summary = at(snapshot, 2, row, column);
    snapshot.model().formula_cache(summary).cloned()
}

fn change(doc: &Document, row: u32, price: f64) -> Snapshot {
    let base = doc.snapshot().unwrap();
    let cell = at(&base, 0, row, 3);
    doc.edit(base.version(), |tx| {
        set_value(tx, cell, CellValue::Number(price))
    })
    .unwrap()
}

fn calculate(doc: &Document, calc: &mut Calculator, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    let report = calc.calculate(doc, version, command, CONTEXT).unwrap();
    assert!(report.failures.is_empty());
    report
}

fn part<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> &'a str {
    let (_, bytes) = entries.iter().find(|(n, _)| n == name).unwrap();
    std::str::from_utf8(bytes).unwrap()
}

/// The one contiguous difference between two texts.
fn difference<'a>(old: &'a str, new: &'a str) -> (&'a str, &'a str) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let room = a.len().min(b.len()) - head;
    let tail = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(room)
        .take_while(|(x, y)| x == y)
        .count();
    (&old[head..old.len() - tail], &new[head..new.len() - tail])
}

/// Opens a T2 workbook, raises one record's price by one, recalculates, saves and reopens. Results stored in the file are current when `fresh`.
fn round_trip(source: &[u8], rows: u64, fresh: bool) {
    let changed = if rows == 1_000_000 { 500_000 } else { rows / 2 };
    let mut expected = Totals::of(rows);
    heap::process();
    let mut session = Session::default();
    let start = Instant::now();
    let id = session.open_bytes(source).unwrap();
    step("open", start);
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    if fresh {
        expected.check(|r, c| cached(&base, r, c));
    }
    let sheet = table(base.model(), at(&base, 0, 0, 0).table).unwrap();
    let last = format!("=C{0}*D{0}-E{0}", rows + 1);
    assert_eq!(sheet.formula(rows as u32, 6), Some(last.as_str()));
    let row = (1..=rows as u32)
        .find(|&r| sheet.value(r, 0) == CellValue::Number(changed as f64))
        .unwrap();
    let price = 100 + changed % 997;
    assert_eq!(sheet.value(row, 3), CellValue::Number(price as f64));
    let mut calc = Calculator::default();
    let start = Instant::now();
    let command = if fresh {
        Command::Recalculate
    } else {
        Command::Full
    };
    let first = calculate(doc, &mut calc, command);
    step("calculate_first", start);
    let summary = |r, column| CellAddress {
        table: base.model().order()[2],
        row: r,
        column,
    };
    expected.check(|r, c| first.snapshot.confirmed_result(summary(r, c)).cloned());
    drop(first);
    let start = Instant::now();
    let edited = change(doc, row, (price + 1) as f64);
    step("edit", start);
    let start = Instant::now();
    let manual = base.model().calculation_settings().mode == CalculationMode::Manual;
    let command = if manual {
        Command::Recalculate
    } else {
        Command::Edit
    };
    let report = calculate(doc, &mut calc, command);
    step("calculate_edit", start);
    if !changed.is_multiple_of(7) {
        expected.groups[(changed % 100) as usize] += 1 + changed % 10;
    }
    println!("measure=evaluated formulas={}", report.evaluated.len());
    expected.check(|r, c| {
        report
            .snapshot
            .confirmed_result(at(&edited, 2, r, c))
            .cloned()
    });
    let start = Instant::now();
    let saved = session
        .encode(&report.snapshot, SaveTarget::NewFile)
        .unwrap();
    step("save", start);
    drop((edited, report, base, calc, session));
    let (live, _) = heap::process();
    println!("measure=closed live={}", live >> 20);

    let before = entries(source);
    let after = entries(&saved);
    if fresh {
        let (old, new) = difference(part(&before, DATA), part(&after, DATA));
        println!("measure=changed old={} new={}", old.len(), new.len());
        assert!(old.len() < 200 && new.len() < 200, "{old} became {new}");
    }
    for (name, bytes) in &before {
        if name.ends_with("sheet1.xml") || name.ends_with("sheet3.xml") {
            continue;
        }
        if let Some((_, saved)) = after.iter().find(|(n, _)| n == name)
            && !matches!(
                name.as_str(),
                "[Content_Types].xml" | "xl/_rels/workbook.xml.rels"
            )
        {
            assert!(saved == bytes, "{name}");
        }
    }
    drop((before, after));
    heap::process();
    let mut session = Session::default();
    let start = Instant::now();
    let id = session.open_bytes(&saved).unwrap();
    step("reopen", start);
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    expected.check(|r, c| cached(&snapshot, r, c));
    let sheet = table(snapshot.model(), at(&snapshot, 0, 0, 0).table).unwrap();
    assert_eq!(sheet.value(row, 3), CellValue::Number((price + 1) as f64));
    assert_eq!(sheet.value(row, 0), CellValue::Number(changed as f64));
}

#[cfg(not(debug_assertions))]
#[test]
fn a_quarter_million_rows_save_after_an_edit() {
    round_trip(&package(250_000), 250_000, true);
}

/// Needs about 5 GB. EOC_T2 lists T2 files from bench/make.py, or the same content is generated here.
#[test]
#[ignore = "needs several gigabytes"]
fn a_million_rows_save_after_an_edit() {
    let Some(paths) = std::env::var_os("EOC_T2") else {
        return round_trip(&package(1_000_000), 1_000_000, true);
    };
    for path in std::env::split_paths(&paths) {
        let name = path.file_stem().unwrap().to_str().unwrap();
        println!("file={name}");
        let source = std::fs::read(&path).unwrap();
        let fresh = !matches!(name, "no_cache" | "stale");
        round_trip(&source, 1_000_000, fresh);
    }
}

/// Recalculates a file, compares every formula with the result its generator stored, then saves an edit and reopens it.
fn verify(path: &Path) -> Result<(), String> {
    let source = std::fs::read(path).map_err(|e| e.to_string())?;
    heap::process();
    let mut session = Session::default();
    let start = Instant::now();
    let id = session
        .open_bytes(&source)
        .map_err(|e| format!("open {e:?}"))?;
    step("open", start);
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let mut calc = Calculator::default();
    let start = Instant::now();
    let report = calc
        .calculate(doc, base.version(), Command::Full, CONTEXT)
        .map_err(|e| format!("calculate {e:?}"))?;
    step("calculate", start);
    let results: Vec<_> = report
        .evaluated
        .iter()
        .map(|&cell| (cell, report.snapshot.confirmed_result(cell).cloned()))
        .collect();
    println!(
        "measure=evaluated formulas={} failures={}",
        results.len(),
        report.failures.len()
    );
    let differs = |model: &Model| {
        let mut wrong = results
            .iter()
            .filter(|(cell, value)| model.formula_cache(*cell) != value.as_ref());
        wrong.next().map(|(cell, value)| {
            let stored = model.formula_cache(*cell);
            format!(
                "row {} column {}: {value:?}, stored {stored:?}, and {} more",
                cell.row,
                cell.column,
                wrong.count()
            )
        })
    };
    if let Some(error) = differs(base.model()) {
        return Err(format!("calculated {error}"));
    }
    let probe = at(&base, 0, 1_048_000, 16_000);
    let version = doc.snapshot().unwrap().version();
    doc.edit(version, |tx| {
        set_value(tx, probe, CellValue::Text("probe".into()))
    })
    .map_err(|e| format!("edit {e:?}"))?;
    let version = doc.snapshot().unwrap().version();
    let edited = calc
        .calculate(doc, version, Command::Edit, CONTEXT)
        .map_err(|e| format!("calculate {e:?}"))?;
    let start = Instant::now();
    let saved = session
        .encode(&edited.snapshot, SaveTarget::NewFile)
        .map_err(|e| format!("save {e:?}"))?;
    step("save", start);
    let mut session = Session::default();
    let start = Instant::now();
    let id = session
        .open_bytes(&saved)
        .map_err(|e| format!("reopen {e:?}"))?;
    step("reopen", start);
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let order = snapshot.model().order();
    let sheet = table(snapshot.model(), order[0]).unwrap();
    if sheet.value(probe.row, probe.column) != CellValue::Text("probe".into()) {
        return Err("the edit was lost".into());
    }
    let tables = base.model().order();
    for (cell, value) in &results {
        let index = tables.iter().position(|&t| t == cell.table).unwrap();
        let cell = CellAddress {
            table: order[index],
            ..*cell
        };
        if snapshot.model().formula_cache(cell) != value.as_ref() {
            return Err(format!("reopened row {} column {}", cell.row, cell.column));
        }
    }
    Ok(())
}

/// EOC_T3 names a folder of T3 files from bench/make.py.
#[test]
#[ignore = "needs generated files"]
fn generated_loads_recalculate_to_their_stored_results_and_save() {
    let folder = std::env::var_os("EOC_T3").expect("EOC_T3 names a folder");
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "xlsx"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    let mut failed = Vec::new();
    for path in paths {
        let name = path.file_stem().unwrap().to_str().unwrap();
        println!("file={name}");
        if let Err(error) = verify(&path) {
            println!("failed={name} {error}");
            failed.push(name.to_owned());
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
