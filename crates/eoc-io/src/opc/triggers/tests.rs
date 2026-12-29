use super::*;

fn cleaned(source: &str) -> Result<String> {
    let output = clean(source)?.ok_or(Error::Unrepresentable)?;
    assert_eq!(clean(&output)?, None);
    Ok(output)
}

#[test]
fn simple_field_retains_cached_runs_and_ordinary_instructions() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let label = r#"<z:r><z:rPr><z:b/></z:rPr><z:t>MACROBUTTON &amp; 示例</z:t></z:r>"#;
        let page = r#"<z:fldSimple z:instr=" REF MACROBUTTON "/>"#;
        let before = format!(
            r#"<z:p xmlns:z="{w}"><z:fldSimple z:instr=" &#x6D;acroButton Missing Label"><z:fldData>AA==</z:fldData>{label}</z:fldSimple>{page}</z:p>"#
        );
        let expected = format!(r#"<z:p xmlns:z="{w}">{label}{page}</z:p>"#);
        assert_eq!(cleaned(&before)?, expected);
    }
    Ok(())
}

#[test]
fn split_and_nested_fields_keep_the_result_and_other_fields() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let begin = r#"<w:fldChar w:fldCharType="begin"/>"#;
        let separate = r#"<w:fldChar w:fldCharType="separate"/>"#;
        let end = r#"<w:fldChar w:fldCharType="end"/>"#;
        let outer = format!("{begin}<w:instrText> PAGE </w:instrText>{separate}");
        let label = "<w:t>图 2</w:t>";
        let before = format!(
            r#"<w:p xmlns:w="{w}"><w:r>{outer}
            <w:fldChar w:fldCharType="begin"><w:ffData><w:entryMacro w:val="Missing"/></w:ffData></w:fldChar>
            <w:instrText> MAC<!--ignored-->R</w:instrText></w:r>
            <w:r><w:instrText><![CDATA[Obut]]>&#x74;on Missing</w:instrText>{separate}{label}{end}{end}</w:r></w:p>"#
        );
        let output = cleaned(&before)?;
        assert!(output.contains(&outer));
        assert!(output.contains(&format!("{label}{end}</w:r>")));
        assert!(!output.contains("Missing"));
        assert_eq!(output.matches("fldCharType").count(), 3);
        assert_eq!(output.matches("<w:instrText").count(), 1);
    }
    Ok(())
}

#[test]
fn form_and_keyboard_metadata_leave_unrelated_properties_alone() -> Result<()> {
    let w = Conformance::Transitional.word();
    let before = format!(
        r#"<w:ffData xmlns:w="{w}"><w:entryMacro w:val="Missing"/><w:exitMacro w:val="Missing"/><w:enabled/></w:ffData>"#
    );
    assert_eq!(
        cleaned(&before)?,
        format!(r#"<w:ffData xmlns:w="{w}"><w:enabled/></w:ffData>"#)
    );
    let keys = format!(
        r#"<k:keymaps xmlns:k="{WORD_EXT}"><k:keymap k:kcmPrimary="0241"><k:macro k:macroName="Missing"/></k:keymap>
        <k:keymap><k:wll k:macroName="Missing"/></k:keymap><k:keymap><k:fci k:fciName="Keep"/></k:keymap></k:keymaps>"#
    );
    let output = cleaned(&keys)?;
    assert!(output.contains(r#"k:fciName="Keep""#));
    assert!(!output.contains("Missing"));
    Ok(())
}

#[test]
fn all_alternatives_including_nested_unselected_branches_are_cleaned() -> Result<()> {
    let w = Conformance::Strict.word();
    let before = format!(
        r#"<z:p xmlns:z="{w}" xmlns:m="{MC}" xmlns:u="urn:unseen">
        <m:AlternateContent><m:Choice Requires="u">
          <m:AlternateContent><m:Choice Requires="u">
            <z:r><z:fldChar z:fldCharType="begin"/><z:delInstrText>MACROBUTTON Missing</z:delInstrText><z:fldChar z:fldCharType="end"/></z:r>
          </m:Choice><m:Fallback><z:fldSimple z:instr="MACROBUTTON Missing"/></m:Fallback></m:AlternateContent>
        </m:Choice><m:Fallback>
          <z:fldSimple z:instr="MACROBUTTON Missing"><z:r><z:t>Label</z:t></z:r></z:fldSimple>
        </m:Fallback></m:AlternateContent></z:p>"#
    );
    let output = cleaned(&before)?;
    assert!(output.contains("<z:t>Label</z:t>"));
    assert_eq!(output.matches("<m:Fallback>").count(), 2);
    assert!(!output.contains("Missing"));
    assert!(!output.contains("fldChar"));
    Ok(())
}

#[test]
fn excel_removes_macro_names_without_changing_ordinary_names() -> Result<()> {
    for class in CLASSES {
        let s = class.sheet();
        let keep = r#"<definedName name="MacroNotes" vbProcedure="0" xlm="false">Sheet1!$A$1</definedName>"#;
        let workbook = format!(
            r#"<workbook xmlns="{s}" xmlns:e="{EXCEL_MACROS}"><workbookPr codeName="Missing" date1904="1"/>
            <definedNames>{keep}
            <definedName name="Missing1" vbProcedure="true">0</definedName>
            <definedName name="Missing2" xlm="1">0</definedName>
            <definedName name="Missing3" shortcutKey="A">0</definedName>
            <definedName name="_xlnm.Auto_x005F_Open">Missing4</definedName>
            <definedName name="Auto_Close">Missing5</definedName>
            </definedNames><extLst><ext uri="{NAME_EXTENSION}"><e:definedNames><e:definedName name="Missing1"/></e:definedNames></ext>
            <ext uri="unrelated"/></extLst></workbook>"#
        );
        let output = cleaned(&workbook)?;
        assert!(output.contains(keep));
        assert!(output.contains(r#"date1904="1""#));
        assert!(output.contains(r#"<ext uri="unrelated"/>"#));
        assert!(!output.contains("Missing"));
        assert!(!output.contains(NAME_EXTENSION));
    }
    Ok(())
}

#[test]
fn formulas_and_caches_survive_but_unclassified_calls_block_the_copy() -> Result<()> {
    for class in CLASSES {
        let s = class.sheet();
        let plain =
            r#"<c><f>IF(A1&gt;0,"Missing(""x"")",SUM('Q(2)'!A1:A2)+(B4+1))</f><v>4</v></c>"#;
        let future = "<c><f>_xlfn._xlws.FILTER(A1:A2,B1:B2)</f></c>";
        let input = format!(
            r#"<worksheet xmlns="{s}"><sheetPr codeName="Missing"/>{plain}{future}</worksheet>"#
        );
        let output = cleaned(&input)?;
        assert!(output.contains(plain));
        assert!(output.contains(future));
        for fragment in [
            "<f>SUM(1,Miss<!-- comment -->ing(A1))</f>",
            "<formula1>Missing&#x28;1)</formula1>",
            "<calculatedColumnFormula>Missing(A1)</calculatedColumnFormula>",
            r#"<definedName name="Range">Missing(1)</definedName>"#,
            r#"<definedName name="Flag" xlm="invalid">0</definedName>"#,
            r#"<definedName name="Other" refersTo="Missing(1)"/>"#,
        ] {
            let source = format!(r#"<worksheet xmlns="{s}">{fragment}</worksheet>"#);
            assert_eq!(clean(&source), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}

#[test]
fn drawing_and_control_properties_survive_in_both_representations() -> Result<()> {
    for class in CLASSES {
        let sheet = class.sheet();
        let xdr = class.drawing().replace("/main", "/spreadsheetDrawing");
        let source = format!(
            r#"<worksheet xmlns="{sheet}" xmlns:d="{xdr}" xmlns:v="{EXCEL_VML}" xmlns:m="{MC}">
            <sheetPr codeName='Missing' filterMode='1'/><controlPr macro = 'Missing' linkedCell="B4"/>
            <m:AlternateContent><m:Choice Requires="d">
              <d:sp macro="Missing"><d:pic macro="Missing" name="macro"/></d:sp>
            </m:Choice><m:Fallback>
              <v:ClientData><v:FmlaMacro>Missing</v:FmlaMacro><v:Row>2</v:Row></v:ClientData>
            </m:Fallback></m:AlternateContent></worksheet>"#
        );
        let output = cleaned(&source)?;
        assert!(!output.contains("Missing"));
        assert!(!output.contains("FmlaMacro"));
        assert!(output.contains("filterMode='1'"));
        assert!(output.contains(r#"linkedCell="B4""#));
        assert!(output.contains("<d:pic"));
        assert!(output.contains(r#"name="macro""#));
        assert!(output.contains("<v:Row>2</v:Row>"));
    }
    Ok(())
}

#[test]
fn actions_leave_shapes_text_and_ordinary_navigation_intact() -> Result<()> {
    for class in CLASSES {
        let a = class.drawing();
        let p = class.presentation();
        let keep = r#"<a:hlinkClick action="ppaction://hlinksldjump" tooltip="macro"/>"#;
        let text = "<a:t>ppaction://macro?name=Example</a:t>";
        let source = format!(
            r#"<p:sp xmlns:a="{a}" xmlns:p="{p}"><p:nvPr macro="Missing"/>
            <a:hlinkClick action="ppaction://macro?name=Missing"/>
            <a:hlinkHover action=" PPACTION://m&#97;cro?name=Missing "/>
            <a:hlinkMouseOver action="ppaction://%6dacro?name=Missing"/>
            {keep}{text}</p:sp>"#
        );
        let output = cleaned(&source)?;
        assert!(output.contains(keep));
        assert!(output.contains(text));
        assert!(output.contains("<p:nvPr"));
        assert!(!output.contains("Missing"));
    }
    Ok(())
}

#[test]
fn ambiguous_or_malformed_fields_never_emit_a_partial_copy() {
    let w = Conformance::Transitional.word();
    let begin = r#"<w:fldChar w:fldCharType="begin"/>"#;
    let end = r#"<w:fldChar w:fldCharType="end"/>"#;
    for body in [
        format!(r#"{begin}<w:instrText>MACROBUTTON Missing</w:instrText>"#),
        format!(
            r#"{begin}<w:instrText>MACRO</w:instrText><w:delInstrText>BUTTON</w:delInstrText>{end}"#
        ),
        format!(
            r#"<m:AlternateContent><m:Choice Requires="w">{begin}</m:Choice><m:Fallback>{end}</m:Fallback></m:AlternateContent>"#
        ),
        format!(r#"<w:footnote>{begin}</w:footnote><w:footnote>{end}</w:footnote>"#),
        r#"<w:fldSimple xmlns:q="urn:scoped" w:instr="MACROBUTTON Missing"><q:t/></w:fldSimple>"#
            .to_owned(),
    ] {
        let source = format!(r#"<w:p xmlns:w="{w}" xmlns:m="{MC}"><w:entryMacro/>{body}</w:p>"#);
        assert_eq!(clean(&source), Err(Error::Unrepresentable));
    }
}

#[test]
fn unknown_trigger_metadata_fails_closed_but_plain_text_is_untouched() {
    for source in [
        r#"<x:object xmlns:x="urn:other" macro="Missing"/>"#,
        r#"<x:unknown xmlns:x="urn:other" action="ppaction://macro?name=Missing"/>"#,
        r#"<shape href="macro:Missing"/>"#,
        r#"<item onAction="Missing"/>"#,
        r#"<x:macrosheet xmlns:x="http://schemas.microsoft.com/office/excel/2006/main"/>"#,
        r#"<x:customUI xmlns:x="http://schemas.microsoft.com/office/2009/07/customui"/>"#,
    ] {
        assert_eq!(clean(source), Err(Error::Unrepresentable));
    }
    assert_eq!(clean("<!DOCTYPE a><a/>"), Err(Error::InvalidXml));
    assert_eq!(
        clean("<a>MACROBUTTON macro VBA ppaction://macro</a>"),
        Ok(None)
    );
}

#[test]
fn ordinary_hyperlinks_and_macro_targets_are_distinct() {
    let w = Conformance::Strict.word();
    let link = |target: &str| {
        format!(r#"<w:p xmlns:w="{w}"><w:fldSimple w:instr=' HYPERLINK "{target}" '/></w:p>"#)
    };
    assert_eq!(
        clean(&link("https://example.invalid/macro?name=Missing")),
        Ok(None)
    );
    assert_eq!(clean(&link("macro%3AMissing")), Err(Error::Unrepresentable));
    assert_eq!(
        clean(&link("ppaction://macro?name=Missing")),
        Err(Error::Unrepresentable)
    );
}
