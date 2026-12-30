use super::*;
use eoc::model::{
    Orientation, PrintArea, PrintOrder, PrintPaper, PrintScale, SheetPrintSettings,
    WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::{print, workbook};

const FILE: &str = "content.xml";
const STYLES: &str = "styles.xml";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";

fn ods() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn settings(state: &Snapshot, slot: usize) -> Result<&SheetPrintSettings> {
    let id = state.model().order()[slot];
    Ok(workbook::table(state.model(), id)?.print_settings())
}

fn sample() -> SheetPrintSettings {
    SheetPrintSettings {
        areas: vec![
            PrintArea {
                rows: 0..WORKSHEET_ROWS,
                columns: 0..4,
            },
            PrintArea {
                rows: 7..12,
                columns: 5..9,
            },
        ],
        repeat_rows: Some(1..3),
        repeat_columns: Some(1..3),
        row_breaks: vec![3, 8, WORKSHEET_ROWS - 1],
        column_breaks: vec![4, WORKSHEET_COLUMNS - 1],
        scale: PrintScale::Percent(85),
        orientation: Orientation::Landscape,
        paper: PrintPaper::LETTER,
        margins: [122_001, 234_002, 345_003, 456_004],
        order: PrintOrder::OverThenDown,
        ..SheetPrintSettings::default()
    }
}

fn configure(
    format: FileFormat,
    bytes: Option<&[u8]>,
    expected: &SheetPrintSettings,
) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = match bytes {
        Some(data) => session.open_bytes(data)?,
        None => session.create(format)?,
    };
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    if bytes.is_none() {
        assert_eq!(settings(&original, 0)?, &SheetPrintSettings::default());
    }
    let sheet = original.model().order()[0];
    let edited = doc.edit(original.version(), |tx| {
        print::set_settings(tx, sheet, expected.clone())
    })?;
    assert_eq!(settings(&edited, 0)?, expected);
    let undo = doc.undo(edited.version())?;
    assert_eq!(settings(&undo, 0)?, settings(&original, 0)?);
    let redo = doc.redo(undo.version())?;
    let out = session.encode(&redo, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&out)?;
    assert_eq!(session.input(copy)?, Input::Document(format));
    let saved = session.document(copy)?.snapshot()?;
    assert!(settings(&saved, 0)?.equivalent(expected));
    Ok(out)
}

#[test]
fn blank_ods_multiple_print_ranges_remote_breaks_and_titles_round_trip_sparsely() -> Result<()> {
    for format in ods() {
        let mut state = sample();
        let bytes = configure(format, None, &state)?;
        let xml = part(&bytes, FILE)?;
        let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
        let sheet = tree
            .descendants()
            .find(|n| n.has_tag_name((TABLE_NS, "table")))
            .unwrap();
        let name = sheet.attribute((TABLE_NS, "name")).unwrap();
        let ranges = format!("$'{name}'.$A$1:.$D$1048576 $'{name}'.$F$8:.$I$12");
        assert_eq!(
            sheet.attribute((TABLE_NS, "print-ranges")),
            Some(ranges.as_str())
        );
        for axis in ["row", "column"] {
            let group = format!("table-header-{axis}s");
            let track = format!("table-{axis}");
            assert_eq!(
                sheet
                    .descendants()
                    .filter(|n| n.has_tag_name((TABLE_NS, group.as_str())))
                    .count(),
                1
            );
            assert!(
                sheet
                    .descendants()
                    .filter(|n| n.has_tag_name((TABLE_NS, track.as_str())))
                    .count()
                    < 12
            );
        }
        assert!(
            tree.descendants()
                .any(|n| n.attribute((FO, "break-before")) == Some("page"))
        );
        let styles = part(&bytes, STYLES)?;
        let style_tree = roxmltree::Document::parse(&styles).map_err(|_| Error::InvalidXml)?;
        assert!(
            style_tree
                .descendants()
                .any(|n| n.attribute((STYLE, "scale-to")) == Some("85%")
                    && n.attribute((STYLE, "print-page-order")) == Some("ltr")
                    && n.attribute((STYLE, "print-orientation")) == Some("landscape"))
        );
        state.print = false;
        state.repeat_rows = Some(0..2);
        state.repeat_columns = Some(0..1);
        state.row_breaks = vec![1, 2, 3, 12];
        state.column_breaks = vec![1, 9];
        state.scale = PrintScale::Pages(3);
        let second = configure(format, Some(&bytes), &state)?;
        state.scale = PrintScale::Fit {
            width: 1,
            height: 1,
        };
        let fit = configure(format, Some(&second), &state)?;
        if format == Ods(OdfVersion::V1_2) {
            let xml = part(&fit, STYLES)?;
            let doc = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
            assert!(
                doc.descendants()
                    .any(|n| n.attribute((STYLE, "scale-to-pages")) == Some("1"))
            );
            assert!(!xml.contains("scale-to-X") && !xml.contains("scale-to-Y"));
        }
        let cleared = configure(format, Some(&fit), &SheetPrintSettings::default())?;
        assert!(!part(&cleared, FILE)?.contains("print-ranges"));
    }
    Ok(())
}

#[test]
fn fit_each_axis_has_no_implicit_limit_on_the_other_axis() -> Result<()> {
    for format in ods().filter(|f| *f != Ods(OdfVersion::V1_2)) {
        let mut previous = None;
        for (width, height) in [(2, 0), (0, 4), (3, 2)] {
            let target = SheetPrintSettings {
                scale: PrintScale::Fit { width, height },
                ..SheetPrintSettings::default()
            };
            previous = Some(configure(format, previous.as_deref(), &target)?);
        }
    }
    Ok(())
}

const RANGES: &str = "$'EOC ''2'.$A$1:.$C$8 'EOC ''2'.XFD1:'EOC ''2'.XFD2";
const OTHER: &str = r#"<table:table table:name="EOC3" table:style-name="t1" table:print="false"><table:table-column/><table:table-row><table:table-cell/></table:table-row></table:table>"#;
const LAYOUT: &str = r#"<style:page-layout style:name="p1"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" fo:margin="1cm" style:scale-to-pages="3" style:table-centering="horizontal"/></style:page-layout>"#;
const MASTER: &str = r#"<style:master-page style:name="m1" style:page-layout-name="p1" style:next-style-name="m1"><style:header><text:p>123</text:p></style:header></style:master-page>"#;

fn fixture(format: FileFormat) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    let blank = package.encode(&document.snapshot()?)?;
    let input = part(&blank, FILE)?;
    let tree = roxmltree::Document::parse(&input).map_err(|_| Error::InvalidXml)?;
    let sheet = tree
        .descendants()
        .find(|n| n.has_tag_name((TABLE_NS, "table")))
        .unwrap();
    let version = tree.root_element().attribute((OFFICE, "version")).unwrap();
    let styles = format!(
        r#"<office:automatic-styles xmlns:style="{STYLE}" xmlns:fo="{FO}">
      <style:style style:name="t1" style:family="table" style:master-page-name="m1"><style:table-properties table:display="true"/></style:style>
      <style:style style:name="r1" style:family="table-row"><style:table-row-properties fo:break-after="page" style:row-height="1cm"/></style:style>
      <style:style style:name="r2" style:family="table-row"><style:table-row-properties fo:break-before="page"/></style:style>
      <style:style style:name="c1" style:family="table-column"><style:table-column-properties fo:break-before="page" style:column-width="2cm"/></style:style>
    </office:automatic-styles>"#
    );
    let sheets = format!(
        r#"<table:table table:name="EOC '2" table:style-name="t1" table:print-ranges="{RANGES}">
      <table:table-header-columns><table:table-column table:number-columns-repeated="2"/></table:table-header-columns>
      <table:table-column table:style-name="c1"/><table:table-column table:number-columns-repeated="16381"/>
      <table:table-header-rows><table:table-row table:style-name="r1"><table:table-cell office:value-type="float" office:value="7"><text:p>7</text:p></table:table-cell></table:table-row></table:table-header-rows>
      <table:table-row table:style-name="r2" table:number-rows-repeated="2"><table:table-cell/></table:table-row>
      <table:table-row table:visibility="collapse"><table:table-cell/></table:table-row>
    </table:table>{OTHER}"#
    );
    let content = input
        .replace(&input[sheet.range()], &sheets)
        .replace("<office:body>", &format!("{styles}<office:body>"));
    let pages = format!(
        r#"<office:document-styles xmlns:office="{OFFICE}" xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="{version}"><office:automatic-styles>{LAYOUT}</office:automatic-styles><office:master-styles>{MASTER}</office:master-styles></office:document-styles>"#
    );
    let index = "META-INF/manifest.xml";
    let manifest=part(&blank,index)?.replace("</manifest:manifest>",&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#));
    with_parts(
        &blank,
        &[
            (FILE, content.as_bytes()),
            (STYLES, pages.as_bytes()),
            (index, manifest.as_bytes()),
        ],
    )
}

#[test]
fn shared_master_and_row_breaks_keep_implicit_sizes_headers_and_other_tables() -> Result<()> {
    for format in ods() {
        let bytes = fixture(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let original = session.document(id)?.snapshot()?;
        let current = settings(&original, 0)?;
        assert_eq!(
            current.areas,
            vec![
                PrintArea {
                    rows: 0..8,
                    columns: 0..3
                },
                PrintArea {
                    rows: 0..2,
                    columns: WORKSHEET_COLUMNS - 1..WORKSHEET_COLUMNS
                },
            ]
        );
        assert_eq!(current.repeat_rows, Some(0..1));
        assert_eq!(current.repeat_columns, Some(0..2));
        assert_eq!(current.row_breaks, [1, 2]);
        assert_eq!(current.column_breaks, [2]);
        assert_eq!(current.margins, [360_000; 4]);
        assert_eq!(current.scale, PrintScale::Pages(3));
        assert!(!settings(&original, 1)?.print);
        let unchanged = session.encode(&original, SaveTarget::NewFile)?;
        assert_eq!(part(&unchanged, FILE)?, part(&bytes, FILE)?);
        assert_eq!(part(&unchanged, STYLES)?, part(&bytes, STYLES)?);
        let mut target = current.clone();
        target.row_breaks = vec![2, 4];
        target.column_breaks.clear();
        target.repeat_rows = Some(1..2);
        target.repeat_columns = None;
        target.scale = PrintScale::Percent(135);
        target.orientation = Orientation::Landscape;
        target.paper = PrintPaper::A3;
        target.margins = [1, 10, 100, 1000];
        let out = configure(format, Some(&bytes), &target)?;
        let content = part(&out, FILE)?;
        assert!(content.contains(OTHER));
        assert!(content.contains(RANGES));
        assert!(content.contains(r#"table:visibility="collapse""#));
        assert!(content.contains(r#"office:value="7""#));
        let styles = part(&out, STYLES)?;
        assert!(styles.contains(MASTER));
        assert!(styles.contains(LAYOUT));
        assert_eq!(styles.matches("<text:p>123</text:p>").count(), 2);
        assert_eq!(
            styles
                .matches(r#"style:table-centering="horizontal""#)
                .count(),
            2
        );
        let new_id = session.open_bytes(&out)?;
        let saved = session.document(new_id)?.snapshot()?;
        assert_eq!(settings(&saved, 1)?, settings(&original, 1)?);
        let original_table = workbook::table(original.model(), original.model().order()[0])?;
        let restored_table = workbook::table(saved.model(), saved.model().order()[0])?;
        assert_eq!(original_table.grid(), restored_table.grid());
    }
    Ok(())
}

#[test]
fn renamed_and_duplicated_print_ranges_bind_locally_and_new_sheet_stays_default() -> Result<()> {
    for format in ods() {
        let bytes = fixture(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let first = original.model().order()[0];
        let edited = doc.edit(original.version(), |tx| {
            workbook::rename_sheet(tx, first, "EOC '4")?;
            let copy = workbook::copy_sheet(tx, first, "EOC 5")?;
            workbook::move_sheet(tx, copy, 0)?;
            workbook::add_sheet(tx, "EOC6")?;
            Ok(())
        })?;
        let out = session.encode(&edited, SaveTarget::NewFile)?;
        let copy = session.open_bytes(&out)?;
        let saved = session.document(copy)?.snapshot()?;
        assert_eq!(settings(&saved, 0)?, settings(&original, 0)?);
        assert_eq!(settings(&saved, 1)?, settings(&original, 0)?);
        assert_eq!(settings(&saved, 2)?, settings(&original, 1)?);
        assert_eq!(settings(&saved, 3)?, &SheetPrintSettings::default());
        assert_eq!(
            part(&out, STYLES)?.matches("<text:p>123</text:p>").count(),
            1
        );
        let content = part(&out, FILE)?;
        let tree = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
        let ranges: Vec<_> = tree
            .descendants()
            .filter_map(|n| n.attribute((TABLE_NS, "print-ranges")))
            .collect();
        assert_eq!(ranges.len(), 2);
        assert!(ranges[0].starts_with("$'EOC 5'.$A$1"));
        assert!(ranges[1].starts_with("$'EOC ''4'.$A$1"));
    }
    Ok(())
}

#[test]
fn invalid_ranges_conflicting_scales_and_dangling_page_styles_do_not_load_as_defaults() -> Result<()>
{
    let mut session = Session::default();
    let bytes = fixture(Ods(OdfVersion::V1_4))?;
    let original = session.open_bytes(&bytes)?;
    let snapshot = session.document(original)?.snapshot()?;
    let content = part(&bytes, FILE)?;
    let styles = part(&bytes, STYLES)?;
    for malformed in [
        "EOC3.A1:.C3",
        "$'EOC ''2'.$D$5:.$C$2",
        "$'EOC ''2'.$XFE$1",
        "$'EOC ''2.$B$3",
        "$'EOC ''2'.$A$1:EOC3.$C$8",
    ] {
        let patch = content.replace(RANGES, malformed);
        let input = with_parts(&bytes, &[(FILE, patch.as_bytes())])?;
        assert!(matches!(
            session.open_bytes(&input),
            Err(Error::InvalidPackage)
        ));
    }
    let empty = content.replace(
        "<table:table-header-rows>",
        "<table:table-header-rows/><table:table-header-rows>",
    );
    let input = with_parts(&bytes, &[(FILE, empty.as_bytes())])?;
    assert!(matches!(
        session.open_bytes(&input),
        Err(Error::InvalidPackage)
    ));
    for malformed in [
        styles.replace(
            r#"style:page-layout-name="p1""#,
            r#"style:page-layout-name="p2""#,
        ),
        styles.replace(
            r#"style:next-style-name="m1""#,
            r#"style:next-style-name="m2""#,
        ),
        styles.replace(r#"style:scale-to-pages="3""#, r#"style:scale-to-pages="0""#),
        styles.replace(r#"style:scale-to-pages="3""#, r#"style:scale-to="9e1%""#),
        styles.replace(r#"fo:margin="1cm""#, r#"fo:margin="10%%""#),
        styles.replace(
            r#"style:scale-to-pages="3""#,
            r#"style:scale-to-pages="3" style:scale-to="90%""#,
        ),
        styles.replace(r#"fo:margin="1cm""#, r#"fo:margin="21cm""#),
    ] {
        let input = with_parts(&bytes, &[(STYLES, malformed.as_bytes())])?;
        assert!(matches!(
            session.open_bytes(&input),
            Err(Error::InvalidPackage | Error::InvalidXml | Error::Unrepresentable)
        ));
    }
    assert_eq!(
        session.document(original)?.snapshot()?.version(),
        snapshot.version()
    );
    assert_eq!(session.encode(&snapshot, SaveTarget::NewFile)?, bytes);
    Ok(())
}

#[test]
fn unsupported_axis_limits_and_chained_master_fail_before_writing_the_original() -> Result<()> {
    let format = Ods(OdfVersion::V1_2);
    let bytes = fixture(format)?;
    let styles=part(&bytes,STYLES)?.replace(r#"style:next-style-name="m1""#,r#"style:next-style-name="m2""#)
        .replace("</office:master-styles>",r#"<style:master-page style:name="m2" style:page-layout-name="p1"/></office:master-styles>"#);
    let linked = with_parts(&bytes, &[(STYLES, styles.as_bytes())])?;
    for (source, scale) in [
        (
            &bytes,
            PrintScale::Fit {
                width: 1,
                height: 0,
            },
        ),
        (
            &bytes,
            PrintScale::Fit {
                width: 0,
                height: 2,
            },
        ),
        (&linked, PrintScale::Percent(123)),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(source)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let mut target = settings(&before, 0)?.clone();
        target.scale = scale;
        target.areas.clear();
        target.repeat_rows = None;
        let edited = doc.edit(before.version(), |tx| {
            print::set_settings(tx, before.model().order()[0], target)
        })?;
        assert_eq!(
            session.encode(&edited, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        assert_eq!(doc.snapshot()?.version(), edited.version());
        let undo = doc.undo(edited.version())?;
        assert_eq!(settings(&undo, 0)?, settings(&before, 0)?);
        assert_eq!(
            session.encode(&undo, SaveTarget::NewFile)?.as_slice(),
            source.as_slice()
        );
    }
    Ok(())
}

#[test]
fn changing_header_spans_keeps_local_prefixes_on_rows_columns_and_descendants() -> Result<()> {
    let format = Ods(OdfVersion::V1_4);
    let bytes = fixture(format)?;
    let content=part(&bytes,FILE)?
        .replace(r#"<table:table-header-columns><table:table-column table:number-columns-repeated="2"/></table:table-header-columns>"#,
            &format!(r#"<a:table-header-columns xmlns:a="{TABLE_NS}"><a:table-column a:number-columns-repeated="2"/></a:table-header-columns>"#))
        .replace(r#"<table:table-header-rows><table:table-row table:style-name="r1"><table:table-cell office:value-type="float" office:value="7"><text:p>7</text:p></table:table-cell></table:table-row></table:table-header-rows>"#,
            &format!(r#"<table:table-header-rows xmlns:b="{TABLE_NS}" xmlns:v="{OFFICE}" xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:x="urn:eoc:1"><b:table-row b:style-name="r1" x:key="123" xmlns:v="{OFFICE}"><b:table-cell v:value-type="float" v:value="7"><t:p>7</t:p></b:table-cell></b:table-row></table:table-header-rows>"#));
    assert!(content.contains("a:table-header-columns") && content.contains("b:table-row"));
    let input = with_parts(&bytes, &[(FILE, content.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&input)?;
    let before = session.document(id)?.snapshot()?;
    let mut target = settings(&before, 0)?.clone();
    target.repeat_columns = Some(0..1);
    target.repeat_rows = Some(1..2);
    target.column_breaks = vec![1];
    target.row_breaks = vec![2];
    let out = configure(format, Some(&input), &target)?;
    let xml = part(&out, FILE)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let row = doc
        .descendants()
        .find(|n| n.attribute(("urn:eoc:1", "key")) == Some("123"))
        .unwrap();
    assert!(row.has_tag_name((TABLE_NS, "table-row")));
    assert!(
        row.parent_element()
            .unwrap()
            .has_tag_name((TABLE_NS, "table"))
    );
    let cell = row.first_element_child().unwrap();
    assert_eq!(cell.attribute((OFFICE, "value")), Some("7"));
    assert_eq!(cell.first_element_child().unwrap().text(), Some("7"));
    let mut tracks = doc
        .descendants()
        .filter(|n| n.has_tag_name((TABLE_NS, "table-column")));
    assert_eq!(
        tracks
            .next()
            .unwrap()
            .attribute((TABLE_NS, "number-columns-repeated")),
        Some("1")
    );
    let outside = tracks.next().unwrap();
    assert!(outside.has_attribute((TABLE_NS, "style-name")));
    assert!(
        outside
            .parent_element()
            .unwrap()
            .has_tag_name((TABLE_NS, "table"))
    );
    Ok(())
}

#[test]
fn whole_axis_address_lists_and_the_default_page_layout_survive_local_changes() -> Result<()> {
    for format in ods() {
        let original = fixture(format)?;
        let ranges = "$'EOC ''2'.$A:.$D  'EOC ''2'.$17:'EOC ''2'.$20 $'EOC ''2'.$E$4";
        let content = part(&original, FILE)?.replace(RANGES, ranges);
        let pages=part(&original,STYLES)?.replace("<office:automatic-styles>",r#"<office:styles><style:default-page-layout><style:page-layout-properties style:print-page-order="ltr" fo:margin="2cm"/></style:default-page-layout></office:styles><office:automatic-styles>"#)
            .replace(r#"fo:margin="1cm""#,r#"fo:margin-left="12pt""#);
        let source = with_parts(
            &original,
            &[(FILE, content.as_bytes()), (STYLES, pages.as_bytes())],
        )?;
        let mut session = Session::default();
        let file = session.open_bytes(&source)?;
        let snapshot = session.document(file)?.snapshot()?;
        let mut target = settings(&snapshot, 0)?.clone();
        assert_eq!(
            target.areas,
            vec![
                PrintArea {
                    rows: 0..WORKSHEET_ROWS,
                    columns: 0..4
                },
                PrintArea {
                    rows: 16..20,
                    columns: 0..WORKSHEET_COLUMNS
                },
                PrintArea {
                    rows: 3..4,
                    columns: 4..5
                },
            ]
        );
        assert_eq!(target.order, PrintOrder::OverThenDown);
        assert_eq!(target.margins, [720_000, 720_000, 720_000, 152_400]);
        target.scale = PrintScale::Pages(1);
        let changed = configure(format, Some(&source), &target)?;
        assert!(part(&changed, FILE)?.contains(ranges));
    }
    Ok(())
}

#[test]
fn grouped_titles_may_cross_adjacent_owners_once_and_cannot_split_one_owners_span() -> Result<()> {
    let format = Ods(OdfVersion::V1_3);
    let bytes = fixture(format)?;
    let repeated = r#"<table:table-row table:style-name="r2" table:number-rows-repeated="2"><table:table-cell/></table:table-row>"#;
    let source=part(&bytes,FILE)?.replace(repeated,&format!(r#"<table:table-row-group table:display="true"><table:table-rows><text:soft-page-break/>{repeated}</table:table-rows></table:table-row-group>"#));
    let input = with_parts(&bytes, &[(FILE, source.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&input)?;
    let original = session.document(id)?.snapshot()?;
    let mut target = settings(&original, 0)?.clone();
    target.repeat_rows = Some(0..3);
    let out = configure(format, Some(&input), &target)?;
    let xml = part(&out, FILE)?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    assert!(xml.contains("<table:table-header-rows><text:soft-page-break/><table:table-row"));
    let groups: Vec<_> = tree
        .descendants()
        .filter(|n| n.has_tag_name((TABLE_NS, "table-header-rows")))
        .map(|n| n.parent_element().unwrap().tag_name().name())
        .collect();
    assert_eq!(groups, ["table", "table-row-group"]);
    let saved = session.open_bytes(&out)?;
    let doc = session.document(saved)?;
    let before = doc.snapshot()?;
    let sheet = before.model().order()[0];
    target.repeat_rows = Some(0..4);
    let changed = doc.edit(before.version(), |tx| {
        print::set_settings(tx, sheet, target)
    })?;
    assert_eq!(
        session.encode(&changed, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let undo = doc.undo(changed.version())?;
    assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, out);
    Ok(())
}

#[test]
fn unsupported_layout_cannot_expand_known_ranges_or_overwrite_original_settings() -> Result<()> {
    use eoc::model::{CellAddress, CellValue, DiagnosticKind, Location};
    use eoc::render::RenderError;
    let bytes = fixture(Ods(OdfVersion::V1_4))?;
    for (path, original, other) in [
        (STYLES, r#"fo:margin="1cm""#, r#"fo:margin="10%""#),
        (
            STYLES,
            r#"style:scale-to-pages="3""#,
            r#"style:scale-to="87.125%""#,
        ),
        (
            FILE,
            r#"fo:break-after="page""#,
            r#"fo:break-after="odd-page""#,
        ),
        (
            FILE,
            r#"fo:break-before="page""#,
            r#"fo:break-before="column""#,
        ),
    ] {
        let patch = part(&bytes, path)?.replace(original, other);
        let input = with_parts(&bytes, &[(path, patch.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        assert_eq!(settings(&before, 0)?.areas.len(), 2);
        assert_eq!(settings(&before, 0)?.repeat_rows, Some(0..1));
        assert!(
            before
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnknownLayoutOption
                    && d.location == Location::Object(sheet))
        );
        assert!(
            matches!(print::paginate(&before,sheet,64),Err(RenderError::UnsupportedObject(id)) if id==sheet)
        );
        let changed = doc.edit(before.version(), |tx| {
            eoc::table::edit::set_value(
                tx,
                CellAddress {
                    table: sheet,
                    row: 0,
                    column: 0,
                },
                CellValue::Number(11.0),
            )
        })?;
        let out = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&out, STYLES)?, part(&input, STYLES)?);
        assert!(part(&out, FILE)?.contains(RANGES));
        assert!(part(&out, path)?.contains(other));
        let mut next = settings(&changed, 0)?.clone();
        next.areas.clear();
        let invalid = doc.edit(changed.version(), |tx| print::set_settings(tx, sheet, next))?;
        assert_eq!(
            session.encode(&invalid, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        let undo = doc.undo(invalid.version())?;
        assert_eq!(settings(&undo, 0)?, settings(&before, 0)?);
        let new = session.open_bytes(&out)?;
        let copy = session.document(new)?.snapshot()?;
        let table = copy.model().order()[0];
        assert_eq!(
            workbook::table(copy.model(), table)?
                .cell(0, 0)
                .unwrap()
                .text,
            "11"
        );
        assert_eq!(settings(&copy, 0)?, settings(&before, 0)?);
        assert!(
            matches!(print::paginate(&copy,table,64),Err(RenderError::UnsupportedObject(id)) if id==table)
        );
    }
    Ok(())
}
