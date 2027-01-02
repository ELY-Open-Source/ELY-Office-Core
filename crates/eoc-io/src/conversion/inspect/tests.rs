use eoc_model::{Cell, Drawing, Model, Object, Shape, Table};

use super::*;
use crate::conversion::{Sheet, Visibility};
use crate::{Conformance::Strict, OdfVersion::V1_4Extended};

const DOC: &str = "word/document.xml";
const TAB: &str = "xl/worksheets/sheet1.xml";
const PAGE: &str = "ppt/slides/slide1.xml";
const TEXT_VALUE: &str = "初版往返校验文本";

fn substitute(parts: &mut Parts, path: &str, token: &str, new: &str) -> Result<()> {
    let source = parts.text(path)?;
    assert!(source.contains(token));
    parts.set(path, source.replacen(token, new, 1))
}

fn inspect(parts: &Parts) -> Result<Vec<ConversionDifference>> {
    let (package, _) = Package::open(&parts.encode()?)?;
    let mut changes = Vec::new();
    check(&package, &mut changes, false, None)?;
    Ok(changes)
}

fn location(
    parts: &Parts,
    changes: &[ConversionDifference],
    path: &str,
    raw: &str,
    name: &str,
    effect: ConversionEffect,
) -> Result<()> {
    let at = parts.text(path)?.find(raw).unwrap();
    let expected = ConversionDifference {
        subject: ConversionSubject::Markup {
            part: path.into(),
            bytes: at..at + raw.len(),
            name: name.into(),
        },
        effect,
    };
    assert!(changes.contains(&expected), "{expected:?} {changes:?}");
    Ok(())
}

fn discarded(changes: &[ConversionDifference], path: &str) {
    assert!(changes.contains(&ConversionDifference {
        subject: ConversionSubject::Part(path.to_owned()),
        effect: Discard,
    }));
}

#[test]
fn blank_and_plain_native_edits_need_only_a_format_rewrite() -> Result<()> {
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        for format in [
            app.ooxml(Strict),
            app.ooxml(Conformance::Transitional),
            app.odf(V1_4Extended),
        ] {
            let (package, document) = Package::create(format)?;
            assert_eq!(inspect(&package.parts)?, []);
            let snapshot = document.snapshot()?;
            let edited = document.edit(snapshot.version(), |tx| {
                let text = format!(" \t{TEXT_VALUE}\n  <&> ");
                match app {
                    DocumentApp::Doc => {
                        tx.replace(snapshot.model().order()[0], Object::Paragraph(text))?;
                    }
                    DocumentApp::Table => {
                        let id = snapshot.model().order()[0];
                        let Object::Table(mut tab) = snapshot.model().object(id)?.clone() else {
                            unreachable!()
                        };
                        tab.set(
                            8,
                            3,
                            Cell {
                                text,
                                ..Cell::default()
                            },
                        )
                        .unwrap();
                        tx.replace(id, Object::Table(tab))?;
                    }
                    DocumentApp::Show => {
                        tx.insert(Object::Drawing(Drawing {
                            left_emu: -1,
                            top_emu: 20,
                            width_emu: 360000,
                            height_emu: 720000,
                            shape: Shape::TextBox(text),
                        }))?;
                    }
                }
                Ok(())
            })?;
            let parts = Parts::read(&package.encode(&edited)?)?;
            assert_eq!(inspect(&parts)?, [], "{format:?}");
        }
    }
    Ok(())
}

#[test]
fn textbox_name_uses_only_the_ordinal_or_its_matching_allocated_id() -> Result<()> {
    for class in [Strict, Conformance::Transitional] {
        let (package, doc) = Package::create(FileFormat::Pptx(class))?;
        let snapshot = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 360000,
                height_emu: 720000,
                shape: Shape::TextBox(TEXT_VALUE.into()),
            }))?;
            Ok(())
        })?;
        let mut parts = Parts::read(&package.encode(&snapshot)?)?;
        assert_eq!(inspect(&parts)?, []);
        // The single-line insertion path uses the ordinal even though the root owns ID 1.
        let ordinal = r#"name="TextBox 1""#;
        let name = r#"name="TextBox 2""#;
        let label = r#"name="TextBox 3""#;
        substitute(&mut parts, PAGE, ordinal, name)?;
        assert_eq!(inspect(&parts)?, []);
        substitute(&mut parts, PAGE, name, label)?;
        location(&parts, &inspect(&parts)?, PAGE, label, "name", Discard)?;
        substitute(&mut parts, PAGE, label, name)?;
        substitute(
            &mut parts,
            PAGE,
            r#"id="2" name="TextBox 2""#,
            r#"id="3" name="TextBox 2""#,
        )?;
        location(&parts, &inspect(&parts)?, PAGE, name, "name", Discard)?;
    }
    Ok(())
}

#[test]
fn names_and_ordinary_hidden_states_are_retained_in_both_encodings() -> Result<()> {
    let mut model = Model::default();
    model.insert(Object::Table(Table::new(3, 2)?))?;
    model.insert(Object::Table(Table::new(3, 2)?))?;
    let tabs = [
        Sheet {
            name: "Sheet1".into(),
            visibility: Visibility::Hidden,
        },
        Sheet {
            name: TEXT_VALUE.into(),
            visibility: Visibility::Visible,
        },
    ];
    assert_eq!(
        inspect(&sheet::convert::build(&model, Strict, &tabs, false)?)?,
        []
    );
    assert_eq!(
        inspect(&odf::sheet::convert::build(&model, V1_4Extended, &tabs)?)?,
        []
    );
    Ok(())
}

#[test]
fn xlsx_typed_values_and_arrays_retain_editability_and_iso_dates_remain_located() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Table, Strict)?;
    let data = r#"<sheetData><row r="1">
<c r="A1"><f>1+1</f><v>2</v></c><c r="B1" t="b"><v>1</v></c>
<c r="C1" t="d"><v>2026-12-29</v></c><c r="D1" t="e"><v>#N/A</v></c>
<c r="E1" t="str"><v>初版往返校验文本</v></c><c r="F1"><f t="array" ref="F1">1+1</f><v>2</v></c>
</row></sheetData>"#;
    substitute(&mut parts, TAB, "<sheetData/>", data)?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, TAB, "<v>2026-12-29</v>", "v", Flatten)?;
    assert_eq!(changes.len(), 1);
    Ok(())
}

#[test]
fn a_skipped_group_cannot_turn_its_cached_results_into_independent_inputs() -> Result<()> {
    for formula in [
        r#"<f t="array" ref="A1:B1">{1,2}</f>"#,
        r#"<f t="shared" ref="A1:B1" si="7">1</f>"#,
    ] {
        let mut parts = opc::blank(DocumentApp::Table, Strict)?;
        let follower = if formula.contains("shared") {
            r#"<f t="shared" si="7"/>"#
        } else {
            ""
        };
        let data = format!(
            r#"<sheetData><row><c>{formula}<v>1</v></c><c>{follower}<v>2</v><extLst/></c></row></sheetData>"#
        );
        substitute(&mut parts, TAB, "<sheetData/>", &data)?;
        assert_eq!(inspect(&parts), Err(Error::Unrepresentable));
    }
    let mut parts = odf::blank(DocumentApp::Table, V1_4Extended)?;
    let cell = r#"<table:table-cell xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2"
        table:formula="of:=1" table:number-matrix-rows-spanned="1" office:value-type="float" office:value="1"/>"#;
    substitute(&mut parts, odf::CONTENT, "<table:table-cell/>", cell)?;
    assert_eq!(inspect(&parts), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn ods_preserves_known_formulas_and_locates_unsupported_expressions_and_display_changes()
-> Result<()> {
    let mut parts = odf::blank(DocumentApp::Table, V1_4Extended)?;
    let data = r#"<table:table-cell xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2"
table:formula="of:=1+1" office:value-type="float" office:value="2"><text:p>2.00</text:p></table:table-cell>
<table:table-cell office:value-type="string" office:string-value="初版往返校验文本"><text:p>初版往返校验文本</text:p></table:table-cell>
<table:table-cell table:formula="u:=1+1" office:value-type="percentage" office:value="2"><text:p>2</text:p></table:table-cell>"#;
    substitute(&mut parts, odf::CONTENT, "<table:table-cell/>", data)?;
    let changes = inspect(&parts)?;
    for (raw, name, effect) in [
        (r#"table:formula="u:=1+1""#, "formula", LoseEditability),
        (r#"office:value-type="percentage""#, "value-type", Flatten),
        ("<text:p>2.00</text:p>", "p", Discard),
    ] {
        location(&parts, &changes, odf::CONTENT, raw, name, effect)?;
    }
    assert_eq!(changes.len(), 3);
    Ok(())
}

#[test]
fn inactive_alternatives_fields_styles_and_extensions_are_not_plain_text() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Doc, Strict)?;
    let branches = format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}">
<mc:Choice Requires="u"><u:t/></mc:Choice>
<mc:Fallback><w:r><w:t>初版往返校验文本</w:t></w:r></mc:Fallback>
</mc:AlternateContent>"#
    );
    let field = r#"<w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#;
    let paragraph = format!(
        r#"<w:p xmlns:u="urn:eoc:test"><w:r><w:rPr><w:b/></w:rPr><w:t u:data="1">初版往返校验文本</w:t></w:r>
{branches}{field}<!--1--></w:p>"#
    );
    substitute(&mut parts, DOC, "<w:p/>", &paragraph)?;
    let changes = inspect(&parts)?;
    for (raw, name, effect) in [
        (branches.as_str(), "AlternateContent", Flatten),
        ("<u:t/>", "t", Discard),
        (field, "fldSimple", LoseEditability),
        ("<w:b/>", "b", Discard),
        (r#"u:data="1""#, "data", Discard),
        ("<!--1-->", "#comment", Discard),
    ] {
        location(&parts, &changes, DOC, raw, name, effect)?;
    }
    Ok(())
}

#[test]
fn a_link_is_reported_even_when_the_destination_is_valid() -> Result<()> {
    let mut parts = opc::unstyled(Strict)?;
    let rel = Strict.rel();
    let link = format!(
        r#"<w:hyperlink xmlns:r="{rel}" r:id="rId1"><w:r><w:t>初版往返校验文本</w:t></w:r></w:hyperlink>"#
    );
    substitute(&mut parts, DOC, "<w:p/>", &format!("<w:p>{link}</w:p>"))?;
    let path = relationship::path(DOC);
    let edge = format!(
        r#"<Relationship Id="rId1" Type="{rel}/hyperlink" Target="https://example.invalid/" TargetMode="External"/>"#
    );
    parts.add(
        &path,
        format!(
            r#"<Relationships xmlns="{}">{edge}</Relationships>"#,
            relationship::NS
        ),
    )?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, DOC, &link, "hyperlink", Flatten)?;
    location(&parts, &changes, &path, &edge, "Relationship", Discard)?;
    Ok(())
}

#[test]
fn modified_presentation_defaults_and_unreferenced_payloads_need_confirmation() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Show, Strict)?;
    let changed = [
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/theme/theme1.xml",
    ];
    let added = [
        "ppt/notesSlides/notesSlide1.xml",
        "ppt/embeddings/oleObject1.bin",
        "ppt/media/image1.png",
        "docProps/custom.xml",
    ];
    for name in changed {
        parts.set(name, format!("{}<!--1-->", parts.text(name)?))?;
    }
    for name in added {
        parts.add(name, "<x/>".into())?;
    }
    substitute(&mut parts, PAGE, "<p:sld ", r#"<p:sld show="0" "#)?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, PAGE, r#"show="0""#, "show", Discard)?;
    for name in changed.into_iter().chain(added) {
        discarded(&changes, name);
    }
    let (package, document) = Package::open(&parts.encode()?)?;
    let plan = package.plan_conversion(&document.snapshot()?, FileFormat::Odp(V1_4Extended))?;
    assert!(plan.requires_confirmation());
    assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
    let (converted, _) = Package::open(&plan.encode_confirmed()?)?;
    assert_eq!(
        converted.input(),
        Input::Document(FileFormat::Odp(V1_4Extended))
    );
    for path in added {
        assert!(!converted.parts.contains(path));
    }
    Ok(())
}

#[test]
fn odp_notes_and_hidden_pages_are_independent_of_the_default_master() -> Result<()> {
    let mut parts = odf::blank(DocumentApp::Show, V1_4Extended)?;
    let p = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
    let page = format!(
        r#"<draw:page xmlns:p="{p}" draw:master-page-name="Default" p:visibility="hidden">
<p:notes/></draw:page>"#
    );
    let source = parts.text(odf::CONTENT)?;
    let slot = xml::parse(source)?
        .descendants()
        .find(|n| n.has_tag_name((DRAW, "page")))
        .unwrap()
        .range();
    parts.set(odf::CONTENT, source.replace(&source[slot], &page))?;
    substitute(&mut parts, odf::STYLES, "25.4cm", "21cm")?;
    let changes = inspect(&parts)?;
    discarded(&changes, odf::STYLES);
    location(
        &parts,
        &changes,
        odf::CONTENT,
        r#"p:visibility="hidden""#,
        "visibility",
        Discard,
    )?;
    location(
        &parts,
        &changes,
        odf::CONTENT,
        "<p:notes/>",
        "notes",
        Discard,
    )?;
    Ok(())
}

#[test]
fn worksheet_relationships_determine_which_data_is_projected() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Table, Strict)?;
    let path = "xl/worksheets/data.xml";
    parts.add(path, parts.text(TAB)?.to_owned())?;
    substitute(&mut parts, "xl/_rels/workbook.xml.rels", TAB, path)?;
    substitute(&mut parts, opc::TYPES, TAB, path)?;
    substitute(
        &mut parts,
        TAB,
        "<sheetData/>",
        "<sheetData><row><c><v>1</v></c></row></sheetData>",
    )?;
    let changes = inspect(&parts)?;
    discarded(&changes, TAB);
    parts.remove(TAB)?;
    assert_eq!(inspect(&parts)?, []);
    substitute(
        &mut parts,
        path,
        "<sheetData/>",
        r#"<sheetData><row><c><v>2</v></c><c t="d"><v>2026-12-29</v></c></row></sheetData>"#,
    )?;
    let changes = inspect(&parts)?;
    assert_eq!(changes.len(), 1);
    location(&parts, &changes, path, "<v>2026-12-29</v>", "v", Flatten)
}

#[test]
fn shared_strings_distinguish_referenced_text_from_rich_and_unused_entries() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Table, Strict)?;
    let ns = Strict.sheet();
    let path = "xl/sharedStrings.xml";
    parts.add(
        path,
        format!(r#"<sst xmlns="{ns}"><si><t>初版往返校验文本</t></si></sst>"#),
    )?;
    let edge = format!(
        r#"<Relationship Id="rId2" Type="{}/sharedStrings" Target="/{path}"/></Relationships>"#,
        Strict.rel()
    );
    substitute(
        &mut parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &edge,
    )?;
    substitute(
        &mut parts,
        opc::TYPES,
        "</Types>",
        &format!("{}</Types>", opc::override_xml(path, STRINGS)?),
    )?;
    substitute(
        &mut parts,
        TAB,
        "<sheetData/>",
        r#"<sheetData><row><c t="s"><v>0</v></c></row></sheetData>"#,
    )?;
    assert_eq!(inspect(&parts)?, []);
    substitute(&mut parts, path, "<si><t>", "<si><r><rPr><b/></rPr><t>")?;
    let unused = "<si><t>修订后往返校验文本</t></si>";
    substitute(
        &mut parts,
        path,
        "</t></si>",
        &format!("</t></r></si>{unused}"),
    )?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, path, unused, "si", Discard)?;
    location(&parts, &changes, path, "<b/>", "b", Discard)
}

#[test]
fn an_inactive_shared_string_reference_is_not_a_live_dependency() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Table, Strict)?;
    let choice = r#"<mc:Choice Requires="u"><c t="s"><v>4</v></c></mc:Choice>"#;
    let data = format!(
        r#"<sheetData><row><mc:AlternateContent xmlns:mc="{MC}" xmlns:u="urn:eoc:test">
{choice}<mc:Fallback><c t="inlineStr"><is><t>初版往返校验文本</t></is></c></mc:Fallback>
</mc:AlternateContent></row></sheetData>"#
    );
    substitute(&mut parts, TAB, "<sheetData/>", &data)?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, TAB, choice, "Choice", Discard)?;
    let (package, document) = Package::open(&parts.encode()?)?;
    let plan = package.plan_conversion(&document.snapshot()?, FileFormat::Ods(V1_4Extended))?;
    assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
    let (output, _) = Package::open(&plan.encode_confirmed()?)?;
    assert!(output.parts.text(odf::CONTENT)?.contains(TEXT_VALUE));
    Ok(())
}

#[test]
fn an_empty_typed_cell_and_a_style_on_another_cell_are_not_ordinary_text() -> Result<()> {
    let mut parts = opc::blank(DocumentApp::Table, Strict)?;
    parts.add(
        "xl/styles.xml",
        r#"<styleSheet xmlns="http://purl.oclc.org/ooxml/spreadsheetml/main"><fonts count="1"><font/></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf xfId="0"/><xf numFmtId="2" xfId="0" applyNumberFormat="1"/></cellXfs></styleSheet>"#.into(),
    )?;
    substitute(
        &mut parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        r#"<Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/styles" Target="/xl/styles.xml"/></Relationships>"#,
    )?;
    substitute(
        &mut parts,
        "[Content_Types].xml",
        "</Types>",
        r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#,
    )?;
    let data = r#"<sheetData><row><c t="d"/><c s="1" t="inlineStr"><is><t>初版往返校验文本</t></is></c></row></sheetData>"#;
    substitute(&mut parts, TAB, "<sheetData/>", data)?;
    let changes = inspect(&parts)?;
    location(&parts, &changes, TAB, r#"t="d""#, "t", Flatten)?;
    location(&parts, &changes, TAB, r#"s="1""#, "s", Discard)?;
    Ok(())
}

#[test]
fn a_visibility_style_does_not_hide_other_table_properties() -> Result<()> {
    let mut parts = odf::blank(DocumentApp::Table, V1_4Extended)?;
    let unused = r#"<s:style s:family="table" s:name="ta2"/>"#;
    let content = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}">
<s:style s:family="table" s:name="ta1">
<s:table-properties table:display="true" s:width="1cm"/></s:style>
{unused}</office:automatic-styles><office:body>"#
    );
    substitute(&mut parts, odf::CONTENT, "<office:body>", &content)?;
    substitute(
        &mut parts,
        odf::CONTENT,
        "<table:table ",
        r#"<table:table table:style-name="ta1" "#,
    )?;
    let changes = inspect(&parts)?;
    assert_eq!(changes.len(), 2);
    location(
        &parts,
        &changes,
        odf::CONTENT,
        r#"s:width="1cm""#,
        "width",
        Discard,
    )?;
    location(&parts, &changes, odf::CONTENT, unused, "style", Discard)
}

#[test]
fn odt_fields_and_manifest_extensions_are_located_even_when_the_text_survives() -> Result<()> {
    let mut parts = odf::blank(DocumentApp::Doc, V1_4Extended)?;
    let field = "<text:page-number>1</text:page-number>";
    substitute(
        &mut parts,
        odf::CONTENT,
        "<text:p/>",
        &format!("<text:p>{field}</text:p>"),
    )?;
    substitute(
        &mut parts,
        odf::INDEX,
        "<manifest:manifest ",
        r#"<manifest:manifest xmlns:u="urn:eoc:test" u:data="1" "#,
    )?;
    let changes = inspect(&parts)?;
    location(
        &parts,
        &changes,
        odf::CONTENT,
        field,
        "page-number",
        LoseEditability,
    )?;
    location(
        &parts,
        &changes,
        odf::INDEX,
        r#"u:data="1""#,
        "data",
        Discard,
    )
}

#[test]
fn a_sheet_inspected_in_blocks_names_the_same_losses_and_places_as_one_tree() -> Result<()> {
    let class = Conformance::Transitional;
    let gap = " ".repeat(70 * 1024);
    let rows: String = (1..=12)
        .map(|r| {
            format!(
                r#"<row r="{r}" ht="{r}"><c r="A{r}" s="1"><v>{r}</v><x:n/></c><!--{r}--></row>stray{r}{gap}<?p {r}?>"#
            )
        })
        .collect();
    let source = format!(
        r#"<worksheet xmlns="{}" xmlns:x="urn:x"><cols><col min="1" max="2"/></cols><sheetData x:a="1">{rows}</sheetData><hyperlinks><hyperlink ref="A1"/></hyperlinks><!--end--></worksheet>"#,
        class.sheet()
    );
    assert!(Blocks::split(&source, List::Rows)?.is_split());
    let run = |blocks: bool| -> Result<Vec<String>> {
        let mut changes = Vec::new();
        let mut report = Report {
            changes: &mut changes,
            remaining: MAX_EXPANDED_BYTES,
            display_remaining: MAX_EXPANDED_BYTES,
            notes: 0,
            grouped: 0,
            to_ods: false,
        };
        let mut used = BTreeSet::new();
        let inspect =
            |part: &mut Markup<'_, '_>, node: Node<'_, '_>| worksheet(part, node, class, &mut used);
        if blocks {
            report.scan_blocks(TAB, &source, List::Rows, inspect)?;
        } else {
            report.scan(TAB, &source, inspect)?;
        }
        let mut found: Vec<_> = changes.iter().map(|c| format!("{c:?}")).collect();
        found.sort();
        Ok(found)
    };
    let whole = run(false)?;
    assert!(whole.len() > 12 * 5, "{whole:?}");
    assert_eq!(run(true)?, whole);
    Ok(())
}
