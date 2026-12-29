use eoc_model::Document;

use super::*;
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
    assert_eq!(sheet(&model, 1)?.cells().count(), 12);
    assert_eq!(sheet(&model, 1)?.cell(2, 2).unwrap().text, OLD);
    let value = format!(" {NEW}\t<&>\n ");
    let result = edit(&source, 1, |t| {
        put(t, 2, 2, &value)?;
        t.remove(3, 1);
        Ok(())
    })?;
    assert!(result.contains(blank()));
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
fn formulas_matrix_covered_cells_and_complex_content_block_overwrite() {
    let source = book(&format!(
        r#"<t:table t:name="Sheet1" xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <t:table-column t:number-columns-repeated="8"/><t:table-row>
        <t:table-cell t:formula="of:=1" o:value-type="float" o:value="1" t:number-matrix-columns-spanned="2"/>
        <t:table-cell/><t:covered-table-cell/><t:table-cell><x:p>{OLD}</x:p><x:p>{NEW}</x:p></t:table-cell>
        <t:table-cell><o:annotation/></t:table-cell><t:table-cell t:formula="of:=1"/>
        <t:table-cell t:protect="true"/><t:table-cell t:protected="true"/></t:table-row></t:table>"#
    ));
    for col in 0..8 {
        assert_eq!(
            edit(&source, 0, |t| put(t, 0, col, NEW)),
            Err(Error::Unrepresentable)
        );
    }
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
