use super::*;
use eoc::{MergeData, MergeError, RecordSelection, doc, text::Fonts};
use eoc_model::{EditTarget, FieldCode, ReferenceKind};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    package.encode(&document.snapshot()?)
}

fn xlsx(class: Conformance, state: &str, amount: &str) -> Result<Vec<u8>> {
    let original = blank(Xlsx(class))?;
    let book = "xl/workbook.xml";
    let path = "xl/worksheets/sheet1.xml";
    let directory = part(&original, book)?.replace(
        "name=\"Sheet1\"",
        &format!(r#"name="Data" state="{state}""#),
    );
    let table = part(&original, path)?.replace("<sheetData/>", &format!(r#"<sheetData>
    <row r="1"><c t="inlineStr"><is><t>A</t></is></c><c t="inlineStr"><is><t>D</t></is></c><c t="str"><v>E</v></c></row>
    <row r="2"><c t="str"><v>A</v></c><c><v>25000</v></c><c t="b"><v>1</v></c></row>
    <row r="3"><c t="str"><v>B</v></c>{amount}<c t="b"><v>0</v></c></row>
    <row r="4"><c t="str"><v>A</v></c><c><v>8000</v></c></row>
    <row r="1048576"><c r="XFD1048576"/></row></sheetData>"#));
    with_parts(
        &original,
        &[(book, directory.as_bytes()), (path, table.as_bytes())],
    )
}

const AMOUNT: &str = "<c><f>3*4000</f><v>12000</v></c>";

#[test]
fn xlsx_selects_visible_sheet_and_preserves_cached_values_only() -> Result<()> {
    for class in [Strict, Transitional] {
        let package = xlsx(class, "visible", AMOUNT)?;
        let data = MergeData::worksheet(&package, "Data")?;
        assert_eq!(data.headers(), &["A", "D", "E"]);
        assert_eq!(data.record_count(), 3);
        assert_eq!(data.value(2, 1)?, "12000");
        assert_eq!(data.value(1, 2)?, "TRUE");
        assert_eq!(data.value(2, 2)?, "FALSE");
        assert_eq!(data.value(3, 2)?, "");
        assert_eq!(
            MergeData::worksheet(&package, "Sheet1").unwrap_err(),
            Error::InvalidRange
        );
        for state in ["hidden", "veryHidden"] {
            let hidden = xlsx(class, state, AMOUNT)?;
            assert_eq!(
                MergeData::worksheet(&hidden, "Data").unwrap_err(),
                Error::InvalidRange
            );
        }
        for cell in [
            "<c><f>3*4000</f></c>",
            "<c><f>1</f><v/></c>",
            r#"<c t="e"><v>#REF!</v></c>"#,
        ] {
            let invalid = xlsx(class, "visible", cell)?;
            assert_eq!(
                MergeData::worksheet(&invalid, "Data").unwrap_err(),
                Error::Unrepresentable
            );
        }
    }
    Ok(())
}

fn ods(version: OdfVersion, visibility: &str, amount: &str) -> Result<Vec<u8>> {
    let original = blank(Ods(version))?;
    let xml = part(&original, "content.xml")?
        .replace("<office:body>", r#"<office:automatic-styles xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"><style:style style:name="S" style:family="table"><style:table-properties table:display="false"/></style:style></office:automatic-styles><office:body>"#)
        .replace(r#"table:name="Sheet1""#, &format!(r#"table:name="Data" {visibility}"#))
        .replace("<table:table-row><table:table-cell/></table:table-row>", &format!(r#"<table:table-row>
    <table:table-cell office:value-type="string"><text:p>A</text:p></table:table-cell>
    <table:table-cell office:value-type="string" office:string-value="D"/>
    <table:table-cell office:value-type="string" office:string-value="E"/></table:table-row>
    <table:table-row table:number-rows-repeated="2">
    <table:table-cell office:value-type="string"><text:p>B</text:p></table:table-cell>
    <table:table-cell table:formula="of:=3*4000" {amount}/>
    <table:table-cell office:value-type="boolean" office:boolean-value="true"/></table:table-row>
    <table:table-row><table:table-cell office:value-type="string" office:string-value="A"/>
    <table:table-cell office:value-type="float" office:value="8000"/></table:table-row>"#));
    with_parts(&original, &[("content.xml", xml.as_bytes())])
}

#[test]
fn ods_visibility_includes_style_hiding_and_repeated_rows() -> Result<()> {
    let amount = r#"office:value-type="float" office:value="12000""#;
    for version in VERSIONS {
        let bytes = ods(version, "", amount)?;
        let data = MergeData::worksheet(&bytes, "Data")?;
        assert_eq!(data.headers(), &["A", "D", "E"]);
        assert_eq!(data.record_count(), 3);
        for row in [1, 2] {
            assert_eq!(data.value(row, 0)?, "B");
            assert_eq!(data.value(row, 1)?, "12000");
            assert_eq!(data.value(row, 2)?, "TRUE");
        }
        for hidden in [r#"table:display="false""#, r#"table:style-name="S""#] {
            let bytes = ods(version, hidden, amount)?;
            assert_eq!(
                MergeData::worksheet(&bytes, "Data").unwrap_err(),
                Error::InvalidRange
            );
        }
        let error = ods(version, "", "")?;
        assert_eq!(
            MergeData::worksheet(&error, "Data").unwrap_err(),
            Error::Unrepresentable
        );
    }
    Ok(())
}

#[test]
fn selecting_the_second_visible_sheet_uses_declared_order_and_does_not_read_hidden_data()
-> Result<()> {
    for (format, bytes) in two_sheet_inputs()? {
        let input = match format {
            Xlsx(_) => {
                let book = part(&bytes, "entry/body.xml")?
                    .replace(r#"sheetId="9""#, r#"sheetId="9" state="veryHidden""#);
                let front = part(&bytes, "grid/z.xml")?.replace(r#"t="s""#, r#"t="e""#);
                let back = part(&bytes, "grid/b.xml")?.replace(
                    "<x:sheetData/>",
                    r#"<x:sheetData>
                    <x:row><x:c t="str"><x:v>D</x:v></x:c></x:row>
                    <x:row><x:c><x:v>8000</x:v></x:c></x:row></x:sheetData>"#,
                );
                with_parts(
                    &bytes,
                    &[
                        ("entry/body.xml", book.as_bytes()),
                        ("grid/z.xml", front.as_bytes()),
                        ("grid/b.xml", back.as_bytes()),
                    ],
                )?
            }
            Ods(_) => {
                let xml = part(&bytes, "content.xml")?
                    .replacen("<b:table b:name=",r#"<b:table b:display="false" b:name="#,1)
                    .replace(r#"o:value-type="string""#,r#"o:value-type="error""#)
                    .replace("<b:table-column/><b:table-row><b:table-cell/></b:table-row>",r#"<b:table-column/>
                        <b:table-row><b:table-cell o:value-type="string" o:string-value="D"/></b:table-row>
                        <b:table-row><b:table-cell o:value-type="float" o:value="8000"/></b:table-row>"#);
                with_parts(&bytes, &[("content.xml", xml.as_bytes())])?
            }
            _ => unreachable!(),
        };
        assert_eq!(
            MergeData::worksheet(&input, ORIGINAL).unwrap_err(),
            Error::InvalidRange
        );
        let data = MergeData::worksheet(&input, REVISED)?;
        assert_eq!(data.headers(), &["D"]);
        assert_eq!(data.record_count(), 1);
        assert_eq!(data.value(1, 0)?, "8000");
    }
    Ok(())
}

#[test]
fn nonfinite_or_malformed_numeric_cells_are_not_merge_text() -> Result<()> {
    for raw in ["1e340", "NaN", "1.2.3"] {
        for class in [Strict, Transitional] {
            for formula in ["", "<f>3*4000</f>"] {
                let data = xlsx(class, "visible", &format!("<c>{formula}<v>{raw}</v></c>"))?;
                assert_eq!(
                    MergeData::worksheet(&data, "Data").unwrap_err(),
                    Error::InvalidXml
                );
            }
        }
        for version in VERSIONS {
            for kind in ["float", "percentage", "currency"] {
                let data = ods(
                    version,
                    "",
                    &format!(r#"office:value-type="{kind}" office:value="{raw}""#),
                )?;
                assert_eq!(
                    MergeData::worksheet(&data, "Data").unwrap_err(),
                    Error::InvalidXml
                );
            }
        }
    }
    Ok(())
}

fn template(format: FileFormat) -> Result<Vec<u8>> {
    let bytes = blank(format)?;
    let (path, needle, replacement) = match format {
        Docx(_) => (
            "word/document.xml",
            "<w:p/>",
            r#"<w:p><w:r><w:t>0</w:t></w:r><w:fldSimple w:instr=" MERGEFIELD A \* MERGEFORMAT "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGEFIELD &quot;D&quot;"><w:r><w:t>2</w:t></w:r></w:fldSimple></w:p>"#,
        ),
        Odt(_) => (
            "content.xml",
            "<text:p/>",
            r#"<text:p>0<text:database-display text:table-name="Data" text:column-name="A">1</text:database-display>/<text:database-display text:table-name="Data" text:column-name="D">2</text:database-display></text:p>"#,
        ),
        _ => return Err(Error::Unsupported),
    };
    let xml = part(&bytes, path)?.replace(needle, replacement);
    with_parts(&bytes, &[(path, xml.as_bytes())])
}

fn checked_text(snapshot: &Snapshot, value: &str) -> Result<()> {
    let model = snapshot.model();
    let id = model.order()[0];
    assert_eq!(EditTarget::Object(id).text(model)?, value);
    assert!(!model.paragraph_properties(id)?.references.iter().any(|r| {
        matches!(&r.kind, ReferenceKind::Field(body) if matches!(body.code(), Some(FieldCode::Merge(_))))
    }));
    Ok(())
}

#[test]
fn merge_takes_one_revision_keeps_field_order_and_never_publishes_partial_results() -> Result<()> {
    let source = xlsx(Strict, "visible", AMOUNT)?;
    for format in [Docx(Strict), Docx(Transitional)]
        .into_iter()
        .chain(VERSIONS.map(Odt))
    {
        let bytes = template(format)?;
        let mut session = Session::default();
        let owner = session.open_bytes(&bytes)?;
        let document = session.document(owner)?;
        let base = document.snapshot()?;
        let id = base.model().order()[0];
        assert_eq!(doc::merge_fields(base.model()).unwrap(), ["A", "D"]);
        let revised = document.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..1, "3")])
        })?;
        let saved = document.saved_revision()?;
        let data = MergeData::worksheet(&source, "Data")?;
        let batch = session
            .mail_merge(&revised, data, &[("D", 1), ("A", 0)])
            .unwrap();
        assert_eq!(batch.source(), revised.version());
        assert_eq!(batch.format(), format);
        assert_eq!(batch.record_count(), 3);
        let preview = batch.preview(2).unwrap();
        checked_text(&preview, "3B/12000")?;
        assert_ne!(preview.version().document, owner);
        let files = batch
            .documents(RecordSelection::Range(2..=3), &mut || false)
            .unwrap();
        assert_eq!(files.len(), 2);
        for (file, expected) in files.iter().zip(["3B/12000", "3A/8000"]) {
            let (package, copy) = Package::open(&file.bytes)?;
            assert_eq!(package.input(), Input::Document(format));
            checked_text(&copy.snapshot()?, expected)?;
        }
        let mut checks = 0;
        let interrupted = batch.documents(RecordSelection::Range(2..=3), &mut || {
            checks += 1;
            checks == 3
        });
        assert!(matches!(interrupted, Err(MergeError::Cancelled)));
        assert_eq!(checks, 3);
        assert_eq!(document.snapshot()?.version(), revised.version());
        assert_eq!(document.saved_revision()?, saved);
        assert!(document.is_modified()?);
        let undo = document.undo(revised.version())?;
        assert_eq!(undo.content_id(), base.content_id());
        assert!(!document.is_modified()?);
        checked_text(&batch.preview(3).unwrap(), "3A/8000")?;
        assert!(document.can_redo(undo.version())?);
        assert_eq!(
            document.redo(undo.version())?.content_id(),
            revised.content_id()
        );
    }
    Ok(())
}

#[test]
fn mappings_and_ranges_are_explicit_and_pdfs_share_the_preview_options() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(&template(Docx(Transitional))?)?;
    let snapshot = session.document(id)?.snapshot()?;
    let data = || MergeData::csv(b"A,D\nA,25000\nB,12000\nA,8000\n");
    for bad in [
        vec![],
        vec![("D", 0)],
        vec![("A", 0), ("A", 1)],
        vec![("A", 0), ("Z", 1)],
        vec![("A", 0), ("D", 2)],
    ] {
        assert!(matches!(
            session.mail_merge(&snapshot, data()?, &bad),
            Err(MergeError::InvalidMapping)
        ));
    }
    let job = session
        .mail_merge(&snapshot, data()?, &[("A", 0), ("D", 1)])
        .unwrap();
    for records in [
        RecordSelection::Current(0),
        RecordSelection::Range(1..=4),
        RecordSelection::Range(std::ops::RangeInclusive::new(2, 1)),
    ] {
        assert!(matches!(
            job.documents(records, &mut || false),
            Err(MergeError::InvalidSelection)
        ));
    }
    let all = job.documents(RecordSelection::All, &mut || false).unwrap();
    assert_eq!(all.iter().map(|f| f.record).collect::<Vec<_>>(), [1, 2, 3]);
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let options = doc::PrintOptions::default();
    let pdfs = job
        .pdfs(
            RecordSelection::Current(2),
            &mut fonts,
            &options,
            &Default::default(),
            &mut || false,
        )
        .unwrap();
    assert_eq!(pdfs.len(), 1);
    assert_eq!(pdfs[0].record, 2);
    assert!(pdfs[0].bytes.starts_with(b"%PDF-"));
    assert!(pdfs[0].bytes.ends_with(b"%%EOF\n"));
    assert!(matches!(
        job.pdfs(
            RecordSelection::All,
            &mut fonts,
            &options,
            &Default::default(),
            &mut || true
        ),
        Err(MergeError::Cancelled)
    ));
    // OS/2.fsType 2 forbids embedding. The font takes the name that new documents state. Every record is still written and names the replacement.
    let mut data = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").to_vec();
    let record = data.windows(4).position(|tag| tag == b"OS/2").unwrap();
    let at = u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap()) as usize;
    data[at + 8..at + 10].copy_from_slice(&2u16.to_be_bytes());
    let locked = fonts.add_embedded_as("Aptos", data.into()).unwrap()[0];
    let mut options = options;
    options.default_style.families = vec!["Aptos".into()];
    let pdfs = job
        .pdfs(
            RecordSelection::All,
            &mut fonts,
            &options,
            &Default::default(),
            &mut || false,
        )
        .unwrap();
    assert_eq!(pdfs.len(), 3);
    for file in &pdfs {
        assert!(file.bytes.starts_with(b"%PDF-"));
        let [replaced] = &file.embedding.replaced[..] else {
            panic!("{:?}", file.embedding);
        };
        assert_eq!((replaced.font, &replaced.pages[..]), (locked, &[1][..]));
        assert_eq!(replaced.requested, ["Aptos"]);
        assert_eq!(replaced.replacements.len(), 1);
    }
    Ok(())
}

#[test]
fn delimited_records_remain_text_in_each_merge_preview_and_reopened_copy() -> Result<()> {
    use eoc::delimited::{Dialect, Encoding, RecordEnding};
    let input = "A\tD\r\n00123\t\"1,2\"\r\n123456789012345678\t=1+2\r\n";
    let encoding = Encoding::Utf16Le;
    let text = encoding.encode(input, true)?;
    let dialect = Dialect {
        encoding,
        ..Dialect::TSV
    };
    for format in formats().filter(|f| f.app() == Doc) {
        let mut session = Session::default();
        let id = session.open_bytes(&template(format)?)?;
        let doc = session.document(id)?;
        let snap = doc.snapshot()?;
        let records = MergeData::delimited(&text, dialect, RecordEnding::CrLf)?;
        let job = session
            .mail_merge(&snap, records, &[("A", 0), ("D", 1)])
            .unwrap();
        assert_eq!(job.record_count(), 2);
        let files = job
            .documents(RecordSelection::Range(1..=2), &mut || false)
            .unwrap();
        assert_eq!(files.len(), 2);
        for (i, expected) in ["000123/1,2", "0123456789012345678/=1+2"]
            .iter()
            .enumerate()
        {
            checked_text(&job.preview(i as u32 + 1).unwrap(), expected)?;
            let (package, copy) = Package::open(&files[i].bytes)?;
            assert_eq!(package.input(), Input::Document(format));
            checked_text(&copy.snapshot()?, expected)?;
        }
        assert_eq!(doc.snapshot()?.version(), snap.version());
    }
    Ok(())
}

#[test]
fn recalculation_changes_the_saved_merge_value_and_invalidates_the_previous_value() -> Result<()> {
    use eoc::model::{CellAddress, CellValue};
    use eoc::table::{
        calculation::{Calculator, Command},
        edit,
        eval::Context,
    };
    for format in formats().filter(|f| f.app() == Table) {
        let (package, doc) = Package::create(format)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let at = |row, column| CellAddress {
            table: id,
            row,
            column,
        };
        let base = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, at(0, 0), CellValue::Text("A".into()))?;
            edit::set_value(tx, at(0, 1), CellValue::Text("D".into()))?;
            edit::set_value(tx, at(1, 0), CellValue::Number(3.))?;
            edit::set_value(tx, at(1, 1), CellValue::Formula("=A2*4000".into()))
        })?;
        let mut engine = Calculator::default();
        let context = Context {
            now: 45_000.,
            seed: 1,
            cell_limit: 256,
        };
        let first = engine
            .calculate(&doc, base.version(), Command::Full, context)
            .unwrap()
            .snapshot;
        let name = &first.model().sheet(id).unwrap().name;
        let source = package.encode(&first)?;
        let data = MergeData::worksheet(&source, name)?;
        assert_eq!(data.value(1, 1)?, "12000");
        let pending = doc.edit(first.version(), |tx| {
            edit::set_value(tx, at(1, 0), CellValue::Number(4.))
        })?;
        let unconfirmed = package.encode(&pending)?;
        assert!(
            MergeData::worksheet(&unconfirmed, name).is_err(),
            "{format:?}"
        );
        let second = engine
            .calculate(&doc, pending.version(), Command::Full, context)
            .unwrap()
            .snapshot;
        let refreshed = MergeData::worksheet(&package.encode(&second)?, name)?;
        assert_eq!(refreshed.value(1, 1)?, "16000");
        assert_eq!(data.value(1, 1)?, "12000");
    }
    Ok(())
}
