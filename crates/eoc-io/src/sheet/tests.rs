use super::*;
use eoc_model::{Capability, DiagnosticKind, Location, ModelError};

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";
const STRINGS: &str = "book/text.xml";

fn indexed_book(class: Conformance, first: &str, second: &str, strings: &str) -> Result<Parts> {
    let ns = class.sheet();
    let rel = class.rel();
    let mut parts = Parts::default();
    parts.add("[Content_Types].xml", format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <Override PartName="/book/a.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
        <Override PartName="/book/z.xml" ContentType="{WORKSHEET}"/>
        <Override PartName="/book/b.xml" ContentType="{WORKSHEET}"/>
        <Override PartName="/{STRINGS}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
        </Types>"#
    ))?;
    let links = "http://schemas.openxmlformats.org/package/2006/relationships";
    parts.add("_rels/.rels", format!(
        r#"<Relationships xmlns="{links}"><Relationship Id="m" Type="{rel}/officeDocument" Target="book/a.xml"/></Relationships>"#
    ))?;
    parts.add(
        "book/_rels/a.xml.rels",
        format!(
            r#"<Relationships xmlns="{links}">
        <Relationship Id="b" Type="{rel}/worksheet" Target="b.xml"/>
        <Relationship Id="z" Type="{rel}/worksheet" Target="z.xml"/>
        <Relationship Id="s" Type="{rel}/sharedStrings" Target="text.xml"/>
        </Relationships>"#
        ),
    )?;
    parts.add(
        "book/a.xml",
        format!(
            r#"<workbook xmlns="{ns}" xmlns:r="{rel}"><sheets>
        <sheet name="{ORIGINAL}" sheetId="4" r:id="z"/>
        <sheet name="{REVISED}" sheetId="1" r:id="b"/>
        </sheets></workbook>"#
        ),
    )?;
    for (path, body) in [("book/z.xml", first), ("book/b.xml", second)] {
        parts.add(
            path,
            format!(
                r#"<worksheet xmlns="{ns}"><sheetData><row>{body}</row></sheetData></worksheet>"#
            ),
        )?;
    }
    parts.add(STRINGS, format!(r#"<sst xmlns="{ns}">{strings}</sst>"#))?;
    Parts::read(&parts.encode()?)
}

fn first_sheet(parts: &Parts) -> Result<Model> {
    let mut model = Model::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    assert_eq!(
        read_range(&Opc::open(parts)?, 0..1, &mut model, &mut remaining)?,
        2
    );
    Ok(model)
}

fn change(document: &eoc_model::Document, row: u32, column: u32) -> Result<()> {
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let Object::Table(original) = before.model().object(id)? else {
        return Err(Error::InvalidPackage);
    };
    let mut update = original.clone();
    before
        .model()
        .check_edit_target(eoc_model::EditTarget::Cell(eoc_model::CellAddress {
            table: id,
            row,
            column,
        }))?;
    update.set_value(row, column, eoc_model::CellValue::Text(REVISED.into()))?;
    document.edit(before.version(), |tx| tx.replace(id, Object::Table(update)))?;
    Ok(())
}

#[test]
fn a_workbook_with_a_repeated_sheet_name_keeps_every_sheet_when_a_cell_changes() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let second = "<c><v>17</v></c><c><f>A1*2</f><v>34</v></c>";
        let mut parts = indexed_book(class, "<c><v>1</v></c>", second, "")?;
        let book = parts.text("book/a.xml")?.replace(REVISED, ORIGINAL);
        parts.set("book/a.xml", book.clone())?;
        let (package, document) = crate::Package::open(&parts.encode()?)?;
        change(&document, 0, 1)?;
        let edited = document.snapshot()?;
        let bytes = package.encode(&edited)?;
        let out = Parts::read(&bytes)?;
        assert_eq!(out.text("book/a.xml")?, book);
        assert!(out.text("book/b.xml")?.contains("<f>A1*2</f><v>34</v>"));
        let (_, reopened) = crate::Package::open(&bytes)?;
        let saved = reopened.snapshot()?;
        let (old, new) = (edited.model(), saved.model());
        assert_eq!(new.order().len(), 2);
        for (&a, &b) in old.order().iter().zip(new.order()) {
            assert_eq!(old.object(a)?, new.object(b)?);
        }
    }
    Ok(())
}

#[test]
fn workbook_order_copies_and_deletion_follow_ids_and_reindex_views() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = indexed_book(
            class,
            r#"<c r="A1" t="s"><v>0</v></c>"#,
            "<c><v>17</v></c>",
            &format!("<si><t>{ORIGINAL}</t></si>"),
        )?;
        parts.set(
            "book/a.xml",
            parts.text("book/a.xml")?.replace(
                "<sheets>",
                r#"<bookViews><workbookView activeTab="0" firstSheet="0"/></bookViews><sheets>"#,
            ),
        )?;
        parts.set("book/z.xml", parts.text("book/z.xml")?.replace(
            "<sheetData>",
            r#"<sheetViews><sheetView workbookViewId="0" tabSelected="1"/></sheetViews><sheetData>"#,
        ))?;
        let (package, document) = crate::Package::open(&parts.encode()?)?;
        let before = document.snapshot()?;
        let front = before.model().order()[0];
        let back = before.model().order()[1];
        document.edit(before.version(), |tx| {
            let copy = tx.duplicate(front)?;
            tx.move_to(copy, 0)?;
            tx.move_to(back, 1)
        })?;
        change(&document, 0, 1)?;
        let edited = document.snapshot()?;
        let bytes = package.encode(&edited)?;
        let out = Parts::read(&bytes)?;
        let (main, paths) = worksheets(&Opc::open(&out)?)?;
        assert_eq!(paths, ["book/sheet1.xml", "book/b.xml", "book/z.xml"]);
        let entries: Vec<_> = main
            .descendants()
            .filter(|n| n.has_tag_name("sheet"))
            .collect();
        assert_eq!(
            entries[0].attribute("name").unwrap(),
            format!("{ORIGINAL}2")
        );
        assert_eq!(entries[0].attribute("sheetId"), Some("2"));
        assert_eq!(entries[1].attribute("sheetId"), Some("1"));
        assert_eq!(entries[2].attribute("sheetId"), Some("4"));
        assert!(
            main.input_text()
                .contains(r#"activeTab="2" firstSheet="2""#)
        );
        assert!(out.text(&paths[0])?.contains(r#"tabSelected="0""#));
        for path in ["book/z.xml", "book/b.xml", STRINGS] {
            assert_eq!(out.text(path)?, parts.text(path)?);
        }
        let types = xml::parse(out.text(crate::opc::TYPES)?)?;
        let kind = crate::opc::declaration(types.root_element(), &paths[0])?;
        assert_eq!(kind.attribute("ContentType"), Some(WORKSHEET));
        let (_, loaded) = crate::Package::open(&bytes)?;
        let read = loaded.snapshot()?;
        assert_eq!(read.model().order().len(), 3);
        for (&reopened, &saved) in read.model().order().iter().zip(edited.model().order()) {
            assert_eq!(
                read.model().object(reopened)?,
                edited.model().object(saved)?
            );
        }
        let removed = document.edit(edited.version(), |tx| tx.remove(back).map(drop))?;
        let bytes = package.encode(&removed)?;
        let smaller = Parts::read(&bytes)?;
        assert!(!smaller.contains("book/b.xml"));
        assert!(!smaller.text(crate::opc::TYPES)?.contains("/book/b.xml"));
        assert!(
            !smaller
                .text("book/_rels/a.xml.rels")?
                .contains(r#"Target="b.xml""#)
        );
        let (main, paths) = worksheets(&Opc::open(&smaller)?)?;
        assert_eq!(paths, ["book/sheet1.xml", "book/z.xml"]);
        assert!(
            main.input_text()
                .contains(r#"activeTab="1" firstSheet="1""#)
        );
        assert_eq!(
            crate::Package::open(&bytes)?
                .1
                .snapshot()?
                .model()
                .order()
                .len(),
            2
        );
        let restored = document.undo(removed.version())?;
        let undo = Parts::read(&package.encode(&restored)?)?;
        for path in out.names() {
            assert_eq!(undo.bytes(path)?, out.bytes(path)?);
        }
    }
    Ok(())
}

#[test]
fn sheet_reorder_preserves_hidden_state_names_and_unknown_extensions() -> Result<()> {
    for (needle, replacement) in [
        (r#"sheetId="1""#, r#"sheetId="1" state="veryHidden""#),
        (
            "</sheets>",
            r#"</sheets><definedNames><definedName name="N" localSheetId="1">1</definedName></definedNames>"#,
        ),
        (
            "</sheets>",
            r#"</sheets><extLst><ext uri="urn:test"/></extLst>"#,
        ),
    ] {
        let mut parts = indexed_book(Conformance::Strict, "<c><v>1</v></c>", "", "")?;
        let xml = parts.text("book/a.xml")?.replace(needle, replacement);
        parts.set("book/a.xml", xml.clone())?;
        let (package, document) = crate::Package::open(&parts.encode()?)?;
        change(&document, 0, 0)?;
        let edited = document.snapshot()?;
        let out = Parts::read(&package.encode(&edited)?)?;
        assert_eq!(out.text("book/a.xml")?, xml);
        assert_eq!(out.text("book/b.xml")?, parts.text("book/b.xml")?);
        let moved = document.edit(edited.version(), |tx| {
            tx.move_to(edited.model().order()[1], 0)
        })?;
        if replacement.contains("extLst") {
            let out = Parts::read(&package.encode(&moved)?)?;
            assert!(out.text("book/a.xml")?.contains(replacement));
            continue;
        }
        let (_, reopened) = crate::Package::open(&package.encode(&moved)?)?;
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        let first = model.order()[0];
        let tab = model.sheet(first).unwrap();
        assert_eq!(tab.name, REVISED);
        if replacement.contains("veryHidden") {
            assert_eq!(tab.visibility, eoc_model::SheetVisibility::VeryHidden);
        } else {
            assert_eq!(model.defined_name(Some(first), "N").unwrap().formula, "=1");
            assert!(model.defined_name(Some(model.order()[1]), "N").is_none());
        }
    }
    Ok(())
}

#[test]
fn unchanged_hidden_sheet_preserves_its_background_relationship() -> Result<()> {
    let class = Conformance::Strict;
    let mut input = indexed_book(class, "", "", "")?;
    let rel = class.rel();
    let ns = crate::opc::relationship::NS;
    let types = crate::opc::TYPES;
    let links = "book/_rels/b.xml.rels";
    let image = "media/b.svg";
    input.set(
        "book/a.xml",
        input
            .text("book/a.xml")?
            .replace(r#"sheetId="1""#, r#"sheetId="1" state="hidden""#),
    )?;
    input.set(
        "book/b.xml",
        input.text("book/b.xml")?.replace(
            "</worksheet>",
            &format!(r#"<picture xmlns:r="{rel}" r:id="bg"/></worksheet>"#),
        ),
    )?;
    input.set(
        types,
        input.text(types)?.replace(
            "</Types>",
            r#"<Override PartName="/media/b.svg" ContentType="image/svg+xml"/></Types>"#,
        ),
    )?;
    input.add(
        links,
        format!(
            r#"<Relationships xmlns="{ns}">
        <Relationship Id="bg" Type="{rel}/image" Target="../media/b.svg"/></Relationships>"#
        ),
    )?;
    input.add(
        image,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#.into(),
    )?;
    let (package, doc) = crate::Package::open(&input.encode()?)?;
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| {
        tx.duplicate(before.model().order()[0])?;
        Ok(())
    })?;
    let bytes = package.encode(&after)?;
    let stored = Parts::read(&bytes)?;
    for path in [links, image, "book/b.xml"] {
        assert_eq!(stored.bytes(path)?, input.bytes(path)?);
    }
    assert_eq!(
        crate::Package::open(&bytes)?
            .1
            .snapshot()?
            .model()
            .order()
            .len(),
        3
    );
    Ok(())
}

#[test]
fn worksheet_and_shared_strings_only_decode_and_update_the_active_branch() -> Result<()> {
    let class = Conformance::Strict;
    let ns = class.sheet();
    let mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    let skipped = r#"<c r="B1"><f t="array" ref="B1:C1">INDIRECT(A1)</f><v>17</v></c>"#;
    let chosen = r#"<c r="B1" t="s"><v>0</v></c>"#;
    for (required, choice, fallback) in [("u", skipped, chosen), ("x", chosen, skipped)] {
        let row = format!(
            r#"<mc:AlternateContent xmlns:mc="{mc}" xmlns:u="urn:test" xmlns:x="{ns}">
        <mc:Choice Requires="{required}">{choice}</mc:Choice>
        <mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#
        );
        let strings = format!(
            r#"<mc:AlternateContent xmlns:mc="{mc}" xmlns:u="urn:test">
        <mc:Choice Requires="u"><si><r><t>{REVISED}</t></r></si></mc:Choice>
        <mc:Fallback><si><t>{ORIGINAL}</t></si></mc:Fallback></mc:AlternateContent>"#
        );
        let parts = indexed_book(class, &row, "", &strings)?;
        let (_, document) = crate::Package::open(&parts.encode()?)?;
        let initial = document.snapshot()?;
        let model = initial.model();
        assert!(model.diagnostics().next().is_none());
        let Object::Table(table) = model.object(model.order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(table.cell(0, 1).unwrap().text, ORIGINAL);
        change(&document, 0, 1)?;
        let edited = document.snapshot()?;
        let mut out = parts.clone();
        write(&Opc::open(&parts)?, model, edited.model(), &mut out)?;
        assert!(out.text("book/z.xml")?.contains(skipped));
        assert!(out.text("book/z.xml")?.contains(REVISED));
        assert_eq!(out.text(STRINGS)?, parts.text(STRINGS)?);
        let loaded = first_sheet(&out)?;
        assert_eq!(
            loaded.object(loaded.order()[0])?,
            edited.model().object(model.order()[0])?
        );
    }
    Ok(())
}

#[test]
fn extension_stays_on_an_addressed_cell_that_is_changed_and_emptied() -> Result<()> {
    let marker = r#"<extLst><ext uri="urn:test"><u:k n="7"/></ext></extLst>"#;
    let cell = format!(r#"<c r="B1" xmlns:u="urn:test" u:key="3"><v>5</v>{marker}</c>"#);
    let parts = indexed_book(Conformance::Strict, &cell, "", "")?;
    let (package, document) = crate::Package::open(&parts.encode()?)?;
    change(&document, 0, 1)?;
    let edited = document.snapshot()?;
    let out = Parts::read(&package.encode(&edited)?)?;
    let xml = out.text("book/z.xml")?;
    assert!(xml.contains(r#"u:key="3""#));
    assert!(xml.contains(&format!("</is>{marker}</c>")));
    let id = edited.model().order()[0];
    let Object::Table(table) = edited.model().object(id)? else {
        return Err(Error::InvalidPackage);
    };
    let mut new = table.clone();
    new.remove(0, 1).unwrap();
    let deleted = document.edit(edited.version(), |tx| tx.replace(id, Object::Table(new)))?;
    let out = Parts::read(&package.encode(&deleted)?)?;
    let xml = out.text("book/z.xml")?;
    assert!(xml.contains(r#"u:key="3""#) && xml.contains(marker));
    assert!(!xml.contains("</is>") && !xml.contains("inlineStr"));
    Ok(())
}

fn set_styles(parts: &mut Parts, class: Conformance, body: &str) -> Result<()> {
    let ns = class.sheet();
    let rel = class.rel();
    let types = parts.text("[Content_Types].xml")?.replace("</Types>",
            r#"<Override PartName="/book/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#);
    parts.set("[Content_Types].xml", types)?;
    let links = parts.text("book/_rels/a.xml.rels")?.replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="format" Type="{rel}/styles" Target="styles.xml"/></Relationships>"#
        ),
    );
    parts.set("book/_rels/a.xml.rels", links)?;
    parts.add(
        "book/styles.xml",
        format!(r#"<styleSheet xmlns="{ns}">{body}</styleSheet>"#),
    )?;
    Ok(())
}

#[test]
fn font_coverage_tracks_styled_and_rich_cells_without_materializing_theme_fonts() -> Result<()> {
    use eoc_model::CellAddress;
    use std::collections::BTreeMap;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let shared = r#"<si><r><rPr><rFont val="C"/></rPr><t>1</t></r><r><rPr><rFont val="B"/></rPr><t>初</t></r></si>"#;
        let data = r#"<c s="1" t="str"><v>0</v></c><c t="s"><v>0</v></c>
            <c t="inlineStr"><is><r><rPr><rFont val="B"/></rPr><t>1初</t></r></is></c>
            <c s="2"><v>3</v></c>"#;
        let mut parts = indexed_book(class, data, "", shared)?;
        set_styles(
            &mut parts,
            class,
            r#"<fonts><font/><font><name val="A"/></font><font><name val="D"/><scheme val="minor"/></font></fonts>
            <cellXfs><xf/><xf fontId="1" applyFont="1"/><xf fontId="2"/></cellXfs>"#,
        )?;
        let (package, doc) = crate::Package::open(&parts.encode()?)?;
        let fonts = BTreeMap::from([("B".into(), BTreeSet::from(['1']))]);
        let first = doc.snapshot()?;
        let table = first.model().order()[0];
        let issues = first.diagnostics(&fonts)?;
        let location = |column, bytes, family: &str| Location::CellText {
            cell: CellAddress {
                table,
                row: 0,
                column,
            },
            bytes,
            family: family.into(),
        };
        for (kind, loc) in [
            (DiagnosticKind::MissingFont, location(0, 0..1, "A")),
            (DiagnosticKind::MissingFont, location(1, 0..1, "C")),
            (DiagnosticKind::MissingGlyph, location(1, 1..4, "B")),
            (DiagnosticKind::MissingGlyph, location(2, 1..4, "B")),
            // The theme decides before the stored name, and Excel has one for every workbook.
            (
                DiagnosticKind::MissingFont,
                location(3, 0..1, "Aptos Narrow"),
            ),
        ] {
            assert!(
                issues
                    .iter()
                    .any(|d| d.kind == kind && d.location == loc && !d.blocks_save)
            );
        }
        assert_eq!(
            issues
                .iter()
                .filter(|d| matches!(d.location, Location::CellText { .. }))
                .count(),
            5
        );
        change(&doc, 0, 0)?;
        let updated = doc.snapshot()?;
        assert!(
            updated
                .diagnostics(&fonts)?
                .iter()
                .any(|d| d.location == location(0, 0..REVISED.len(), "A"))
        );
        let data = package.encode(&updated)?;
        let (copy, reopened) = crate::Package::open(&data)?;
        assert_eq!(
            copy.part("book/styles.xml")?,
            package.part("book/styles.xml")?
        );
        assert!(reopened.snapshot()?.diagnostics(&fonts)?.iter().any(|d|
            matches!(&d.location,Location::CellText{cell,bytes,family} if cell.column==0 && *bytes==(0..REVISED.len())&&family.as_ref()=="A")
        ));
    }
    Ok(())
}

#[test]
fn protection_tracks_eligible_styles_and_open_ranges_without_expanding_cells() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let ns = class.sheet();
        let mut parts = indexed_book(class, "", "", "")?;
        set_styles(
            &mut parts,
            class,
            r#"<cellXfs count="3"><xf/>
            <xf applyProtection="false"><protection locked="false"/></xf>
            <xf applyProtection="1"><protection hidden="1"/></xf></cellXfs>"#,
        )?;
        parts.set(
            "book/z.xml",
            format!(
                r#"<worksheet xmlns="{ns}"><sheetData><row><c s="1"/><c s="2"/></row></sheetData>
            <sheetProtection sheet="true"/><protectedRanges>
            <protectedRange name="r" sqref="B2:D3 C2:XFD1048576"/>
            <protectedRange name="p" sqref="A2:A3" hashValue="AA=="/>
            </protectedRanges></worksheet>"#
            ),
        )?;
        let model = first_sheet(&parts)?;
        assert!(model.diagnostics().count() <= 4);
        model.check_save()?;
        let Object::Table(grid) = model.object(model.order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(grid.cells().count(), 2);
        let document = eoc_model::Document::new(model)?;
        for (r, c) in [(0, 1), (1, 0), (3, 1), (ROWS - 1, 1)] {
            assert!(matches!(
                change(&document, r, c),
                Err(Error::Model(ModelError::Restricted {
                    level: Capability::ReadOnly,
                    reason: DiagnosticKind::ProtectedRegion,
                    ..
                }))
            ));
        }
        for (r, c) in [(0, 0), (1, 1), (2, 3), (ROWS - 1, COLUMNS - 1)] {
            change(&document, r, c)?;
        }
    }
    Ok(())
}

#[test]
fn missing_hyperlink_is_located_and_does_not_disable_editing() -> Result<()> {
    let class = Conformance::Transitional;
    let ns = class.sheet();
    let rel = class.rel();
    let mut parts = indexed_book(class, "", "", "")?;
    parts.set(
        "book/z.xml",
        format!(
            r#"<worksheet xmlns="{ns}" xmlns:q="{rel}"><sheetData/><sheetProtection sheet="false"/>
        <hyperlinks><hyperlink ref="B4:E7" q:id="gone"/><hyperlink ref="A1" q:id="external"/>
        <hyperlink ref="F8" location="B2"/></hyperlinks></worksheet>"#
        ),
    )?;
    parts.add("book/_rels/z.xml.rels", format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="external" Type="{rel}/hyperlink" Target="https://example.invalid/" TargetMode="External"/>
        </Relationships>"#
    ))?;
    let model = first_sheet(&parts)?;
    let id = model.order()[0];
    assert_eq!(model.diagnostics().count(), 1);
    let issue = model.diagnostics().next().ok_or(Error::InvalidPackage)?;
    assert_eq!(issue.kind, DiagnosticKind::BrokenLink);
    assert_eq!(issue.location, Location::Cells(region(id, 3..7, 1..5)));
    model.check_save()?;
    change(&eoc_model::Document::new(model)?, 3, 1)?;
    Ok(())
}

#[test]
fn merged_anchor_stays_editable_while_unsupported_formula_inputs_and_rich_strings_are_preserved()
-> Result<()> {
    let class = Conformance::Strict;
    let ns = class.sheet();
    let mut parts = indexed_book(
        class,
        "",
        "",
        &format!("<si><r><rPr><u/></rPr><t>{ORIGINAL}</t></r></si>"),
    )?;
    let formula = r#"<f t="array" ref="C1:D1" bx="1">SUM($A:$A)+B3*2</f>"#;
    parts.set(
        "book/z.xml",
        format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row><c r="C1">{formula}<v>2</v></c>
        <c r="E1" t="s"><v>0</v></c><c cm="1"/><c><extLst/></c></row></sheetData>
        <mergeCells><mergeCell ref="H1:J5"/></mergeCells></worksheet>"#
        ),
    )?;
    let partial = first_sheet(&parts)?;
    assert_eq!(
        write(&Opc::open(&parts)?, &partial, &partial, &mut parts.clone()),
        Err(Error::Unrepresentable)
    );
    let (package, document) = crate::Package::open(&parts.encode()?)?;
    let before = document.snapshot()?;
    let model = before.model();
    assert_eq!(model.order().len(), 2);
    let id = model.order()[0];
    assert!(
        model
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                && d.location == Location::Cells(region(id, 0..ROWS, 0..1)))
    );
    model.check_save()?;
    for (r, c) in [
        (ROWS - 1, 0),
        (2, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (0, 5),
        (0, 6),
    ] {
        assert!(matches!(
            change(&document, r, c),
            Err(Error::Model(ModelError::Restricted {
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
                ..
            }))
        ));
    }
    assert_eq!(document.snapshot()?.version(), before.version());
    for (row, column) in [(0, 9), (4, 7)] {
        let cell = eoc_model::CellAddress {
            table: id,
            row,
            column,
        };
        assert_eq!(model.cell_capability(cell)?, Capability::Preserve);
        assert_eq!(
            change(&document, row, column),
            Err(Error::Model(ModelError::InvalidCell(cell)))
        );
    }
    change(&document, 0, 7)?;
    change(&document, 2, 2)?;
    let edited = document.snapshot()?;
    let bytes = package.encode(&edited)?;
    let output = Parts::read(&bytes)?;
    assert!(output.text("book/z.xml")?.contains(formula));
    assert_eq!(output.text(STRINGS)?, parts.text(STRINGS)?);
    assert_eq!(output.text("book/b.xml")?, parts.text("book/b.xml")?);
    let (_, reopened) = crate::Package::open(&bytes)?;
    let after = reopened.snapshot()?;
    assert_eq!(after.model().order().len(), 2);
    for (&loaded, &saved) in after.model().order().iter().zip(edited.model().order()) {
        assert_eq!(after.model().object(loaded)?, edited.model().object(saved)?);
    }
    Ok(())
}

#[test]
fn unresolved_expression_reports_exact_source_and_blocks_writes() -> Result<()> {
    for formula in [
        r#"<f t="array" ref="A1:B1">INDIRECT(B2)</f>"#,
        "<f>[1]Rates!$A$1</f>",
        r#"<f t="array" ref="A1:B1">A1+OFFSET(A2,1,1)</f>"#,
    ] {
        let parts = indexed_book(Conformance::Strict, &format!("<c>{formula}</c>"), "", "")?;
        let model = first_sheet(&parts)?;
        assert!(
            !model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::BrokenLink)
        );
        let issue = model
            .diagnostics()
            .find(|d| d.kind == DiagnosticKind::UnresolvedDependency)
            .ok_or(Error::InvalidPackage)?;
        let Location::Source {
            part,
            bytes,
            object: None,
        } = &issue.location
        else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(part.as_ref(), "book/z.xml");
        assert_eq!(&parts.text(part)?[bytes.clone()], formula);
        assert!(matches!(
            model.check_save(),
            Err(ModelError::Restricted {
                object: None,
                level: Capability::Reject,
                reason: DiagnosticKind::UnresolvedDependency
            })
        ));
        let document = eoc_model::Document::new(model)?;
        assert!(matches!(
            change(&document, 13, 9),
            Err(Error::Model(ModelError::Restricted {
                level: Capability::Reject,
                reason: DiagnosticKind::UnresolvedDependency,
                ..
            }))
        ));
    }
    Ok(())
}

#[test]
fn later_unresolved_dependencies_keep_first_sheet_edits_and_prevent_save() -> Result<()> {
    let parts = indexed_book(
        Conformance::Strict,
        "",
        r#"<c><f t="array" ref="A1:B1">INDIRECT(B2)</f></c>"#,
        "",
    )?;
    let (mut package, document) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
    let first = document.snapshot()?.model().order()[0];
    let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
    change(&document, 1, 0)?;
    let edited = document.snapshot()?;
    assert_eq!(package.encode(&edited), Err(Error::Incomplete));
    package.publish_load(&document, batch)?;
    let merged = document.snapshot()?;
    assert_eq!(merged.model().order().len(), 2);
    let Object::Table(table) = merged.model().object(first)? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cell(1, 0).unwrap().text, REVISED);
    let error = Error::Model(ModelError::Restricted {
        object: None,
        level: Capability::Reject,
        reason: DiagnosticKind::UnresolvedDependency,
    });
    assert_eq!(change(&document, 2, 0), Err(error));
    assert_eq!(package.encode(&merged), Err(error));
    assert_eq!(document.snapshot()?.version(), merged.version());
    Ok(())
}

#[test]
fn inline_sheet_defers_other_sheet_and_broken_shared_part() -> Result<()> {
    let inline = format!(r#"<c t="inlineStr"><is><t>{ORIGINAL}</t></is></c><c t="s"/>"#);
    let shared = r#"<c t="s"><v>0</v></c>"#;
    let parts = indexed_book(Conformance::Strict, &inline, shared, "<si>")?;
    let book = Opc::open(&parts)?;
    let (_, paths) = worksheets(&book)?;
    assert_eq!(paths, ["book/z.xml", "book/b.xml"]);
    assert!(!parts.loaded(&paths[0]));
    assert!(!parts.loaded(&paths[1]));
    assert!(!parts.loaded(STRINGS));
    let mut model = Model::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    assert_eq!(read_range(&book, 0..1, &mut model, &mut remaining)?, 2);
    assert!(parts.loaded(&paths[0]));
    assert!(!parts.loaded(&paths[1]));
    assert!(!parts.loaded(STRINGS));
    assert_eq!(
        remaining,
        MAX_EXPANDED_BYTES - 2 * Table::CELL_BYTES - ORIGINAL.len()
    );
    let before = remaining;
    let id = model.order()[0];
    assert_eq!(
        read_range(&book, 1..usize::MAX, &mut model, &mut remaining),
        Err(Error::InvalidXml)
    );
    assert!(parts.loaded(&paths[1]));
    assert!(parts.loaded(STRINGS));
    assert_eq!(remaining, before);
    assert_eq!(model.order(), [id]);
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cell(0, 0).unwrap().text, ORIGINAL);
    let parts = indexed_book(Conformance::Strict, &inline, &inline, "<si>")?;
    let mut remaining = MAX_EXPANDED_BYTES;
    assert_eq!(
        read_range(
            &Opc::open(&parts)?,
            0..usize::MAX,
            &mut Model::default(),
            &mut remaining
        )?,
        2
    );
    assert!(!parts.loaded(STRINGS));
    Ok(())
}

#[test]
fn shared_item_is_decoded_only_when_referenced() -> Result<()> {
    let strings = format!("<si><t>a<b/></t></si><si><t>{REVISED}</t></si>");
    let parts = indexed_book(
        Conformance::Transitional,
        r#"<c t="s"><v>1</v></c>"#,
        r#"<c t="s"><v>0</v></c>"#,
        &strings,
    )?;
    let book = Opc::open(&parts)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut model = Model::default();
    assert_eq!(read_range(&book, 0..1, &mut model, &mut remaining)?, 2);
    assert!(parts.loaded(STRINGS));
    assert!(!parts.loaded("book/b.xml"));
    let Object::Table(table) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(table.cell(0, 0).unwrap().text, REVISED);
    assert_eq!(
        read_range(&book, 1..2, &mut model, &mut remaining),
        Err(Error::InvalidXml)
    );
    assert_eq!(model.order().len(), 1);
    assert_eq!(
        read_range(&book, 0..usize::MAX, &mut Model::default(), &mut remaining),
        Err(Error::InvalidXml)
    );
    Ok(())
}

#[test]
fn malformed_shared_run_is_deferred_and_failed_batches_keep_prior_edits_and_progress() -> Result<()>
{
    let strings = r#"<si><t>_x0031_初</t></si><si><r><t>1</t></r><r><t>2</t><t>3</t></r></si>
        <si><t>_x005F_xD800_</t></si>"#;
    let first = r#"<c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>2</v></c>"#;
    let later = r#"<c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c>"#;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let data = indexed_book(class, first, later, strings)?.encode()?;
        let (package, document) = crate::Package::open_workbook(&data, Some(1), |_| false)?;
        let progress = package.load_progress();
        assert_eq!((progress.body.loaded, progress.body.total), (1, 2));
        assert!(package.parts.loaded(STRINGS));
        assert!(!package.parts.loaded("book/b.xml"));
        let initial = document.snapshot()?;
        let id = initial.model().order()[0];
        let Object::Table(table) = initial.model().object(id)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(table.cell(0, 0).unwrap().text, "1初");
        assert_eq!(table.cell(0, 1).unwrap().text, "_xD800_");
        change(&document, 0, 2)?;
        let edited = document.snapshot()?;
        for _ in 0..2 {
            assert!(matches!(
                package.prepare_workbook_load(1, |_| false),
                Err(Error::InvalidXml)
            ));
            assert_eq!(package.load_progress(), progress);
            assert!(!package.parts.loaded("book/b.xml"));
            let state = document.snapshot()?;
            assert_eq!(state.version(), edited.version());
            assert_eq!(state.model().order(), [id]);
            let Object::Table(table) = state.model().object(id)? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(table.cell(0, 2).unwrap().text, REVISED);
            assert_eq!(package.encode(&state), Err(Error::Incomplete));
        }
        assert!(matches!(
            crate::Package::open_workbook(&data, None, |_| false),
            Err(Error::InvalidXml)
        ));
    }
    Ok(())
}

fn check_shared_faces(model: &Model, id: ObjectId, split: u32) -> Result<()> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    for column in 0..2 {
        let at = eoc_model::CellAddress {
            table: id,
            row: 0,
            column,
        };
        assert_eq!(table.cell(0, column).unwrap().text, "1初");
        // Every property of these runs is held by the model.
        assert_eq!(model.cell_capability(at)?, Capability::Editable);
        let runs = model.layout_formats(eoc_model::EditTarget::Cell(at))?;
        let faces = runs
            .iter()
            .map(|r| (r.bytes.clone(), r.format.font_family.as_deref()))
            .collect::<Vec<_>>();
        if column == split {
            assert_eq!(faces, [(0..1, Some("B")), (1..4, Some("C"))]);
        } else {
            assert_eq!(faces, [(0..4, Some("A"))]);
        }
    }
    Ok(())
}

#[test]
fn identical_visible_shared_text_keeps_distinct_indexes_and_runs_across_batch_publication()
-> Result<()> {
    let strings = r#"<si><r><rPr><rFont val="A"/><b/></rPr><t>_x0031_初</t></r></si>
        <si><r><rPr><rFont val="B"/><vertAlign val="superscript"/></rPr><t>1</t></r>
        <r><rPr><rFont val="C"/><vertAlign val="subscript"/></rPr><t>初</t></r></si>
        <si><r/></si>"#;
    let indexed = r#"<c r="A1" t="s"><v>1</v></c><c r="B1" t="s"><v>0</v></c>"#;
    let first = format!(r#"{indexed}<c r="C1" t="inlineStr"><is><t>{ORIGINAL}</t></is></c>"#);
    let second = r#"<c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c>"#;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let source = indexed_book(class, &first, second, strings)?;
        let (mut package, document) =
            crate::Package::open_workbook(&source.encode()?, Some(1), |_| false)?;
        let initial = document.snapshot()?;
        let id = initial.model().order()[0];
        check_shared_faces(initial.model(), id, 0)?;
        let progress = package.load_progress();
        let batch = package
            .prepare_workbook_load(1, |_| false)?
            .ok_or(Error::Incomplete)?;
        assert_eq!(package.load_progress(), progress);
        assert!(!package.parts.loaded("book/b.xml"));
        change(&document, 0, 2)?;
        package.publish_load(&document, batch)?;
        assert_eq!(package.load_progress().body.loaded, 2);
        assert!(package.parts.loaded("book/b.xml"));
        let merged = document.snapshot()?;
        assert_eq!(merged.model().order()[0], id);
        let bytes = package.encode_workbook(&merged, |_| false)?;
        let (saved, reopened) = crate::Package::open_workbook(&bytes, None, |_| false)?;
        assert_eq!(saved.part(STRINGS)?, source.bytes(STRINGS)?);
        assert_eq!(saved.part("book/b.xml")?, source.bytes("book/b.xml")?);
        assert!(saved.parts.text("book/z.xml")?.contains(indexed));
        for snapshot in [merged, reopened.snapshot()?] {
            let model = snapshot.model();
            assert_eq!(model.order().len(), 2);
            check_shared_faces(model, model.order()[0], 0)?;
            check_shared_faces(model, model.order()[1], 1)?;
            let Object::Table(table) = model.object(model.order()[0])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(table.cell(0, 2).unwrap().text, REVISED);
        }
    }
    Ok(())
}

#[test]
fn shared_text_charges_each_cell_across_full_and_incremental_loads() -> Result<()> {
    let cell = r#"<c t="s"><v>0</v></c>"#;
    let strings = format!("<si><t>{ORIGINAL}</t></si><si><r/></si>");
    let parts = indexed_book(Conformance::Transitional, cell, &cell.repeat(2), &strings)?;
    let book = Opc::open(&parts)?;
    let cost = Table::CELL_BYTES + ORIGINAL.len();
    let mut remaining = 3 * cost - 1;
    let mut model = Model::default();
    assert_eq!(read_range(&book, 0..1, &mut model, &mut remaining)?, 2);
    assert_eq!(remaining, 2 * cost - 1);
    assert_eq!(
        read_range(&book, 1..2, &mut model, &mut remaining),
        Err(Error::Limit)
    );
    assert_eq!(model.order().len(), 1);
    assert_eq!(remaining, 2 * cost - 1);
    remaining += 1;
    assert_eq!(
        read_range(&book, 1..usize::MAX, &mut model, &mut remaining)?,
        2
    );
    assert_eq!(remaining, 0);
    let mut full = Model::default();
    let mut full_budget = 3 * cost;
    assert_eq!(
        read_range(&book, 0..usize::MAX, &mut full, &mut full_budget)?,
        2
    );
    assert_eq!(full_budget, 0);
    assert_eq!(full.order().len(), 2);
    assert_eq!(model.order().len(), 2);
    for (&a, &b) in full.order().iter().zip(model.order()) {
        assert_eq!(full.object(a)?, model.object(b)?);
    }
    let mut available = 3 * cost - 1;
    assert_eq!(
        read_range(&book, 0..usize::MAX, &mut Model::default(), &mut available),
        Err(Error::Limit)
    );
    assert_eq!(available, 2 * cost - 1);
    Ok(())
}

fn illustrated_book(class: Conformance) -> Result<Parts> {
    let ns = class.sheet();
    let rel = class.rel();
    let drawing = class.drawing();
    let xdr = drawing.replace("/main", "/spreadsheetDrawing");
    let links = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut parts = indexed_book(class, "", "", "")?;
    let types = parts.text("[Content_Types].xml")?.replace(
        "</Types>",
        r#"<Default Extension="svg" ContentType="image/svg+xml"/>
        <Default Extension="bin" ContentType="application/octet-stream"/>
        <Override PartName="/art/z.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>
        <Override PartName="/art/b.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>
        </Types>"#
    );
    parts.set("[Content_Types].xml", types)?;
    let image = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#;
    for key in ["z", "b"] {
        parts.set(&format!("book/{key}.xml"), format!(
            r#"<x:worksheet xmlns:x="{ns}" xmlns:q="{rel}"><x:sheetData><x:row><x:c><x:v>1</x:v></x:c></x:row></x:sheetData>
            <x:drawing q:id="view"/><x:picture q:id="bg"/></x:worksheet>"#
        ))?;
        parts.add(
            &format!("book/_rels/{key}.xml.rels"),
            format!(
                r#"<Relationships xmlns="{links}">
            <Relationship Id="view" Type="{rel}/drawing" Target="../art/{key}.xml"/>
            <Relationship Id="bg" Type="{rel}/image" Target="../media/{key}-bg.svg"/>
            <Relationship Id="pkg" Type="{rel}/package" Target="../embedded/data.bin"/>
            </Relationships>"#
            ),
        )?;
        parts.add(
            &format!("art/{key}.xml"),
            format!(
                r#"<g:wsDr xmlns:g="{xdr}" xmlns:d="{drawing}" xmlns:q="{rel}">
            <g:absoluteAnchor><g:pos x="0" y="0"/><g:ext cx="9525" cy="9525"/>
            <g:pic><g:nvPicPr><g:cNvPr id="1" name="{key}"/><g:cNvPicPr/></g:nvPicPr>
            <g:blipFill><d:blip q:embed="pic"/><d:stretch><d:fillRect/></d:stretch></g:blipFill>
            <g:spPr><d:prstGeom prst="rect"><d:avLst/></d:prstGeom></g:spPr></g:pic>
            <g:clientData/></g:absoluteAnchor></g:wsDr>"#
            ),
        )?;
        parts.add(
            &format!("art/_rels/{key}.xml.rels"),
            format!(
                r#"<Relationships xmlns="{links}">
            <Relationship Id="pic" Type="{rel}/image" Target="../media/{key}.svg"/>
            <Relationship Id="other" Type="{rel}/image" Target="../media/unused.svg"/>
            <Relationship Id="video" Type="{rel}/video" Target="../media/video.bin"/>
            </Relationships>"#
            ),
        )?;
        parts.add(&format!("media/{key}.svg"), image.into())?;
        parts.add(&format!("media/{key}-bg.svg"), image.into())?;
    }
    parts.add("media/unused.svg", image.into())?;
    parts.add("media/video.bin", "0".into())?;
    parts.add("embedded/data.bin", "1".into())?;
    Ok(parts)
}

#[test]
fn range_follows_only_selected_drawings_and_backgrounds() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = Parts::read(&illustrated_book(class)?.encode()?)?;
        let book = Opc::open(&parts)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        let mut model = Model::default();
        let first = ["book/z.xml", "art/z.xml", "media/z-bg.svg", "media/z.svg"];
        let second = ["book/b.xml", "art/b.xml", "media/b-bg.svg", "media/b.svg"];
        assert_eq!(
            read_range(&book, usize::MAX..usize::MAX, &mut model, &mut remaining)?,
            2
        );
        assert!(model.order().is_empty());
        assert!(first.iter().chain(&second).all(|path| !parts.loaded(path)));
        assert_eq!(read_range(&book, 0..1, &mut model, &mut remaining)?, 2);
        assert_eq!(model.order().len(), 1);
        assert!(first.iter().all(|path| parts.loaded(path)));
        assert!(second.iter().all(|path| !parts.loaded(path)));
        assert_eq!(
            read_range(&book, 1..usize::MAX, &mut model, &mut remaining)?,
            2
        );
        assert_eq!(model.order().len(), 2);
        assert!(second.iter().all(|path| parts.loaded(path)));
        for path in [
            STRINGS,
            "media/unused.svg",
            "media/video.bin",
            "embedded/data.bin",
        ] {
            assert!(parts.contains(path) && !parts.loaded(path));
        }
    }
    Ok(())
}

#[test]
fn invalid_drawing_dependencies_fail_only_when_selected() -> Result<()> {
    for (path, original, replacement, expected) in [
        (
            "book/_rels/b.xml.rels",
            r#"Target="../art/b.xml""#,
            r#"Target="https://example.invalid/b.xml" TargetMode="External""#,
            Error::InvalidPackage,
        ),
        ("art/b.xml", "g:wsDr", "g:sp", Error::InvalidXml),
        (
            "art/b.xml",
            r#"q:embed="pic""#,
            r#"q:embed="video""#,
            Error::InvalidPackage,
        ),
        (
            "book/b.xml",
            r#"q:id="bg""#,
            r#"q:id="pkg""#,
            Error::InvalidPackage,
        ),
    ] {
        let mut input = illustrated_book(Conformance::Strict)?;
        let edited = input.text(path)?.replace(original, replacement);
        input.set(path, edited)?;
        let parts = Parts::read(&input.encode()?)?;
        let book = Opc::open(&parts)?;
        let mut model = Model::default();
        let mut remaining = MAX_EXPANDED_BYTES;
        assert_eq!(read_range(&book, 0..1, &mut model, &mut remaining)?, 2);
        assert!(!parts.loaded("art/b.xml"));
        let old = model.order()[0];
        let before = remaining;
        assert_eq!(
            read_range(&book, 1..2, &mut model, &mut remaining),
            Err(expected)
        );
        assert_eq!(model.order(), [old]);
        assert_eq!(remaining, before);
        assert!(!parts.loaded("media/b.svg"));
        assert!(!parts.loaded("media/video.bin"));
        assert!(!parts.loaded("embedded/data.bin"));
    }
    Ok(())
}

fn load(xml: &str, ns: &str) -> Result<Table> {
    let mut remaining = MAX_EXPANDED_BYTES;
    let doc = xml::parse(xml)?;
    read_table(
        root(&doc, ns, "worksheet")?,
        |_, _| Err(Error::InvalidPackage),
        &mut remaining,
        None,
        Default::default(),
    )
}

fn set(table: &mut Table, row: u32, column: u32, value: &str) -> Result<()> {
    table.set(
        row,
        column,
        Cell {
            text: value.into(),
            ..Cell::default()
        },
    )?;
    Ok(())
}

#[test]
fn sparse_blank_to_last_address_in_both_classes() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let ns = class.sheet();
        let source = format!(r#"<x:worksheet xmlns:x="{ns}"><x:sheetData/></x:worksheet>"#);
        let old = load(&source, ns)?;
        assert_eq!((old.rows(), old.columns()), (1_048_576, 16_384));
        assert_eq!(old.cells().count(), 0);
        let mut new = old.clone();
        set(&mut new, ROWS - 1, COLUMNS - 1, ORIGINAL)?;
        set(&mut new, 9, 26, "")?;
        set(&mut new, 9, 701, " \t<&>\"'\r\n_x0041_\0 ")?;
        set(&mut new, 9, 702, "_x005F_x000D_")?;
        let (xml, _) = update::table(&source, ns, &old, &new, &[], &Default::default())?;
        for address in ["AA10", "ZZ10", "AAA10", "XFD1048576"] {
            assert!(xml.contains(&format!(r#"r="{address}""#)));
        }
        assert_eq!(load(&xml, ns)?, new);
    }
    Ok(())
}

#[test]
fn insert_before_between_and_after_without_rewriting_unknown_content() -> Result<()> {
    let ns = Conformance::Strict.sheet();
    let formula = r#"<x:c r="F3" s="1"><x:f>B3*2</x:f><x:v>4</x:v></x:c>"#;
    let foreign = r#"<c r="E3"><t>7</t></c>"#;
    let source = format!(
        r#"<x:worksheet xmlns:x="{ns}" xmlns="urn:test"><x:dimension ref="B3:F7"/>
        <x:sheetData><x:row r="3" spans="2:6"><x:c r="B3"><x:v>2</x:v></x:c>{foreign}{formula}<x:extLst/></x:row>
        <x:row r="6" hidden="1"/><x:row><x:c/><x:c t="inlineStr"><x:is><x:t/></x:is></x:c></x:row>
        </x:sheetData><x:extLst><c r="A1"/></x:extLst></x:worksheet>"#
    );
    let old = load(&source, ns)?;
    assert_eq!(old.cells().count(), 4);
    assert_eq!(old.cell(2, 5).unwrap().text, "4");
    let mut new = old.clone();
    for (r, c) in [
        (0, 2),
        (2, 0),
        (2, 3),
        (2, 8),
        (4, 0),
        (5, 5),
        (6, 0),
        (6, 1),
        (8, 2),
    ] {
        set(&mut new, r, c, REVISED)?;
    }
    set(&mut new, 2, 1, "3")?;
    let (xml, _) = update::table(&source, ns, &old, &new, &[], &Default::default())?;
    assert_eq!(load(&xml, ns)?, new);
    for fragment in [
        formula,
        foreign,
        r#"ref="A1:I9""#,
        r#"hidden="1""#,
        r#"<x:c r="B3"><x:v>3</x:v></x:c>"#,
        r#"<x:extLst><c r="A1"/></x:extLst>"#,
    ] {
        assert!(xml.contains(fragment));
    }
    assert!(xml.find(r#"r="I3""#).unwrap() < xml.find("<x:extLst/>").unwrap());
    Ok(())
}

#[test]
fn shared_values_stay_independent_and_skip_phonetics() -> Result<()> {
    let ns = Conformance::Transitional.sheet();
    let source = format!(
        r#"<worksheet xmlns="{ns}"><sheetData><row r="4"><c r="B4" t="s" s="2"><v>1</v></c>
        <c t="s"><v>1</v></c><c t="s"><v>0</v></c></row></sheetData></worksheet>"#
    );
    let sst = format!(
        r#"<q:sst xmlns:q="{ns}"><q:si><q:r><q:t>_xD83D__xDE00_</q:t></q:r><q:r><q:t>&amp;</q:t></q:r>
        <q:rPh sb="0" eb="1"><q:t>2</q:t></q:rPh></q:si><q:si><q:t>{ORIGINAL}</q:t></q:si></q:sst>"#
    );
    let shared = shared_strings(Some(&sst), ns, None)?;
    let bytes = 3 * Table::CELL_BYTES + 2 * ORIGINAL.len() + "😀&".len();
    let mut lookup = |i, left| shared_value(&shared, i, left);
    let input = xml::parse(&source)?;
    let sheet = root(&input, ns, "worksheet")?;
    assert_eq!(
        read_table(
            sheet,
            &mut lookup,
            &mut (bytes - 1),
            None,
            Default::default()
        ),
        Err(Error::Limit)
    );
    let mut remaining = bytes;
    let old = read_table(sheet, lookup, &mut remaining, None, Default::default())?;
    assert_eq!(remaining, 0);
    assert_eq!(old.cell(3, 1).unwrap().text, ORIGINAL);
    assert_eq!(old.cell(3, 3).unwrap().text, "😀&");
    let mut new = old.clone();
    set(&mut new, 3, 1, REVISED)?;
    let (xml, counts_changed) =
        update::table(&source, ns, &old, &new, &shared, &Default::default())?;
    assert!(counts_changed);
    assert!(xml.contains(r#"s="2""#));
    assert_eq!(xml.matches(r#"t="s""#).count(), 2);
    let mut remaining = MAX_EXPANDED_BYTES;
    let lookup = |i, left| shared_value(&shared, i, left);
    let edited = xml::parse(&xml)?;
    assert_eq!(
        read_table(
            root(&edited, ns, "worksheet")?,
            lookup,
            &mut remaining,
            None,
            Default::default(),
        )?,
        new
    );
    set(&mut new, 3, 3, REVISED)?;
    assert_eq!(
        update::table(&source, ns, &old, &new, &shared, &Default::default()),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn deletion_preserves_positions_and_lexical_values() -> Result<()> {
    let ns = Conformance::Transitional.sheet();
    let xml = format!(
        r#"<worksheet xmlns="{ns}"><sheetData><row><c r="B9" t="str"><v>{ORIGINAL}</v></c>
        <c t="b"><v>1</v></c><c t="e"><v>#REF!</v></c><c t="d"><v>2026-01-01</v></c>
        <c><f>SUM(B9:C9)</f></c></row></sheetData></worksheet>"#
    );
    let old = load(&xml, ns)?;
    let values: Vec<_> = old.cells().map(|(_, c)| c.text.as_str()).collect();
    assert_eq!(values, [ORIGINAL, "TRUE", "#REF!", "2026-01-01", ""]);
    assert_eq!(old.value(8, 4), eoc_model::CellValue::Number(46_023.0));
    let mut new = old.clone();
    new.remove(8, 1).unwrap();
    set(&mut new, 8, 2, "0")?;
    let (out, _) = update::table(&xml, ns, &old, &new, &[], &Default::default())?;
    assert_eq!(load(&out, ns)?, new);
    assert!(out.contains(r#"t="b"><v>0</v>"#));
    Ok(())
}

/// Excel shows a logical value as TRUE or FALSE. The file keeps what it stores.
#[test]
fn logical_cells_hold_the_words_excel_shows_and_the_file_keeps_its_own() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let ns = class.sheet();
        let xml = format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row><c t="b"><v>1</v></c><c t="b"><v>0</v></c>
            <c t="b"><v>true</v></c><c t="b"><v>false</v></c><c t="str"><v>1</v></c></row></sheetData></worksheet>"#
        );
        let old = load(&xml, ns)?;
        let values: Vec<_> = old.cells().map(|(_, c)| c.text.as_str()).collect();
        assert_eq!(values, ["TRUE", "FALSE", "TRUE", "FALSE", "1"]);
        let mut new = old.clone();
        set(&mut new, 0, 0, "FALSE")?;
        set(&mut new, 0, 3, "1")?;
        set(&mut new, 0, 4, "TRUE")?;
        let (out, _) = update::table(&xml, ns, &old, &new, &[], &Default::default())?;
        assert!(
            out.contains(r#"<c t="b"><v>0</v></c><c t="b"><v>0</v></c>"#),
            "{out}"
        );
        assert!(
            out.contains(r#"<c t="b"><v>true</v></c><c t="b"><v>1</v></c>"#),
            "{out}"
        );
        let back = load(&out, ns)?;
        assert_eq!(back, new);
        let value = |c| back.value(0, c);
        assert_eq!(value(0), eoc_model::CellValue::Boolean(false));
        assert_eq!(value(3), eoc_model::CellValue::Boolean(true));
        assert_eq!(value(4), eoc_model::CellValue::Text("TRUE".into()));
    }
    Ok(())
}

#[test]
fn refuse_destructive_edits_to_formulas_runs_and_covered_cells() -> Result<()> {
    let ns = Conformance::Strict.sheet();
    let source = format!(
        r#"<worksheet xmlns="{ns}"><sheetData><row>
        <c><f t="array" ref="A1:B1">1</f><v>1</v></c><c><v>1</v></c>
        <c t="inlineStr"><is><r><rPr><u/></rPr><t>{ORIGINAL}</t></r></is></c><c vm="1"/>
        </row></sheetData><mergeCells><mergeCell ref="E1:F1"/></mergeCells></worksheet>"#
    );
    let old = load(&source, ns)?;
    for c in [0, 1, 2, 3, 5] {
        let mut new = old.clone();
        set(&mut new, 0, c, REVISED)?;
        assert_eq!(
            update::table(&source, ns, &old, &new, &[], &Default::default()),
            Err(Error::Unrepresentable)
        );
    }
    let mut new = old.clone();
    set(&mut new, 0, 4, REVISED)?;
    assert_eq!(
        load(
            &update::table(&source, ns, &old, &new, &[], &Default::default())?.0,
            ns
        )?,
        new
    );
    Ok(())
}

#[test]
fn reject_invalid_coordinates_strings_and_namespaces() {
    let ns = Conformance::Strict.sheet();
    for data in [
        r#"<row r="0"/>"#,
        r#"<row r="1"><c r="A2"/></row>"#,
        r#"<row><c r="XFE1"/></row>"#,
        r#"<row><c r="A1048577"/></row>"#,
        r#"<row><c r="A1"/><c r="A1"/></row>"#,
        r#"<row><c r="A1" t="s"><v>0</v></c></row>"#,
        r#"<row><c t="inlineStr"><v>2</v></c></row>"#,
        r#"<row><c t="str"><v><b/></v></c></row>"#,
    ] {
        let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData>{data}</sheetData></worksheet>"#);
        assert!(load(&xml, ns).is_err(), "{data}");
    }
    // Excel writes half a character like this, so it is no fault.
    let half = r#"<row><c t="str"><v>_xD800_</v></c></row>"#;
    let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData>{half}</sheetData></worksheet>"#);
    let text = eoc_model::halves::from_units([0xd800]);
    assert_eq!(load(&xml, ns).unwrap().cell(0, 0).unwrap().text, text);
    let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#);
    assert_eq!(
        load(&xml, Conformance::Transitional.sheet()),
        Err(Error::InvalidXml)
    );
}

#[test]
fn inline_text_has_simple_content_and_marks_its_outer_spaces() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let ns = class.sheet();
        let source = format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row>
            <c t="inlineStr"><is><t/></is></c>
            <c t="inlineStr"><is><t xml:space="preserve">{ORIGINAL}</t></is></c>
            <c t="inlineStr"><is><t xml:space="default"/></is></c>
            </row></sheetData></worksheet>"#
        );
        let old = load(&source, ns)?;
        let mut new = old.clone();
        for col in 0..4 {
            set(&mut new, 0, col, " \t_x0020_ \n")?;
        }
        let (xml, _) = update::table(&source, ns, &old, &new, &[], &Default::default())?;
        // Excel drops the spaces at both ends of every text without the mark.
        let kept = "<t xml:space=\"preserve\"> \t_x005F_x0020_ \n</t>";
        assert_eq!(xml.matches(kept).count(), 4);
        assert_eq!(load(&xml, ns)?, new);
    }
    Ok(())
}

#[test]
fn literal_hex_prefixes_stay_literal_before_an_escaped_unit() -> Result<()> {
    let ns = Conformance::Strict.sheet();
    for hi in 0..=u8::MAX {
        let mut original = String::new();
        let mut expected = String::new();
        for lo in 0..=u8::MAX {
            let code = u16::from_be_bytes([hi, lo]);
            original.push_str(&format!("_x{code:04X}\r"));
            expected.push_str(&format!("_x005F_x{code:04X}_x000D_"));
        }
        let value = strings::encode(&original)?;
        assert_eq!(value, expected);
        let xml = format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row><c t="inlineStr"><is><t>{value}</t></is></c></row></sheetData></worksheet>"#
        );
        assert_eq!(load(&xml, ns)?.cell(0, 0).unwrap().text, original);
    }
    for ch in (0..=31u8).map(char::from).chain(['\u{fffe}', '\u{ffff}']) {
        let input = format!("_xD800{ch}");
        let expected = if matches!(ch, '\t' | '\n') {
            input.clone()
        } else {
            format!("_x005F_xD800_x{:04X}_", u32::from(ch))
        };
        assert_eq!(strings::encode(&input)?, expected);
    }
    assert_eq!(strings::encode("_x0041")?, "_x0041");
    assert_eq!(strings::encode("_x0041é")?, "_x0041é");
    let at_limit = "_x0041\r".repeat(4681);
    assert_eq!(at_limit.len(), 32767);
    assert!(strings::encode(&at_limit).is_ok());
    assert_eq!(
        strings::encode(&(at_limit + "_")),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn internal_links_check_sheet_and_defined_names_before_their_targets_load() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let ns = class.sheet();
        let mut parts = indexed_book(class, "", "", "")?;
        let xml = parts
            .text("book/a.xml")?
            .replace(
                "</sheets>",
                r#"</sheets><definedNames>
            <definedName name="N">Sheet1!$A$1</definedName>
            <definedName name="M" localSheetId="1">'A'' B'!$A$1</definedName>
            </definedNames>"#,
            )
            .replace(ORIGINAL, "Sheet1")
            .replace(REVISED, "A' B");
        parts.set("book/a.xml", xml)?;
        parts.set(
            "book/z.xml",
            format!(
                r#"<worksheet xmlns="{ns}"><sheetData/><hyperlinks>
            <hyperlink ref="A1" location="'A'' B'!$A$1"/>
            <hyperlink ref="A2" location="sheet1!C2:D4"/>
            <hyperlink ref="A3" location="n"/>
            <hyperlink ref="A4" location="'A'' B'!M"/>
            <hyperlink ref="A5" location="Sheet2!A1"/>
            <hyperlink ref="A6" location="Sheet1!M"/>
            <hyperlink ref="A7" location="Sheet1!XFE1"/>
            <hyperlink ref="A8" location="M"/>
            <hyperlink ref="A9" location="Sheet1!"/>
            </hyperlinks></worksheet>"#
            ),
        )?;
        let parts = Parts::read(&parts.encode()?)?;
        let model = first_sheet(&parts)?;
        assert!(!parts.loaded("book/b.xml"));
        let id = model.order()[0];
        let broken: Vec<_> = model
            .diagnostics()
            .map(|d| {
                assert_eq!(d.kind, DiagnosticKind::BrokenLink);
                assert!(!d.blocks_save);
                d.location.clone()
            })
            .collect();
        assert_eq!(
            broken,
            (4..9)
                .map(|row| Location::Cells(region(id, row..row + 1, 0..1)))
                .collect::<Vec<_>>()
        );
        model.check_save()?;
    }
    Ok(())
}

#[test]
fn shared_rich_runs_count_towards_the_expanded_sheet_limit() -> Result<()> {
    let cell = r#"<c t="s"><v>0</v></c>"#;
    let strings = r#"<si><r><rPr><rFont val="A"/></rPr><t>1</t></r></si>"#;
    let parts = indexed_book(Conformance::Strict, &cell.repeat(4), "", strings)?;
    let book = Opc::open(&parts)?;
    let cost = 4 * (Table::CELL_BYTES + 1);
    let mut remaining = cost;
    let mut model = Model::default();
    assert_eq!(
        read_range(&book, 0..1, &mut model, &mut remaining),
        Err(Error::Limit)
    );
    assert_eq!(remaining, cost);
    Ok(())
}

#[test]
fn styled_blanks_under_a_merge_reappear_after_split_and_accept_a_typed_value() -> Result<()> {
    use eoc_model::{CellAddress, CellValue};
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut input = indexed_book(
            class,
            r#"<c r="A1"><v>8.0</v></c><c r="B1" s="1"/><c r="C1"><f>A1+1</f></c>"#,
            "",
            "",
        )?;
        set_styles(
            &mut input,
            class,
            r#"<cellXfs count="2"><xf/><xf applyAlignment="1"><alignment wrapText="1"/></xf></cellXfs>"#,
        )?;
        let path = "book/z.xml";
        input.set(
            path,
            input.text(path)?.replace(
                "</worksheet>",
                r#"<mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#,
            ),
        )?;
        let (package, doc) = crate::Package::open(&input.encode()?)?;
        let before = doc.snapshot()?;
        let t = before.model().order()[0];
        let at = |column| CellAddress {
            table: t,
            row: 0,
            column,
        };
        assert_eq!(before.model().cell_capability(at(1))?, Capability::Preserve);
        assert_eq!(before.model().cell_capability(at(0))?, Capability::Editable);
        let changed = doc.edit(before.version(), |tx| {
            eoc_table::edit::set_value(tx, at(0), CellValue::Number(17.))?;
            eoc_table::edit::split(tx, at(0))?;
            eoc_table::edit::set_value(tx, at(1), CellValue::Boolean(false))
        })?;
        let bytes = package.encode(&changed)?;
        let out = Parts::read(&bytes)?;
        let xml = out.text(path)?;
        assert!(!xml.contains("mergeCells"));
        assert_eq!(xml.matches(r#"r="B1""#).count(), 1);
        assert!(xml.contains(r#"s="1""#) && xml.contains("<f>A1+1</f>"));
        let (_, reopened) = crate::Package::open(&bytes)?;
        let loaded = reopened.snapshot()?;
        let data = eoc_table::workbook::table(loaded.model(), loaded.model().order()[0])?;
        assert_eq!(data.value(0, 0), CellValue::Number(17.));
        assert_eq!(data.value(0, 1), CellValue::Boolean(false));
        assert!(data.grid().unwrap().is_wrapped(0, 1));
        let restored = doc.undo(changed.version())?;
        assert_eq!(
            Parts::read(&package.encode(&restored)?)?.text(path)?,
            input.text(path)?
        );
    }
    Ok(())
}

#[test]
fn scalar_updates_choose_typed_numbers_and_leave_unmodified_lexical_values_intact() -> Result<()> {
    use eoc_model::CellValue;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let input = indexed_book(class, "<c><v>1</v></c><c><v>8.00</v></c>", "", "")?;
        let (package, doc) = crate::Package::open(&input.encode()?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut values = eoc_table::workbook::table(before.model(), id)?.clone();
        let cell = values.cell(0, 0).unwrap().clone();
        values.set_typed(0, 0, cell, CellValue::Number(17.0))?;
        let changed = doc.edit(before.version(), |tx| tx.replace(id, Object::Table(values)))?;
        let bytes = package.encode(&changed)?;
        let out = Parts::read(&bytes)?;
        assert!(out.text("book/z.xml")?.contains("<v>8.00</v>"));
        let (_, reopened) = crate::Package::open(&bytes)?;
        let snapshot = reopened.snapshot()?;
        assert_eq!(
            eoc_table::workbook::table(snapshot.model(), snapshot.model().order()[0])?.value(0, 0),
            CellValue::Number(17.)
        );
    }
    Ok(())
}

#[test]
fn editable_dynamic_addresses_bind_during_calculation_and_follow_edits() -> Result<()> {
    use eoc_model::{CalculatedValue as Value, CellAddress, CellValue};
    use eoc_table::{
        calculation::{Calculator, Command},
        edit::set_value,
        eval::Context,
    };
    let data = r#"<c><f>INDIRECT(B1)</f><v>999</v></c><c t="str"><v>C1</v></c><c><v>2</v></c><c><v>7</v></c><c><f>OFFSET(C1,0,F1)</f><v>999</v></c><c><v>1</v></c>"#;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let source = indexed_book(class, data, "", "")?.encode()?;
        let (pkg, doc) = crate::Package::open(&source)?;
        let base = doc.snapshot()?;
        let table = base.model().order()[0];
        let cell = |column| CellAddress {
            table,
            row: 0,
            column,
        };
        let context = Context {
            now: 45123.,
            seed: 57,
            cell_limit: 64,
        };
        let mut calc = Calculator::default();
        let first = calc
            .calculate(&doc, base.version(), Command::Full, context)
            .unwrap();
        assert!(first.failures.is_empty(), "{:?}", first.failures);
        assert_eq!(
            first.snapshot.confirmed_result(cell(0)),
            Some(&Value::Number(2.))
        );
        assert_eq!(
            first.snapshot.confirmed_result(cell(4)),
            Some(&Value::Number(7.))
        );
        let edited = doc.edit(first.snapshot.version(), |tx| {
            set_value(tx, cell(1), CellValue::Text("D1".into()))?;
            set_value(tx, cell(5), CellValue::Number(0.))
        })?;
        let next = calc
            .calculate(&doc, edited.version(), Command::Edit, context)
            .unwrap();
        assert!(next.failures.is_empty());
        let (_, loaded) = crate::Package::open(&pkg.encode(&next.snapshot)?)?;
        let saved = loaded.snapshot()?;
        for (column, number) in [(0, 7.), (4, 2.)] {
            let target = CellAddress {
                table: saved.model().order()[0],
                ..cell(column)
            };
            assert_eq!(
                next.snapshot.confirmed_result(cell(column)),
                Some(&Value::Number(number))
            );
            assert_eq!(
                saved.model().formula_cache(target),
                Some(&Value::Number(number))
            );
        }
    }
    Ok(())
}
