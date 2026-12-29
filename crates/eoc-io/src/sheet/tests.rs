use super::*;
use crate::Conformance;

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";

fn load(xml: &str, ns: &str) -> Result<Table> {
    let mut remaining = MAX_EXPANDED_BYTES;
    read_table(xml, ns, &mut [], &mut remaining)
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
        let (xml, _) = update::table(&source, ns, &old, &new, &[])?;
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
    let (xml, _) = update::table(&source, ns, &old, &new, &[])?;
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
    let doc = xml::parse(&sst)?;
    let mut shared = shared_strings(Some(&doc), ns)?;
    let bytes = 3 * size_of::<Cell>() + 2 * ORIGINAL.len() + "😀&".len();
    assert_eq!(
        read_table(&source, ns, &mut shared, &mut (bytes - 1)),
        Err(Error::Limit)
    );
    let mut remaining = bytes;
    let old = read_table(&source, ns, &mut shared, &mut remaining)?;
    assert_eq!(remaining, 0);
    assert_eq!(old.cell(3, 1).unwrap().text, ORIGINAL);
    assert_eq!(old.cell(3, 3).unwrap().text, "😀&");
    let mut new = old.clone();
    set(&mut new, 3, 1, REVISED)?;
    let (xml, counts_changed) = update::table(&source, ns, &old, &new, &shared)?;
    assert!(counts_changed);
    assert!(xml.contains(r#"s="2""#));
    assert_eq!(xml.matches(r#"t="s""#).count(), 2);
    let mut remaining = MAX_EXPANDED_BYTES;
    assert_eq!(read_table(&xml, ns, &mut shared, &mut remaining)?, new);
    set(&mut new, 3, 3, REVISED)?;
    assert_eq!(
        update::table(&source, ns, &old, &new, &shared),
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
    assert_eq!(values, [ORIGINAL, "1", "#REF!", "2026-01-01", ""]);
    let mut new = old.clone();
    new.remove(8, 1).unwrap();
    set(&mut new, 8, 2, "0")?;
    let (out, _) = update::table(&xml, ns, &old, &new, &[])?;
    assert_eq!(load(&out, ns)?, new);
    assert!(out.contains(r#"t="b"><v>0</v>"#));
    Ok(())
}

#[test]
fn refuse_destructive_edits_to_formulas_runs_and_covered_cells() -> Result<()> {
    let ns = Conformance::Strict.sheet();
    let source = format!(
        r#"<worksheet xmlns="{ns}"><sheetData><row>
        <c><f t="array" ref="A1:B1">1</f><v>1</v></c><c><v>1</v></c>
        <c t="inlineStr"><is><r><t>{ORIGINAL}</t></r></is></c><c vm="1"/>
        </row></sheetData><mergeCells><mergeCell ref="E1:F1"/></mergeCells></worksheet>"#
    );
    let old = load(&source, ns)?;
    for c in [0, 1, 2, 3, 5] {
        let mut new = old.clone();
        set(&mut new, 0, c, REVISED)?;
        assert_eq!(
            update::table(&source, ns, &old, &new, &[]),
            Err(Error::Unrepresentable)
        );
    }
    let mut new = old.clone();
    set(&mut new, 0, 4, REVISED)?;
    assert_eq!(
        load(&update::table(&source, ns, &old, &new, &[])?.0, ns)?,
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
        r#"<row><c t="str"><v>_xD800_</v></c></row>"#,
    ] {
        let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData>{data}</sheetData></worksheet>"#);
        assert!(load(&xml, ns).is_err());
    }
    let xml = format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#);
    assert_eq!(
        load(&xml, Conformance::Transitional.sheet()),
        Err(Error::InvalidXml)
    );
}

#[test]
fn inline_text_has_simple_content_and_preserves_existing_space_directives() -> Result<()> {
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
        let (xml, _) = update::table(&source, ns, &old, &new, &[])?;
        assert_eq!(xml.matches("<t> \t_x005F_x0020_ \n</t>").count(), 2);
        assert_eq!(xml.matches(r#"<t xml:space="preserve">"#).count(), 2);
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
