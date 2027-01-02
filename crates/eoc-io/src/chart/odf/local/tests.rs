use super::*;
use eoc_model::{
    ErrorAmount, ErrorBars, ErrorSides, ErrorSource, LegendPosition, ModelError, Scalar,
};

const VERSIONS: [&str; 3] = ["1.2", "1.3", "1.4"];
const KEEP: &str =
    r#"<t:table-cell o:value-type="float" o:value="19" u:k='2'><p:p>&#49;9</p:p></t:table-cell>"#;

fn open(xml: &str) -> Result<(Document, ObjectId)> {
    super::open(xml, None, &Notes::default())
}

fn fixture(version: &str) -> String {
    format!(
        r#"<o:document-content o:version="{version}" xmlns:o="{OFFICE}" xmlns:c="{CHART}"
        xmlns:t="{TABLE}" xmlns:p="{TEXT}" xmlns:x="{XLINK}" xmlns:u="urn:x">
        <o:body><o:chart><c:chart c:class="c:line" x:type="simple" x:href="." u:k='1'>
        <c:title><p:p>EOC</p:p></c:title>
        <c:plot-area>
          <c:axis c:dimension="x"><c:categories t:cell-range-address="local-table.A2:.A4"/></c:axis>
          <c:axis c:dimension="y"/>
          <c:series c:values-cell-range-address="local-table.C2:.C4" c:label-cell-address="local-table.B1"/>
          <c:series c:values-cell-range-address="local-table.B2:.B4" c:label-cell-address="local-table.D1"/>
        </c:plot-area>
        <t:table t:name="local-table">
          <t:table-header-columns><t:table-column/></t:table-header-columns>
          <t:table-columns><t:table-column t:number-columns-repeated="3"/></t:table-columns>
          <t:table-header-rows><t:table-row>
            <t:table-cell/>
            <t:table-cell o:value-type="string" o:string-value="形式"><p:p>形式</p:p></t:table-cell>
            <t:table-cell o:value-type="string"><p:p>123</p:p></t:table-cell>
            <t:table-cell o:value-type="string"><p:p>形势</p:p></t:table-cell>
          </t:table-row></t:table-header-rows>
          <t:table-rows>
            <t:table-row>
              <t:table-cell o:value-type="string"><p:p>1</p:p></t:table-cell>
              <t:table-cell o:value-type="float" o:value="2"><p:p>2</p:p></t:table-cell>
              <t:table-cell o:value-type="float" o:value="5"><p:p>5</p:p></t:table-cell>
              {KEEP}
            </t:table-row>
            <t:table-row t:number-rows-repeated="2">
              <t:table-cell o:value-type="string"><p:p>2</p:p></t:table-cell>
              <t:table-cell t:number-columns-repeated="2" o:value-type="float" o:value="3"/>
              <t:table-cell/>
            </t:table-row>
          </t:table-rows>
        </t:table></c:chart></o:chart></o:body>
    </o:document-content>"#
    )
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn objects(snapshot: &Snapshot, id: ObjectId) -> Result<(ObjectId, &Table, &Chart)> {
    let model = snapshot.model();
    let &[sheet, chart] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(chart, id);
    let (Object::Table(table), Object::Chart(chart)) = (model.object(sheet)?, model.object(id)?)
    else {
        return Err(Error::InvalidPackage);
    };
    Ok((sheet, table, chart))
}

#[test]
fn local_addresses_bind_the_real_table_and_split_only_changed_repeated_cells() -> Result<()> {
    for version in VERSIONS {
        let xml = fixture(version);
        let (doc, id) = open(&xml)?;
        let base = doc.snapshot()?;
        let (sheet, table, chart) = objects(&base, id)?;
        assert_eq!((table.rows(), table.columns()), (4, 4));
        assert_eq!(chart.series[0].values, Some(region(sheet, 1..4, 2..3)));
        assert_eq!(chart.series[1].values, Some(region(sheet, 1..4, 1..2)));
        assert_eq!(
            chart.series[0].name_cell,
            Some(CellAddress {
                table: sheet,
                row: 0,
                column: 1
            })
        );
        assert_eq!(
            chart.series[1].name_cell,
            Some(CellAddress {
                table: sheet,
                row: 0,
                column: 3
            })
        );
        let data = base.chart_data(id)?;
        assert_eq!(data.series[0].name, "形式");
        assert_eq!(data.series[1].name, "形势");
        assert_eq!(data.series[0].values, [Some(5.), Some(3.), Some(3.)]);
        assert_eq!(data.series[1].values, [Some(2.), Some(3.), Some(3.)]);
        assert_eq!(write(&xml, &base, id)?, xml);
        let mut updated = table.clone();
        updated.set(0, 1, cell("EOC"))?;
        updated.set(1, 0, cell("形式"))?;
        updated.set(2, 2, cell("41"))?;
        updated.remove(3, 1);
        let mut item = chart.clone();
        item.title = "形势".into();
        item.legend = Some(LegendPosition::Right);
        item.primary.y.title = "2".into();
        let edited = doc.edit(base.version(), |tx| {
            tx.replace(sheet, Object::Table(updated.clone()))?;
            tx.replace(id, Object::Chart(item))
        })?;
        let out = write(&xml, &edited, id)?;
        assert!(out.contains(KEEP));
        assert!(out.contains("u:k='1'"));
        assert!(out.contains(r#"o:string-value="EOC""#));
        assert!(out.contains(r#"o:value="41""#));
        assert!(out.contains(r#"x:href=".""#));
        assert!(out.contains(&format!(r#"o:version="{version}""#)));
        let (copy, key) = open(&out)?;
        let saved = copy.snapshot()?;
        let (_, table, chart) = objects(&saved, key)?;
        assert_eq!(table, &updated);
        assert_eq!(chart.title, "形势");
        assert_eq!(chart.primary.y.title, "2");
        assert_eq!(chart.legend, Some(LegendPosition::Right));
        let data = saved.chart_data(key)?;
        assert_eq!(data.series, edited.chart_data(id)?.series);
        assert_eq!(data.series[0].name, "EOC");
        assert_eq!(data.series[0].values, [Some(5.), Some(41.), Some(3.)]);
        assert_eq!(data.series[1].values, [Some(2.), Some(3.), None]);
        assert_eq!(
            data.series[0].categories.as_ref().unwrap()[0].as_deref(),
            Some("形式")
        );
        assert_eq!(write(&out, &saved, key)?, out);
        let undone = doc.undo(edited.version())?;
        assert_eq!(write(&xml, &undone, id)?, xml);
        assert_eq!(write(&xml, &doc.redo(undone.version())?, id)?, out);
    }
    Ok(())
}

#[test]
fn writing_sparse_rows_keeps_gaps_and_distinguishes_values_from_text() -> Result<()> {
    let xml = fixture("1.4")
        .replace(KEEP, "")
        .replace(
            r#"<t:table-cell o:value-type="float" o:value="5"><p:p>5</p:p></t:table-cell>"#,
            "",
        )
        .replace(
            r#"<t:table-cell o:value-type="float" o:value="2"><p:p>2</p:p></t:table-cell>"#,
            "",
        );
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, table, _) = objects(&base, id)?;
    assert_eq!(
        base.chart_data(id)?.series[0].values,
        [None, Some(3.), Some(3.)]
    );
    let mut next = table.clone();
    next.set(1, 2, cell("-1"))?;
    next.set(1, 3, cell("形式"))?;
    let edited = doc.edit(base.version(), |tx| {
        tx.replace(sheet, Object::Table(next.clone()))
    })?;
    let out = write(&xml, &edited, id)?;
    let tree = parse(&out)?;
    let source = Source::new(tree.root_element())?;
    let row = rows(source.table).nth(1).unwrap();
    let cols = cells(row)?;
    assert_eq!(cols[2].1.attribute((OFFICE, "value")), Some("-1"));
    assert_eq!(cols[3].1.attribute((OFFICE, "value-type")), Some("string"));
    let (copy, key) = open(&out)?;
    let saved = copy.snapshot()?;
    assert_eq!(objects(&saved, key)?.1, &next);
    assert_eq!(saved.chart_data(key)?.series, edited.chart_data(id)?.series);
    Ok(())
}

#[test]
fn row_and_column_ranges_and_series_labels_are_followed_without_reordering_the_table() -> Result<()>
{
    let xml = fixture("1.4").replace("local-table", "EOC");
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, table, chart) = objects(&base, id)?;
    let mut chart = chart.clone();
    chart.series[0].values = Some(region(sheet, 1..2, 1..4));
    chart.series[0].name_cell = Some(CellAddress {
        table: sheet,
        row: 0,
        column: 2,
    });
    for item in &mut chart.series {
        item.categories = Some(region(sheet, 1..4, 1..2));
    }
    chart.series[1].kind = ChartKind::Column;
    let changed = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(chart)))?;
    let out = write(&xml, &changed, id)?;
    let tree = parse(&out)?;
    let source = Source::new(tree.root_element())?;
    let node = source
        .plot
        .children()
        .find(|n| n.has_tag_name((CHART, "series")))
        .unwrap();
    assert_eq!(
        node.attribute((CHART, "values-cell-range-address")),
        Some("EOC.$B$2:.$D$2")
    );
    assert_eq!(
        node.attribute((CHART, "label-cell-address")),
        Some("EOC.$C$1")
    );
    let (copy, key) = open(&out)?;
    let saved = copy.snapshot()?;
    let (new, grid, chart) = objects(&saved, key)?;
    assert_eq!(grid, table);
    assert_eq!(chart.series[1].kind, ChartKind::Column);
    assert_eq!(chart.series[1].categories, Some(region(new, 1..4, 1..2)));
    let data = saved.chart_data(key)?;
    assert_eq!(data.series[0].name, "123");
    assert_eq!(data.series[0].values, [Some(2.), Some(5.), Some(19.)]);
    assert_eq!(data.series, changed.chart_data(id)?.series);
    Ok(())
}

#[test]
fn a_self_closing_axis_accepts_title_and_categories_in_one_edit() -> Result<()> {
    let xml = fixture("1.2").replace(
        r#"<c:axis c:dimension="x"><c:categories t:cell-range-address="local-table.A2:.A4"/></c:axis>"#,
        r#"<c:axis c:dimension="x" u:k='3'/>"#,
    );
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, _, chart) = objects(&base, id)?;
    let mut chart = chart.clone();
    chart.primary.x.title = "EOC".into();
    for item in &mut chart.series {
        assert!(item.categories.is_none());
        item.categories = Some(region(sheet, 1..4, 0..1));
    }
    let edited = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(chart)))?;
    let out = write(&xml, &edited, id)?;
    assert!(out.contains("u:k='3'"));
    let (copy, key) = open(&out)?;
    let saved = copy.snapshot()?;
    assert_eq!(objects(&saved, key)?.2.primary.x.title, "EOC");
    assert_eq!(saved.chart_data(key)?.series, edited.chart_data(id)?.series);
    Ok(())
}

#[test]
fn scatter_domain_inheritance_does_not_redirect_the_next_series_after_a_change() -> Result<()> {
    let xml = fixture("1.3")
        .replace("c:line", "c:scatter")
        .replace(r#"<c:categories t:cell-range-address="local-table.A2:.A4"/>"#, "")
        .replace(r#"c:label-cell-address="local-table.B1"/>"#,
            r#"c:label-cell-address="local-table.B1"><c:domain t:cell-range-address="local-table.A2:.A4"/></c:series>"#);
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, _, chart) = objects(&base, id)?;
    let mut chart = chart.clone();
    assert_eq!(chart.series[0].categories, chart.series[1].categories);
    chart.series[0].categories = Some(region(sheet, 1..4, 1..2));
    let edited = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(chart)))?;
    let out = write(&xml, &edited, id)?;
    let (copy, key) = open(&out)?;
    let saved = copy.snapshot()?;
    let (sheet, _, chart) = objects(&saved, key)?;
    assert_eq!(chart.series[0].categories, Some(region(sheet, 1..4, 1..2)));
    assert_eq!(chart.series[1].categories, Some(region(sheet, 1..4, 0..1)));
    assert_eq!(saved.chart_data(key)?.series, edited.chart_data(id)?.series);
    Ok(())
}

#[test]
fn unbound_headers_retain_their_cells_without_guessing_a_series_name() -> Result<()> {
    let xml = fixture("1.4").replace(r#" c:label-cell-address="local-table.B1""#, "");
    let ambiguous = xml.replace(
        "<c:plot-area>",
        r#"<c:plot-area c:data-source-has-labels="both">"#,
    );
    assert_eq!(open(&ambiguous).err(), Some(Error::Unsupported));
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, table, chart) = objects(&base, id)?;
    assert_eq!(table.cell(0, 1), Some(&cell("形式")));
    assert_eq!(chart.series[0].name_cell, None);
    assert!(base.chart_data(id)?.series[0].name.is_empty());
    let mut chart = chart.clone();
    chart.series[0].name_cell = Some(CellAddress {
        table: sheet,
        row: 0,
        column: 1,
    });
    let changed = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(chart)))?;
    let out = write(&xml, &changed, id)?;
    let (copy, key) = open(&out)?;
    assert_eq!(copy.snapshot()?.chart_data(key)?.series[0].name, "形式");
    Ok(())
}

#[test]
fn parent_and_external_sources_invalid_references_and_unbounded_repeats_are_rejected() {
    let xml = fixture("1.4");
    for (from, to, expected) in [
        (r#"x:href=".""#, r#"x:href="..""#, Error::Unsupported),
        (
            r#"x:href=".""#,
            r#"x:href="https://example.invalid/1""#,
            Error::Unsupported,
        ),
        (
            r#"x:href=".""#,
            r#"x:href="." xml:base="https://example.invalid/1""#,
            Error::Unsupported,
        ),
        ("<o:body>", "<o:scripts/><o:body>", Error::Unsupported),
        (
            "<t:table-cell/>",
            "<t:table-cell><p:p><t:table-row><t:table-cell/></t:table-row></p:p></t:table-cell>",
            Error::Unsupported,
        ),
        ("local-table.C2:.C4", "EOC.C2:.C4", Error::InvalidRange),
        (
            "local-table.C2:.C4",
            "local-table.E2:.E4",
            Error::InvalidRange,
        ),
        ("local-table.B1", "local-table.B5", Error::InvalidRange),
        (
            "local-table.C2:.C4",
            "local-table.B2:.C4",
            Error::Unsupported,
        ),
        (
            r#"c:class="c:line""#,
            r#"c:class="c:line" c:row-mapping="1 2""#,
            Error::Unsupported,
        ),
        (
            "<t:table-cell/>",
            r#"<t:table-cell t:formula="1"/>"#,
            Error::Unsupported,
        ),
        (
            "<t:table-cell/>",
            r#"<t:table-cell t:number-columns-spanned="2"/>"#,
            Error::Unsupported,
        ),
        (
            "<t:table-cell/>",
            r#"<t:table-cell t:protected="true"/>"#,
            Error::Unsupported,
        ),
        (
            r#"t:number-rows-repeated="2""#,
            r#"t:number-rows-repeated="0""#,
            Error::InvalidXml,
        ),
        (
            r#"t:number-rows-repeated="2""#,
            r#"t:number-rows-repeated="1048576""#,
            Error::Limit,
        ),
    ] {
        assert!(xml.contains(from));
        assert_eq!(
            open(&xml.replacen(from, to, 1)).err(),
            Some(expected),
            "{from}"
        );
    }
    // PowerPoint leaves the address of the chart's own cells out.
    let stated = open(&xml).unwrap().0.snapshot().unwrap();
    let silent = open(&xml.replacen(r#"x:href=".""#, "", 1)).unwrap().0;
    let silent = silent.snapshot().unwrap();
    let values = |state: &Snapshot| {
        let id = *state.model().order().last().unwrap();
        state.chart_data(id).unwrap().series
    };
    assert_eq!(values(&silent), values(&stated));
    let large = xml
        .replace(
            r#"t:number-rows-repeated="2""#,
            r#"t:number-rows-repeated="1000""#,
        )
        .replace(
            r#"t:number-columns-repeated="2""#,
            r#"t:number-columns-repeated="12000""#,
        );
    assert_eq!(open(&large).err(), Some(Error::Limit));
}

#[test]
fn unsupported_edits_do_not_discard_unrelated_rich_content_or_create_cache_values() -> Result<()> {
    let rich = "<p:p><p:span>1</p:span><p:span>2</p:span></p:p>";
    let xml = fixture("1.4").replace("<p:p>EOC</p:p>", rich);
    let (doc, id) = open(&xml)?;
    let base = doc.snapshot()?;
    let (sheet, table, chart) = objects(&base, id)?;
    assert_eq!(chart.title, "12");
    assert_eq!(write(&xml, &base, id)?, xml);
    assert_eq!(write(&xml, &base, sheet), Err(Error::Unrepresentable));
    let mut changed = chart.clone();
    changed.title = "3".into();
    let edited = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(changed)))?;
    assert_eq!(write(&xml, &edited, id), Err(Error::Unrepresentable));
    let back = doc.undo(edited.version())?;
    let mut next = table.clone();
    next.set(1, 2, cell("12"))?;
    let edited = doc.edit(back.version(), |tx| {
        tx.replace(sheet, Object::Table(next.clone()))
    })?;
    let output = write(&xml, &edited, id)?;
    assert!(output.contains(rich));
    assert!(output.contains(r#"o:value="12"><p:p>12</p:p>"#));
    next.set(1, 2, cell("=1+1"))?;
    let pending = doc.edit(edited.version(), |tx| {
        tx.replace(sheet, Object::Table(next))
    })?;
    let addr = CellAddress {
        table: sheet,
        row: 1,
        column: 2,
    };
    assert_eq!(
        write(&xml, &pending, id),
        Err(Error::Model(ModelError::UnconfirmedCell(addr)))
    );
    assert_eq!(write(&xml, &base, id)?, xml);
    Ok(())
}

#[test]
fn error_bars_come_change_and_go_in_an_existing_file() -> Result<()> {
    let bars = |amount| ErrorBars {
        across: false,
        sides: ErrorSides::Both,
        amount,
        capped: true,
        line: None,
    };
    let change = |xml: &str, errors: Vec<ErrorBars>| -> Result<String> {
        let (doc, id) = open(xml)?;
        let base = doc.snapshot()?;
        let (_, _, chart) = objects(&base, id)?;
        let mut item = chart.clone();
        item.series[1].look.errors = errors;
        let edited = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(item)))?;
        write(xml, &edited, id)
    };
    let shown = |xml: &str| -> Result<Vec<Vec<ErrorBars>>> {
        let (doc, id) = open(xml)?;
        let base = doc.snapshot()?;
        let series = objects(&base, id)?.2.series.iter();
        Ok(series.map(|s| s.look.errors.clone()).collect())
    };
    for version in VERSIONS {
        let xml = fixture(version);
        let fixed = bars(ErrorAmount::Fixed(Scalar::new(2.)?));
        let first = change(&xml, vec![fixed.clone()])?;
        assert_eq!(shown(&first)?, [vec![], vec![fixed]]);
        assert!(first.contains(KEEP) && first.contains("u:k='1'"));
        let share = bars(ErrorAmount::Percent(Scalar::new(25.)?));
        let second = change(&first, vec![share.clone()])?;
        assert_eq!(shown(&second)?, [vec![], vec![share]]);
        assert_eq!(second.matches("error-indicator").count(), 1);
        let (doc, id) = open(&second)?;
        let base = doc.snapshot()?;
        let mut item = objects(&base, id)?.2.clone();
        let column = item.series[0].values.unwrap();
        item.series[1].look.errors = vec![bars(ErrorAmount::Own {
            plus: Some(ErrorSource::Cells(column)),
            minus: Some(ErrorSource::Cells(column)),
        })];
        let edited = doc.edit(base.version(), |tx| tx.replace(id, Object::Chart(item)))?;
        let linked = write(&second, &edited, id)?;
        let found = shown(&linked)?;
        assert!(found[0].is_empty() && found[1].len() == 1);
        let own = |range: eoc_model::CellRange| (range.first_column, range.row_count);
        assert!(found[1][0].ranges().map(own).eq([own(column); 2]));
        let third = change(&linked, Vec::new())?;
        assert_eq!(shown(&third)?, [vec![], vec![]]);
        assert!(!third.contains("error-indicator"));
    }
    Ok(())
}
