use super::*;
use crate::odf::{INDEX, MANIFEST};
use crate::{DocumentApp, OdfVersion, Package};

const FIRST: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/></svg>"#;
const NEXT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="1"/></svg>"#;

fn sample(app: DocumentApp, body: &str) -> Result<Parts> {
    let mut parts = odf::blank(app, OdfVersion::V1_3)?;
    let source = parts.text(CONTENT)?.replace(
        "<office:body>",
        &format!(r#"<office:body xmlns:x="{XLINK}" xmlns:d="{DRAW}">"#),
    );
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    edits.set_inner(odf::body(doc.root_element(), app)?, body.into())?;
    parts.set(CONTENT, edits.apply(&source)?)?;
    Ok(parts)
}

fn links(parts: &Parts) -> Result<Vec<Candidate>> {
    let mut out = Vec::new();
    read(parts, &mut out)?;
    Ok(out)
}

#[test]
fn frames_keep_their_source_and_shared_package_image_after_undo_and_reopen() -> Result<()> {
    let mut input = sample(
        DocumentApp::Doc,
        r#"<text:p>
        <d:frame d:name="a"><d:image x:type="simple" x:href="https://example.invalid/x?a=1&amp;b=2"/>
        <svg:desc>1</svg:desc></d:frame>
        <d:frame d:name="b"><d:image x:type="simple" x:href="https://example.invalid/x?a=1&amp;b=2"/></d:frame>
        <d:frame d:name="c"><d:object x:type="simple" x:href="../book.ods"/>
        <d:image x:type="simple" x:href="./Pictures/old%20file.svg"/></d:frame>
        <d:frame><d:image x:type="simple" x:href="Pictures/old%20file.svg"/></d:frame>
        </text:p>"#,
    )?;
    let old = "Pictures/old file.svg";
    input.add_bytes(old, FIRST.to_vec())?;
    input.set(INDEX, input.text(INDEX)?.replace("</manifest:manifest>", &format!(
        r#"<manifest:file-entry manifest:full-path="{old}" manifest:media-type="image/svg+xml"/></manifest:manifest>"#
    )))?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let before = doc.snapshot()?;
    let all = package.external_links(&before)?;
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].source, "https://example.invalid/x?a=1&b=2");
    assert_eq!(all[0].cache, None);
    assert_eq!(all[2].kind, ExternalKind::LinkedObject);
    assert_eq!(all[2].cache, Some(FIRST));
    let picture = package.authorize_external(&doc, all[0].id)?;
    let bad = br#"<svg xmlns="http://www.w3.org/2000/svg"><script/></svg>"#;
    assert!(picture.update(before.version(), bad).is_err());
    assert_eq!(doc.snapshot()?.version(), before.version());
    let filled = picture.update(before.version(), FIRST)?;
    let object = package.authorize_external(&doc, all[2].id)?;
    let changed = object.update(filled.version(), NEXT)?;
    let undone = doc.undo(changed.version())?;
    assert_eq!(package.external_links(&undone)?[2].cache, Some(FIRST));
    let restored = doc.redo(undone.version())?;
    let bytes = package.encode(&restored)?;
    let out = Parts::read(&bytes)?;
    assert_eq!(out.bytes(old)?, FIRST);
    assert_eq!(
        out.text(CONTENT)?
            .matches("x:href=\"https://example.invalid/x?a=1&amp;b=2\"")
            .count(),
        2
    );
    let manifest = parse(out.text(INDEX)?)?;
    for path in out.names().filter(|p| p.starts_with("Pictures/")) {
        let entry = odf::manifest_entry(manifest.root_element(), path)?;
        assert_eq!(
            entry.attribute((MANIFEST, "media-type")),
            Some("image/svg+xml")
        );
    }
    let (opened, other) = Package::open(&bytes)?;
    let current = other.snapshot()?;
    let reopened = opened.external_links(&current)?;
    assert_eq!(reopened.len(), 3);
    assert_eq!(reopened[0].cache, Some(FIRST));
    assert_eq!(reopened[1].cache, None);
    assert_eq!(reopened[2].cache, Some(NEXT));
    assert_eq!(reopened[2].source, "../book.ods");
    Ok(())
}

#[test]
fn inline_previews_roundtrip_and_dde_embedded_data_and_fragments_are_not_link_targets() -> Result<()>
{
    let mut input = sample(
        DocumentApp::Doc,
        r##"<text:p>
        <d:frame><d:object-ole x:type="simple" x:href="file:///object.bin"/>
        <d:image><office:binary-data>PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcv
        MjAwMC9zdmciPjxyZWN0IHdpZHRoPSIxIiBoZWlnaHQ9IjEiLz48L3N2Zz4=</office:binary-data></d:image></d:frame>
        <d:frame><d:image x:href="https://example.invalid/ignored"><office:binary-data>AA==</office:binary-data></d:image></d:frame>
        <d:frame><d:object x:type="simple" x:href="./Object%201"/></d:frame>
        <text:a x:href="https://example.invalid/">a</text:a></text:p>
        <text:section text:name="a"><office:dde-source office:dde-application="A"/><text:p>1</text:p></text:section>
        <text:section text:name="b"><text:section-source x:href="#a"/></text:section>"##,
    )?;
    let before = links(&input)?;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].kind, ExternalKind::LinkedObject);
    assert_eq!(before[0].cache.as_deref(), Some(FIRST));
    before[0].write(&mut input, NEXT)?;
    let after = links(&input)?;
    assert!(before[0].same_link(&after[0]));
    assert_eq!(after[0].cache.as_deref(), Some(NEXT));
    assert!(input.text(CONTENT)?.contains(
        "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjxjaXJjbGUgcj0iMSIvPjwvc3ZnPg=="
    ));
    Ok(())
}

#[test]
fn ambiguous_preview_unsafe_uri_and_protection_refuse_updates_without_side_effects() -> Result<()> {
    let mut input = sample(
        DocumentApp::Doc,
        r#"<text:p>
        <d:frame><d:object x:href="../a"/><d:image x:href="a"/><d:image x:href="b"/></d:frame>
        <d:frame><d:image x:href="javascript:example"/></d:frame></text:p>
        <text:section text:name="z" text:protected="true"><text:section-source x:href="../x"/>
        <text:p>1</text:p></text:section>"#,
    )?;
    let original = input.clone();
    let found = links(&input)?;
    assert_eq!(found[0].cache, None);
    for item in found {
        let value: &[u8] = if item.kind == ExternalKind::Field {
            b"2"
        } else {
            NEXT
        };
        assert_eq!(item.write(&mut input, value), Err(Error::Unrepresentable));
    }
    assert!(input.names().eq(original.names()));
    for part in original.names() {
        assert!(input.unchanged(&original, part));
    }
    Ok(())
}

#[test]
fn section_cache_preserves_styles_and_escapes_host_markup() -> Result<()> {
    let input = sample(
        DocumentApp::Doc,
        r#"<text:section text:name="a">
        <text:section-source x:type="simple" x:href="../source.odt#part"/>
        <text:p text:style-name="P"><text:span text:style-name="S">A</text:span></text:p><text:p>B</text:p>
        </text:section><text:section text:name="b"><text:section-source x:type="simple" x:href="../other.odt"/></text:section>"#,
    )?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let initial = doc.snapshot()?;
    let list = package.external_links(&initial)?;
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].kind, ExternalKind::Field);
    assert_eq!(list[0].cache, Some(b"A\nB".as_slice()));
    assert_eq!(list[1].cache, None);
    let grant = package.authorize_external(&doc, list[0].id)?;
    assert!(grant.update(initial.version(), b"1").is_err());
    let first = grant.update(initial.version(), b"<x/>\n & ")?;
    let second = package
        .authorize_external(&doc, list[1].id)?
        .update(first.version(), b"\t1\n2")?;
    let out = Parts::read(&package.encode(&second)?)?;
    let body = out.text(CONTENT)?;
    assert!(body.contains(r#"<text:span text:style-name="S">&lt;x/&gt;</text:span>"#));
    assert!(body.contains(r#"x:href="../source.odt#part""#));
    let saved = links(&out)?;
    assert_eq!(saved[0].cache.as_deref(), Some(b"<x/>\n & ".as_slice()));
    assert_eq!(saved[1].cache.as_deref(), Some(b"\t1\n2".as_slice()));
    Ok(())
}

#[test]
fn table_source_keeps_types_coordinates_and_quoted_tabs_newlines_and_quotes() -> Result<()> {
    let input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a">
        <table:table-source x:type="simple" x:href="../source.ods" table:table-name="b" table:refresh-delay="PT1M"/>
        <table:table-column table:number-columns-repeated="2"/>
        <table:table-row><table:table-cell office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell>
        <table:table-cell office:value-type="string"><text:p>A<text:tab/>B"</text:p></table:table-cell></table:table-row>
        <table:table-row><table:table-cell office:value-type="boolean" office:boolean-value="false"/>
        <table:table-cell office:value-type="string" office:string-value="old"/></table:table-row>
        </table:table>"#,
    )?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let before = doc.snapshot()?;
    let list = package.external_links(&before)?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, ExternalKind::Workbook);
    assert_eq!(
        list[0].cache,
        Some(b"42\t\"A\tB\"\"\"\nfalse\told".as_slice())
    );
    let grant = package.authorize_external(&doc, list[0].id)?;
    for bad in [
        "NaN",
        "3\t\"x",
        "7\tx\ty",
        "7",
        "3\t\"A\"x\n0\ts",
        "2\t1\n2\ts",
    ] {
        assert!(grant.update(before.version(), bad.as_bytes()).is_err());
        assert_eq!(before.version(), doc.snapshot()?.version());
    }
    let value = b"-1.5\t\"A\nB\t\"\"\"\ntrue\t<&";
    let changed = grant.update(before.version(), value)?;
    let bytes = package.encode(&changed)?;
    let (reopened, other) = Package::open(&bytes)?;
    assert_eq!(
        reopened.external_links(&other.snapshot()?)?[0].cache,
        Some(value.as_slice())
    );
    let out = Parts::read(&bytes)?;
    let body = out.text(CONTENT)?;
    assert!(body.contains(r#"office:value="-1.5""#));
    assert!(body.contains(r#"office:boolean-value="true""#));
    assert!(body.contains(r#"office:string-value="&lt;&amp;""#));
    assert!(
        body.contains(r#"x:href="../source.ods" table:table-name="b" table:refresh-delay="PT1M""#)
    );
    Ok(())
}

#[test]
fn range_source_keeps_unlinked_cells_and_refuses_incomplete_multi_cell_updates() -> Result<()> {
    let mut input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a">
        <table:table-column table:number-columns-repeated="3"/>
        <table:table-row><table:table-cell><table:cell-range-source x:type="simple" x:href="../a"
        table:last-row-spanned="1" table:last-column-spanned="1" table:name="A"/></table:table-cell>
        <table:table-cell office:value-type="float" office:value="2"><table:cell-range-source x:type="simple"
        x:href="../b" table:last-row-spanned="1" table:last-column-spanned="2" table:name="B"/></table:table-cell>
        <table:table-cell office:value-type="float" office:value="3"/></table:table-row></table:table>"#,
    )?;
    let found = links(&input)?;
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].cache, None);
    assert_eq!(found[1].cache.as_deref(), Some(b"2\t3".as_slice()));
    found[0].write(&mut input, b"x")?;
    assert_eq!(links(&input)?[0].cache.as_deref(), Some(b"x".as_slice()));
    let old = input.clone();
    assert_eq!(
        found[1].write(&mut input, b"4"),
        Err(Error::Unrepresentable)
    );
    assert!(input.unchanged(&old, CONTENT));
    assert!(input.text(CONTENT)?.contains(r#"office:value="3""#));
    Ok(())
}

#[test]
fn range_source_splits_repeated_rows_and_columns_inside_the_rectangle_only() -> Result<()> {
    let input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a">
        <table:table-column table:number-columns-repeated="6"/>
        <table:table-header-rows><table:table-row table:number-rows-repeated="2">
        <table:table-cell table:number-columns-repeated="6" office:value-type="string" office:string-value="top"/>
        </table:table-row></table:table-header-rows>
        <table:table-row>
        <table:table-cell office:value-type="string" office:string-value="left"/>
        <table:table-cell office:value-type="string"><table:cell-range-source x:type="simple" x:href="../b.ods"
        table:name="B" table:last-column-spanned="3" table:last-row-spanned="3"/><text:p>a</text:p></table:table-cell>
        <table:table-cell table:style-name="S" table:number-columns-repeated="4" office:value-type="float" office:value="2"/>
        </table:table-row>
        <table:table-row-group><table:table-row table:number-rows-repeated="3">
        <table:table-cell table:number-columns-repeated="6" office:value-type="string" office:string-value="x"/>
        </table:table-row></table:table-row-group></table:table>"#,
    )?;
    let tree = parse(input.text(CONTENT)?)?;
    let (source, _, _) = sources(tree.root_element()).next().unwrap();
    assert_eq!(table::read(source, 7), Err(Error::Limit));
    let (package, doc) = Package::open(&input.encode()?)?;
    let before = doc.snapshot()?;
    let list = package.external_links(&before)?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].cache, Some(b"a\t2\t2\nx\tx\tx\nx\tx\tx".as_slice()));
    let grant = package.authorize_external(&doc, list[0].id)?;
    let value = b"b\t3\t4\n\"c\td\"\t\te\nf\tg\t\"h\ni\"";
    let changed = grant.update(before.version(), value)?;
    let bytes = package.encode(&changed)?;
    let (saved, fresh) = Package::open(&bytes)?;
    let snapshot = fresh.snapshot()?;
    let output = saved.external_links(&snapshot)?;
    assert_eq!(output[0].source, "../b.ods");
    assert_eq!(output[0].cache, Some(value.as_slice()));
    let eoc_model::Object::Table(grid) = snapshot.model().object(snapshot.model().order()[0])?
    else {
        return Err(Error::InvalidPackage);
    };
    for (r, expected) in [
        (0, ["top"; 6]),
        (1, ["top"; 6]),
        (2, ["left", "b", "3", "4", "2", "2"]),
        (3, ["x", "c\td", "", "e", "x", "x"]),
        (4, ["x", "f", "g", "h\ni", "x", "x"]),
        (5, ["x"; 6]),
    ] {
        for (c, text) in expected.into_iter().enumerate() {
            assert_eq!(grid.cell(r, c as u32).unwrap().text, text);
        }
    }
    let out = Parts::read(&bytes)?;
    let xml = out.text(CONTENT)?;
    assert_eq!(xml.matches("table:cell-range-source").count(), 1);
    assert_eq!(xml.matches(r#"table:style-name="S""#).count(), 3);
    assert!(xml.contains(r#"table:last-column-spanned="3" table:last-row-spanned="3""#));
    Ok(())
}

#[test]
fn range_source_preserves_rectangular_empty_fields_and_rejects_ragged_input() -> Result<()> {
    let input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a"><table:table-column table:number-columns-repeated="2"/>
        <table:table-row><table:table-cell><table:cell-range-source x:type="simple" x:href="../b"
        table:name="B" table:last-column-spanned="2" table:last-row-spanned="2"/></table:table-cell>
        <table:table-cell/></table:table-row>
        <table:table-row><table:table-cell table:number-columns-repeated="2"/></table:table-row>
        </table:table>"#,
    )?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let before = doc.snapshot()?;
    let list = package.external_links(&before)?;
    assert_eq!(list[0].cache, None);
    let grant = package.authorize_external(&doc, list[0].id)?;
    for wrong in [
        "1\t2\n3",
        "1\t2\t3\n4",
        "1\n2\t3",
        "1\t2\n3\t4\t5",
        "\"1\"\t2\n3\t4",
    ] {
        assert!(grant.update(before.version(), wrong.as_bytes()).is_err());
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    let blank = grant.update(before.version(), b"\t\n\t")?;
    let encoded = package.encode(&blank)?;
    let (saved, fresh) = Package::open(&encoded)?;
    assert_eq!(
        saved.external_links(&fresh.snapshot()?)?[0].cache,
        Some(b"\t\n\t".as_slice())
    );
    let next = grant.update(blank.version(), b"x\t\n\t")?;
    let data = Parts::read(&package.encode(&next)?)?;
    assert_eq!(
        links(&data)?[0].cache.as_deref(),
        Some(b"x\t\n\t".as_slice())
    );
    Ok(())
}

#[test]
fn range_source_rejects_overlapping_ranges_merges_formulas_and_unsafe_splits() -> Result<()> {
    for row in [
        r#"<table:table-cell><table:cell-range-source x:type="simple" x:href="../c" table:name="C" table:last-row-spanned="1" table:last-column-spanned="2"/></table:table-cell><table:table-cell/><table:table-cell/>"#,
        r#"<table:table-cell table:number-columns-spanned="2"/><table:covered-table-cell/><table:table-cell/>"#,
        r#"<table:table-cell/><table:table-cell table:formula="of:=1" office:value-type="float" office:value="1"/><table:table-cell/>"#,
        r#"<table:table-cell table:number-columns-repeated="3" xml:id="n"/>"#,
        r#"<table:table-cell/><table:table-cell table:protected="true"/><table:table-cell/>"#,
        r#"<table:table-cell/><table:table-cell/>"#,
    ] {
        let mut input = sample(
            DocumentApp::Table,
            &format!(
                r#"<table:table table:name="a"><table:table-column table:number-columns-repeated="3"/>
            <table:table-row><table:table-cell/><table:table-cell><table:cell-range-source x:type="simple" x:href="../b"
            table:name="B" table:last-column-spanned="2" table:last-row-spanned="2"/></table:table-cell>
            <table:table-cell/></table:table-row><table:table-row>{row}</table:table-row></table:table>"#
            ),
        )?;
        let original = input.clone();
        let list = links(&input)?;
        assert_eq!(
            list[0].write(&mut input, b"a\tb\n2\t3"),
            Err(Error::Unrepresentable)
        );
        assert!(input.unchanged(&original, CONTENT));
    }
    Ok(())
}

#[test]
fn repeated_empty_tails_do_not_expand_and_nonempty_repetitions_obey_the_budget() -> Result<()> {
    let input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a">
        <table:table-source x:href="../book.ods"/><table:table-column table:number-columns-repeated="16384"/>
        <table:table-row><table:table-cell/><table:table-cell office:value-type="string"><text:p>x</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="1048575"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
        </table:table>"#,
    )?;
    let doc = parse(input.text(CONTENT)?)?;
    let (source, _, _) = sources(doc.root_element()).next().unwrap();
    assert_eq!(table::read(source, 2)?.as_deref(), Some(b"\tx".as_slice()));
    assert_eq!(table::read(source, 1), Err(Error::Limit));
    Ok(())
}

#[test]
fn unchanged_cells_keep_formatted_values_and_blanks_while_formulas_are_locked() -> Result<()> {
    let mut input = sample(
        DocumentApp::Table,
        r#"<table:table table:name="a">
        <table:table-source x:type="simple" x:href="../book.ods"/>
        <table:table-column table:number-columns-repeated="4"/>
        <table:table-row><table:table-cell office:value-type="float" office:value="5"><text:p>5.00</text:p></table:table-cell>
        <table:table-cell/><table:table-cell table:formula="of:=1" office:value-type="float" office:value="1"/>
        <table:table-cell office:value-type="string"><text:p>a</text:p></table:table-cell></table:table-row>
        </table:table>"#,
    )?;
    let original = input.text(CONTENT)?.to_owned();
    let list = links(&input)?;
    assert_eq!(list[0].cache.as_deref(), Some(b"5\t\t1\ta".as_slice()));
    assert_eq!(
        list[0].write(&mut input, b"5\t\t2\tb"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(input.text(CONTENT)?, original);
    list[0].write(&mut input, b"5\t\t1\tb")?;
    assert_eq!(input.text(CONTENT)?, original.replace(">a<", ">b<"));
    Ok(())
}
