use eoc_model::{Capability, DiagnosticKind, Document, Location, ModelError};

use super::*;
use crate::odf::CONTENT;
use crate::sheet::region;
use crate::xml::parse;

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";

fn book(inner: &str) -> String {
    format!(
        r#"<o:spreadsheet xmlns:o="{OFFICE}" xmlns:t="{TABLE}" xmlns:table="{TABLE}"
         xmlns:x="{TEXT}" xmlns:office="urn:x">{inner}</o:spreadsheet>"#
    )
}

fn load(source: &str) -> Result<Model> {
    let mut model = Model::default();
    crate::odf::read_all(
        parse(source)?.root_element(),
        DocumentApp::Table,
        &mut model,
    )?;
    Ok(model)
}

fn sheet(model: &Model, index: usize) -> Result<&Table> {
    let Object::Table(table) = model.object(model.order()[index])? else {
        return Err(Error::InvalidPackage);
    };
    Ok(table)
}

fn put(table: &mut Table, r: u32, c: u32, value: &str) -> Result<()> {
    table.set(
        r,
        c,
        Cell {
            text: value.into(),
            ..Cell::default()
        },
    )?;
    Ok(())
}

fn edit(
    source: &str,
    index: usize,
    apply: impl FnOnce(&mut Table) -> Result<()>,
) -> Result<String> {
    let doc = Document::new(load(source)?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[index];
    let mut update = sheet(before.model(), index)?.clone();
    apply(&mut update)?;
    let after = doc.edit(before.version(), |tx| tx.replace(id, Object::Table(update)))?;
    let mut edits = Edits::default();
    write(
        parse(source)?.root_element(),
        before.model(),
        after.model(),
        &mut edits,
        &Parts::default(),
        &Default::default(),
    )?;
    let result = edits.apply(source)?;
    let reopened = load(&result)?;
    assert_eq!(reopened.order().len(), after.model().order().len());
    for n in 0..reopened.order().len() {
        assert_eq!(sheet(&reopened, n)?, sheet(after.model(), n)?);
    }
    Ok(result)
}

#[test]
fn explicit_cell_identity_keeps_opaque_siblings_without_repeating_or_erasing_them() -> Result<()> {
    let opaque = r#"<u:anchor u:key="6"/>"#;
    let cell = format!(
        r#"<t:table-cell xml:id="id1" u:extra="7" o:value-type="string">
        <x:p>{OLD}</x:p>{opaque}</t:table-cell>"#
    );
    let source = book(&format!(
        r#"<t:table t:name="Sheet1" xmlns:u="urn:test">
        <t:table-column t:number-columns-repeated="2"/><t:table-row>{cell}</t:table-row></t:table>"#
    ));
    let output = edit(&source, 0, |table| put(table, 0, 0, NEW))?;
    assert!(output.contains(&format!("<x:p>{NEW}</x:p>{opaque}")));
    assert!(output.contains(r#"xml:id="id1" u:extra="7""#));
    assert_eq!(
        edit(&source, 0, |table| {
            table.remove(0, 0).unwrap();
            Ok(())
        }),
        Err(Error::Unrepresentable)
    );
    for blocked in [
        source.replace(r#" xml:id="id1""#, ""),
        source.replace(r#"xml:id="id1""#, r#"t:number-columns-repeated="2""#),
        source.replace(r#"u:key="6""#, r##"u:href="#id1""##),
    ] {
        assert!(matches!(
            edit(&blocked, 0, |table| put(table, 0, 0, NEW)),
            Err(Error::Model(ModelError::Restricted {
                level: Capability::Preserve,
                ..
            }))
        ));
    }
    Ok(())
}

#[test]
fn structural_edits_require_sheet_identity_and_unambiguous_anchors() -> Result<()> {
    let base = book(&format!(
        "{}{}",
        blank(),
        blank().replace("Sheet1", "Sheet2")
    ));
    for source in [
        base.replace("Sheet2", "Sheet1"),
        base.replace("Sheet2", "sheet1"),
        base.replace(r#" table:name="Sheet2""#, ""),
    ] {
        let doc = Document::new(load(&source)?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[1];
        assert!(before.model().sheet(id).is_none());
        assert!(matches!(
            doc.edit(before.version(), |tx| tx.move_to(id, 0)),
            Err(ModelError::Restricted {
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
                object: None
            })
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
        let xml = parse(&source)?;
        let root = xml.root_element();
        let tabs: Vec<_> = units(root, DocumentApp::Table).collect();
        assert_eq!(
            structure::verify(
                root,
                (&Parts::default(), &Default::default()),
                &tabs,
                &Default::default()
            ),
            Err(Error::Unrepresentable)
        );
    }
    for source in [
        base.replace("</o:spreadsheet>", "<t:database-ranges/></o:spreadsheet>"),
        base.replace(
            "</table:table><table:table ",
            "</table:table><!--1--><table:table ",
        ),
        base.replace(
            r#"table:name="Sheet2""#,
            r#"table:name="Sheet2" xml:id="x1""#,
        ),
    ] {
        let doc = Document::new(load(&source)?)?;
        let before = doc.snapshot()?;
        let moved = doc.edit(before.version(), |tx| {
            tx.move_to(before.model().order()[0], 1)
        })?;
        assert_eq!(
            write(
                parse(&source)?.root_element(),
                before.model(),
                moved.model(),
                &mut Edits::default(),
                &Parts::default(),
                &Default::default(),
            ),
            Err(Error::Unrepresentable)
        );
    }
    let names = "<t:named-expressions/>";
    let source = base.replace("</o:spreadsheet>", &format!("{names}</o:spreadsheet>"));
    let doc = Document::new(load(&source)?)?;
    let before = doc.snapshot()?;
    let moved = doc.edit(before.version(), |tx| {
        tx.move_to(before.model().order()[0], 1)
    })?;
    let mut edits = Edits::default();
    write(
        parse(&source)?.root_element(),
        before.model(),
        moved.model(),
        &mut edits,
        &Parts::default(),
        &Default::default(),
    )?;
    let result = edits.apply(&source)?;
    let reopened = load(&result)?;
    assert_eq!(reopened.sheet(reopened.order()[0]).unwrap().name, "Sheet2");
    assert_eq!(result.matches(names).count(), 1);
    Ok(())
}

#[test]
fn insert_into_blank_and_last_cell_without_materializing_gaps() -> Result<()> {
    let source = book(blank());
    let model = load(&source)?;
    let table = sheet(&model, 0)?;
    assert_eq!(
        (table.rows(), table.columns(), table.cells().count()),
        (ROWS, COLUMNS, 0)
    );
    let result = edit(&source, 0, |t| {
        put(t, 0, 0, OLD)?;
        put(t, 0, 2, "")?;
        put(t, ROWS - 1, COLUMNS - 1, NEW)
    })?;
    assert!(result.contains(r#"table:number-rows-repeated="1048574""#));
    assert!(result.contains(r#"table:number-columns-repeated="16383""#));
    assert!(result.len() < 3000);
    Ok(())
}

#[test]
fn explicit_empty_strings_survive_reopen_and_differ_from_absent_cells() -> Result<()> {
    let source = book(&format!(
        r#"<t:table t:name="Sheet1"><t:table-column t:number-columns-repeated="6"/><t:table-row>
        <t:table-cell><x:p/></t:table-cell><t:table-cell o:value-type="string"><x:p/></t:table-cell>
        <t:table-cell o:value-type="string"/><t:table-cell o:value-type="string" o:string-value=""/>
        <t:table-cell o:value-type="string"><x:p>{OLD}</x:p></t:table-cell><t:table-cell/>
        </t:table-row></t:table>"#
    ));
    let model = load(&source)?;
    let table = sheet(&model, 0)?;
    for c in 1..=3 {
        assert_eq!(table.cell(0, c).unwrap().text, "");
    }
    assert_eq!(table.cells().count(), 4);
    let result = edit(&source, 0, |table| {
        table.remove(0, 1);
        put(table, 0, 2, NEW)?;
        put(table, 0, 4, "")?;
        put(table, 0, 5, "")
    })?;
    let reopened = load(&result)?;
    assert_eq!(sheet(&reopened, 0)?.cell(0, 1), None);
    assert_eq!(sheet(&reopened, 0)?.cell(0, 4).unwrap().text, "");
    let ambiguous = book(
        r#"<t:table t:name="Sheet1"><t:table-row>
        <t:table-cell o:value-type="string"><x:list/></t:table-cell></t:table-row></t:table>"#,
    );
    assert_eq!(load(&ambiguous).err(), Some(Error::Unsupported));
    Ok(())
}

#[test]
fn sparse_repeated_blank_split_preserves_both_sides_and_styles() -> Result<()> {
    let source = book(
        r#"<t:table t:name="Sheet1"><t:table-column t:number-columns-repeated="16384"/>
        <t:table-row t:number-rows-repeated="1048576" t:style-name="r">
        <t:table-cell t:style-name="c" t:number-columns-repeated="16384"><x:p/></t:table-cell>
        </t:table-row></t:table>"#,
    );
    assert_eq!(sheet(&load(&source)?, 0)?.cells().count(), 0);
    let result = edit(&source, 0, |t| {
        put(t, 500_000, 4, OLD)?;
        put(t, 500_000, 7, NEW)?;
        put(t, 700_000, 0, NEW)
    })?;
    assert_eq!(result.matches(r#"t:style-name="r""#).count(), 5);
    assert_eq!(result.matches(r#"t:style-name="c""#).count(), 10);
    assert!(result.len() < 5000);
    Ok(())
}

#[test]
fn repeated_strings_in_grouped_rows_and_other_sheets_keep_their_values() -> Result<()> {
    let source = book(&format!(
        r#"{}<t:table><t:table-column t:number-columns-repeated="4"/>
        <t:table-row-group><t:table-header-rows><t:table-row/></t:table-header-rows>
        <t:table-rows><t:table-row t:number-rows-repeated='3'>
        <t:table-cell t:number-columns-repeated="4" o:value-type="string" o:string-value="{OLD}">
        <x:p><x:span x:style-name="a">{OLD}</x:span></x:p></t:table-cell>
        </t:table-row></t:table-rows></t:table-row-group></t:table>"#,
        blank()
    ));
    let model = load(&source)?;
    assert_eq!(model.order().len(), 2);
    assert!(model.sheet(model.order()[1]).is_none());
    assert_eq!(sheet(&model, 1)?.cells().count(), 12);
    assert_eq!(sheet(&model, 1)?.cell(2, 2).unwrap().text, OLD);
    let value = format!(" {NEW}\t<&>\n ");
    let result = edit(&source, 1, |t| {
        put(t, 2, 2, &value)?;
        t.remove(3, 1);
        Ok(())
    })?;
    assert!(result.contains(blank()));
    assert!(result.contains(r#"<t:table><t:table-column t:number-columns-repeated="4"/>"#));
    assert_eq!(result.matches("table:name=").count(), 1);
    assert!(result.contains(r#"x:style-name="a""#));
    assert!(result.contains("&#9;&lt;&amp;&gt;&#10;"));
    assert_eq!(sheet(&load(&result)?, 1)?.cells().count(), 11);
    Ok(())
}

#[test]
fn self_closing_targets_and_nested_tables_do_not_shift_sheet_coordinates() -> Result<()> {
    let source = book(&format!(
        r#"<t:table t:name="Sheet1"><t:table-column/><t:table-row>
        <t:table-cell><t:table><t:table-row><t:table-cell><x:p>{OLD}</x:p></t:table-cell>
        </t:table-row></t:table></t:table-cell><t:covered-table-cell/>
        <t:table-cell o:value-type="string" o:string-value="{OLD}" office:q="1"/>
        </t:table-row><t:table-row/><t:named-expressions/></t:table>"#
    ));
    let model = load(&source)?;
    assert_eq!(model.order().len(), 1);
    assert_eq!(sheet(&model, 0)?.cell(0, 2).unwrap().text, OLD);
    let result = edit(&source, 0, |t| {
        put(t, 0, 2, NEW)?;
        put(t, 1, 1, OLD)?;
        put(t, 4, 3, NEW)
    })?;
    assert!(result.contains(r#"office:q="1""#));
    assert!(result.contains("</table:table-row><t:named-expressions/>"));
    Ok(())
}

#[test]
fn ordinary_formula_edits_leave_matrix_covered_cells_and_complex_content_protected() -> Result<()> {
    let source = book(&format!(
        r#"<t:table t:name="Sheet1" xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <t:table-column t:number-columns-repeated="8"/><t:table-row>
        <t:table-cell t:formula="of:=1" o:value-type="float" o:value="1" t:number-matrix-columns-spanned="2"/>
        <t:table-cell/><t:covered-table-cell/><t:table-cell><x:p>{OLD}</x:p><x:p>{NEW}</x:p></t:table-cell>
        <t:table-cell><o:annotation/></t:table-cell><t:table-cell t:formula="of:=1"/>
        <t:table-cell t:protect="true"/><t:table-cell t:protected="true"/></t:table-row></t:table>"#
    ));
    let model = load(&source)?;
    let old = sheet(&model, 0)?;
    let tree = parse(&source)?;
    let node = units(tree.root_element(), DocumentApp::Table)
        .next()
        .ok_or(Error::InvalidPackage)?;
    assert_eq!(old.formula(0, 5), Some("=1"));
    let actual = edit(&source, 0, |t| put(t, 0, 5, NEW))?;
    let changed = load(&actual)?;
    assert_eq!(sheet(&changed, 0)?.value(0, 5), CellValue::Text(NEW.into()));
    assert_eq!(actual.matches(r#"t:formula="of:=1""#).count(), 1);
    assert!(actual.contains(r#"t:number-matrix-columns-spanned="2""#));
    for col in [0, 1, 2, 3, 4, 6, 7] {
        let mut new = old.clone();
        put(&mut new, 0, col, NEW)?;
        let mut available = MAX_EXPANDED_BYTES;
        let updates = changes(old, &new, &mut available)?;
        assert_eq!(
            edit_sheet(
                node,
                old,
                &updates,
                &mut Edits::default(),
                eoc_table::format::DateSystem::ODF
            ),
            Err(Error::Unrepresentable)
        );
        let (expected, kind) = if col < 6 {
            (Capability::Preserve, DiagnosticKind::UnsupportedObject)
        } else {
            (Capability::ReadOnly, DiagnosticKind::ProtectedRegion)
        };
        assert!(matches!(
            edit(&source, 0, |t| put(t, 0, col, NEW)),
            Err(Error::Model(ModelError::Restricted { level, reason, .. }))
                if level == expected && reason == kind
        ));
    }
    Ok(())
}

#[test]
fn repeated_protected_blanks_remain_sparse_and_leave_an_editable_column() -> Result<()> {
    let source = book(
        r#"<t:table><t:table-column t:number-columns-repeated="16384"/>
        <t:table-row t:number-rows-repeated="1048576">
        <t:table-cell t:number-columns-repeated="16383" t:protected="1"/>
        <t:table-cell t:protected="false"/></t:table-row></t:table>"#,
    );
    let model = load(&source)?;
    let id = model.order()[0];
    assert_eq!(sheet(&model, 0)?.cells().count(), 0);
    assert_eq!(model.diagnostics().count(), 2);
    assert!(
        model
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                && matches!(&d.location, Location::Source { object: None, .. }))
    );
    let issue = model
        .diagnostics()
        .find(|d| d.kind == DiagnosticKind::ProtectedRegion)
        .ok_or(Error::InvalidPackage)?;
    assert_eq!(issue.kind, DiagnosticKind::ProtectedRegion);
    assert_eq!(
        issue.location,
        Location::Cells(region(id, 0..ROWS, 0..COLUMNS - 1))
    );
    model.check_save()?;
    assert!(matches!(
        edit(&source, 0, |t| put(t, ROWS - 1, COLUMNS - 2, OLD)),
        Err(Error::Model(ModelError::Restricted {
            level: Capability::ReadOnly,
            ..
        }))
    ));
    let reopened = edit(&source, 0, |t| put(t, ROWS - 1, COLUMNS - 1, OLD))?;
    assert!(reopened.len() < 3000);
    assert!(!reopened.contains(":name="));
    assert!(reopened.contains(r#"t:protected="1""#));
    Ok(())
}

#[test]
fn protected_sheet_and_broken_link_coexist_with_external_link() -> Result<()> {
    let source = book(&format!(
        r##"<t:table t:protected="true" xmlns:l="http://www.w3.org/1999/xlink">
        <t:table-row><t:table-cell><x:p><x:a>{OLD}</x:a></x:p></t:table-cell>
        <t:table-cell><x:p><x:a l:href="https://example.invalid/">{NEW}</x:a></x:p></t:table-cell>
        <t:table-cell><x:p><x:a l:href="#Sheet1.B2">{OLD}</x:a></x:p></t:table-cell>
        <t:table-cell><x:p><x:a l:href="#Sheet2.B2">{OLD}</x:a></x:p></t:table-cell>
        </t:table-row></t:table>{}"##,
        blank()
    ));
    let model = load(&source)?;
    let id = model.order()[0];
    assert!(
        model.diagnostics().any(
            |d| d.kind == DiagnosticKind::ProtectedRegion && d.location == Location::Object(id)
        )
    );
    let mut links = model
        .diagnostics()
        .filter(|d| d.kind == DiagnosticKind::BrokenLink);
    assert_eq!(
        links.next().map(|d| &d.location),
        Some(&Location::Cells(region(id, 0..1, 0..1)))
    );
    assert_eq!(
        links.next().map(|d| &d.location),
        Some(&Location::Cells(region(id, 0..1, 3..4)))
    );
    assert!(links.next().is_none());
    assert!(matches!(
        edit(&source, 0, |t| put(t, 1, 2, OLD)),
        Err(Error::Model(ModelError::Restricted {
            level: Capability::ReadOnly,
            ..
        }))
    ));
    edit(&source, 1, |t| put(t, 0, 0, NEW))?;
    Ok(())
}

#[test]
fn repeated_formula_references_and_spans_do_not_expand_blank_inputs() -> Result<()> {
    let source = book(
        r#"<t:table xmlns:q="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <t:table-row><t:table-cell t:number-columns-repeated="3" t:formula="q:=SUM([.D2:.E3])+[.$G$4]"/>
        <t:table-cell t:number-columns-spanned="3" t:number-rows-spanned="2"/>
        <t:covered-table-cell t:number-columns-repeated="2"/></t:table-row></t:table>"#,
    );
    let model = load(&source)?;
    let id = model.order()[0];
    for area in [
        region(id, 1..3, 3..7),
        region(id, 3..4, 6..7),
        region(id, 0..2, 3..6),
    ] {
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                    && d.location == Location::Cells(area))
        );
    }
    assert_eq!(sheet(&model, 0)?.cells().count(), 0);
    model.check_save()?;
    assert!(matches!(
        edit(&source, 0, |t| put(t, 2, 6, OLD)),
        Err(Error::Model(ModelError::Restricted {
            level: Capability::Preserve,
            ..
        }))
    ));
    let result = edit(&source, 0, |t| put(t, 2, 7, OLD))?;
    assert!(!result.contains(":name="));
    assert!(result.contains(r#"t:formula="q:=SUM([.D2:.E3])+[.$G$4]""#));
    Ok(())
}

#[test]
fn unknown_formula_language_blocks_writes_without_treating_it_as_a_broken_link() -> Result<()> {
    let source = book(
        r#"<t:table xmlns:q="urn:unknown"><t:table-row>
        <t:table-cell t:formula="q:=1"/></t:table-row></t:table>"#,
    );
    let model = load(&source)?;
    assert!(model.diagnostics().any(|d| d.kind == DiagnosticKind::UnresolvedDependency
        && matches!(&d.location, Location::Source { part, object: None, .. } if part.as_ref() == "content.xml")));
    assert!(
        !model
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::BrokenLink)
    );
    assert!(matches!(
        edit(&source, 0, |t| put(t, 12, 17, OLD)),
        Err(Error::Model(ModelError::Restricted {
            level: Capability::Reject,
            ..
        }))
    ));
    Ok(())
}

#[test]
fn repetition_must_be_positive_bounded_and_fit_the_expanded_budget() {
    for (rows, cols, expected) in [
        (0, 1, Error::InvalidXml),
        (1, 0, Error::InvalidXml),
        (ROWS + 1, 1, Error::Limit),
        (1, COLUMNS + 1, Error::Limit),
        (ROWS, COLUMNS, Error::Limit),
    ] {
        let source = book(&format!(
            r#"<t:table t:name="Sheet1"><t:table-row t:number-rows-repeated="{rows}">
            <t:table-cell t:number-columns-repeated="{cols}"><x:p>{OLD}</x:p></t:table-cell>
            </t:table-row></t:table>"#
        ));
        assert_eq!(load(&source).err(), Some(expected));
    }
}

#[test]
fn repeated_cells_share_declarations_and_report_each_text_location() -> Result<()> {
    use crate::odf::{self, CONTENT, STYLE, XLINK};
    use eoc_model::DiagnosticKind::{
        BrokenLink, MissingFont, MissingGlyph, ProtectedRegion, UnsupportedObject,
    };
    use std::collections::BTreeSet;
    let body = format!(
        r##"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TABLE}" xmlns:x="{TEXT}" xmlns:s="{STYLE}" xmlns:l="{XLINK}"
        xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" o:version="1.4">
        <o:automatic-styles>
        <s:style s:name="P" s:family="table-cell"><s:text-properties s:font-family-asian="B" f:font-family="A"/></s:style>
        <s:style s:name="C" s:family="table-cell" s:parent-style-name="P"/>
        </o:automatic-styles><o:body><o:spreadsheet><t:table t:name="Sheet1"><t:table-column t:number-columns-repeated="4"/>
        <t:table-row t:number-rows-repeated="2"><t:table-cell t:style-name="C" t:number-columns-repeated="2" o:value-type="string">
        <x:p>1初</x:p></t:table-cell><t:table-cell t:protected="true"/>
        <t:table-cell o:value-type="string"><x:p><x:a l:href="#Z">0</x:a></x:p></t:table-cell>
        </t:table-row></t:table></o:spreadsheet></o:body></o:document-content>"##
    );
    let mut parts = odf::blank(DocumentApp::Table, crate::OdfVersion::V1_4)?;
    parts.set(CONTENT, body)?;
    let (package, doc) = crate::Package::open(&parts.encode()?)?;
    let snapshot = doc.snapshot()?;
    let table = snapshot.model().order()[0];
    let catalog = BTreeMap::from([("B".into(), BTreeSet::from(['1']))]);
    let issues = snapshot.diagnostics(&catalog)?;
    for kind in [BrokenLink, ProtectedRegion, UnsupportedObject] {
        assert!(issues.iter().any(|d| d.kind == kind));
    }
    for row in 0..2 {
        for column in 0..2 {
            let cell = CellAddress { table, row, column };
            for (kind, bytes, family) in [(MissingFont, 0..1, "A"), (MissingGlyph, 1..4, "B")] {
                let location = Location::CellText {
                    cell,
                    bytes,
                    family: family.into(),
                };
                assert!(
                    issues
                        .iter()
                        .any(|d| d.kind == kind && d.location == location)
                );
            }
        }
    }
    assert_eq!(
        issues
            .iter()
            .filter(|d| matches!(d.location, Location::CellText { .. }))
            .count(),
        8
    );
    let (reopened, _) = crate::Package::open(&package.encode(&snapshot)?)?;
    assert_eq!(reopened.part(CONTENT)?, parts.bytes(CONTENT)?);
    Ok(())
}

#[test]
fn repeated_font_runs_count_towards_the_expanded_sheet_limit() -> Result<()> {
    use crate::odf::STYLE;
    let source = format!(
        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TABLE}" xmlns:x="{TEXT}" xmlns:s="{STYLE}"
        xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
        <o:automatic-styles><s:style s:name="A" s:family="table-cell">
        <s:text-properties f:font-family="A" s:font-family-asian="B"/></s:style></o:automatic-styles>
        <o:body><o:spreadsheet><t:table t:name="Sheet1"><t:table-row t:number-rows-repeated="2">
        <t:table-cell t:style-name="A" t:number-columns-repeated="2" o:value-type="string"><x:p>1初</x:p></t:table-cell>
        </t:table-row></t:table></o:spreadsheet></o:body></o:document-content>"#
    );
    let doc = parse(&source)?;
    let root = doc.root_element();
    let sheet = root
        .descendants()
        .find(|n| n.has_tag_name((TABLE, "table")))
        .ok_or(Error::InvalidXml)?;
    let fonts = text::Fonts::new(root, None);
    let mut limit = size_of::<Object>() + 4 * (size_of::<Cell>() + "1初".len());
    let mut model = Model::default();
    assert_eq!(
        read(sheet, &mut model, &mut limit, &fonts),
        Err(Error::Limit)
    );
    assert!(model.order().is_empty());
    Ok(())
}

#[test]
fn content_too_large_to_rewrite_as_one_tree_refuses_edits_when_it_opens() -> Result<()> {
    let format = DocumentApp::Table.odf(crate::OdfVersion::V1_4);
    let (package, _) = crate::Package::create(format)?;
    let content = package.parts.text(CONTENT)?.to_owned();
    let used = parse(&content)?.descendants().count();
    let end = content.rfind("</office:spreadsheet>").unwrap();
    for (extra, editable) in [(-1isize, true), (0, true), (1, false)] {
        let pad = (crate::xml::MAX_NODES / 2 - used).strict_add_signed(extra);
        let (head, tail) = content.split_at(end);
        let mut parts = package.parts.clone();
        parts.set(CONTENT, [head, &"<!---->".repeat(pad), tail].concat())?;
        let (package, doc) = crate::Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut changed = sheet(base.model(), 0)?.clone();
        put(&mut changed, 3, 3, NEW)?;
        let after = doc.edit(base.version(), |tx| tx.replace(id, Object::Table(changed)));
        if !editable {
            assert!(matches!(
                after,
                Err(ModelError::Restricted {
                    reason: DiagnosticKind::UnsupportedObject,
                    ..
                })
            ));
            continue;
        }
        let (_, saved) = crate::Package::open(&package.encode(&after?)?)?;
        let saved = saved.snapshot()?;
        assert_eq!(
            sheet(saved.model(), 0)?.value(3, 3),
            CellValue::Text(NEW.into())
        );
    }
    Ok(())
}
